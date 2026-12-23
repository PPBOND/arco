//! A store that is listed again reads only what changed.

use std::io::Write;

use super::*;

fn cli_store(name: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(name);
    let root = tmp.0.join("antigravity-cli");
    fs::create_dir_all(root.join("conversations")).unwrap();
    fs::create_dir_all(root.join("log")).unwrap();
    (tmp, root)
}

/// Changes a file and leaves its length and time as they were.
fn change_unseen(path: &Path, change: impl FnOnce()) {
    let before = fs::metadata(path).unwrap();
    change();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before.modified().unwrap())
        .unwrap();
    assert_eq!(fs::metadata(path).unwrap().len(), before.len());
}

#[test]
fn a_log_is_read_again_only_when_it_grew() {
    let (_tmp, root) = cli_store("listed-logs");
    let add = |id: &str| {
        let path = root.join(format!("conversations/{id}.db"));
        drop(create_conversation(&path, None, &[user_step(0, id)]));
    };
    let line = |id: &str| format!("I printmode.go:1] Created conversation {id} (x)\n");
    let ended = root.join("log/cli-1.log");
    fs::write(&ended, line("1111-a")).unwrap();
    add("1111-a");
    let store = Store::open(&root);
    let source = |id: &str| {
        let list = store.list().unwrap();
        list.into_iter().find(|r| r.native_id == id).unwrap().source
    };
    assert_eq!(source("1111-a"), ThreadSource::Exec);
    change_unseen(&ended, || fs::write(&ended, line("9999-f")).unwrap());
    assert_eq!(source("1111-a"), ThreadSource::Exec);

    // A run in progress keeps its log open, and Windows then shows an old size in the folder.
    let mut running = fs::File::create(root.join("log/cli-2.log")).unwrap();
    running
        .write_all(b"I printmode.go:1] Print mode: start\n")
        .unwrap();
    assert_eq!(source("1111-a"), ThreadSource::Exec);
    running.write_all(line("2222-b").as_bytes()).unwrap();
    add("2222-b");
    assert_eq!(source("2222-b"), ThreadSource::Exec);
    assert_eq!(source("1111-a"), ThreadSource::Exec);

    // A log that is gone names nothing any more.
    fs::remove_file(&ended).unwrap();
    assert_eq!(source("1111-a"), ThreadSource::Cli);
}

#[test]
fn a_conversation_is_read_again_only_when_it_changed() {
    let (_tmp, root) = cli_store("listed-facts");
    let path = root.join("conversations/1111-a.db");
    let write = |text: &str| {
        let _ = fs::remove_file(&path);
        drop(create_conversation(&path, None, &[user_step(0, text)]));
    };
    write("First");
    let store = Store::open(&root);
    let title = || store.list().unwrap().remove(0).title;
    assert_eq!(title(), "First");
    change_unseen(&path, || write("Other"));
    assert_eq!(title(), "First");

    // The file itself does not change until the write-ahead log is copied into it.
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    conn.execute(
        "UPDATE steps SET step_payload = ?1",
        [user_step(0, "Third").3],
    )
    .unwrap();
    assert_eq!(title(), "Third");
    drop(conn);
    assert_eq!(title(), "Third");
}
