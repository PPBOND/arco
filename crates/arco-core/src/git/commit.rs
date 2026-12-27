//! Details of one commit, read when the user opens it.

use arco_agent_api::Result;
use arco_proto::rpc::{GitCommitResult, GitFileChange, GitSignature};
use gix::{
    ObjectId,
    actor::SignatureRef,
    bstr::ByteSlice,
    diff::{
        blob::{Diff, InternedInput, sources::byte_lines},
        tree_with_rewrites::Change,
    },
    objs::tree::EntryMode,
};

use super::{is_binary, log};
use crate::{internal, not_found};

/// Files listed per commit.
const FILE_LIMIT: usize = 3_000;
/// Files whose line counts are computed, and the bytes read for them.
const STAT_FILES: usize = 1_000;
const STAT_BYTES: usize = 64 * 1024 * 1024;
/// Renames are compared by content only while added times deleted files stay under this squared;
/// gitoxide diffs each pair, so a large move otherwise costs seconds. Exact moves are always found.
const RENAME_LIMIT: usize = 100;

pub(super) fn detail(repo: &gix::Repository, id: ObjectId) -> Result<GitCommitResult> {
    let commit = repo
        .find_commit(id)
        .map_err(|_| not_found("Commit not found"))?;
    let decoded = commit.decode().map_err(internal)?;
    let parents: Vec<ObjectId> = decoded.parents().collect();
    let author = signature(decoded.author().map_err(internal)?)?;
    let committer = signature(decoded.committer().map_err(internal)?)?;
    let message = decoded.message.to_str_lossy().into_owned();
    let tree = commit.tree().map_err(internal)?;
    let base = match parents.first() {
        Some(parent) => repo
            .find_commit(*parent)
            .map_err(internal)?
            .tree()
            .map_err(internal)?,
        None => repo.empty_tree(),
    };
    let changes = repo
        .diff_tree_to_tree(Some(&base), Some(&tree), Some(diff_options()))
        .map_err(internal)?;
    let mut files: Vec<(GitFileChange, Option<(ObjectId, ObjectId)>)> =
        changes.into_iter().filter_map(file_change).collect();
    files.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    let files_truncated = files.len() > FILE_LIMIT;
    files.truncate(FILE_LIMIT);
    let algorithm = repo.diff_algorithm().map_err(internal)?;
    let mut budget = STAT_BYTES;
    let mut buffers = (Vec::new(), Vec::new());
    for (change, blobs) in files.iter_mut().take(STAT_FILES) {
        let Some((old, new)) = blobs else {
            continue;
        };
        let Some((additions, deletions)) =
            line_counts(repo, *old, *new, algorithm, &mut budget, &mut buffers)?
        else {
            continue;
        };
        change.additions = Some(additions);
        change.deletions = Some(deletions);
    }
    let (_, mut labels) = log::labels(repo)?;
    Ok(GitCommitResult {
        id: id.to_string(),
        parents: parents.iter().map(ToString::to_string).collect(),
        author,
        committer,
        message,
        refs: labels.remove(&id).unwrap_or_default(),
        files: files.into_iter().map(|(change, _)| change).collect(),
        files_truncated,
    })
}

/// Tree comparison with the rename detection the file list uses.
pub(super) fn diff_options() -> gix::diff::Options {
    gix::diff::Options::default().with_rewrites(Some(gix::diff::Rewrites {
        limit: RENAME_LIMIT,
        ..Default::default()
    }))
}

fn signature(signature: SignatureRef<'_>) -> Result<GitSignature> {
    let signature = signature.trim();
    let time = signature.time().map_err(internal)?;
    Ok(GitSignature {
        name: signature.name.to_str_lossy().into_owned(),
        email: signature.email.to_str_lossy().into_owned(),
        time: time.seconds,
        offset_minutes: time.offset / 60,
    })
}

/// A listed file and, when both sides are files, the blobs to count lines in.
fn file_change(change: Change) -> Option<(GitFileChange, Option<(ObjectId, ObjectId)>)> {
    let null = |id: &ObjectId| ObjectId::null(id.kind());
    let (status, path, old_path, mode, old, new) = match change {
        Change::Addition {
            location,
            entry_mode,
            id,
            ..
        } => ("added", location, None, entry_mode, null(&id), id),
        Change::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => ("deleted", location, None, entry_mode, id, null(&id)),
        Change::Modification {
            location,
            previous_id,
            entry_mode,
            id,
            ..
        } => ("modified", location, None, entry_mode, previous_id, id),
        Change::Rewrite {
            source_location,
            location,
            entry_mode,
            source_id,
            id,
            copy,
            ..
        } => {
            let (status, old_path) = if copy {
                ("added", None)
            } else {
                ("renamed", Some(source_location))
            };
            (status, location, old_path, entry_mode, source_id, id)
        }
    };
    if mode.is_tree() {
        return None;
    }
    let blobs = is_file(mode).then_some((old, new));
    Some((
        GitFileChange {
            path: path.to_str_lossy().into_owned(),
            status: status.into(),
            additions: None,
            deletions: None,
            old_path: old_path.map(|path| path.to_str_lossy().into_owned()),
        },
        blobs,
    ))
}

fn is_file(mode: EntryMode) -> bool {
    mode.is_blob() && !mode.is_link()
}

/// Added and deleted lines between two blobs (a null id is an empty side); `None` for binary
/// files or once the byte budget is spent.
fn line_counts(
    repo: &gix::Repository,
    old: ObjectId,
    new: ObjectId,
    algorithm: gix::diff::blob::Algorithm,
    budget: &mut usize,
    (old_buf, new_buf): &mut (Vec<u8>, Vec<u8>),
) -> Result<Option<(u32, u32)>> {
    for (id, buf) in [(old, &mut *old_buf), (new, &mut *new_buf)] {
        buf.clear();
        if id.is_null() {
            continue;
        }
        let header = repo.find_header(id).map_err(internal)?;
        let size = header.size() as usize;
        if size > *budget {
            *budget = 0;
            return Ok(None);
        }
        *budget -= size;
        let mut blob = repo.find_blob(id).map_err(internal)?;
        // Return the previous buffer to gitoxide without copying the new blob.
        std::mem::swap(buf, &mut blob.data);
        if is_binary(buf) {
            return Ok(None);
        }
    }
    let input = InternedInput::new(byte_lines(old_buf), byte_lines(new_buf));
    let mut diff = Diff::compute(algorithm, &input);
    diff.postprocess_lines(&input);
    Ok(Some((diff.count_additions(), diff.count_removals())))
}
