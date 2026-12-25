use super::*;
use crate::workspace::{create_worktree, test_repo::Repo};

struct Checkout {
    dir: tempfile::TempDir,
    repo: Repo,
}

impl Checkout {
    /// A repository with one commit of a few files.
    fn new(settings: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        fs::create_dir(&path).unwrap();
        let repo = Repo::new(&path);
        for (name, value) in settings {
            repo.git(&["config", name, value]);
        }
        repo.write(".gitignore", "*.log\n");
        repo.write("src/main.txt", "one\ntwo\n");
        repo.write("src/gone.txt", "gone\n");
        repo.write("staged.txt", "staged\n");
        repo.commit("first");
        Self { dir, repo }
    }

    async fn uncommitted(&self) -> Result<Uncommitted> {
        let repo = Repository::discover(&self.repo.path)
            .await
            .unwrap()
            .unwrap();
        repo.uncommitted(&self.repo.head()).await
    }

    /// Makes a worktree with everything that is not committed, and checks that nothing changed here.
    async fn copy(&self) -> (Uncommitted, PathBuf) {
        let before = self.repo.state();
        let uncommitted = self.uncommitted().await.unwrap();
        let slot = tempfile::tempdir_in(self.dir.path()).unwrap().keep();
        let head = self.repo.head();
        let made = create_worktree(&self.repo.path, Some(&head), || Ok(slot))
            .await
            .unwrap();
        let path = PathBuf::from(made.path);
        uncommitted.put_into(&path).await.unwrap();
        assert!(self.repo.state() == before, "the checkout stays as it was");
        assert_eq!(self.repo.git_in(&path, &["rev-parse", "HEAD"]), head);
        // What is changed there from now on is easy to tell.
        assert_eq!(self.repo.git_in(&path, &["diff", "--name-only"]), "");
        let status = self.repo.git_in(&path, &["status", "--porcelain"]);
        assert!(!status.contains("??"), "{status}");
        (uncommitted, path)
    }
}

fn read(folder: &Path, path: &str) -> Option<String> {
    fs::read_to_string(folder.join(path)).ok()
}

#[test]
fn every_kind_of_status_entry_is_read() {
    let hash = "0".repeat(40);
    let entry = |kind: &str, sub: &str, rest: &str| {
        format!("{kind} .M {sub} 100644 100644 100644 {hash} {hash} {rest}\0")
    };
    let status = [
        entry("1", "N...", "a b.txt"),
        entry("2", "N...", "R100 new name.txt") + "old name.txt\0",
        entry("1", "S.M.", "third_party/lib"),
        format!("u UU N... 100644 100644 100644 100644 {hash} {hash} {hash} both.txt\0"),
        "? new file.txt\0? nested/\0! x.log\0".into(),
    ];
    let tracked = |path: &str| Change::Tracked(path.into());
    let untracked = |path: &str| Change::Untracked(path.into());
    assert_eq!(
        changes(status.concat().as_bytes()),
        [
            tracked("a b.txt"),
            tracked("new name.txt"),
            Change::Submodule,
            tracked("both.txt"),
            untracked("new file.txt"),
            untracked("nested/"),
        ]
    );
}

#[tokio::test]
async fn a_worktree_gets_what_is_not_committed_and_the_checkout_stays() {
    let checkout = Checkout::new(&[]);
    let clean = checkout.uncommitted().await.unwrap();
    assert_eq!((clean.tree, clean.files), (None, 0));

    checkout.repo.write("src/main.txt", "one\nTWO\n");
    fs::remove_file(checkout.repo.path.join("src/gone.txt")).unwrap();
    checkout.repo.write("staged.txt", "staged first\n");
    checkout.repo.git(&["add", "staged.txt"]);
    checkout.repo.write("staged.txt", "and changed again\n");
    checkout.repo.write("new folder/ü 1.txt", "new\n");
    checkout.repo.write("debug.log", "ignored\n");
    let (uncommitted, copy) = checkout.copy().await;
    assert_eq!(uncommitted.files, 4);
    assert!(uncommitted.left_out.is_empty());
    assert_eq!(read(&copy, "src/main.txt").unwrap(), "one\nTWO\n");
    assert_eq!(read(&copy, "src/gone.txt"), None);
    assert_eq!(read(&copy, "staged.txt").unwrap(), "and changed again\n");
    assert_eq!(read(&copy, "new folder/ü 1.txt").unwrap(), "new\n");
    assert_eq!(read(&copy, "debug.log"), None);
}

/// The file has the size and the time that the index knows. Only the time of the index says that Git
/// has to read it all the same.
#[tokio::test]
async fn a_change_in_the_second_of_the_last_commit_goes_along() {
    let settings = [("core.checkStat", "minimal"), ("core.trustCtime", "false")];
    let checkout = Checkout::new(&settings);
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let set_back = |path: &str| {
        let path = checkout.repo.path.join(path);
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(then).unwrap();
    };
    set_back("src/main.txt");
    checkout.repo.git(&["add", "src/main.txt"]);
    checkout.repo.write("src/main.txt", "one\nTWO\n");
    set_back("src/main.txt");
    set_back(".git/index");
    let (uncommitted, copy) = checkout.copy().await;
    assert_eq!(uncommitted.files, 1);
    assert_eq!(read(&copy, "src/main.txt").unwrap(), "one\nTWO\n");
}

