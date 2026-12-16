use super::*;
use gix::diff::blob::{
    Diff, InternedInput, UnifiedDiff,
    sources::byte_lines,
    unified_diff::{ConsumeHunk, DiffLineKind, HunkHeader},
};
use std::{
    collections::HashMap,
    fmt::Write,
    sync::{LazyLock, Mutex},
};

const LIMIT: usize = 16 * 1024 * 1024;

fn gitlink(id: ObjectId) -> Capture {
    Capture {
        data: format!("Subproject commit {id}\n").into_bytes(),
        ..Default::default()
    }
}

fn tree(repo: &gix::Repository, head: Option<ObjectId>) -> Result<Option<gix::Tree<'_>>> {
    head.map(|id| {
        repo.find_commit(id)
            .map_err(internal)?
            .tree()
            .map_err(internal)
    })
    .transpose()
}

fn blob(
    repo: &gix::Repository,
    tree: Option<&gix::Tree<'_>>,
    path: &str,
    limit: usize,
) -> Result<Option<Capture>> {
    let Some(tree) = tree else { return Ok(None) };
    let Some(entry) = tree.lookup_entry(path.split('/')).map_err(internal)? else {
        return Ok(None);
    };
    Ok(Some(capture_entry(
        repo,
        entry.object_id(),
        entry.mode(),
        limit,
    )?))
}

fn capture_entry(
    repo: &gix::Repository,
    id: ObjectId,
    mode: gix::objs::tree::EntryMode,
    limit: usize,
) -> Result<Capture> {
    if mode.is_commit() {
        return Ok(gitlink(id));
    }
    if !mode.is_blob() && !mode.is_link() {
        return Ok(Capture {
            binary: true,
            ..Default::default()
        });
    }
    if repo.find_header(id).map_err(internal)?.size() > LIMIT as u64 {
        return Ok(Capture {
            truncated: true,
            ..Default::default()
        });
    }
    let mut data = repo.find_blob(id).map_err(internal)?.detach().data;
    let binary = data.contains(&0);
    let truncated = data.len() > limit;
    data.truncate(limit);
    Ok(Capture {
        data,
        binary,
        truncated,
    })
}

pub(in crate::workspace) fn original(
    repo: &gix::Repository,
    head: ObjectId,
    path: &str,
    limit: usize,
) -> Result<Option<Capture>> {
    blob(repo, tree(repo, Some(head))?.as_ref(), path, limit)
}

fn current(
    repo: &gix::Repository,
    index: &gix::index::State,
    path: &str,
) -> Result<(Option<Capture>, bool)> {
    let root = repo
        .workdir()
        .ok_or_else(|| bad_request("Missing Git work tree"))?;
    let relative = relative_path(path)?;
    let full = work_tree_file(root, &relative)?;
    // Authorize the resolved path, but compare the link itself as Git does.
    let original = root.join(&relative);
    if fs::symlink_metadata(&original).is_ok_and(|m| m.is_symlink()) {
        let target = fs::read_link(&original).map_err(internal)?;
        return Ok((
            Some(Capture {
                data: target.as_os_str().as_encoded_bytes().to_vec(),
                ..Default::default()
            }),
            true,
        ));
    }
    // Only a registered gitlink can be read as a directory. An uninitialized
    // submodule has no checkout, so its staged commit is still authoritative.
    if let Some(entry) = index.entry_by_path(path.as_bytes().as_bstr())
        && entry.mode == gix::index::entry::Mode::COMMIT
        && full.is_dir()
    {
        let id = if full.join(".git").exists() {
            let sub = gix::open_opts(&full, crate::git::open_options()).map_err(internal)?;
            head_id(&sub)?.unwrap_or(entry.id)
        } else {
            entry.id
        };
        return Ok((Some(gitlink(id)), false));
    }
    Ok((read_diff_file(root, &full, LIMIT)?, false))
}

fn attributes<'a>(
    repo: &'a gix::Repository,
    index: &gix::index::State,
) -> Result<gix::AttributeStack<'a>> {
    repo.attributes_only(
        index,
        gix::worktree::stack::state::attributes::Source::WorktreeThenIdMapping,
    )
    .map_err(internal)
}

fn binary_attribute(stack: &mut gix::AttributeStack<'_>, path: &str) -> Result<bool> {
    let mut matches = stack.selected_attribute_matches(["diff"]);
    stack
        .at_path(path, Some(gix::index::entry::Mode::FILE))
        .map_err(internal)?
        .matching_attributes(&mut matches);
    Ok(matches
        .iter_selected()
        .any(|m| m.assignment.state.is_unset()))
}

