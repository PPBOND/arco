use super::*;

#[cfg(test)]
#[test]
fn data_directory_has_one_owner_until_closed() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(".arco");
    let user_home = parent.path().to_owned();
    let first = Home::open(root.clone(), user_home.clone()).unwrap();
    #[cfg(unix)]
    let _inherited_handle = first._directory_lock._file.try_clone().unwrap();
    let second = Home::open(root.join("."), user_home.clone());
    assert!(matches!(second, Err(error) if error.code == ErrorCode::Busy));
    let other = Home::open(parent.path().join("parallel"), user_home.clone()).unwrap();

    first
        .change_state(|state| {
            state.projects.entry("first".into()).or_default().added = true;
            state.threads.entry("thread".into()).or_default().pinned = Some(true);
        })
        .unwrap();
    drop(first);
    let next = Home::open(root, user_home).unwrap();
    next.change_state(|state| {
        state.projects.entry("second".into()).or_default().added = true;
    })
    .unwrap();
    assert!(next.read_state(|state| state.projects["first"].added
        && state.projects["second"].added
        && state.threads["thread"].pinned == Some(true)));
    assert!(other.read_state(|state| state.projects.is_empty()));
}

#[cfg(test)]
#[test]
fn state_readers_keep_the_committed_snapshot_while_a_write_is_in_progress() {
    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    std::thread::scope(|scope| {
        let (started, writing) = std::sync::mpsc::channel();
        let (resume, finish) = std::sync::mpsc::channel();
        let (result, read) = std::sync::mpsc::channel();
        let home_ref = &home;
        scope.spawn(move || {
            home_ref
                .change_state(|state| {
                    state.projects.entry("new".into()).or_default().added = true;
                    started.send(()).unwrap();
                    finish.recv().unwrap();
                })
                .unwrap();
        });
        writing.recv().unwrap();
        scope.spawn(move || {
            let _ = result.send(home_ref.read_state(|state| state.projects.contains_key("new")));
        });
        let observed = read.recv_timeout(std::time::Duration::from_secs(5));
        resume.send(()).unwrap();
        assert!(!observed.expect("reader must not wait for the writer"));
    });
    assert!(home.read_state(|state| state.projects.contains_key("new")));
}

#[cfg(test)]
#[test]
fn scratch_dir_creates_isolated_folders_inside_arco_home() {
    assert_eq!(utc_date(0), "1970-01-01");
    assert_eq!(utc_date(1_795_520_000_000), "2026-11-24");
    assert_eq!(
        scratch_slug("Fix Google Drive sync!"),
        "fix-google-drive-sync"
    );
    assert_eq!(scratch_slug("我的云端硬盘空间不够"), "");

    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    let first = home.create_scratch_dir("Check disk usage").unwrap();
    let second = home.create_scratch_dir("中文快速对话").unwrap();
    let root = home.scratch_root().unwrap();
    assert!(first.is_dir());
    assert!(second.is_dir());
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(root.as_path()));
    assert_eq!(second.parent(), Some(root.as_path()));
    assert!(
        first
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .contains("-check-disk-usage-")
    );
}

#[cfg(test)]
#[test]
fn worktree_slots_are_new_four_digit_folders_inside_arco_home() {
    let parent = tempfile::tempdir().unwrap();
    let home = Home::open(parent.path().join(".arco"), parent.path().into()).unwrap();
    let first = home.create_worktree_slot().unwrap();
    let second = home.create_worktree_slot().unwrap();
    let root = crate::files::normalize(&parent.path().join(".arco").join("worktrees"));
    assert_ne!(first, second);
    for slot in [&first, &second] {
        assert!(slot.is_dir());
        assert_eq!(fs::read_dir(slot).unwrap().count(), 0);
        assert_eq!(slot.parent(), Some(root.as_path()));
        let id = slot.file_name().unwrap().to_str().unwrap();
        assert_eq!(id.len(), 4);
        assert!(id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}

#[cfg(all(test, unix))]
#[test]
fn tightens_existing_directory_and_creates_private_files() {
    use std::os::unix::fs::PermissionsExt;

    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(".arco");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("config.json"), "{}").unwrap();
    fs::set_permissions(root.join("config.json"), fs::Permissions::from_mode(0o644)).unwrap();
    let home = Home::open(root.clone(), parent.path().into()).unwrap();
    let _index = crate::storage::Index::open(home.root()).unwrap();
    home.log("test");
    for name in ["", "raw", "logs"] {
        assert_eq!(
            fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    for name in [
        "config.json",
        "state.json",
        crate::storage::INDEX_FILE,
        "logs/core.log",
    ] {
        assert_eq!(
            fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[cfg(all(test, unix))]
#[test]
fn programs_in_the_home_stay_executable_when_arco_starts_again() {
    use std::os::unix::fs::PermissionsExt;

    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join(".arco");
    let change = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let home = Home::open(root.clone(), parent.path().into()).unwrap();
    let folders = [
        home.create_worktree_slot().unwrap(),
        home.create_scratch_dir("Quick").unwrap(),
        root.join("agents").join("claude-work"),
        root.join("voice").join("engine"),
    ];
    for folder in &folders {
        fs::create_dir_all(folder).unwrap();
        for (name, mode) in [("run.sh", 0o755), ("text", 0o644)] {
            fs::write(folder.join(name), "").unwrap();
            change(&folder.join(name), mode);
        }
        change(folder, 0o755);
        change(folder.parent().unwrap(), 0o755);
    }
    let log = root.join("raw").join("log");
    fs::write(&log, "").unwrap();
    change(&log, 0o644);
    drop(home);
    let _again = Home::open(root, parent.path().into()).unwrap();
    for folder in &folders {
        let place = folder.parent().unwrap();
        let modes = [place, folder, &folder.join("run.sh"), &folder.join("text")].map(mode);
        assert_eq!(modes, [0o700, 0o755, 0o755, 0o644], "{}", folder.display());
    }
    assert_eq!(mode(&log), 0o600);
}
