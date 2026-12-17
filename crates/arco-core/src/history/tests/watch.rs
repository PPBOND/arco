use super::*;

#[test]
fn missing_binaries_are_never_asked_but_their_files_are_read() {
    let start = Instant::now();
    let state = WatchState::default();
    let missing = WatchInput {
        installed: false,
        explicit: true,
        requested: true,
        visible: true,
        runtime_running: true,
        ..input()
    };
    assert_eq!(state.step(&missing, start), Step::Idle);
    let on_disk = WatchInput {
        disk_store: true,
        ..missing
    };
    assert_eq!(state.step(&on_disk, start), Step::Scan { protocol: false });
}

#[test]
fn protocol_polls_wait_for_someone_looking() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let mut state = WatchState::default();
    check_first_poll(&state, start);
    state.last_protocol = Some(start);
    state.last_scan = Some(start);
    check_hidden_poll(&state, &at);
    let visible = WatchInput {
        visible: true,
        ..input()
    };
    assert!(!state.protocol_due(&visible, at(599)));
    assert!(state.protocol_due(&visible, at(600)), "slow revisit");
    let disk = WatchInput {
        disk_store: true,
        ..visible
    };
    assert!(
        !state.protocol_due(&disk, at(24 * 3600)),
        "disk stores list from disk"
    );
    let running = WatchInput {
        runtime_running: true,
        ..disk
    };
    assert!(!state.protocol_due(&running, at(59)));
    assert!(
        state.protocol_due(&running, at(60)),
        "a running agent is cheap to ask"
    );

    check_session_change(&mut state, &visible, start);

    let open = WatchInput {
        has_open: true,
        ..visible
    };
    assert!(
        state.protocol_due(&open, at(60)),
        "an open thread stays fresh"
    );
    let returned = WatchInput {
        returned_at: Some(at(30)),
        ..visible
    };
    assert!(!state.protocol_due(&returned, at(119)));
    assert!(state.protocol_due(&returned, at(120)), "someone came back");
    let earlier = WatchInput {
        returned_at: Some(start - Duration::from_secs(1)),
        ..visible
    };
    assert!(!state.protocol_due(&earlier, at(120)));

    check_retry_backoff(&mut state, &visible, &at);
}

fn check_retry_backoff(state: &mut WatchState, visible: &WatchInput, at: &impl Fn(u64) -> Instant) {
    let explicit = WatchInput {
        explicit: true,
        ..input()
    };
    state.retry_at = Some(at(3600));
    assert!(state.protocol_due(&explicit, at(1)), "the user asked");
    assert!(!state.protocol_due(visible, at(3599)), "backing off");
    assert!(state.protocol_due(visible, at(3600)));
}

fn check_first_poll(state: &WatchState, start: Instant) {
    for disk_store in [false, true] {
        for runtime_running in [false, true] {
            let hidden = WatchInput {
                disk_store,
                runtime_running,
                requested: true,
                ..input()
            };
            assert!(
                !state.protocol_due(&hidden, start),
                "starting up hidden asks nobody"
            );
            let looking = WatchInput {
                visible: true,
                ..hidden
            };
            assert_eq!(
                state.protocol_due(&looking, start),
                !disk_store || runtime_running,
                "first look, unless the disk can answer"
            );
        }
    }
}

fn check_hidden_poll(state: &WatchState, at: &impl Fn(u64) -> Instant) {
    for disk_store in [false, true] {
        for runtime_running in [false, true] {
            let hidden = WatchInput {
                disk_store,
                runtime_running,
                has_open: true,
                returned_at: Some(at(1)),
                ..input()
            };
            assert!(!hidden.visible);
            assert!(!state.protocol_due(&hidden, at(24 * 3600)));
        }
    }
}

fn check_session_change(state: &mut WatchState, visible: &WatchInput, start: Instant) {
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    state.session_change = Some(at(10));
    assert!(!state.protocol_due(visible, at(59)));
    assert!(
        state.protocol_due(visible, at(60)),
        "its session folder changed"
    );
    state.session_change = Some(start - Duration::from_secs(1));
    assert!(
        !state.protocol_due(visible, at(60)),
        "a change it already saw"
    );
    state.session_change = None;
}

#[test]
fn scans_follow_changes_and_fall_back_slowly() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let mut state = WatchState {
        last_protocol: Some(start),
        last_scan: Some(start),
        ..WatchState::default()
    };
    let protocol_only = input();
    assert_eq!(state.step(&protocol_only, at(3600)), Step::Idle);
    let changed = WatchInput {
        requested: true,
        visible: true,
        ..input()
    };
    assert_eq!(state.step(&changed, at(1)), Step::Idle);
    let watched = WatchInput {
        disk_store: true,
        ..input()
    };
    assert_eq!(state.step(&watched, at(59)), Step::Idle);
    assert_eq!(state.step(&watched, at(60)), Step::Scan { protocol: false });

    // Nobody looks: changes wait for the fallback scan instead of re-reading on every write.
    let written = WatchInput {
        requested: true,
        ..watched
    };
    assert_eq!(state.step(&written, at(5)), Step::Idle);
    assert_eq!(state.step(&written, at(60)), Step::Scan { protocol: false });
    let seen = WatchInput {
        visible: true,
        ..written
    };
    assert_eq!(state.step(&seen, at(5)), Step::Scan { protocol: false });
    let refreshed = WatchInput {
        explicit: true,
        ..written
    };
    assert_eq!(state.step(&refreshed, at(5)), Step::Scan { protocol: true });
    check_initial_scan(&state, &protocol_only, &watched, &at);
    check_queued_work(&mut state, &protocol_only, &seen, &at);

    check_partial_inventory(&mut state, watched, &at);
}

