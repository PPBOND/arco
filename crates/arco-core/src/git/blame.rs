//! Blame for the work tree version of a file, a block of lines at a time.
//!
//! The file's current bytes are blamed starting from HEAD, so lines changed in the work tree come
//! back without a commit. Results are cached per block of `BLOCK` lines under a snapshot of HEAD and
//! the file's bytes; scrolling asks only for blocks not yet blamed, in one traversal.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    ops::Range,
    path::Path,
    time::SystemTime,
};

use arco_agent_api::Result;
use arco_proto::rpc::{GitBlameRange, GitBlameResult};
use gix::{
    ObjectId,
    blame::{BlameRanges, Start},
    bstr::{BStr, BString, ByteSlice},
    config::tree::Core,
    objs::{Find, tree::EntryMode},
    worktree::stack::state::attributes::Source as AttributeSource,
};

use super::{Repo, bstr, is_binary, lines, rename, summary};
use crate::{
    bad_request, internal,
    workspace::{self, review::fingerprint},
};

const BLOCK: u32 = 512;
const MAX_LINES: u32 = 2_000;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const RENAME_HOPS: usize = 64;

pub(super) struct File {
    path: String,
    contents: Vec<u8>,
    head: Option<ObjectId>,
    pub(super) snapshot: String,
    /// The `review.snapshot` `workspace.readFile` reports for these bytes.
    file_snapshot: Option<String>,
    line_count: u32,
}

/// The index file's size and modification time; `None` when the repository has no index.
pub(super) type IndexStamp = Option<(u64, SystemTime)>;

/// What converting one file needs from the index, read once per index version: the
/// `.gitattributes` entries on the file's path, used where the work tree copy is missing, and the
/// blob staged for the file.
pub(crate) struct Staged {
    pub(super) stamp: IndexStamp,
    attributes: gix::index::State,
    blob: Option<ObjectId>,
}

impl Staged {
    pub(super) fn stamp(repo: &Repo) -> IndexStamp {
        let metadata = fs::metadata(repo.repo.index_path()).ok()?;
        Some((metadata.len(), metadata.modified().ok()?))
    }

    pub(super) fn read(repo: &Repo, path: &str, stamp: IndexStamp) -> Result<Self> {
        let mut staged = Self {
            stamp,
            attributes: gix::index::State::new(repo.repo.object_hash()),
            blob: None,
        };
        if stamp.is_none() {
            return Ok(staged);
        }
        let index = repo.repo.open_index().map_err(internal)?;
        staged.blob = index.entry_by_path(bstr(path)).map(|entry| entry.id);
        let mut directory = "";
        for (end, _) in path.match_indices('/').chain([(path.len(), "")]) {
            let candidate = if directory.is_empty() {
                Cow::Borrowed(".gitattributes")
            } else {
                Cow::Owned(format!("{directory}/.gitattributes"))
            };
            // Git reads an executable `.gitattributes` too, but gix maps only plain files, so both
            // regular modes enter as plain files. Symbolic links are never followed.
            if let Some(entry) = index.entry_by_path(bstr(&candidate)) {
                use gix::index::entry::Mode;
                if entry.mode == Mode::FILE || entry.mode == Mode::FILE_EXECUTABLE {
                    staged.attributes.dangerously_push_entry(
                        Default::default(),
                        entry.id,
                        gix::index::entry::Flags::empty(),
                        Mode::FILE,
                        bstr(&candidate),
                    );
                }
            }
            directory = &path[..end];
        }
        staged.attributes.sort_entries();
        Ok(staged)
    }
}

impl File {
    /// Reads the work tree file at `path`, already checked by `repo_path`.
    pub(super) fn read(repo: &Repo, path: &str, staged: &Staged) -> Result<Self> {
        let relative = Path::new(path);
        let unopenable = || bad_request("File does not exist or cannot be opened");
        let metadata = fs::symlink_metadata(repo.root.join(relative)).map_err(|_| unopenable())?;
        if !metadata.is_file() {
            return Err(bad_request("Expected a regular file"));
        }
        let resolved = workspace::work_tree_file(&repo.root, relative)?;
        let mut raw = Vec::new();
        fs::File::open(resolved)
            .map_err(|_| unopenable())?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(internal)?;
        if raw.len() as u64 > MAX_BYTES {
            return Err(bad_request("File is too large to blame"));
        }
        if is_binary(&raw) {
            return Err(bad_request("Binary files cannot be blamed"));
        }
        let file_snapshot = workspace::text_snapshot(&raw);
        let contents = to_git(&repo.repo, path, raw, staged)?;
        let head = repo.head()?;
        let snapshot = fingerprint(&[
            b"blame",
            head.as_ref().map_or(&[][..], |id| id.as_bytes()),
            &contents,
        ])[..32]
            .to_owned();
        Ok(Self {
            path: path.to_owned(),
            line_count: lines(&contents),
            contents,
            head,
            snapshot,
            file_snapshot,
        })
    }
}

