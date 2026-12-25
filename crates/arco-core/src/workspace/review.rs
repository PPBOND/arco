use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use arco_agent_api::Result;
use arco_proto::rpc::{
    FilePreviewContent, FileReview, GitReviewContextParams, GitReviewGap, GitReviewResult,
    GitReviewRow, GitReviewRowKind as Kind, ReviewSide,
};
use sha2::{Digest, Sha256};

use super::{
    Capture, Repository, TEXT_LIMIT, contained_path, has_git_component, open_preview_file,
    preview_relative, read_file, relative_path,
};
use crate::bad_request;

const ROW_LIMIT: usize = 12_000;
const CONTEXT_SCAN_LIMIT: usize = 8 * 1024 * 1024;
const CONTEXT_LINE_STRIDE: usize = 128;

#[derive(Default)]
pub(crate) struct ContextCache {
    old: tokio::sync::Mutex<Option<OldContext>>,
    review: tokio::sync::Mutex<Option<CachedReview>>,
}

struct CachedReview {
    root: PathBuf,
    head: String,
    requested_path: String,
    requested_old_path: Option<String>,
    inputs: ReviewInputs,
    result: Arc<GitReviewResult>,
}

type Stamp = Option<(SystemTime, u64)>;

#[derive(PartialEq, Eq)]
struct ReviewInputs {
    file: (PathBuf, Stamp),
    old_file: Option<(PathBuf, Stamp)>,
    index: (PathBuf, Stamp),
    attributes: Vec<Stamp>,
}