#[tokio::test]
async fn a_checkout_in_the_middle_of_something_can_be_copied() {
    let checkout = Checkout::new(&[]);
    checkout.repo.git(&["switch", "-q", "-c", "other"]);
    checkout.repo.write("src/main.txt", "one\nother\n");
    checkout.repo.commit("other");
    checkout.repo.git(&["switch", "-q", "main"]);
    checkout.repo.write("src/main.txt", "one\nmain\n");
    checkout.repo.commit("main");
    let merge = checkout
        .repo
        .try_git(&checkout.repo.path, &["merge", "-q", "other"]);
    assert!(!merge.status.success(), "both changed the same line");
    // The user no longer tracks one file, but keeps it.
    checkout.repo.git(&["rm", "-q", "--cached", "staged.txt"]);
    let (_, copy) = checkout.copy().await;
    assert!(read(&copy, "src/main.txt").unwrap().contains("<<<<<<<"));
    assert_eq!(read(&copy, "staged.txt").unwrap(), "staged\n");
}

#[tokio::test]
async fn line_endings_follow_the_settings_and_stop_nothing() {
    // As Git for Windows is set up, with the strictest check on top.
    let checkout = Checkout::new(&[("core.autocrlf", "true")]);
    checkout.repo.git(&["config", "core.safecrlf", "true"]);
    checkout.repo.write("lf.txt", "one\ntwo\n");
    checkout.repo.write("crlf.txt", "one\r\ntwo\r\n");
    checkout.repo.write("src/main.txt", "one\nTWO\n");
    let (uncommitted, copy) = checkout.copy().await;
    assert_eq!(uncommitted.files, 3);
    for file in ["lf.txt", "crlf.txt"] {
        assert_eq!(read(&copy, file).unwrap(), "one\r\ntwo\r\n", "{file}");
    }
}

#[tokio::test]
async fn data_and_other_repositories_stay_behind_by_name() {
    let checkout = Checkout::new(&[]);
    let data = fs::File::create(checkout.repo.path.join("data.bin")).unwrap();
    data.set_len(LARGEST + 1).unwrap();
    drop(data);
    checkout.repo.write("vendor/tool/file.txt", "its own\n");
    let nested = checkout.repo.path.join("vendor/tool");
    checkout.repo.git_in(&nested, &["init", "-q"]);
    checkout.repo.write("note.txt", "small\n");
    let uncommitted = checkout.uncommitted().await.unwrap();
    assert_eq!(uncommitted.files, 1);
    assert_eq!(uncommitted.left_out, ["data.bin", "vendor/tool"]);
}

#[test]
fn a_forgotten_build_folder_is_not_copied() {
    let checkout = Checkout::new(&[]);
    let mut changes = Vec::new();
    for n in 0..9 {
        let name = format!("part{n}.bin");
        let file = fs::File::create(checkout.repo.path.join(&name)).unwrap();
        file.set_len(LARGEST).unwrap();
        changes.push(Change::Untracked(name.into()));
    }
    let error = select(&checkout.repo.path, changes).unwrap_err();
    assert!(error.message.contains("576 MB"), "{}", error.message);
    assert!(error.message.contains("worktree=clean"));
}

#[tokio::test]
async fn submodules_are_named_and_keep_their_changes() {
    let library = Checkout::new(&[]);
    let checkout = Checkout::new(&[]);
    let source = library.repo.path.to_string_lossy().into_owned();
    checkout
        .repo
        .git(&["submodule", "--quiet", "add", &source, "third party/lib"]);
    checkout.repo.commit("submodule");
    checkout
        .repo
        .write("third party/lib/staged.txt", "changed inside\n");
    checkout.repo.write("src/main.txt", "one\nTWO\n");
    let (uncommitted, copy) = checkout.copy().await;
    assert_eq!(uncommitted.files, 1);
    assert_eq!(uncommitted.submodules, ["third party/lib"]);
    assert_eq!(read(&copy, "third party/lib/staged.txt"), None);
}

#[tokio::test]
async fn a_worktree_can_be_made_from_another_one_and_taken_away() {
    let checkout = Checkout::new(&[]);
    checkout.repo.write("new.txt", "new\n");
    let (_, first) = checkout.copy().await;
    // That one has an index of its own, elsewhere.
    let repo = Repository::discover(&first).await.unwrap().unwrap();
    let uncommitted = repo.uncommitted(&checkout.repo.head()).await.unwrap();
    assert_eq!(uncommitted.files, 1);
    assert_eq!(checkout.repo.worktrees(), 2);
    discard_worktree(&checkout.repo.path, &first).await;
    assert!(!first.parent().unwrap().exists());
    assert_eq!(checkout.repo.worktrees(), 1);
    assert_eq!(read(&checkout.repo.path, "new.txt").unwrap(), "new\n");
}

#[tokio::test]
async fn a_repository_without_an_index_is_no_exception() {
    let checkout = Checkout::new(&[]);
    fs::remove_file(checkout.repo.path.join(".git/index")).unwrap();
    checkout.repo.write("src/main.txt", "changed\n");
    let uncommitted = checkout.uncommitted().await.unwrap();
    // Without an index every file counts as deleted from it and as new.
    assert!(uncommitted.files >= 1);
    assert!(!checkout.repo.path.join(".git/index").exists());
}
