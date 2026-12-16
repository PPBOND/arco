use super::*;
use std::time::Duration;
fn total(s: &mut State, id: &str, tokens: u64, now: Instant) -> bool {
    s.time_output("thread/tokenUsage/updated",&json!({"turnId":id,"tokenUsage":{"last":{"outputTokens":17},"total":{"outputTokens":tokens}}}),now)
}
fn start(s: &mut State, id: &str, now: Instant) {
    assert!(s.time_output("turn/started", &json!({"turn":{"id":id}}), now));
}
fn end(s: &mut State, id: &str, status: &str, now: Instant) {
    s.time_output(
        "turn/completed",
        &json!({"turn":{"id":id,"status":status}}),
        now,
    );
}
#[test]
fn fresh_thread_reports_first_turn_and_duplicate_counts_do_not_slow_it() {
    let now = Instant::now();
    let mut s = State::default();
    s.begin_output(now, true);
    start(&mut s, "a", now);
    total(&mut s, "a", 120, now + Duration::from_secs(2));
    total(&mut s, "a", 120, now + Duration::from_secs(3));
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(60.));
    end(&mut s, "a", "completed", now + Duration::from_secs(4));
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(30.));
}

#[test]
fn resumed_thread_counts_only_observed_deltas_and_discards_cancelled_windows() {
    for status in ["completed", "failed", "interrupted"] {
        let now = Instant::now();
        let mut s = State::default();
        start(&mut s, "a", now);
        total(&mut s, "a", 10000, now + Duration::from_secs(1));
        assert!(s.usage.output_speed.is_none());
        total(&mut s, "a", 10100, now + Duration::from_secs(3));
        let window = s.usage.output_speed.unwrap();
        assert_eq!(
            window.basis,
            Some(arco_proto::OutputSpeedBasis::CounterWindow)
        );
        assert_eq!(window.per_second(), Some(50.));
        end(&mut s, "a", status, now + Duration::from_secs(5));
        total(&mut s, "a", 10110, now + Duration::from_secs(6));
        assert_eq!(
            s.usage.output_speed,
            (status == "completed").then_some(window)
        );
    }
}

#[test]
fn turn_rate_pairs_total_counter_difference_with_full_turn_time() {
    let mut s = State::default();
    let now = Instant::now();
    total(&mut s, "previous", 100, now);
    s.begin_output(now, false);
    start(&mut s, "a", now + Duration::from_secs(1));
    total(&mut s, "a", 500, now + Duration::from_secs(9));
    let live = s.usage.output_speed.unwrap();
    assert_eq!(
        live.basis,
        Some(arco_proto::OutputSpeedBasis::CounterWindow)
    );
    assert_eq!((live.tokens, live.ms), (400, 9000));
    end(&mut s, "a", "completed", now + Duration::from_secs(10));
    let speed = s.usage.output_speed.unwrap();
    assert_eq!(speed.tokens, 400);
    assert_eq!(speed.per_second(), Some(40.));
    assert_eq!(speed.basis, Some(arco_proto::OutputSpeedBasis::TurnAverage));
}
#[test]
fn completed_before_usage_keeps_its_original_endpoint_and_repeats_do_not_move_start() {
    let mut s = State::default();
    let now = Instant::now();
    total(&mut s, "previous", 100, now);
    s.begin_output(now, false);
    start(&mut s, "a", now);
    start(&mut s, "a", now + Duration::from_secs(5));
    end(&mut s, "a", "completed", now + Duration::from_secs(10));
    assert!(s.usage.output_speed.is_none());
    total(&mut s, "a", 500, now + Duration::from_secs(20));
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(40.));
    end(&mut s, "a", "completed", now + Duration::from_secs(30));
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(40.));
}
#[test]
fn old_turn_receipts_cannot_pollute_a_new_baseline_or_resurrect_failed_work() {
    let mut s = State::default();
    let now = Instant::now();
    total(&mut s, "previous", 100, now);
    s.begin_output(now, false);
    start(&mut s, "a", now);
    total(&mut s, "a", 200, now + Duration::from_secs(1));
    end(&mut s, "a", "completed", now + Duration::from_secs(2));
    s.last_completed = Some("a".into());
    s.begin_output(now + Duration::from_secs(3), false);
    start(&mut s, "b", now + Duration::from_secs(3));
    assert!(!total(&mut s, "a", 220, now + Duration::from_secs(4)));
    assert_eq!(s.usage.total.as_ref().unwrap().output, Some(200));
    assert!(!s.time_output(
        "turn/started",
        &json!({"turn":{"id":"a"}}),
        now + Duration::from_secs(4)
    ));
    total(&mut s, "b", 400, now + Duration::from_secs(5));
    end(&mut s, "b", "completed", now + Duration::from_secs(6));
    assert!(s.usage.output_speed.is_none());
    s.begin_output(now + Duration::from_secs(7), false);
    start(&mut s, "c", now + Duration::from_secs(7));
    end(&mut s, "c", "failed", now + Duration::from_secs(8));
    total(&mut s, "c", 500, now + Duration::from_secs(9));
    assert!(s.usage.output_speed.is_none());
}
#[test]
fn a_start_from_more_than_one_closed_turn_ago_cannot_replace_current_work() {
    let now = Instant::now();
    let mut s = State::default();
    total(&mut s, "previous", 100, now);
    for (i, id) in [(0, "a"), (1, "b")] {
        let t = now + Duration::from_secs(i * 3);
        s.begin_output(t, false);
        start(&mut s, id, t);
        total(&mut s, id, 200 + i * 100, t + Duration::from_secs(1));
        end(&mut s, id, "completed", t + Duration::from_secs(2));
        s.last_completed = Some(id.into());
    }
    let t = now + Duration::from_secs(6);
    s.begin_output(t, false);
    start(&mut s, "c", t);
    assert!(!s.time_output(
        "turn/started",
        &json!({"turn":{"id":"a"}}),
        t + Duration::from_secs(1)
    ));
    assert_eq!(s.output_timing.as_ref().unwrap().id.as_deref(), Some("c"));
    total(&mut s, "c", 400, t + Duration::from_secs(1));
    end(&mut s, "c", "completed", t + Duration::from_secs(2));
    assert_eq!(s.usage.output_speed.unwrap().per_second(), Some(50.));
}
#[test]
fn unknown_baselines_counter_resets_and_cancellation_hide_the_rate() {
    let now = Instant::now();
    for case in 0..3 {
        let mut s = State::default();
        if case != 0 {
            total(&mut s, "previous", 100, now);
        }
        s.begin_output(now, false);
        start(&mut s, "a", now);
        total(
            &mut s,
            "a",
            if case == 1 { 50 } else { 200 },
            now + Duration::from_secs(1),
        );
        s.cancelling = case == 2;
        end(&mut s, "a", "completed", now + Duration::from_secs(2));
        total(&mut s, "a", 300, now + Duration::from_secs(3));
        assert!(s.usage.output_speed.is_none(), "case {case}");
    }
}