fn stamp(path: &Path) -> io::Result<Stamp> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some((metadata.modified()?, metadata.len()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn review_inputs(root: &Path, raw: &str, old: Option<&str>) -> Option<ReviewInputs> {
    let read = |raw| {
        let (_, path) = checked_path(root, raw).ok()?;
        let stamp = stamp(&path).ok()?;
        Some((path, stamp))
    };
    let file = read(raw)?;
    let old_file = match old {
        Some(old) => Some(read(old)?),
        None => None,
    };
    let dotgit = root.join(".git");
    let gitdir = if dotgit.is_dir() {
        dotgit
    } else {
        let mut link = String::new();
        File::open(dotgit)
            .ok()?
            .take(4096)
            .read_to_string(&mut link)
            .ok()?;
        let path = Path::new(
            link.trim_end_matches(['\n', '\r'])
                .strip_prefix("gitdir: ")?,
        );
        root.join(path)
    };
    let index = gitdir.join("index");
    let index = (index.clone(), stamp(&index).ok()?);
    let mut attributes = vec![
        stamp(&gitdir.join("config")).ok()?,
        stamp(&gitdir.join("info/attributes")).ok()?,
    ];
    for (path, _) in std::iter::once(&file).chain(old_file.as_ref()) {
        for dir in path
            .parent()?
            .ancestors()
            .take_while(|dir| dir.starts_with(root))
        {
            attributes.push(stamp(&dir.join(".gitattributes")).ok()?);
        }
    }
    Some(ReviewInputs {
        file,
        old_file,
        index,
        attributes,
    })
}

struct OldContext {
    root: PathBuf,
    object: String,
    file: Arc<ContextText>,
}

struct ContextText {
    text: String,
    offsets: Vec<usize>,
    truncated: bool,
}

impl ContextText {
    fn new(capture: Capture) -> Result<Self> {
        let text = context_prefix(&capture.data, capture.truncated)?.to_owned();
        let mut offsets = vec![0];
        for (line, (index, _)) in text
            .bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .enumerate()
        {
            if (line + 1) % CONTEXT_LINE_STRIDE == 0 {
                offsets.push(index + 1);
            }
        }
        Ok(Self {
            text,
            offsets,
            truncated: capture.truncated,
        })
    }

    fn lines(&self, line: u32) -> impl Iterator<Item = &str> {
        let index = line as usize - 1;
        let text = self
            .offsets
            .get(index / CONTEXT_LINE_STRIDE)
            .map_or("", |offset| &self.text[*offset..]);
        text.lines().skip(index % CONTEXT_LINE_STRIDE)
    }
}

pub(crate) fn file_snapshot(content: &FilePreviewContent) -> Option<FileReview> {
    let FilePreviewContent::Text {
        text, truncated, ..
    } = content
    else {
        return None;
    };
    let mut last_line = text.lines().count();
    if *truncated && !text.ends_with('\n') {
        last_line = last_line.saturating_sub(1);
    } else if !truncated && text.is_empty() {
        last_line = 1;
    }
    Some(FileReview {
        snapshot: fingerprint(&[
            if *truncated { b"prefix" } else { b"text" },
            text.as_bytes(),
        ]),
        last_line: last_line as u32,
        notes: Vec::new(),
    })
}

pub(crate) fn fingerprint(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    faster_hex::hex_string(&hash.finalize())
}

pub(crate) fn tree_directory(root: &Path, raw: &str) -> Result<PathBuf> {
    let path = if raw.is_empty() {
        root.to_owned()
    } else {
        contained_path(root, &relative_path(raw)?)?
    };
    if !path.is_dir() || path.strip_prefix(root).is_ok_and(has_git_component) {
        return Err(bad_request("Expected a workspace directory"));
    }
    Ok(path)
}

fn checked_path(root: &Path, raw: &str) -> Result<(String, PathBuf)> {
    let path = relative_path(raw)?;
    let resolved = contained_path(root, &path)?;
    // The comparison checks directory entries against the Git index so it
    // can render gitlinks without allowing ordinary directory reads.
    if resolved.strip_prefix(root).is_ok_and(has_git_component) {
        return Err(bad_request("Expected a work tree file"));
    }
    Ok((preview_relative(&path), resolved))
}

fn read_context_lines(file: impl Read, start: u32, count: u32) -> Result<(Vec<String>, bool)> {
    let mut reader = BufReader::new(file.take((CONTEXT_SCAN_LIMIT + 1) as u64));
    let mut line = Vec::new();
    let mut total = 0;
    let mut bytes = 0;
    let mut lines = Vec::new();
    for number in 1..start.saturating_add(count) {
        line.clear();
        let read = reader
            .read_until(b'\n', &mut line)
            .map_err(crate::internal)?;
        if read == 0 {
            break;
        }
        total += read;
        if total > CONTEXT_SCAN_LIMIT {
            return Ok((lines, true));
        }
        let text = context_prefix(&line, false)?;
        if number >= start {
            let text = text
                .strip_suffix('\n')
                .map_or(text, |text| text.strip_suffix('\r').unwrap_or(text));
            bytes += text.len();
            if bytes > TEXT_LIMIT {
                return Err(bad_request(
                    "The requested context exceeds the response size limit",
                ));
            }
            lines.push(text.to_owned());
        }
    }
    Ok((lines, false))
}

fn context_prefix(data: &[u8], truncated: bool) -> Result<&str> {
    let complete = if truncated && !data.ends_with(b"\n") {
        &data[..data
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1)]
    } else {
        data
    };
    if complete
        .iter()
        .any(|byte| *byte < b' ' && !matches!(byte, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return Err(bad_request("Git context is only available for text files"));
    }
    std::str::from_utf8(complete)
        .map_err(|_| bad_request("Git context is only available for UTF-8 text"))
}

fn row(kind: Kind, text: &str, old_line: Option<u32>, new_line: Option<u32>) -> GitReviewRow {
    GitReviewRow {
        kind,
        text: text.into(),
        old_line,
        new_line,
    }
}

fn hunk_range(range: &str, prefix: char) -> Option<(u32, u32)> {
    let range = range.strip_prefix(prefix)?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    let start = start.parse::<u32>().ok()?;
    let count = count.parse::<u32>().ok()?;
    (count == 0 || start > 0).then_some((start, start.checked_add(count)?))
}

/// The old and the new lines of a hunk, each from its first line to the one after its last.
pub(super) fn hunk(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let mut words = line.strip_prefix("@@ ")?.split_whitespace();
    let old = hunk_range(words.next()?, '-')?;
    let new = hunk_range(words.next()?, '+')?;
    (words.next()? == "@@").then_some((old, new))
}

fn context_gaps(rows: &[GitReviewRow], truncated: bool) -> Vec<GitReviewGap> {
    let (mut old_line, mut new_line) = (1_u32, 1_u32);
    let mut found_hunk = false;
    let mut gaps = Vec::new();
    for (index, row) in rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.kind == Kind::Hunk)
    {
        let Some(((mut old, mut old_end), (mut new, mut new_end))) = hunk(&row.text) else {
            continue;
        };
        if old == old_end {
            old = old.saturating_add(1);
            old_end = old;
        }
        if new == new_end {
            new = new.saturating_add(1);
            new_end = new;
        }
        let count = old.checked_sub(old_line);
        if count.is_some_and(|n| n > 0) && count == new.checked_sub(new_line) {
            gaps.push(GitReviewGap {
                before_row: index as u32,
                old_line,
                new_line,
                count,
            });
        }
        (old_line, new_line) = (old_end, new_end);
        found_hunk = true;
    }
    if found_hunk && !truncated {
        gaps.push(GitReviewGap {
            before_row: rows.len() as u32,
            old_line,
            new_line,
            count: None,
        });
    }
    gaps
}

fn patch_rows(patch: &str, truncated: &mut bool) -> Vec<GitReviewRow> {
    let mut rows = Vec::new();
    let mut cursor = None;
    for line in patch.lines() {
        if rows.len() == ROW_LIMIT {
            *truncated = true;
            break;
        }
        if let Some(range) = hunk(line) {
            cursor = Some(range);
            rows.push(row(Kind::Hunk, line, None, None));
        } else if line == "\\ No newline at end of file" {
            rows.push(row(Kind::Meta, line, None, None));
        } else if let Some(((old, old_end), (new, new_end))) = cursor.as_mut() {
            let entry = match line.as_bytes().first() {
                Some(b' ') if old < old_end && new < new_end => {
                    let entry = row(Kind::Context, &line[1..], Some(*old), Some(*new));
                    *old += 1;
                    *new += 1;
                    entry
                }
                Some(b'-') if old < old_end => {
                    let entry = row(Kind::Removed, &line[1..], Some(*old), None);
                    *old += 1;
                    entry
                }
                Some(b'+') if new < new_end => {
                    let entry = row(Kind::Added, &line[1..], None, Some(*new));
                    *new += 1;
                    entry
                }
                _ => {
                    cursor = None;
                    continue;
                }
            };
            rows.push(entry);
        } else if line.starts_with("rename from ")
            || line.starts_with("rename to ")
            || line.starts_with("old mode ")
            || line.starts_with("new mode ")
        {
            rows.push(row(Kind::Meta, line, None, None));
        }
    }
    rows
}

pub(crate) fn side_path(
    result: &GitReviewResult,
    side: ReviewSide,
    start: u32,
    end: u32,
) -> Option<&str> {
    if !covers(&result.rows, side, start, end) {
        return None;
    }
    match side {
        ReviewSide::Old => result.old_path.as_deref(),
        ReviewSide::New => Some(&result.path),
        ReviewSide::Source => None,
    }
}

/// Whether lines `start..=end` of one side all appear in a single hunk of `rows`.
pub(crate) fn covers(rows: &[GitReviewRow], side: ReviewSide, start: u32, end: u32) -> bool {
    let mut next = start;
    for row in rows {
        if row.kind == Kind::Hunk {
            next = start;
        }
        let line = match side {
            ReviewSide::Old => row.old_line,
            ReviewSide::New => row.new_line,
            ReviewSide::Source => return false,
        };
        if line == Some(next) {
            if next == end {
                return true;
            }
            next += 1;
        }
    }
    false
}

#[path = "review/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "review/repository.rs"]
mod repository;
