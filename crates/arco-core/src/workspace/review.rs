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
    contained_path, has_git_component, open_preview_file, preview_relative, read_file,
    relative_path, Capture, Repository, TEXT_LIMIT,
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
    format!("{:x}", hash.finalize())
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
    if resolved.strip_prefix(root).is_ok_and(has_git_component) || resolved.is_dir() {
        return Err(bad_request("Expected a work tree file"));
    }
    Ok((preview_relative(&path), resolved))
}

impl Repository {
    pub(crate) async fn review(self, raw: &str, old: Option<&str>) -> Result<GitReviewResult> {
        self.review_at(raw, old, None, None).await
    }

    pub(crate) async fn review_since(
        self,
        raw: &str,
        old: Option<&str>,
        known: Option<&str>,
    ) -> Result<GitReviewResult> {
        self.review_at(raw, old, None, known).await
    }

    async fn review_at(
        mut self,
        raw: &str,
        old: Option<&str>,
        head: Option<Capture>,
        known: Option<&str>,
    ) -> Result<GitReviewResult> {
        let (path, absolute) = checked_path(self.root(), raw)?;
        let old = old
            .map(|raw| checked_path(self.root(), raw).map(|(path, _)| path))
            .transpose()?;
        let prelude = self.prelude().await?;
        self.config.extend(prelude.filters);
        let base = head.unwrap_or(prelude.base);
        let mut paths = vec![path.as_str()];
        if let Some(old) = old.as_deref() {
            let rename = self
                .run(
                    &[
                        "diff",
                        "--cached",
                        "--name-status",
                        "-z",
                        "--find-renames",
                        "--no-ext-diff",
                        "--no-textconv",
                        base.line(),
                        "--",
                        old,
                        &path,
                    ],
                    TEXT_LIMIT,
                )
                .await?;
            let matches = rename.is_some_and(|output| {
                let mut fields = output.data.split(|byte| *byte == 0);
                fields
                    .next()
                    .is_some_and(|status| status.starts_with(b"R") || status.starts_with(b"C"))
                    && fields.next() == Some(old.as_bytes())
                    && fields.next() == Some(path.as_bytes())
                    && fields.next() == Some(b"".as_slice())
                    && fields.next().is_none()
            });
            if !matches {
                return Err(bad_request("Git rename changed. Refresh the changes list"));
            }
            paths.push(old);
        }
        // The command runs at the worktree root. Older Git rejects --no-relative.
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--word-diff=none",
            "--submodule=short",
            "--ignore-submodules=dirty",
            "--output-indicator-new=+",
            "--output-indicator-old=-",
            "--output-indicator-context= ",
            "--unified=3",
            "--inter-hunk-context=0",
            "--find-renames",
            base.line(),
            "--",
        ];
        args.extend(paths);
        let output = self
            .run(&args, TEXT_LIMIT)
            .await?
            .ok_or_else(|| crate::internal("Could not read Git diff"))?;
        let snapshot = fingerprint(&[
            base.line().as_bytes(),
            path.as_bytes(),
            old.as_deref().unwrap_or_default().as_bytes(),
            &output.data,
            &[u8::from(output.truncated)],
        ]);
        let renamed = old.is_some();
        let mut result = GitReviewResult {
            old_path: Some(old.unwrap_or_else(|| path.clone())),
            path,
            snapshot,
            rows: Vec::new(),
            gaps: Vec::new(),
            binary: false,
            truncated: output.truncated,
            notes: Vec::new(),
        };
        let patch_text = String::from_utf8_lossy(&output.data);
        let patch = if output.truncated && !patch_text.ends_with('\n') {
            patch_text
                .rsplit_once('\n')
                .map_or("", |(complete, _)| complete)
        } else {
            &patch_text
        };
        let replaced = patch
            .lines()
            .take(3)
            .any(|line| line.starts_with("deleted file mode "))
            && absolute.is_file();
        if !renamed
            && patch
                .lines()
                .take(3)
                .any(|line| line.starts_with("new file mode "))
        {
            result.old_path = None;
        }
        result.binary = patch
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch");
        if !output.data.is_empty() && !replaced && known == Some(result.snapshot.as_str()) {
            return Ok(result);
        }
        if !result.binary {
            result.rows = patch_rows(patch, &mut result.truncated);
        }
        if output.data.is_empty() || replaced {
            let untracked = self
                .run(
                    &[
                        "ls-files",
                        "--others",
                        "--exclude-standard",
                        "-z",
                        "--",
                        &result.path,
                    ],
                    TEXT_LIMIT,
                )
                .await?;
            if untracked.is_some_and(|output| {
                output.data.strip_suffix(b"\0") == Some(result.path.as_bytes())
            }) {
                let root = self.root;
                let path = result.path.clone();
                let file =
                    tokio::task::spawn_blocking(move || read_file(Some(&root), &path, false))
                        .await
                        .map_err(crate::internal)??;
                if !replaced && !renamed {
                    result.old_path = None;
                }
                if let (
                    FilePreviewContent::Text {
                        text, truncated, ..
                    },
                    Some(review),
                ) = (file.content, file.review)
                {
                    result.binary = false;
                    result.snapshot =
                        fingerprint(&[result.snapshot.as_bytes(), review.snapshot.as_bytes()]);
                    let limit = if replaced && !result.rows.is_empty() {
                        let keep = ROW_LIMIT - (review.last_line as usize).min(ROW_LIMIT / 2) - 1;
                        result.truncated |= result.rows.len() > keep;
                        result.rows.truncate(keep);
                        let limit = ROW_LIMIT - result.rows.len() - 1;
                        result.rows.push(row(
                            Kind::Hunk,
                            &format!("@@ -0,0 +1,{} @@", review.last_line),
                            None,
                            None,
                        ));
                        limit
                    } else {
                        ROW_LIMIT
                    };
                    result.truncated |= truncated || review.last_line as usize > limit;
                    result.rows.extend(
                        text.lines()
                            .take((review.last_line as usize).min(limit))
                            .enumerate()
                            .map(|(index, line)| {
                                row(Kind::Added, line, None, Some(index as u32 + 1))
                            }),
                    );
                } else {
                    result.binary = result.rows.is_empty();
                }
            }
        }
        if !replaced && !result.binary && result.old_path.is_some() && absolute.is_file() {
            result.gaps = context_gaps(&result.rows, result.truncated);
        }
        if known == Some(result.snapshot.as_str()) {
            result.rows.clear();
            result.gaps.clear();
        }
        Ok(result)
    }

    pub(crate) async fn review_context(
        self,
        params: &GitReviewContextParams,
        cache: &ContextCache,
    ) -> Result<Vec<GitReviewRow>> {
        if !(1..=100).contains(&params.count) || params.old_line == 0 || params.new_line == 0 {
            return Err(bad_request(
                "Expected 1–100 context lines with positive offsets",
            ));
        }
        let Some(head) = self.prelude().await?.head else {
            return Ok(Vec::new());
        };
        let commit = head.line().to_owned();
        let inputs = review_inputs(self.root(), &params.path, params.old_path.as_deref());
        let cached = {
            let cache = cache.review.lock().await;
            cache
                .as_ref()
                .filter(|entry| {
                    entry.root == self.root()
                        && entry.head == commit
                        && entry.requested_path == params.path
                        && entry.requested_old_path == params.old_path
                        && inputs.as_ref() == Some(&entry.inputs)
                })
                .map(|entry| entry.result.clone())
        };
        let latest = if let Some(result) = cached {
            result
        } else {
            let mut result = self
                .clone()
                .review_at(&params.path, params.old_path.as_deref(), Some(head), None)
                .await?;
            result.rows = Vec::new();
            let result = Arc::new(result);
            if let Some(inputs) = inputs {
                if review_inputs(self.root(), &params.path, params.old_path.as_deref()).as_ref()
                    == Some(&inputs)
                {
                    *cache.review.lock().await = Some(CachedReview {
                        root: self.root().to_owned(),
                        head: commit.clone(),
                        requested_path: params.path.clone(),
                        requested_old_path: params.old_path.clone(),
                        inputs,
                        result: result.clone(),
                    });
                }
            }
            result
        };
        if latest.snapshot != params.snapshot {
            return Err(bad_request(
                "The reviewed snapshot changed. Refresh the diff",
            ));
        }
        let gap = latest
            .gaps
            .iter()
            .find(|gap| {
                let offset = params.old_line.checked_sub(gap.old_line);
                offset.is_some()
                    && offset == params.new_line.checked_sub(gap.new_line)
                    && offset
                        .and_then(|offset| offset.checked_add(params.count))
                        .is_some_and(|end| gap.count.is_none_or(|count| end <= count))
            })
            .ok_or_else(|| bad_request("The requested rows are outside an unchanged gap"))?;
        let Some(old_path) = &latest.old_path else {
            return Ok(Vec::new());
        };
        let spec = format!("{commit}:{old_path}");
        let old_read = async {
            let mut cached = cache.old.lock().await;
            if let Some(entry) = cached
                .as_ref()
                .filter(|entry| entry.root == self.root() && entry.object == spec)
            {
                return Ok(Some(entry.file.clone()));
            }
            let args = ["show", "--no-textconv", spec.as_str()];
            let Some(capture) = self
                .run(&args, CONTEXT_SCAN_LIMIT)
                .await?
                .filter(|capture| !capture.binary)
            else {
                return Ok(None);
            };
            let file = Arc::new(ContextText::new(capture)?);
            *cached = Some(OldContext {
                root: self.root().to_owned(),
                object: spec,
                file: file.clone(),
            });
            Ok(file.into())
        };
        let root = self.root().to_owned();
        let path = relative_path(&latest.path)?;
        let start = params.new_line;
        let count = params.count;
        let new_read = async {
            tokio::task::spawn_blocking(move || {
                let (file, _, _) = open_preview_file(&root.join(path), Some(&root))?;
                read_context_lines(file, start, count)
            })
            .await
            .map_err(crate::internal)?
        };
        let (old, (new, truncated)) = tokio::try_join!(old_read, new_read)?;
        let Some(old) = old else {
            return Ok(Vec::new());
        };
        let mut rows = Vec::new();
        for (offset, (old, new)) in old.lines(params.old_line).zip(&new).enumerate() {
            if old != new {
                return Err(bad_request(
                    "The reviewed context changed. Refresh the diff",
                ));
            }
            let offset = offset as u32;
            rows.push(row(
                Kind::Context,
                new,
                Some(params.old_line + offset),
                Some(params.new_line + offset),
            ));
        }
        if rows.len() < params.count as usize && (gap.count.is_some() || truncated || old.truncated)
        {
            return Err(bad_request(
                "Context is outside the 8 MiB scan limit or no longer matches the file",
            ));
        }
        Ok(rows)
    }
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