/// The file's bytes as `git add` would store them, so lines Git sees as unchanged blame to their
/// commits. Applies the built-in `text`, `eol`, `working-tree-encoding` and `ident` conversions from
/// the attributes, read from the work tree or, where a `.gitattributes` is missing there, from the
/// index, and `core.autocrlf`; configured filter drivers are external commands and never run.
fn to_git(git: &gix::Repository, path: &str, raw: Vec<u8>, staged: &Staged) -> Result<Vec<u8>> {
    use gix::filter::plumbing::pipeline::convert::ToGitOutcome;
    let mut pipeline = conversion_pipeline(git);
    let mut attributes = git
        .attributes_only(&staged.attributes, AttributeSource::WorktreeThenIdMapping)
        .map_err(internal)?;
    let entry = attributes
        .at_path(path, Some(gix::index::entry::Mode::FILE))
        .map_err(internal)?;
    // `text=auto` keeps CRLF that the index already has; Git asks the index, so do the same.
    let mut index_object = |buf: &mut Vec<u8>| -> gix::Result<Option<()>> {
        let Some(id) = staged.blob else {
            return Ok(None);
        };
        Ok(match git.objects.try_find(&id, buf) {
            Ok(Some(object)) if object.kind == gix::objs::Kind::Blob => Some(()),
            _ => None,
        })
    };
    let converted = match pipeline
        .convert_to_git(
            raw.as_slice(),
            Path::new(path),
            &mut |_, attributes| {
                entry.matching_attributes(attributes);
            },
            &mut index_object,
        )
        .map_err(internal)?
    {
        ToGitOutcome::Unchanged(_) => None,
        ToGitOutcome::Buffer(data) => Some(data.to_vec()),
        ToGitOutcome::Process(mut read) => {
            let mut data = Vec::new();
            read.read_to_end(&mut data).map_err(internal)?;
            Some(data)
        }
    };
    Ok(converted.unwrap_or(raw))
}

fn conversion_pipeline(git: &gix::Repository) -> gix::filter::plumbing::Pipeline {
    use gix::filter::plumbing::{
        Pipeline, eol,
        pipeline::{CrlfRoundTripCheck, Options},
    };
    let config = git.config_snapshot();
    let auto_crlf = match config.string("core.autocrlf") {
        Some(value) => Core::AUTO_CRLF
            .try_into_autocrlf(value.as_bstr())
            .unwrap_or_default(),
        None => super::system_auto_crlf(),
    };
    let eol = config
        .string("core.eol")
        .and_then(|value| Core::EOL.try_into_eol(value.as_bstr()).ok());

    Pipeline::new(
        gix::command::Context::default(),
        git.object_hash(),
        Options {
            drivers: Vec::new(),
            eol_config: eol::Configuration { auto_crlf, eol },
            crlf_roundtrip_check: CrlfRoundTripCheck::Skip,
            encodings_with_roundtrip_check: Vec::new(),
        },
    )
}

#[derive(Clone)]
struct Entry {
    start: u32,
    len: u32,
    commit: Option<ObjectId>,
    source_start: u32,
    source_path: Option<String>,
}

pub(crate) struct Cached {
    pub(super) snapshot: String,
    blocks: HashMap<u32, Vec<Entry>>,
}

impl Cached {
    pub(super) fn new(file: &File) -> Self {
        Self {
            snapshot: file.snapshot.clone(),
            blocks: HashMap::new(),
        }
    }

    pub(super) fn lines(
        &mut self,
        repo: &Repo,
        file: &File,
        start: u32,
        end: u32,
    ) -> Result<GitBlameResult> {
        let invalid = || bad_request("Expected 1-based lines with at most 2,000 lines per request");
        if start == 0 || end < start {
            return Err(invalid());
        }
        let result = GitBlameResult {
            path: file.path.clone(),
            snapshot: file.snapshot.clone(),
            file_snapshot: file.file_snapshot.clone(),
            line_count: file.line_count,
            ..Default::default()
        };
        let end = end.min(file.line_count);
        if start > end {
            return Ok(result);
        }
        if end - start >= MAX_LINES {
            return Err(invalid());
        }
        self.blame_blocks(start, end, repo, file, result)
    }

