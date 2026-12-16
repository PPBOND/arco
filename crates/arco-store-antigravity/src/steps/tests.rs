use super::*;

#[test]
fn desktop_footer_uses_native_done_transition_and_leaves_active_tail_open() {
    let mut builder = Builder::default();
    builder.start_turn(1, Some(10_000));
    builder.planner(
        2,
        Some(11_000),
        3,
        Msg(b"\x0a\x06answer"),
        Msg(b"\xd2\x01\x08\x0a\x06\x08\x03\x12\x02\x08\x0d"),
    );
    builder.start_turn(3, None);
    builder.planner(4, None, 2, Msg(b"\x0a\x07partial"), Msg(&[]));
    let items = builder.finish();
    let [_, end, partial] = items.as_slice() else {
        panic!("expected one completed answer and an active tail");
    };
    assert_eq!(end.ts, Some(13_000));
    assert_eq!(end.turn_id.as_deref(), Some("turn-1"));
    assert_eq!(partial.turn_id.as_deref(), Some("turn-3"));
    assert!(matches!(
        end.kind,
        ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            duration_ms: Some(3_000),
            usage: None,
        }
    ));
}

#[test]
fn unified_diff_groups_hunks_with_context() {
    let mut lines: Vec<(u64, &str)> = (0..20).map(|_| (3, "same\r")).collect();
    lines[2] = (2, "old");
    lines.insert(3, (1, "new"));
    lines[18] = (1, "added");
    let diff = unified_diff("f.txt", &lines).unwrap();
    let hunks: Vec<&str> = diff.lines().filter(|l| l.starts_with("@@")).collect();
    assert_eq!(hunks, ["@@ -1,6 +1,6 @@", "@@ -15,5 +15,6 @@"]);
    assert!(diff.contains("\n-old\n+new\n"));
    assert!(!diff.contains('\r'));
}

#[test]
fn result_header_is_stripped() {
    assert_eq!(
        result_text("Created At: x\nCompleted At: y\nbody\nmore"),
        "body\nmore"
    );
    assert_eq!(result_text("plain"), "plain");
}