fn hunk(line: &str) -> Option<((u32, u32), (u32, u32))> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_independent_hunk_offsets_and_rejects_gaps() {
        let patch = "@@ -10,3 +20,4 @@\n same\n-old\n+new\n+another\n last\n\\ No newline at end of file\n@@ -90 +101 @@\n-other\n+fresh";
        let rows = patch_rows(patch, &mut false);
        assert_eq!((rows[1].old_line, rows[1].new_line), (Some(10), Some(20)));
        assert_eq!((rows[2].old_line, rows[2].new_line), (Some(11), None));
        assert_eq!((rows[4].old_line, rows[4].new_line), (None, Some(22)));
        let result = GitReviewResult {
            path: "new".into(),
            old_path: Some("old".into()),
            snapshot: String::new(),
            rows,
            gaps: vec![],
            binary: false,
            truncated: false,
            notes: vec![],
        };
        assert_eq!(side_path(&result, ReviewSide::Old, 10, 12), Some("old"));
        assert_eq!(side_path(&result, ReviewSide::New, 21, 23), Some("new"));
        assert_eq!(side_path(&result, ReviewSide::New, 23, 101), None);
        assert_eq!(side_path(&result, ReviewSide::Old, 20, 20), None);
    }

    #[test]
    fn excludes_only_the_incomplete_last_line_from_source_anchors() {
        let preview = |text: &str, truncated| FilePreviewContent::Text {
            text: text.into(),
            language: None,
            truncated,
        };
        assert_eq!(
            file_snapshot(&preview("a\r\n非", false)).unwrap().last_line,
            2
        );
        assert_eq!(
            file_snapshot(&preview("a\r\n非", true)).unwrap().last_line,
            1
        );
        assert_eq!(file_snapshot(&preview("a\r\n", true)).unwrap().last_line, 1);
        assert_eq!(file_snapshot(&preview("", false)).unwrap().last_line, 1);
    }
}