    fn blame_blocks(
        &mut self,
        start: u32,
        end: u32,
        repo: &Repo,
        file: &File,
        mut result: arco_proto::rpc::GitBlameResult,
    ) -> Result<GitBlameResult> {
        let blocks = (start - 1) / BLOCK..=(end - 1) / BLOCK;
        let missing: Vec<u32> = blocks
            .clone()
            .filter(|block| !self.blocks.contains_key(block))
            .collect();
        if !missing.is_empty() {
            self.fill(repo, file, &missing)?;
        }
        let mut commits = Vec::new();
        let mut seen = HashSet::new();
        for block in blocks {
            for entry in &self.blocks[&block] {
                let first = entry.start.max(start - 1);
                let last = (entry.start + entry.len).min(end);
                if first >= last {
                    continue;
                }
                let source_line = entry.source_start + (first - entry.start) + 1;
                let commit = entry.commit.map(|id| id.to_string());
                if let Some(id) = entry.commit
                    && seen.insert(id)
                {
                    commits.push(id);
                }
                if let Some(previous) = result.ranges.last_mut()
                    && previous.commit == commit
                    && previous.source_path == entry.source_path
                    && previous.start_line + previous.line_count == first + 1
                    && previous.source_line + previous.line_count == source_line
                {
                    previous.line_count += last - first;
                    continue;
                }
                result.ranges.push(GitBlameRange {
                    start_line: first + 1,
                    line_count: last - first,
                    commit,
                    source_line,
                    source_path: entry.source_path.clone(),
                });
            }
        }
        for id in commits {
            result.commits.push(summary(&repo.repo, id, &[])?);
        }
        Ok(result)
    }

    fn fill(&mut self, repo: &Repo, file: &File, blocks: &[u32]) -> Result<()> {
        let span = |block: u32| block * BLOCK..((block + 1) * BLOCK).min(file.line_count);
        let entries: Vec<Entry> = match file.head {
            None => vec![Entry {
                start: 0,
                len: file.line_count,
                commit: None,
                source_start: 0,
                source_path: None,
            }],
            Some(head) => {
                let ranges = merged(blocks.iter().map(|block| span(*block)));
                let path = bstr(&file.path);
                blame(
                    &repo.repo,
                    head,
                    &file.contents,
                    path,
                    ranges,
                    None,
                    RENAME_HOPS,
                )?
                .into_iter()
                .map(|span| Entry {
                    start: span.start,
                    len: span.len,
                    commit: span.commit,
                    source_start: span.source_start,
                    source_path: (span.source_path != path)
                        .then(|| span.source_path.to_str_lossy().into_owned()),
                })
                .collect()
            }
        };
        for &block in blocks {
            let lines = span(block);
            let first = entries.partition_point(|entry| entry.start + entry.len <= lines.start);
            let clipped = entries[first..]
                .iter()
                .take_while(|entry| entry.start < lines.end)
                .map(|entry| {
                    let first = entry.start.max(lines.start);
                    let last = (entry.start + entry.len).min(lines.end);
                    Entry {
                        start: first,
                        len: last - first,
                        source_start: entry.source_start + (first - entry.start),
                        ..entry.clone()
                    }
                })
                .collect();
            self.blocks.insert(block, clipped);
        }
        Ok(())
    }
}

/// Lines `start..start + len` of the blamed contents, found at `source_start` of `source_path` in
/// `commit` (`None`: not committed).
struct Span {
    start: u32,
    len: u32,
    commit: Option<ObjectId>,
    source_start: u32,
    source_path: BString,
}

/// Blames `ranges` (0-based, sorted, disjoint) of `contents`, the file at `path`, from `suspect` on.
/// Lines not found in `suspect` belong to `added_by`. Where a commit added `path`, its lines are
/// followed into the file it was renamed from, up to `hops` renames deep.
fn blame(
    git: &gix::Repository,
    suspect: ObjectId,
    contents: &[u8],
    path: &BStr,
    ranges: Vec<Range<u32>>,
    added_by: Option<ObjectId>,
    hops: usize,
) -> Result<Vec<Span>> {
    let outcome = blame_file(git, suspect, contents, path, ranges)?;
    let mut spans = collect_spans(outcome, added_by, path);
    spans.sort_by_key(|span| span.start);
    if hops == 0 {
        return Ok(spans);
    }
    let mut renamed: HashMap<ObjectId, Vec<Span>> = HashMap::new();
    let commits: HashSet<ObjectId> = spans
        .iter()
        .filter_map(|span| span.commit)
        .filter(|commit| Some(*commit) != added_by)
        .collect();
    for commit in commits {
        let Some(added) = added(git, commit, path)? else {
            continue;
        };
        let Some(source) = rename::source(git, added.old_tree, added.tree, path, added.entry)?
        else {
            continue;
        };
        let data = git.find_blob(added.entry.0).map_err(internal)?.take_data();
        let ranges = merged(
            spans
                .iter()
                .filter(|span| span.commit == Some(commit))
                .map(|span| span.source_start..span.source_start + span.len),
        );
        let inner = blame(
            git,
            added.parent,
            &data,
            source.as_bstr(),
            ranges,
            Some(commit),
            hops - 1,
        )?;
        renamed.insert(commit, inner);
    }
    resolve_renames(renamed, spans)
}

