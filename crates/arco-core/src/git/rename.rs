//! Where a followed file came from when a commit adds it, like `git log --follow` and `git blame`.
//!
//! Only the followed file is a rename destination, so a commit that moves many files costs one
//! comparison per deleted file instead of one per added and deleted pair. Exact moves are found
//! by blob id; otherwise the most similar deleted file of at least `SIMILARITY` wins, preferring
//! the same file name on a tie, as Git does.

use arco_agent_api::Result;
use gix::{
    ObjectId,
    bstr::{BStr, BString, ByteSlice},
    diff::{
        blob::{Diff, InternedInput, sources::byte_lines},
        tree_with_rewrites::Change,
    },
    objs::tree::EntryMode,
};

use super::is_binary;
use crate::internal;

const SIMILARITY: f32 = 0.5;
/// Deleted files compared by content, and the bytes read for them.
const CANDIDATES: usize = 1_000;
const CANDIDATE_BYTES: usize = 64 * 1024 * 1024;

/// The path in `old_tree` that `path` (with entry `target` in `new_tree`) was renamed from.
pub(super) fn source(
    repo: &gix::Repository,
    old_tree: ObjectId,
    new_tree: ObjectId,
    path: &BStr,
    (target, target_mode): (ObjectId, EntryMode),
) -> Result<Option<BString>> {
    let old = repo.find_tree(old_tree).map_err(internal)?;
    let new = repo.find_tree(new_tree).map_err(internal)?;
    let options = gix::diff::Options::default().with_rewrites(None);
    let changes = repo
        .diff_tree_to_tree(Some(&old), Some(&new), Some(options))
        .map_err(internal)?;
    let deleted: Vec<(BString, ObjectId, EntryMode)> = changes
        .into_iter()
        .filter_map(|change| match change {
            Change::Deletion {
                location,
                entry_mode,
                id,
                ..
            } if entry_mode.is_blob_or_symlink() => Some((location, id, entry_mode)),
            _ => None,
        })
        .collect();
    let name = file_name(path);
    let same_kind = |mode: &EntryMode| mode.is_link() == target_mode.is_link();
    let exact = deleted
        .iter()
        .filter(|(_, id, mode)| *id == target && same_kind(mode))
        .max_by_key(|(location, _, _)| file_name(location.as_bstr()) == name);
    if let Some((location, _, _)) = exact {
        return Ok(Some(location.clone()));
    }
    if target_mode.is_link() {
        return Ok(None);
    }
    let new_data = repo.find_blob(target).map_err(internal)?.take_data();
    match_deleted_files(new_data, deleted, repo, name)
}

fn match_deleted_files(
    new_data: Vec<u8>,
    deleted: Vec<(BString, ObjectId, EntryMode)>,
    repo: &gix::Repository,
    name: &gix::bstr::BStr,
) -> Result<Option<BString>> {
    if is_binary(&new_data) {
        return Ok(None);
    }
    let mut budget = CANDIDATE_BYTES;
    let mut best: Option<(f32, bool, &BString)> = None;
    for (location, id, _) in deleted
        .iter()
        .filter(|(_, _, mode)| !mode.is_link())
        .take(CANDIDATES)
    {
        let size = repo.find_header(*id).map_err(internal)?.size() as usize;
        // Unchanged bytes are at most the smaller side, so this bounds the similarity.
        let (small, large) = (size.min(new_data.len()), size.max(new_data.len()));
        if large == 0 || (small as f32) < SIMILARITY * large as f32 || size > budget {
            continue;
        }
        budget -= size;
        let old_data = repo.find_blob(*id).map_err(internal)?;
        if is_binary(&old_data.data) {
            continue;
        }
        let similarity = similarity(&old_data.data, &new_data);
        if similarity < SIMILARITY {
            continue;
        }
        let same_name = file_name(location.as_bstr()) == name;
        let better = best.is_none_or(|(score, named, _)| {
            similarity > score || (similarity == score && same_name && !named)
        });
        if better {
            best = Some((similarity, same_name, location));
        }
    }
    Ok(best.map(|(_, _, location)| location.clone()))
}

/// Share of the larger side's bytes kept unchanged, as gitoxide scores renames.
fn similarity(old: &[u8], new: &[u8]) -> f32 {
    let input = InternedInput::new(byte_lines(old), byte_lines(new));
    let diff = Diff::compute(gix::diff::blob::Algorithm::Histogram, &input);
    let removed: usize = diff
        .hunks()
        .map(|hunk| {
            input.before[hunk.before.start as usize..hunk.before.end as usize]
                .iter()
                .map(|token| input.interner[*token].len())
                .sum::<usize>()
        })
        .sum();
    (old.len() - removed) as f32 / old.len().max(new.len()) as f32
}

fn file_name(path: &BStr) -> &BStr {
    path.rsplit_str("/").next().unwrap_or_default().as_bstr()
}