#[test]
fn change_scans_wait_a_multiple_of_the_last_scan_cost() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut state = WatchState {
        last_scan: Some(start),
        last_cost: Duration::from_millis(1500),
        ..WatchState::default()
    };
    let changed = WatchInput {
        disk_store: true,
        requested: true,
        visible: true,
        ..input()
    };
    assert_eq!(state.step(&changed, at(7_499)), Step::Idle);
    assert_eq!(
        state.step(&changed, at(7_500)),
        Step::Scan { protocol: false }
    );
    // A refresh the user asked for is never held back.
    let refreshed = WatchInput {
        explicit: true,
        ..changed
    };
    assert_eq!(state.step(&refreshed, at(1)), Step::Scan { protocol: true });
    state.last_cost = Duration::from_millis(10);
    assert_eq!(state.step(&changed, at(1_999)), Step::Idle);
    assert_eq!(
        state.step(&changed, at(2_000)),
        Step::Scan { protocol: false }
    );
    state.last_cost = Duration::from_secs(60);
    assert_eq!(state.step(&changed, at(29_999)), Step::Idle);
    assert_eq!(
        state.step(&changed, at(30_000)),
        Step::Scan { protocol: false }
    );
}

fn check_initial_scan(
    state: &WatchState,
    protocol_only: &WatchInput,
    watched: &WatchInput,
    at: &impl Fn(u64) -> Instant,
) {
    let first = WatchState::default();
    assert_eq!(
        first.step(
            &WatchInput {
                requested: true,
                ..*protocol_only
            },
            at(0)
        ),
        Step::Scan { protocol: false },
        "the first scan reads what it can without asking"
    );
    let unwatched = WatchInput {
        fully_watched: false,
        ..*watched
    };
    assert_eq!(state.step(&unwatched, at(5)), Step::Idle);
    assert_eq!(
        state.step(
            &WatchInput {
                visible: true,
                ..unwatched
            },
            at(5)
        ),
        Step::Scan { protocol: false }
    );
}

fn check_queued_work(
    state: &mut WatchState,
    protocol_only: &WatchInput,
    seen: &WatchInput,
    at: &impl Fn(u64) -> Instant,
) {
    state
        .queue
        .push((summary("kiro", record("queued")), "mark".into()));
    assert_eq!(
        state.step(protocol_only, at(1)),
        Step::Drain { protocol: false }
    );
    state.queue_protocol = true;
    let looking = WatchInput {
        visible: true,
        ..input()
    };
    assert_eq!(state.step(&looking, at(1)), Step::Drain { protocol: true });
    assert_eq!(
        state.step(protocol_only, at(1)),
        Step::Idle,
        "protocol-only work pauses while hidden"
    );
    state.queue_explicit = true;
    assert_eq!(
        state.step(protocol_only, at(1)),
        Step::Drain { protocol: true }
    );
    state.queue_explicit = false;
    state.queue_protocol = false;
    assert_eq!(state.step(seen, at(1)), Step::Drain { protocol: false });
}

fn check_partial_inventory(
    state: &mut WatchState,
    watched: WatchInput,
    at: &impl Fn(u64) -> Instant,
) {
    // Files changed that only the agent itself can list.
    let disk_changed = WatchInput {
        requested: true,
        visible: true,
        ..watched
    };
    state.queue.clear();
    // A change waits at least two seconds after the last scan began.
    assert_eq!(state.step(&disk_changed, at(1)), Step::Idle);
    assert_eq!(
        state.step(&disk_changed, at(2)),
        Step::Scan { protocol: false },
        "read from disk until the files turn out not to list everything"
    );
    state.offline = Some(false);
    assert_eq!(
        state.step(&disk_changed, at(1)),
        Step::Scan { protocol: true }
    );
    assert_eq!(
        state.step(
            &WatchInput {
                visible: false,
                ..disk_changed
            },
            at(1)
        ),
        Step::Idle,
        "nobody looks"
    );
    state.offline = Some(true);
    assert_eq!(state.step(&disk_changed, at(1)), Step::Idle);
    assert_eq!(
        state.step(&disk_changed, at(2)),
        Step::Scan { protocol: false }
    );
}

#[test]
fn failures_back_off_and_log_once() {
    let now = Instant::now();
    let mut state = WatchState::default();
    assert!(state.failed_with(true, "ACP binary not found", now));
    assert_eq!(state.retry_at, Some(now + RETRY_FIRST));
    assert!(!state.failed_with(true, "ACP binary not found", now));
    assert_eq!(state.retry_at, Some(now + RETRY_FIRST * 2));
    for _ in 0..10 {
        state.failed_with(true, "ACP binary not found", now);
    }
    assert_eq!(state.retry_at, Some(now + RETRY_MAX));
    assert!(
        state.failed_with(true, "signed out", now),
        "a different error is new"
    );
    state.succeeded(true);
    assert_eq!(state.retry_at, None);
    assert!(
        state.failed_with(true, "signed out", now),
        "logged again after recovering"
    );
    assert_eq!(state.retry_at, Some(now + RETRY_FIRST));
    assert!(state.failed_with(false, "inventory", now));
    assert_eq!(
        state.retry_at,
        Some(now + RETRY_FIRST),
        "disk errors do not delay asking"
    );
}