// Convert before hashing or diffing. The pipeline has no external drivers.
fn clean(
    pipeline: &mut gix::filter::Pipeline<'_>,
    index: &gix::index::State,
    path: &str,
    data: &[u8],
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    pipeline
        .convert_to_git(data, Path::new(path), index)
        .map_err(internal)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(internal)?;
    Ok(bytes)
}

// The key includes both converted sides and the algorithm, so a same-size
// rewrite, an attribute change or a different HEAD cannot reuse stale counts.
static COUNTS: LazyLock<Mutex<HashMap<String, (u32, u32)>>> = LazyLock::new(Default::default);

pub(super) fn counts(repo: &gix::Repository, files: &mut [GitFileChange]) -> Result<()> {
    if files.iter().all(|f| f.status == "untracked") {
        return Ok(());
    }
    let tree = tree(repo, head_id(repo)?)?;
    let (mut pipeline, index) = repo.filter_pipeline(None).map_err(internal)?;
    let mut attrs = attributes(repo, &index)?;
    let algorithm = repo.diff_algorithm().map_err(internal)?;
    let mut budget = 64 * 1024 * 1024usize;
    for file in files.iter_mut().filter(|f| f.status != "untracked") {
        if budget == 0 {
            break;
        }
        if binary_attribute(&mut attrs, &file.path).unwrap_or(true) {
            continue;
        }
        let old_path = file.old_path.as_deref().unwrap_or(&file.path);
        let Ok(old) = blob(repo, tree.as_ref(), old_path, LIMIT) else {
            continue;
        };
        let (new, link) = if matches!(file.status.as_str(), "deleted" | "replaced") {
            (None, false)
        } else {
            let Ok(new) = current(repo, &index, &file.path) else {
                continue;
            };
            new
        };
        let size = old.iter().chain(&new).map(|x| x.data.len()).sum::<usize>();
        if size > budget {
            break;
        }
        budget -= size;
        if old.iter().chain(&new).any(|x| x.binary || x.truncated) {
            continue;
        }
        let before = old.unwrap_or_default().data;
        let after = match new {
            Some(new) if link => new.data,
            Some(new) => match clean(&mut pipeline, &index, &file.path, &new.data) {
                Ok(data) if data.len() <= LIMIT => data,
                _ => continue,
            },
            None => Vec::new(),
        };
        if before == after && file.old_path.is_none() {
            continue;
        }
        let (added, deleted) = diff_counts(algorithm, &before, &after);
        file.additions = (file.status != "replaced").then_some(added);
        file.deletions = Some(deleted);
    }
    Ok(())
}

fn diff_counts(algorithm: gix::diff::blob::Algorithm, before: &[u8], after: &[u8]) -> (u32, u32) {
    let key = review::fingerprint(&[format!("{algorithm:?}").as_bytes(), before, after]);
    let cached = COUNTS.lock().unwrap().get(&key).copied();
    let (added, deleted) = cached.unwrap_or_else(|| {
        let input = InternedInput::new(byte_lines(before), byte_lines(after));
        let diff = Diff::compute(algorithm, &input);
        let result = (diff.count_additions(), diff.count_removals());
        let mut cache = COUNTS.lock().unwrap();
        if cache.len() >= 2048 {
            cache.clear();
        }
        cache.insert(key, result);
        result
    });
    (added, deleted)
}

impl Write for Capture {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.append(text.as_bytes(), TEXT_LIMIT);
        if self.truncated {
            Err(std::fmt::Error)
        } else {
            Ok(())
        }
    }
}

impl ConsumeHunk for &mut Capture {
    type Out = ();
    fn consume_hunk(
        &mut self,
        mut header: HunkHeader,
        lines: &[(DiffLineKind, &[u8])],
    ) -> io::Result<()> {
        // gix gives one-based offsets even for empty ranges. Unified diffs
        // identify those ranges by the line immediately preceding the insertion.
        if header.before_hunk_len == 0 {
            header.before_hunk_start -= 1;
        }
        if header.after_hunk_len == 0 {
            header.after_hunk_start -= 1;
        }
        let _ = writeln!(self, "{header}");
        for (kind, line) in lines {
            self.append(&[kind.to_prefix() as u8], TEXT_LIMIT);
            self.append(line, TEXT_LIMIT);
            if !line.ends_with(b"\n") {
                self.append(b"\n\\ No newline at end of file\n", TEXT_LIMIT);
            }
            if self.truncated {
                break;
            }
        }
        Ok(())
    }
    fn finish(self) {}
}

