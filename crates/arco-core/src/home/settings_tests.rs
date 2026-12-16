use super::*;
use serde_json::json;
use std::{sync::mpsc, thread, time::Duration};

#[test]
fn settings_readers_see_the_last_commit_while_a_writer_validates() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::open(temp.path().join("home"), temp.path().into()).unwrap();
    let original = home.settings_snapshot();
    let (started, waiting) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (read, observed) = mpsc::channel();
    thread::scope(|scope| {
        let writer = &home;
        let update = scope.spawn(move || {
            writer.update_settings(json!({"port":4123,"closeToTray":true}), |_, _| {
                started.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(())
            })
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        scope.spawn(|| {
            read.send((home.settings_snapshot(), home.close_to_tray()))
                .unwrap()
        });
        let result = observed.recv_timeout(Duration::from_secs(3));
        release.send(()).unwrap();
        update.join().unwrap().unwrap();
        let (snapshot, close) = result.unwrap();
        assert!(Arc::ptr_eq(&snapshot, &original));
        assert!(!close);
    });
    assert_eq!(original.port, 0);
    assert_eq!(home.settings_snapshot().port, 4123);
    assert!(home.close_to_tray());
}

#[test]
fn failed_validation_keeps_the_same_settings_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::open(temp.path().join("home"), temp.path().into()).unwrap();
    let initial = home.settings_snapshot();
    let result = home.update_settings(json!({"port":4124}), |_, _| {
        Err::<(), _>(crate::bad_request("reject"))
    });
    assert!(result.is_err());
    assert!(Arc::ptr_eq(&initial, &home.settings_snapshot()));
    drop(home);
    let reopened = Home::open(temp.path().join("home"), temp.path().into()).unwrap();
    assert_eq!(initial.port, reopened.settings().port);
}

#[test]
fn concurrent_patches_preserve_both_changes() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::open(temp.path().join("home"), temp.path().into()).unwrap();
    let ready = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        for patch in [json!({"port":4125}), json!({"closeToTray":true})] {
            let (home, ready) = (&home, &ready);
            scope.spawn(move || {
                ready.wait();
                home.update_settings(patch, |_, _| Ok(())).unwrap();
            });
        }
    });
    let current = home.settings_snapshot();
    assert_eq!(current.port, 4125);
    assert!(current.close_to_tray);
}
