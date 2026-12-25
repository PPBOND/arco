//! Takes what is not committed in one checkout along to a new worktree of the same repository.
//!
//! Git reads it through a copy of the index, so the checkout, its index and its HEAD stay as they
//! are. The repository only gains the objects that a commit would have added.
use super::{
    GIT_CHANGE_TIMEOUT, Path, PathBuf, Repository, Result, Stdio, bad_request, files, fs, internal,
    io, repository::failure,
};
use std::collections::BTreeSet;
use tokio::io::AsyncWriteExt;

/// An untracked file above this is more likely data than work, and Git would keep a copy for good.
const LARGEST: u64 = 64 << 20;
/// More than this in untracked files is a build folder that nobody told Git to ignore.
const MOST: u64 = 512 << 20;
/// Line endings follow the settings of the user, but no check of them stops this.
const SETTINGS: [&str; 6] = [
    "-c",
    "core.safecrlf=false",
    "-c",
    "core.splitIndex=false",
    "-c",
    "core.longpaths=true",
];

/// What is not committed in a checkout, as a tree of its repository.
#[derive(Debug, Default)]
pub(crate) struct Uncommitted {
    /// `None` when everything is committed.
    tree: Option<String>,
    pub files: usize,
    /// Untracked files that stay behind: those that are too large or cannot be read, and
    /// repositories inside this one.
    pub left_out: Vec<String>,
    /// Submodules, which are empty in a new worktree.
    pub submodules: Vec<String>,
}

/// What `git status` says about one path.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    /// A file that Git tracks, or that the user added to the index.
    Tracked(Vec<u8>),
    Submodule,
    Untracked(Vec<u8>),
}

fn changes(status: &[u8]) -> Vec<Change> {
    let mut found = Vec::new();
    let mut entries = status.split(|byte| *byte == 0);
    while let Some(entry) = entries.next() {
        // The number of fields before the path, which can hold spaces.
        let fields = match entry.first() {
            Some(b'1') => 8,
            Some(b'2') => {
                // The path that a renamed file had follows as an entry of its own.
                entries.next();
                9
            }
            Some(b'u') => 10,
            Some(b'?') => 1,
            _ => continue,
        };
        let mut parts = entry.splitn(fields + 1, |byte| *byte == b' ');
        let submodule = parts.nth(2.min(fields - 1));
        let Some(path) = entry.splitn(fields + 1, |byte| *byte == b' ').nth(fields) else {
            continue;
        };
        found.push(if fields == 1 {
            Change::Untracked(path.to_owned())
        } else if submodule.is_some_and(|field| field.starts_with(b"S")) {
            Change::Submodule
        } else {
            Change::Tracked(path.to_owned())
        });
    }
    found
}

#[cfg(unix)]
fn as_path(path: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(path).into()
}

#[cfg(not(unix))]
fn as_path(path: &[u8]) -> PathBuf {
    String::from_utf8_lossy(path).as_ref().into()
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path)
        .trim_end_matches('/')
        .to_owned()
}

/// Sorts out which paths go along. The others are named in the second list.
fn select(root: &Path, changes: Vec<Change>) -> Result<(BTreeSet<Vec<u8>>, Vec<String>)> {
    let (mut taken, mut left_out, mut size) = (BTreeSet::new(), Vec::new(), 0u64);
    for change in changes {
        let path = match change {
            Change::Submodule => continue,
            Change::Tracked(path) => {
                taken.insert(path);
                continue;
            }
            Change::Untracked(path) => path,
        };
        let file = root.join(as_path(&path));
        let bytes = match fs::symlink_metadata(&file) {
            // Git lists a repository inside this one as a folder.
            _ if path.ends_with(b"/") => None,
            Ok(about) if about.is_symlink() => Some(0),
            // One that is gone by now is no loss.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            _ => fs::File::open(&file)
                .and_then(|file| file.metadata())
                .ok()
                .map(|about| about.len()),
        };
        match bytes.filter(|bytes| *bytes <= LARGEST) {
            Some(bytes) => {
                size += bytes;
                taken.insert(path);
            }
            None => left_out.push(shown(&path)),
        }
    }
    if size > MOST {
        return Err(bad_request(format!(
            "The files here that Git neither tracks nor ignores take {} MB, too much to copy. Use worktree=clean, or have the user ignore them",
            size >> 20
        )));
    }
    Ok((taken, left_out))
}

/// Copies an index with its time. A change within the second in which Git wrote the index can leave
/// a file with the same size and time, so Git reads every file that is not older than its index.
fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    // Asked first: if Git replaces the index meanwhile, it only reads more files than it has to.
    let written = fs::metadata(from)?.modified()?;
    fs::copy(from, to)?;
    let copy = fs::File::options().write(true).open(to)?;
    copy.set_modified(written)
}

