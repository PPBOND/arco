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
        let main = result
            .main_root
            .as_deref()
            .map(path_key)
            .unwrap_or_else(|| folder.clone());
        if self
            .snapshots
            .get(&main)
            .is_some_and(|(current, _)| *current > revision)
        {
            return;
        }
        if let Some((_, old)) = self.snapshots.remove(&main) {
            for item in old.worktrees {
                let key = path_key(&item.path);
                if self
                    .checkouts
                    .get(&key)
                    .is_some_and(|(owner, _)| *owner == main)
                {
                    self.checkouts.remove(&key);
                }
            }
        }
        self.subfolders.remove(&folder);
        if !result.is_repo {
            self.checkouts.remove(&folder);
        }
        let mut current = None;
        for (index, item) in result.worktrees.iter().enumerate() {
            let path = path_key(&item.path);
            if item.is_current {
                current = Some(path.clone());
            }
            self.subfolders.remove(&path);
            self.checkouts.insert(path, (main.clone(), index));
        }
        if folder != main && !self.checkouts.contains_key(&folder) {
            self.subfolders.insert(
                folder,
                (current.unwrap_or_else(|| main.clone()), cwd.to_owned()),
            );
        }
        self.snapshots.insert(main, (revision, result));
    }

    pub(crate) fn failed(&mut self, cwd: &str) {
        if !self.contains_key(cwd) {
            let key = path_key(cwd);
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

    pub(crate) fn by_key(&self, key: &str) -> Option<&WorktreesResult> {
        let key = self.checkout_key(key);
        let main = self
            .checkouts
            .get(key)
            .map_or(key, |(main, _)| main.as_str());
        self.snapshots.get(main).map(|(_, info)| info)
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
        let folders = self.subfolders.iter().filter_map(|(key, (checkout, cwd))| {
            let main = self
                .checkouts
                .get(checkout)
                .map(|(main, _)| main)
                .unwrap_or(checkout);
            self.snapshots.get(main).filter(|(_, info)| info.is_repo)?;
            Some((main.as_str(), key.as_str(), basename(cwd)))
        });
        checkouts.chain(folders)
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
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
        cache.failed("C:/repo");
        assert!(cache.by_key("c:/repo").unwrap().is_repo);
    }
}
