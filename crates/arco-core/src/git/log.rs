//! Repository history, shared by the History list and the Graph.
//!
//! One walk per repository and scope runs in `git log --date-order` order: newest first, never a
//! parent before its children. It advances only as far as the rows asked for, keeps each row's
//! commit and parents, and lays out graph lanes as rows arrive. Pages read the kept rows, so
//! paging never walks from HEAD again.

use std::{collections::HashMap, ops::Range};

use arco_agent_api::Result;
use arco_proto::rpc::{GitLogResult, GitLogScope, GitRefKind, GitRefLabel};
use gix::{
    bstr::ByteSlice,
    refs::{Category, TargetRef},
    traverse::commit::{self as walk, Info},
    ObjectId,
};
use sha2::{Digest, Sha256};

use super::{graph::Layout, summary};
use crate::internal;

pub(super) const PAGE_LIMIT: usize = 500;
/// Graph lanes drawn per request, and the default.
pub(super) const LANE_LIMIT: u16 = 64;
pub(super) const LANES: u16 = 32;
/// Rows kept per walk, about 50 bytes each; longer histories end with `truncated`.
const ROW_LIMIT: usize = 250_000;
/// Rows a single request may add, so a far jump cannot hold a worker for long.
const STEP_LIMIT: usize = 50_000;

type Commits = Box<dyn Iterator<Item = gix::Result<Info>> + Send>;
pub(super) type Labels = HashMap<ObjectId, Vec<GitRefLabel>>;

pub(crate) struct Walk {
    pub(super) snapshot: String,
    commits: Option<Commits>,
    ids: Vec<ObjectId>,
    /// End of each row's parents in `parents`; a row's parents start where the previous row's end.
    parent_ends: Vec<u32>,
    parents: Vec<ObjectId>,
    shallow: Vec<ObjectId>,
    labels: Labels,
    layout: Layout,
    truncated: bool,
}

/// Identifies HEAD and every ref; any change starts a new walk.
pub(super) fn snapshot(repo: &gix::Repository, scope: GitLogScope) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update([scope as u8]);
    let head = repo.head().map_err(internal)?;
    if let Some(name) = head.referent_name() {
        hash.update(name.as_bstr());
    }
    hash.update([0]);
    if let Some(id) = head.id() {
        hash.update(id.as_bytes());
    }
    let refs = repo.references().map_err(internal)?;
    for reference in refs.all().map_err(internal)? {
        let Ok(reference) = reference else {
            continue;
        };
        hash.update([0]);
        hash.update(reference.name().as_bstr());
        hash.update([0]);
        match reference.target() {
            TargetRef::Object(id) => hash.update(id.as_bytes()),
            TargetRef::Symbolic(name) => hash.update(name.as_bstr()),
        }
    }
    Ok(format!("{:x}", hash.finalize())[..32].to_owned())
}

/// Labels for every branch, remote branch and tag that points at a commit, plus a detached HEAD.
pub(super) fn labels(repo: &gix::Repository) -> Result<(Option<ObjectId>, Labels)> {
    let head = repo.head().map_err(internal)?;
    let head_id = head.id().map(|id| id.detach());
    let head_name: Option<Vec<u8>> = head
        .referent_name()
        .map(|name| name.as_bstr().as_bytes().to_vec());
    let mut labels = Labels::new();
    if let (Some(id), None) = (head_id, &head_name) {
        labels.entry(id).or_default().push(GitRefLabel {
            name: "HEAD".into(),
            kind: GitRefKind::Head,
            current: true,
        });
    }
    let refs = repo.references().map_err(internal)?;
    for reference in refs.all().map_err(internal)? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let kind = match reference.name().category() {
            Some(Category::LocalBranch) => GitRefKind::Branch,
            Some(Category::RemoteBranch) => GitRefKind::Remote,
            Some(Category::Tag) => GitRefKind::Tag,
            _ => continue,
        };
        let name = reference.name().shorten().to_str_lossy().into_owned();
        let current = head_name.as_deref() == Some(reference.name().as_bstr().as_bytes());
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let id = id.detach();
        // Branches always name commits; tags may name trees or blobs.
        if kind == GitRefKind::Tag
            && repo
                .find_header(id)
                .map_or(true, |header| header.kind() != gix::objs::Kind::Commit)
        {
            continue;
        }
        labels.entry(id).or_default().push(GitRefLabel {
            name,
            kind,
            current,
        });
    }
    for list in labels.values_mut() {
        list.sort_by_key(|label| (!label.current, label.kind as u8));
    }
    Ok((head_id, labels))
}

