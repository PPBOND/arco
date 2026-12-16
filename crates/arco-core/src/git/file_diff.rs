//! One file's changes in a commit, read when the user opens it from the commit's file list.

use arco_agent_api::Result;
use arco_proto::rpc::{GitCommitDiffResult, GitReviewRow, GitReviewRowKind};
use gix::{
    ObjectId,
    bstr::ByteSlice,
    diff::{
        blob::{Diff, Hunk, InternedInput, sources::byte_lines},
        tree_with_rewrites::Change,
    },
};

use super::{commit, is_binary};
use crate::{internal, not_found};

/// Bytes read from each side; larger files are reported as truncated without rows.
const BYTE_LIMIT: u64 = 16 * 1024 * 1024;
const ROW_LIMIT: usize = 12_000;
/// Unchanged lines shown around each change, as `git diff` does.
const CONTEXT: u32 = 3;

enum Side {
    Missing,
    Text(Vec<u8>),
    Binary,
    TooLarge,
}

pub(super) fn diff(
    repo: &gix::Repository,
    id: ObjectId,
    path: String,
    old_path: Option<String>,
) -> Result<GitCommitDiffResult> {
    let commit = repo
        .find_commit(id)
        .map_err(|_| not_found("Commit not found"))?;
    let parent = commit.decode().map_err(internal)?.parents().next();
    let tree = commit.tree().map_err(internal)?;
    let new = read(repo, &tree, &path)?;
    let mut old_path = old_path;
    let old = match parent {
        Some(parent) => {
            let base = repo
                .find_commit(parent)
                .map_err(internal)?
                .tree()
                .map_err(internal)?;
            let mut old = read(repo, &base, old_path.as_deref().unwrap_or(&path))?;
            // Blame knows only the path in the commit; a file that is new there may be a rename.
            if old_path.is_none()
                && matches!(old, Side::Missing)
                && let Some(source) = rename_source(repo, &base, &tree, &path)?
            {
                old = read(repo, &base, &source)?;
                old_path = Some(source);
            }
            old
        }
        None => Side::Missing,
    };
    let mut result = GitCommitDiffResult {
        path,
        old_path,
        ..Default::default()
    };
    let (old, new) = match (old, new) {
        (Side::Missing, Side::Missing) => return Err(not_found("File not found in this commit")),
        (Side::TooLarge, _) | (_, Side::TooLarge) => {
            result.truncated = true;
            return Ok(result);
        }
        (Side::Binary, _) | (_, Side::Binary) => {
            result.binary = true;
            return Ok(result);
        }
        (old, new) => (text(old), text(new)),
    };
    let algorithm = repo.diff_algorithm().map_err(internal)?;
    let input = InternedInput::new(byte_lines(&old), byte_lines(&new));
    let mut diff = Diff::compute(algorithm, &input);
    diff.postprocess_lines(&input);
    let hunks: Vec<Hunk> = diff.hunks().collect();
    let lines = (split(&old), split(&new));
    result.truncated = !rows(&hunks, &lines, &mut result.rows);
    Ok(result)
}

fn rename_source(
    repo: &gix::Repository,
    base: &gix::Tree<'_>,
    tree: &gix::Tree<'_>,
    path: &str,
) -> Result<Option<String>> {
    let changes = repo
        .diff_tree_to_tree(Some(base), Some(tree), Some(commit::diff_options()))
        .map_err(internal)?;
    Ok(changes.into_iter().find_map(|change| match change {
        Change::Rewrite {
            source_location,
            location,
            copy: false,
            ..
        } if location == path => Some(source_location.to_str_lossy().into_owned()),
        _ => None,
    }))
}

fn read(repo: &gix::Repository, tree: &gix::Tree<'_>, path: &str) -> Result<Side> {
    let Some(entry) = tree.lookup_entry(path.split('/')).map_err(internal)? else {
        return Ok(Side::Missing);
    };
    let mode = entry.mode();
    if !mode.is_blob() && !mode.is_link() {
        return Ok(Side::Binary);
    }
    let id = entry.object_id();
    if repo.find_header(id).map_err(internal)?.size() > BYTE_LIMIT {
        return Ok(Side::TooLarge);
    }
    let data = repo.find_blob(id).map_err(internal)?.detach().data;
    Ok(if is_binary(&data) {
        Side::Binary
    } else {
        Side::Text(data)
    })
}

