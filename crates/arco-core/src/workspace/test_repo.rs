//! A throwaway repository for tests.
use crate::files;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub(crate) struct Repo {
    pub path: PathBuf,
}

/// Everything that nobody but its owner may change: the index to the byte, HEAD, the stash and the
/// files.
#[derive(PartialEq)]
pub(crate) struct State {
    index: Vec<u8>,
    head: String,
    stash: String,
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl Repo {
    /// Makes one in a folder that exists.
    pub fn new(path: &Path) -> Self {
        let repo = Self {
            path: files::normalize(path),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        for (name, value) in [
            ("user.name", "Arco Test"),
            ("user.email", "test@arco.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            repo.git(&["config", name, value]);
        }
        repo
    }

    pub fn try_git(&self, dir: &Path, args: &[&str]) -> Output {
        let mut git = Command::new("git");
        git.current_dir(dir)
            .args(["-c", "protocol.file.allow=always"])
            .args(args);
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            git.env_remove(name);
        }
        git.output().unwrap()
    }

    pub fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.try_git(dir, args);
        let failure = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {failure}");
        String::from_utf8(output.stdout).unwrap().trim_end().into()
    }

    pub fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.path, args)
    }

    pub fn write(&self, path: &str, text: &str) {
        let path = self.path.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    /// How many checkouts there are, this one included.
    pub fn worktrees(&self) -> usize {
        self.git(&["worktree", "list"]).lines().count()
    }

    pub fn state(&self) -> State {
        let index = self.git(&["rev-parse", "--git-path", "index"]);
        let mut found = Vec::new();
        let mut folders = vec![self.path.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() && path.file_name().unwrap() != ".git" {
                    folders.push(path);
                } else if path.is_file() {
                    found.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        found.sort();
        State {
            index: fs::read(self.path.join(index)).unwrap_or_default(),
            head: self.head(),
            stash: self.git(&["stash", "list"]),
            files: found,
        }
    }
}
