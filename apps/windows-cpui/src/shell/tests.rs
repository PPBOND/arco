use super::*;
#[test]
fn failed_notification_startup_releases_queued_jobs_and_reports_the_failure() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let (sender, receiver) = mpsc::channel();
    let (_, clicked) = mpsc::channel();
    let notifications = NativeNotifications {
        sender,
        clicked,
        queued: Arc::new(AtomicUsize::new(0)),
        failure: Arc::new(Mutex::new(None)),
        tickets: NotificationTickets::default(),
    };
    let params =
        || serde_json::from_value(serde_json::json!({"title":"Arco","body":"test"})).unwrap();
    notifications.send(params()).unwrap();
    assert_eq!(notifications.queued.load(Ordering::Acquire), 1);
    drop(receiver);
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
    assert!(notifications.send(params()).is_err());
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
    *notifications.failure.lock().unwrap() = Some("Toast initialization failed".into());
    assert_eq!(
        notifications.send(params()).unwrap_err(),
        "Toast initialization failed"
    );
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
}
#[test]
fn a_cancelled_banner_cannot_outlive_a_blocked_delivery_queue() {
    use std::sync::{Arc, Barrier, atomic::Ordering};
    let tickets = NotificationTickets::default();
    let queued = tickets.issue("thread");
    let other = tickets.issue("other");
    let barrier = Arc::new(Barrier::new(2));
    let gate = barrier.clone();
    let worker = std::thread::spawn(move || {
        gate.wait();
        queued.load(Ordering::Acquire)
    });
    tickets.cancel("thread");
    let newer = tickets.issue("thread");
    barrier.wait();
    assert!(!worker.join().unwrap());
    assert!(newer.load(Ordering::Acquire));
    assert!(other.load(Ordering::Acquire));
    let replacement = tickets.issue("thread");
    assert!(!newer.load(Ordering::Acquire));
    assert!(replacement.load(Ordering::Acquire));
}