struct Comparison {
    old: Option<Capture>,
    new: Option<Capture>,
    output: Capture,
    untracked: bool,
}

fn compare(
    repo: &gix::Repository,
    head: Option<ObjectId>,
    path: &str,
    source: Option<&str>,
) -> Result<Comparison> {
    let tree = tree(repo, head)?;
    let (mut pipeline, index) = repo.filter_pipeline(None).map_err(internal)?;
    if let Some(source) = source {
        validate_rename(repo, tree.as_ref(), &index, path, source)?;
    }
    let old_path = source.unwrap_or(path);
    let entry = tree
        .as_ref()
        .map(|t| t.lookup_entry(old_path.split('/')))
        .transpose()
        .map_err(internal)?
        .flatten();
    let old_mode = entry.as_ref().map(|entry| u32::from(entry.mode().value()));
    let staged = index.entry_by_path(path.as_bytes().as_bstr());
    let mut new_mode = worktree_mode(repo, path, staged.map(|entry| entry.mode.bits()))?;
    let mut old = entry
        .map(|entry| capture_entry(repo, entry.object_id(), entry.mode(), LIMIT))
        .transpose()?;
    let (mut new, link) = current(repo, &index, path)?;
    if link {
        new_mode = Some(0o120000);
    } else if new_mode == Some(0o120000)
        && repo
            .config_snapshot()
            .boolean("core.symlinks")
            .unwrap_or(cfg!(unix))
    {
        new_mode = Some(0o100644);
    }
    if new.is_none() {
        new_mode = None;
    }
    if binary_attribute(&mut attributes(repo, &index)?, path)? {
        for side in old.iter_mut().chain(&mut new) {
            side.binary = true;
        }
    }
    let tracking = tracking_status(repo, &index, path, staged.is_some(), new.is_some())?;
    let paths = DiffPaths {
        path,
        source,
        old_mode,
        new_mode,
    };
    let output = paths.patch(
        repo,
        &index,
        &mut pipeline,
        old.as_ref(),
        new.as_ref(),
        tracking,
    )?;
    let allow_preview = !new.as_ref().is_some_and(|c| c.binary);
    Ok(Comparison {
        old,
        new,
        output,
        untracked: tracking.untracked && allow_preview,
    })
}

fn validate_rename(
    repo: &gix::Repository,
    tree: Option<&gix::Tree<'_>>,
    index: &gix::index::State,
    path: &str,
    source: &str,
) -> Result<()> {
    let mut valid = false;
    if let Some(tree) = tree {
        repo.tree_index_status(&tree.id, index, None, Default::default(), |change, _, _| {
            if let gix::diff::index::ChangeRef::Rewrite {
                source_location,
                location,
                ..
            } = change
            {
                valid |= source_location.as_ref() == source.as_bytes().as_bstr()
                    && location.as_ref() == path.as_bytes().as_bstr();
            }
            Ok(std::ops::ControlFlow::Continue(()))
        })
        .map_err(internal)?;
    }
    if !valid {
        return Err(bad_request("Git rename changed. Refresh the changes list"));
    }
    Ok(())
}

fn worktree_mode(repo: &gix::Repository, path: &str, mode: Option<u32>) -> Result<Option<u32>> {
    #[cfg(not(unix))]
    let _ = (repo, path);
    #[cfg(unix)]
    if matches!(mode, Some(0o100644 | 0o100755))
        && repo
            .config_snapshot()
            .boolean("core.filemode")
            .unwrap_or(true)
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(root) = repo.workdir()
            && let Ok(metadata) = fs::symlink_metadata(work_tree_file(root, &relative_path(path)?)?)
        {
            return Ok(Some(if metadata.permissions().mode() & 0o100 != 0 {
                0o100755
            } else {
                0o100644
            }));
        }
    }
    Ok(mode)
}

fn tracking_status(
    repo: &gix::Repository,
    index: &gix::index::State,
    path: &str,
    tracked: bool,
    exists: bool,
) -> Result<Tracking> {
    let untracked = !tracked
        && exists
        && !repo
            .excludes(
                index,
                None,
                gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
            )
            .map_err(internal)?
            .at_entry(Path::new(path), None)
            .map_err(internal)?
            .is_excluded();
    Ok(Tracking { tracked, untracked })
}

