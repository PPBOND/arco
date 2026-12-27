//! One authoritative list per Git repository. Paths point into that list, so a
//! branch rename or removal is visible to every project using the same checkout.
use std::collections::HashMap;

use arco_proto::rpc::{WorktreeInfo, WorktreesResult};

use crate::sidebar::path_key;

#[derive(Default)]
pub(crate) struct Worktrees {
    snapshots: HashMap<String, (u64, WorktreesResult)>,
    checkouts: HashMap<String, (String, usize)>,
    subfolders: HashMap<String, (String, String)>,
}

impl Worktrees {
    pub(crate) fn replace(&mut self, cwd: &str, revision: u64, result: WorktreesResult) {
        let folder = path_key(cwd);
        if self.newer(&folder, revision) {
            return;
        }
        let main = result
            .main_root
            .as_deref()
            .map(path_key)
            .unwrap_or_else(|| folder.clone());
        if folder == main {
            self.install(main, revision, result);
            return;
        }
        // A sibling's newer list knows the branches, but not which checkout owns this cwd.
        let checkout = result
            .worktrees
            .iter()
            .find(|item| item.is_current)
            .map(|item| path_key(&item.path))
            .unwrap_or_else(|| main.clone());
        if !self.newer(&main, revision) {
            self.install(main.clone(), revision, result);
        }
        if !self.checkouts.contains_key(&folder)
            && self.main_key(&checkout) == main
            && self
                .snapshots
                .get(&main)
                .is_some_and(|(_, info)| info.is_repo)
        {
            self.subfolders
                .insert(folder, (checkout, basename(cwd).into()));
        }
    }

    fn install(&mut self, main: String, revision: u64, mut result: WorktreesResult) {
        let mut removed = false;
        if let Some((_, old)) = self.snapshots.remove(&main) {
            for (index, item) in old.worktrees.into_iter().enumerate() {
                if result
                    .worktrees
                    .get(index)
                    .is_some_and(|new| new.path == item.path)
                {
                    continue;
                }
                let key = path_key(&item.path);
                if self
                    .checkouts
                    .get(&key)
                    .is_some_and(|(owner, _)| *owner == main)
                {
                    self.checkouts.remove(&key);
                    removed = true;
                }
            }
        }
        self.subfolders.remove(&main);
        if !result.is_repo
            && let Some((owner, index)) = self.checkouts.remove(&main)
            && let Some((_, repo)) = self.snapshots.get_mut(&owner)
        {
            // The switcher reads the list directly, while branch labels use its indices.
            repo.worktrees.remove(index);
            for (i, item) in repo.worktrees.iter().enumerate().skip(index) {
                if let Some((root, at)) = self.checkouts.get_mut(&path_key(&item.path))
                    && *root == owner
                {
                    *at = i;
                }
            }
            removed = true;
        }
        let mut index = 0;
        result.worktrees.retain(|item| {
            let path = path_key(&item.path);
            if self.newer(&path, revision) {
                return false;
            }
            self.subfolders.remove(&path);
            self.checkouts.insert(path, (main.clone(), index));
            index += 1;
            true
        });
        self.snapshots.insert(main, (revision, result));
        if removed {
            self.subfolders.retain(|_, (checkout, _)| {
                self.checkouts.contains_key(checkout)
                    || self
                        .snapshots
                        .get(checkout)
                        .is_some_and(|(_, info)| info.is_repo)
            });
        }
    }

    pub(crate) fn failed(&mut self, cwd: &str) {
        let key = path_key(cwd);
        if self.by_key(&key).is_none() {
            self.subfolders.remove(&key);
            self.snapshots.insert(key, (0, WorktreesResult::default()));
        }
    }

    pub(crate) fn contains_key(&self, cwd: &str) -> bool {
        self.by_key(&path_key(cwd)).is_some()
    }

    fn checkout_key<'a>(&'a self, key: &'a str) -> &'a str {
        self.subfolders
            .get(key)
            .map_or(key, |(checkout, _)| checkout)
    }

    fn main_key<'a>(&'a self, key: &'a str) -> &'a str {
        self.checkouts
            .get(key)
            .map_or(key, |(main, _)| main.as_str())
    }

    fn newer(&self, key: &str, revision: u64) -> bool {
        self.snapshots
            .get(self.main_key(key))
            .is_some_and(|(current, _)| *current > revision)
    }

    pub(crate) fn by_key(&self, key: &str) -> Option<&WorktreesResult> {
        self.snapshots
            .get(self.main_key(self.checkout_key(key)))
            .map(|(_, info)| info)
    }