impl Walk {
    pub(super) fn new(
        repo: &gix::Repository,
        scope: GitLogScope,
        snapshot: String,
    ) -> Result<Self> {
        let (head, labels) = labels(repo)?;
        let mut tips: Vec<ObjectId> = head.into_iter().collect();
        if scope == GitLogScope::All {
            let mut others: Vec<ObjectId> = labels
                .keys()
                .filter(|id| Some(**id) != head)
                .copied()
                .collect();
            others.sort();
            tips.extend(others);
        }
        let shallow = match repo.shallow_commits().map_err(internal)? {
            Some(commits) => {
                let mut commits: Vec<ObjectId> = commits.iter().copied().collect();
                commits.sort();
                commits
            }
            None => Vec::new(),
        };
        let commits = if tips.is_empty() {
            None
        } else {
            Some(commits(repo, tips, &shallow)?)
        };
        Ok(Self {
            snapshot,
            commits,
            ids: Vec::new(),
            parent_ends: Vec::new(),
            parents: Vec::new(),
            shallow,
            labels,
            layout: Layout::default(),
            truncated: false,
        })
    }

    fn parents_of(&self, row: usize) -> &[ObjectId] {
        let start = row.checked_sub(1).map_or(0, |prev| self.parent_ends[prev]) as usize;
        &self.parents[start..self.parent_ends[row] as usize]
    }

    fn extend(&mut self, wanted: usize) -> Result<()> {
        let wanted = wanted.min(ROW_LIMIT);
        let mut added = 0;
        while self.ids.len() < wanted && added < STEP_LIMIT {
            let Some(commits) = &mut self.commits else {
                return Ok(());
            };
            let info = match commits.next() {
                Some(Ok(info)) => info,
                Some(Err(error)) => {
                    self.commits = None;
                    return Err(internal(error));
                }
                None => {
                    self.commits = None;
                    return Ok(());
                }
            };
            let first = self.parents.len();
            if self.shallow.binary_search(&info.id).is_err() {
                self.parents.extend(info.parent_ids.iter().copied());
            }
            self.parent_ends.push(self.parents.len() as u32);
            self.layout.push(&info.id, &self.parents[first..]);
            self.ids.push(info.id);
            added += 1;
        }
        if self.ids.len() >= ROW_LIMIT {
            if let Some(mut commits) = self.commits.take() {
                self.truncated = commits.next().is_some();
            }
        }
        Ok(())
    }

    pub(super) fn page(
        &mut self,
        repo: &gix::Repository,
        start: usize,
        count: usize,
        lanes: Range<usize>,
    ) -> Result<GitLogResult> {
        self.extend(start.saturating_add(count))?;
        let end = start.saturating_add(count).min(self.ids.len());
        let mut commits = Vec::with_capacity(end.saturating_sub(start));
        for row in start..end {
            let id = self.ids[row];
            let refs = self.labels.get(&id).map_or(&[][..], Vec::as_slice);
            commits.push(summary(repo, id, refs)?);
        }
        let graph = self.layout.rows(start, end, lanes, |row| {
            (&self.ids[row], self.parents_of(row))
        });
        Ok(GitLogResult {
            snapshot: self.snapshot.clone(),
            start: start as u32,
            commits,
            graph,
            loaded: self.ids.len() as u32,
            complete: self.commits.is_none(),
            truncated: self.truncated,
        })
    }
}

/// Date order with children first. A shallow clone lacks the parents of its boundary commits, which
/// the topological walk needs, so it walks by commit time and skips those parents instead.
fn commits(repo: &gix::Repository, tips: Vec<ObjectId>, shallow: &[ObjectId]) -> Result<Commits> {
    let graph = repo.commit_graph_if_enabled().map_err(internal)?;
    if shallow.is_empty() {
        let walk = walk::topo::Builder::new(repo.objects.clone())
            .with_tips(tips)
            .sorting(walk::topo::Sorting::DateOrder)
            .with_commit_graph(graph)
            .build()
            .map_err(internal)?;
        return Ok(Box::new(walk));
    }
    let lookup = repo.objects.clone();
    let shallow = shallow.to_vec();
    let mut skipped: Vec<ObjectId> = Vec::new();
    let mut buf = Vec::new();
    let walk = walk::Simple::filtered(tips, repo.objects.clone(), move |id| {
        let id = id.to_owned();
        if let Ok(index) = skipped.binary_search(&id) {
            skipped.remove(index);
            return false;
        }
        if shallow.binary_search(&id).is_ok() {
            use gix::objs::FindExt;
            if let Ok(commit) = lookup.find_commit_iter(&id, &mut buf) {
                skipped.extend(commit.parent_ids());
                skipped.sort();
            }
        }
        true
    })
    .sorting(walk::simple::Sorting::ByCommitTime(
        walk::simple::CommitTimeOrder::NewestFirst,
    ))
    .map_err(internal)?
    .commit_graph(graph);
    Ok(Box::new(walk))
}