#[derive(Clone, Copy)]
struct Tracking {
    tracked: bool,
    untracked: bool,
}
struct DiffPaths<'a> {
    path: &'a str,
    source: Option<&'a str>,
    old_mode: Option<u32>,
    new_mode: Option<u32>,
}

impl DiffPaths<'_> {
    fn patch(
        &self,
        repo: &gix::Repository,
        index: &gix::index::State,
        pipeline: &mut gix::filter::Pipeline<'_>,
        old: Option<&Capture>,
        new: Option<&Capture>,
        Tracking { tracked, untracked }: Tracking,
    ) -> Result<Capture> {
        let Self {
            path,
            source,
            old_mode,
            new_mode,
        } = *self;
        let old_path = source.unwrap_or(path);
        let mut output = Capture::default();
        let right = new.filter(|_| tracked);
        if untracked && new.is_some_and(|c| c.binary) && old.is_none() {
            let _ = writeln!(output, "Binary files /dev/null and b/{path} differ");
        } else if old.into_iter().chain(right).any(|x| x.truncated) {
            output.truncated = true;
        } else if old.into_iter().chain(right).any(|x| x.binary) {
            let _ = writeln!(output, "Binary files a/{old_path} and b/{path} differ");
        } else {
            let before = old.map_or(&[][..], |x| x.data.as_slice());
            let after = match right {
                Some(x) if new_mode == Some(0o120000) => x.data.clone(),
                Some(x) => clean(pipeline, index, path, &x.data)?,
                None => Vec::new(),
            };
            if after.len() > LIMIT {
                output.truncated = true;
            } else if before != after || source.is_some() || old_mode != new_mode {
                self.write_header(&mut output, old.is_some(), right.is_some());
                let input = InternedInput::new(byte_lines(before), byte_lines(&after));
                let mut diff = Diff::compute(repo.diff_algorithm().map_err(internal)?, &input);
                diff.postprocess_lines(&input);
                UnifiedDiff::new(&diff, &input, &mut output, Default::default())
                    .consume()
                    .map_err(internal)?;
            }
        }
        Ok(output)
    }

    fn write_header(&self, output: &mut Capture, has_old: bool, has_new: bool) {
        let Self {
            path,
            source,
            old_mode,
            new_mode,
        } = *self;
        let old_path = source.unwrap_or(path);
        let _ = writeln!(output, "diff --git a/{old_path} b/{path}");
        match (old_mode, new_mode) {
            (None, Some(mode)) => {
                let _ = writeln!(output, "new file mode {mode:o}");
            }
            (Some(mode), None) => {
                let _ = writeln!(output, "deleted file mode {mode:o}");
            }
            (Some(from), Some(to)) if from != to => {
                let _ = writeln!(output, "old mode {from:o}\nnew mode {to:o}");
            }
            _ => {}
        }
        if source.is_some() {
            let _ = writeln!(output, "rename from {old_path}\nrename to {path}");
        }
        let a = if has_old {
            format!("a/{old_path}")
        } else {
            "/dev/null".into()
        };
        let b = if has_new {
            format!("b/{path}")
        } else {
            "/dev/null".into()
        };
        let _ = writeln!(output, "--- {a}\n+++ {b}");
    }
}

pub(in crate::workspace) fn patch(
    repo: &gix::Repository,
    head: Option<ObjectId>,
    path: &str,
    source: Option<&str>,
) -> Result<(String, Capture, bool)> {
    let head = match head {
        Some(id) => Some(id),
        None => head_id(repo)?,
    };
    let c = compare(repo, head, path, source)?;
    Ok((
        head.map(|id| id.to_string()).unwrap_or_default(),
        c.output,
        c.untracked,
    ))
}

pub(in crate::workspace) fn diff(repo: &gix::Repository, path: &str) -> Result<GitDiffResult> {
    let c = compare(repo, head_id(repo)?, path, None)?;
    let mut result = GitDiffResult {
        path: path.into(),
        binary: c.old.iter().chain(&c.new).any(|x| x.binary),
        truncated: c.output.truncated
            || c.old
                .iter()
                .chain(&c.new)
                .any(|x| x.truncated || x.data.len() > TEXT_LIMIT),
        ..Default::default()
    };
    if !result.binary {
        result.old_text = c.old.map(|x| x.text(&mut result.truncated));
        result.new_text = c.new.map(|x| x.text(&mut result.truncated));
        result.diff = (!c.output.data.is_empty()).then(|| c.output.text(&mut result.truncated));
    }
    Ok(result)
}
