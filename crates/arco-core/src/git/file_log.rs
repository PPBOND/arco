//! File history, like `git log --follow -- <path>` from HEAD.
//!
//! Commits are walked newest first. A commit whose file entry matches one of its parents' is not
//! shown, and only that parent is followed (Git's default history simplification). A commit that
//! adds the file is checked for a rename from its first parent, and the walk follows the old
//! path from there. Each request scans a bounded number of commits and resumes on the next one.

use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet},
    time::{Duration, Instant},
};

use arco_agent_api::Result;
use arco_proto::rpc::GitLogResult;
use gix::{
    bstr::{BStr, BString, ByteSlice},
    objs::{tree::EntryMode, Find, FindExt},
    ObjectId,
};

use super::{rename, summary, Repo};
use crate::{internal, workspace::review::fingerprint};

const ROW_LIMIT: usize = 250_000;
const SCAN_LIMIT: usize = 2_000_000;
const STEP_COMMITS: usize = 20_000;
const STEP_TIME: Duration = Duration::from_millis(250);
const MEMO_LIMIT: usize = 200_000;

type Entry = Option<(ObjectId, EntryMode)>;

struct Queued {
    time: i64,
    order: u64,
    id: ObjectId,
    tree: ObjectId,
    parents: Vec<ObjectId>,
    path: u16,
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        self.time
            .cmp(&other.time)
            .then_with(|| other.order.cmp(&self.order))
    }
}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Queued {}

pub(crate) struct Walk {
    pub(super) head: Option<ObjectId>,
    snapshot: String,
    queue: BinaryHeap<Queued>,
    seen: HashSet<ObjectId>,
    /// Each path the file had, split into components; rows refer to them by index.
    paths: Vec<Vec<BString>>,
    rows: Vec<(ObjectId, u16)>,
    /// The entry below a tree for the rest of a path: `(tree, path, depth)`.
    memo: HashMap<(ObjectId, u16, u8), Entry>,
    order: u64,
    scanned: usize,
    truncated: bool,
}

impl Walk {
    pub(super) fn new(repo: &Repo, head: Option<ObjectId>, path: String) -> Result<Self> {
        let snapshot = fingerprint(&[
            b"file",
            head.as_ref().map_or(&[][..], |id| id.as_bytes()),
            path.as_bytes(),
        ])[..32]
            .to_owned();
        let mut walk = Self {
            head,
            snapshot,
            queue: BinaryHeap::new(),
            seen: HashSet::new(),
            paths: vec![split(path.as_bytes().as_bstr())],
            rows: Vec::new(),
            memo: HashMap::new(),
            order: 0,
            scanned: 0,
            truncated: false,
        };
        if let Some(head) = head {
            let mut buf = Vec::new();
            if let Some(info) = commit(&repo.repo, head, &mut buf)? {
                walk.enqueue(head, info, 0);
            }
        }
        Ok(walk)
    }

    fn enqueue(&mut self, id: ObjectId, (time, tree, parents): Info, path: u16) {
        if self.seen.insert(id) {
            self.order += 1;
            self.queue.push(Queued {
                time,
                order: self.order,
                id,
                tree,
                parents,
                path,
            });
        }
    }

    fn entry(&mut self, repo: &gix::Repository, tree: ObjectId, path: u16) -> Result<Entry> {
        let components = &self.paths[path as usize];
        let mut current = tree;
        let mut visited: Vec<(ObjectId, u8)> = Vec::new();
        let mut buf = Vec::new();
        let mut found = None;
        for (depth, name) in components.iter().enumerate() {
            if let Some(entry) = self.memo.get(&(current, path, depth as u8)) {
                found = Some(*entry);
                break;
            }
            visited.push((current, depth as u8));
            let tree = repo
                .objects
                .find_tree_iter(&current, &mut buf)
                .map_err(internal)?;
            let child = tree
                .filter_map(std::result::Result::ok)
                .find(|entry| entry.filename == name.as_bstr())
                .map(|entry| (entry.oid.to_owned(), entry.mode));
            match child {
                Some((id, mode)) if depth + 1 == components.len() => {
                    found = Some(Some((id, mode)));
                    break;
                }
                Some((id, mode)) if mode.is_tree() => current = id,
                _ => {
                    found = Some(None);
                    break;
                }
            }
        }
        let entry = found.flatten();
        if self.memo.len() + visited.len() > MEMO_LIMIT {
            self.memo.clear();
        }
        for (tree, depth) in visited {
            self.memo.insert((tree, path, depth), entry);
        }
        Ok(entry)
    }