    pub(crate) fn current(&self, key: &str) -> Option<&WorktreeInfo> {
        let (main, index) = self.checkouts.get(self.checkout_key(key))?;
        self.snapshots.get(main)?.1.worktrees.get(*index)
    }

    pub(crate) fn members(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let checkouts = self.checkouts.iter().filter_map(|(key, (main, index))| {
            let item = self.snapshots.get(main)?.1.worktrees.get(*index)?;
            let label = item
                .branch
                .as_deref()
                .unwrap_or_else(|| basename(&item.path));
            Some((main.as_str(), key.as_str(), label))
        });
        let folders = self
            .subfolders
            .iter()
            .filter_map(|(key, (checkout, label))| {
                let main = self.main_key(checkout);
                self.snapshots.get(main).filter(|(_, info)| info.is_repo)?;
                Some((main, key.as_str(), label.as_str()))
            });
        checkouts.chain(folders)
    }
}

fn basename(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(paths: &[&str], active: &str) -> WorktreesResult {
        WorktreesResult {
            is_repo: true,
            main_root: Some("C:/repo".into()),
            worktrees: paths
                .iter()
                .map(|path| WorktreeInfo {
                    path: (*path).into(),
                    branch: Some(basename(path).into()),
                    head: None,
                    is_current: *path == active,
                    is_main: *path == "C:/repo",
                    detached: false,
                })
                .collect(),
        }
    }

    #[test]
    fn refreshing_a_checkout_replaces_aliases_and_ignores_late_sibling_replies() {
        let mut cache = Worktrees::default();
        let paths = ["C:/repo", "C:/linked"];
        cache.replace("C:/linked/src", 1, listing(&paths, paths[1]));
        cache.replace("C:/repo", 2, listing(&paths, paths[0]));
        assert_eq!(cache.snapshots.len(), 1);
        assert_eq!(cache.current("c:/linked/src").unwrap().path, paths[1]);
        assert!(cache.contains_key(r"C:\LINKED"));
        cache.replace("C:/repo", 4, listing(&paths[..1], paths[0]));
        cache.replace("C:/linked", 3, listing(&paths, paths[1]));
        assert_eq!(cache.members().count(), 1);
        assert!(!cache.contains_key("C:/linked"));
        assert!(!cache.contains_key("C:/linked/src"));
        cache.replace("C:/repo", 5, listing(&paths, paths[0]));
        assert!(!cache.contains_key("C:/linked/src"));
        cache.failed("C:/repo");
        assert!(cache.by_key("c:/repo").unwrap().is_repo);
    }

    #[test]
    fn a_late_subfolder_uses_the_new_branch_only_if_its_checkout_survives() {
        let mut cache = Worktrees::default();
        let paths = ["C:/repo", "C:/linked"];
        let mut latest = listing(&paths, paths[0]);
        latest.worktrees[1].branch = Some("renamed".into());
        cache.replace(paths[0], 2, latest);
        cache.replace("C:/linked/Src/", 1, listing(&paths, paths[1]));
        assert_eq!(
            cache.current("c:/linked/src").unwrap().branch.as_deref(),
            Some("renamed")
        );
        assert!(
            cache
                .members()
                .any(|entry| entry == ("c:/repo", "c:/linked/src", "Src"))
        );
        cache.replace(paths[0], 4, listing(&paths[..1], paths[0]));
        cache.replace("C:/linked/tests", 3, listing(&paths, paths[1]));
        assert!(!cache.contains_key("C:/linked/tests"));
    }

    #[test]
    fn a_checkout_and_a_non_repo_reply_respect_each_others_revision() {
        let mut cache = Worktrees::default();
        let paths = ["C:/repo", "C:/linked", "C:/last"];
        cache.replace(paths[0], 2, listing(&paths, paths[0]));
        cache.replace(paths[1], 1, WorktreesResult::default());
        assert_eq!(cache.current("c:/linked").unwrap().path, paths[1]);
        cache.replace(paths[1], 4, WorktreesResult::default());
        assert_eq!(cache.by_key("c:/repo").unwrap().worktrees.len(), 2);
        assert_eq!(cache.current("c:/last").unwrap().path, paths[2]);
        cache.replace(paths[0], 3, listing(&paths, paths[0]));
        assert!(!cache.by_key("c:/linked").unwrap().is_repo);
        assert_eq!(cache.by_key("c:/repo").unwrap().worktrees.len(), 2);
        assert_eq!(cache.current("c:/last").unwrap().path, paths[2]);
    }
}