fn text(side: Side) -> Vec<u8> {
    match side {
        Side::Text(data) => data,
        _ => Vec::new(),
    }
}

/// Lines as `byte_lines` counts them, without their line endings.
fn split(data: &[u8]) -> Vec<String> {
    data.split_inclusive(|&byte| byte == b'\n')
        .map(|line| {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            line.to_str_lossy().into_owned()
        })
        .collect()
}

/// Unified diff rows for `hunks`, merging changes whose context would touch; `false` once the row
/// limit cuts them off.
fn rows(
    hunks: &[Hunk],
    (old, new): &(Vec<String>, Vec<String>),
    rows: &mut Vec<GitReviewRow>,
) -> bool {
    let mut first = 0;
    while first < hunks.len() {
        let mut last = first;
        while last + 1 < hunks.len()
            && hunks[last + 1].before.start - hunks[last].before.end <= 2 * CONTEXT
        {
            last += 1;
        }
        let lead = hunks[first].before.start.min(CONTEXT);
        let (old_start, new_start) = (
            hunks[first].before.start - lead,
            hunks[first].after.start - lead,
        );
        let tail = (old.len() as u32 - hunks[last].before.end).min(CONTEXT);
        let (old_end, new_end) = (hunks[last].before.end + tail, hunks[last].after.end + tail);
        rows.push(hunk_header(old_start, old_end, new_start, new_end));
        let (mut o, mut n) = (old_start, new_start);
        for hunk in &hunks[first..=last] {
            while o < hunk.before.start {
                rows.push(row(
                    GitReviewRowKind::Context,
                    &old[o as usize],
                    Some(o),
                    Some(n),
                ));
                (o, n) = (o + 1, n + 1);
            }
            append_changes(rows, hunk, old, new);
            (o, n) = (hunk.before.end, hunk.after.end);
            if rows.len() >= ROW_LIMIT {
                rows.truncate(ROW_LIMIT);
                return false;
            }
        }
        while o < old_end {
            rows.push(row(
                GitReviewRowKind::Context,
                &old[o as usize],
                Some(o),
                Some(n),
            ));
            (o, n) = (o + 1, n + 1);
        }
        debug_assert_eq!(n, new_end);
        first = last + 1;
    }
    true
}

fn append_changes(rows: &mut Vec<GitReviewRow>, hunk: &Hunk, old: &[String], new: &[String]) {
    for line in hunk.before.clone() {
        rows.push(row(
            GitReviewRowKind::Removed,
            &old[line as usize],
            Some(line),
            None,
        ));
    }
    for line in hunk.after.clone() {
        rows.push(row(
            GitReviewRowKind::Added,
            &new[line as usize],
            None,
            Some(line),
        ));
    }
}

fn hunk_header(old_start: u32, old_end: u32, new_start: u32, new_end: u32) -> GitReviewRow {
    GitReviewRow {
        kind: GitReviewRowKind::Hunk,
        text: format!(
            "@@ -{} +{} @@",
            range(old_start, old_end),
            range(new_start, new_end)
        ),
        old_line: None,
        new_line: None,
    }
}

/// A hunk header range from 0-based bounds, written as Git does: an empty range names the line
/// before it, and a count of one is left out.
fn range(start: u32, end: u32) -> String {
    match end - start {
        0 => format!("{start},0"),
        1 => format!("{}", start + 1),
        count => format!("{},{count}", start + 1),
    }
}

fn row(kind: GitReviewRowKind, text: &str, old: Option<u32>, new: Option<u32>) -> GitReviewRow {
    GitReviewRow {
        kind,
        text: text.to_owned(),
        old_line: old.map(|line| line + 1),
        new_line: new.map(|line| line + 1),
    }
}