    fn step(&mut self, repo: &gix::Repository, buf: &mut Vec<u8>) -> Result<bool> {
        let Some(item) = self.queue.pop() else {
            return Ok(false);
        };
        self.scanned += 1;
        let entry = self.entry(repo, item.tree, item.path)?;
        let mut parents = Vec::with_capacity(item.parents.len());
        for parent in &item.parents {
            // A missing parent is a shallow clone's boundary.
            if let Some(info) = commit(repo, *parent, buf)? {
                parents.push((*parent, info));
            }
        }
        let mut parent_entries = Vec::with_capacity(parents.len());
        let mut same = None;
        for (index, (_, (_, tree, _))) in parents.iter().enumerate() {
            let parent_entry = if *tree == item.tree {
                entry
            } else {
                self.entry(repo, *tree, item.path)?
            };
            if parent_entry == entry {
                same = Some(index);
                break;
            }
            parent_entries.push(parent_entry);
        }
        if let Some(index) = same {
            let (id, info) = parents.swap_remove(index);
            self.enqueue(id, info, item.path);
            return Ok(true);
        }
        if parents.is_empty() && entry.is_none() {
            return Ok(true);
        }
        if self.rows.len() < ROW_LIMIT {
            self.rows.push((item.id, item.path));
        } else {
            self.truncated = true;
        }
        let mut first_path = item.path;
        if let Some(target) = entry {
            if let (Some((_, (_, old_tree, _))), true) =
                (parents.first(), parent_entries.iter().all(Option::is_none))
            {
                let path = join(&self.paths[item.path as usize]);
                if let Some(source) =
                    rename::source(repo, *old_tree, item.tree, path.as_bstr(), target)?
                {
                    first_path = self.path_index(source.as_bstr());
                }
            }
        }
        for (index, (id, info)) in parents.into_iter().enumerate() {
            let path = if index == 0 { first_path } else { item.path };
            self.enqueue(id, info, path);
        }
        Ok(true)
    }

    fn path_index(&mut self, path: &BStr) -> u16 {
        let components = split(path);
        if let Some(index) = self.paths.iter().position(|known| *known == components) {
            return index as u16;
        }
        self.paths.push(components);
        (self.paths.len() - 1) as u16
    }

    fn complete(&self) -> bool {
        self.queue.is_empty() || self.truncated
    }

    pub(super) fn page(&mut self, repo: &Repo, start: usize, count: usize) -> Result<GitLogResult> {
        let wanted = start.saturating_add(count);
        let began = Instant::now();
        let mut buf = Vec::new();
        let mut steps = 0;
        while self.rows.len() < wanted
            && !self.complete()
            && steps < STEP_COMMITS
            && began.elapsed() < STEP_TIME
        {
            if self.scanned >= SCAN_LIMIT {
                self.truncated = true;
                break;
            }
            self.step(&repo.repo, &mut buf)?;
            steps += 1;
        }
        let end = wanted.min(self.rows.len());
        let mut commits = Vec::with_capacity(end.saturating_sub(start));
        for &(id, path) in self.rows.get(start..end).unwrap_or_default() {
            let mut commit = summary(&repo.repo, id, &[])?;
            if path != 0 {
                commit.path = Some(join(&self.paths[path as usize]).to_str_lossy().into_owned());
            }
            commits.push(commit);
        }
        Ok(GitLogResult {
            snapshot: self.snapshot.clone(),
            start: start as u32,
            commits,
            graph: Vec::new(),
            loaded: self.rows.len() as u32,
            complete: self.complete(),
            truncated: self.truncated,
        })
    }
}

/// Commit time, tree and parents; `None` when the commit is not in the object database.
type Info = (i64, ObjectId, Vec<ObjectId>);

fn commit(repo: &gix::Repository, id: ObjectId, buf: &mut Vec<u8>) -> Result<Option<Info>> {
    let Some(data) = repo.objects.try_find(&id, buf).map_err(internal)? else {
        return Ok(None);
    };
    let commit = gix::objs::CommitRefIter::from_bytes(data.data, repo.object_hash());
    let tree = { commit }.tree_id().map_err(internal)?;
    let parents = commit.parent_ids().collect();
    let time = commit.committer().map_err(internal)?.seconds();
    Ok(Some((time, tree, parents)))
}

fn split(path: &BStr) -> Vec<BString> {
    path.split_str("/").map(BString::from).collect()
}

fn join(components: &[BString]) -> BString {
    let mut path = BString::default();
    for (index, component) in components.iter().enumerate() {
        if index > 0 {
            path.push(b'/');
        }
        path.extend_from_slice(component);
    }
    path
}