fn resolve_renames(renamed: HashMap<ObjectId, Vec<Span>>, spans: Vec<Span>) -> Result<Vec<Span>> {
    if renamed.is_empty() {
        return Ok(spans);
    }
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        let Some(inner) = span.commit.and_then(|commit| renamed.get(&commit)) else {
            out.push(span);
            continue;
        };
        // `inner` is in lines of the commit's version of the file, where this span starts at
        // `source_start`.
        let end = span.source_start + span.len;
        let first = inner.partition_point(|piece| piece.start + piece.len <= span.source_start);
        for piece in inner[first..].iter().take_while(|piece| piece.start < end) {
            let from = piece.start.max(span.source_start);
            let to = (piece.start + piece.len).min(end);
            out.push(Span {
                start: span.start + (from - span.source_start),
                len: to - from,
                commit: piece.commit,
                source_start: piece.source_start + (from - piece.start),
                source_path: if piece.commit == span.commit {
                    span.source_path.clone()
                } else {
                    piece.source_path.clone()
                },
            });
        }
    }
    Ok(out)
}

fn collect_spans(
    outcome: gix::blame::Outcome,
    added_by: Option<ObjectId>,
    path: &BStr,
) -> Vec<Span> {
    let spans: Vec<Span> = outcome
        .entries
        .into_iter()
        .map(|entry| {
            let new = entry.commit_id.is_null();
            Span {
                start: entry.start_in_blamed_file,
                len: entry.len.get(),
                commit: if new { added_by } else { Some(entry.commit_id) },
                source_start: if new {
                    entry.start_in_blamed_file
                } else {
                    entry.start_in_source_file
                },
                source_path: path.to_owned(),
            }
        })
        .collect();
    spans
}

fn blame_file(
    git: &gix::Repository,
    suspect: ObjectId,
    contents: &[u8],
    path: &BStr,
    ranges: Vec<Range<u32>>,
) -> Result<gix::blame::Outcome> {
    let outcome = gix::blame::file(
        &git.objects,
        Start::Contents {
            first_suspect: suspect,
            contents: Cow::Borrowed(contents),
        },
        git.commit_graph_if_enabled().map_err(internal)?,
        &mut git.diff_resource_cache_for_tree_diff().map_err(internal)?,
        path,
        gix::blame::Options {
            diff_algorithm: git.diff_algorithm().map_err(internal)?,
            ranges: BlameRanges::PartialFile(ranges),
            since: None,
            // Rename detection inside gitoxide compares every added file with every deleted one;
            // `rename::source` only looks for this file.
            rewrites: None,
            debug_track_path: false,
        },
    )
    .map_err(internal)?;
    Ok(outcome)
}

/// A commit that adds a file its first parent lacks.
struct Added {
    parent: ObjectId,
    old_tree: ObjectId,
    tree: ObjectId,
    entry: (ObjectId, EntryMode),
}

fn added(git: &gix::Repository, commit: ObjectId, path: &BStr) -> Result<Option<Added>> {
    let commit = git.find_commit(commit).map_err(internal)?;
    let Some(parent) = commit.parent_ids().next() else {
        return Ok(None);
    };
    let tree = commit.tree().map_err(internal)?;
    let Some(entry) = tree
        .lookup_entry_by_path(path.to_path_lossy())
        .map_err(internal)?
    else {
        return Ok(None);
    };
    let Ok(parent_commit) = git.find_commit(parent) else {
        return Ok(None);
    };
    let old_tree = parent_commit.tree().map_err(internal)?;
    if old_tree
        .lookup_entry_by_path(path.to_path_lossy())
        .map_err(internal)?
        .is_some()
    {
        return Ok(None);
    }
    Ok(Some(Added {
        parent: parent.detach(),
        old_tree: old_tree.id,
        tree: tree.id,
        entry: (entry.object_id(), entry.mode()),
    }))
}

/// Sorted line ranges with overlapping and touching ones joined.
fn merged(ranges: impl Iterator<Item = Range<u32>>) -> Vec<Range<u32>> {
    let mut ranges: Vec<Range<u32>> = ranges.filter(|range| !range.is_empty()).collect();
    ranges.sort_by_key(|range| range.start);
    let mut out: Vec<Range<u32>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}