impl Repository {
    /// Runs Git on a large tree, which can take long, and returns what it printed.
    async fn output(&self, args: &[&str], index: Option<&Path>, input: &[u8]) -> Result<Vec<u8>> {
        let args: Vec<_> = SETTINGS.iter().chain(args).copied().collect();
        let mut cmd = self.command(&args);
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut git = cmd.spawn().map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => bad_request("Git is not installed"),
            _ => internal(error),
        })?;
        let mut stdin = git.stdin.take().expect("piped git stdin");
        let write = async move {
            // Git says itself why it did not read all of it.
            let _ = stdin.write_all(input).await;
        };
        let run = async { tokio::join!(write, git.wait_with_output()).1 };
        let output = tokio::time::timeout(GIT_CHANGE_TIMEOUT, run)
            .await
            .map_err(|_| internal("Git command timed out"))?
            .map_err(internal)?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(failure(&output.stderr))
        }
    }

    async fn line(&self, args: &[&str], index: Option<&Path>) -> Result<String> {
        let output = self.output(args, index, &[]).await?;
        Ok(String::from_utf8_lossy(&output).trim().to_owned())
    }

    /// Reads what differs here from the commit `head`, without the files that Git ignores.
    pub(crate) async fn uncommitted(&self, head: &str) -> Result<Uncommitted> {
        let status = self
            .output(
                &[
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--untracked-files=all",
                    "--no-renames",
                    "--ignore-submodules=none",
                ],
                None,
                &[],
            )
            .await?;
        let root = self.root.clone();
        let (taken, left_out) =
            tokio::task::spawn_blocking(move || select(&root, changes(&status)))
                .await
                .map_err(internal)??;
        let submodules = self.submodules().await;
        if taken.is_empty() {
            return Ok(Uncommitted {
                left_out,
                submodules,
                ..Uncommitted::default()
            });
        }
        let private = tempfile::Builder::new()
            .prefix("arco-index-")
            .tempdir()
            .map_err(internal)?;
        let index = private.path().join("index");
        let own = self
            .line(&["rev-parse", "--git-path", "index"], None)
            .await?;
        // Git then need not read every file again. A repository can also have no index.
        if copy_index(&self.root.join(own), &index).is_err() {
            self.output(&["read-tree", head], Some(&index), &[]).await?;
        }
        let paths: Vec<u8> = taken
            .iter()
            .flat_map(|path| path.iter().copied().chain([0]))
            .collect();
        let update = [
            "update-index",
            "-z",
            "--add",
            "--remove",
            "--replace",
            "--stdin",
        ];
        self.output(&update, Some(&index), &paths).await?;
        let tree = self.line(&["write-tree"], Some(&index)).await?;
        let committed = format!("{head}^{{tree}}");
        let same = tree == self.line(&["rev-parse", &committed], None).await?;
        Ok(Uncommitted {
            tree: (!same).then_some(tree),
            files: if same { 0 } else { taken.len() },
            left_out,
            submodules,
        })
    }

    async fn submodules(&self) -> Vec<String> {
        if !self.root.join(".gitmodules").is_file() {
            return Vec::new();
        }
        let paths = [
            "config",
            "-z",
            "--file",
            ".gitmodules",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ];
        let known = self.output(&paths, None, &[]).await.unwrap_or_default();
        let known = known.split(|byte| *byte == 0);
        known
            .filter_map(|entry| Some(shown(entry.split(|byte| *byte == b'\n').nth(1)?)))
            .collect()
    }
}

impl Uncommitted {
    /// Puts it into a new worktree of the same repository. It is staged there, so that what is
    /// changed later can be told from it.
    pub(crate) async fn put_into(&self, worktree: &Path) -> Result<()> {
        let Some(tree) = &self.tree else {
            return Ok(());
        };
        let worktree = Repository {
            root: files::normalize(worktree),
        };
        let put = ["read-tree", "--reset", "-u", tree];
        worktree.output(&put, None, &[]).await.map(drop)
    }
}

/// Takes a worktree away in which nobody has worked, with the folder that Arco made for it.
pub(crate) async fn discard_worktree(cwd: &Path, worktree: &Path) {
    if let (Ok(Some(repo)), Some(target)) = (Repository::discover(cwd).await, worktree.to_str()) {
        // A virus scanner can hold a new file for a moment.
        for _ in 0..2 {
            let remove = ["worktree", "remove", "--force", "--force", target];
            if repo.change(&remove).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }
    if let Some(slot) = worktree.parent().map(Path::to_owned) {
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(slot)).await;
    }
}

#[cfg(test)]
#[path = "uncommitted/tests.rs"]
mod tests;
