use super::*;

#[test]
fn a_waiting_launch_can_take_over_when_the_installer_releases_the_mutex() {
    let name = format!("Local\\arco-instance-test-{}", std::process::id());
    let acquire = || SingleInstance::acquire_named(&name, || panic!("unexpected owner")).unwrap();
    let mut installer = acquire();
    let app = SingleInstance::acquire_named(&name, || {
        assert!(installer.take().is_some());
        false
    })
    .unwrap();
    assert!(app.is_some());
    let second = SingleInstance::acquire_named(&name, || true).unwrap();
    assert!(second.is_none());
    drop(app);
    assert!(acquire().is_some());
}

fn notification_queue() -> (NativeNotifications, mpsc::Receiver<NotificationCommand>) {
    let (sender, receiver) = mpsc::channel();
    let (_, clicked) = mpsc::channel();
    let notifications = NativeNotifications {
        sender,
        clicked,
        queued: Default::default(),
        failure: Default::default(),
        tickets: Default::default(),
    };
    (notifications, receiver)
}

#[test]
fn failed_notification_startup_releases_queued_jobs_and_reports_the_failure() {
    let (notifications, receiver) = notification_queue();
    let params =
        || serde_json::from_value(serde_json::json!({"title":"Arco","body":"test"})).unwrap();
    notifications.send(params()).unwrap();
    assert_eq!(notifications.queued.load(Ordering::Acquire), 1);
    drop(receiver);
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
    assert!(notifications.send(params()).is_err());
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
    assert!(notifications.tickets.borrow().active.is_empty());
    *notifications.failure.lock().unwrap() = Some("Toast initialization failed".into());
    assert_eq!(
        notifications.send(params()).unwrap_err(),
        "Toast initialization failed"
    );
    assert_eq!(notifications.queued.load(Ordering::Acquire), 0);
}

#[test]
fn notification_limit_retires_the_oldest_key_but_keeps_a_replacement() {
    let (notifications, receiver) = notification_queue();
    let send = |id: usize| {
        notifications.send(arco_proto::rpc::NotifyParams {
            title: "Arco".into(),
            body: String::new(),
            thread_id: Some(id.to_string()),
        })
    };
    let take = || {
        let NotificationCommand::Show(job) = receiver.try_recv().unwrap() else {
            panic!("expected a notification");
        };
        job.current
    };
    for id in 0..NOTIFICATION_LIMIT {
        send(id).unwrap();
    }
    assert!(send(0).is_err());
    let first = take();
    let second = take();
    assert!(first.load(Ordering::Acquire));
    for _ in 2..NOTIFICATION_LIMIT {
        take();
    }
    send(0).unwrap();
    let replacement = take();
    assert!(!first.load(Ordering::Acquire));
    send(NOTIFICATION_LIMIT).unwrap();
    assert!(matches!(receiver.try_recv(), Ok(NotificationCommand::Remove(id)) if &*id == "1"));
    assert!(take().load(Ordering::Acquire));
    assert!(!second.load(Ordering::Acquire));
    assert!(replacement.load(Ordering::Acquire));
    assert_eq!(
        notifications.tickets.borrow().active.len(),
        NOTIFICATION_LIMIT
    );
}

#[test]
fn a_cancelled_banner_cannot_outlive_a_blocked_delivery_queue() {
    use std::sync::Barrier;
    let mut tickets = NotificationTickets::default();
    let queued = tickets.issue("thread");
    let other = tickets.issue("other");
    let barrier = Arc::new(Barrier::new(2));
    let gate = barrier.clone();
    let worker = std::thread::spawn(move || {
        gate.wait();
        queued.load(Ordering::Acquire)
    });
    assert_eq!(tickets.cancel("thread").as_deref(), Some("thread"));
    let newer = tickets.issue("thread");
    barrier.wait();
    assert!(!worker.join().unwrap());
    assert!(newer.load(Ordering::Acquire));
    assert!(other.load(Ordering::Acquire));
    let replacement = tickets.issue("thread");
    assert!(!newer.load(Ordering::Acquire));
    assert!(replacement.load(Ordering::Acquire));
}
