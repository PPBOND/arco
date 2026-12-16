use super::*;

#[test]
fn excerpt_boundaries_are_valid_for_every_byte_and_overshoot() {
    let value = "中🙂期 é";
    for at in 0..value.len() + 5 {
        let lower = value.floor_char_boundary(at);
        let upper = value.ceil_char_boundary(at);
        assert!(value.is_char_boundary(lower) && value.is_char_boundary(upper));
        assert!(lower <= at && upper >= at.min(value.len()));
        assert!(upper - lower <= 4);
    }
}

#[test]
fn long_task_keeps_early_goal_late_correction_failure_and_recent_conclusion() {
    let mut s = snapshot();
    s.thread.cwd = Some("/fixture".into());
    let mut items = long_task_items();
    items.push(Item {
        kind: ItemKind::AgentMessage {
            text: "last diagnosis".into(),
            streaming: false,
        },
        ..user(701, "")
    });
    items.push(user(702, "Use vm2 only for supplementary tests"));
    items.push(user(703, &format!("START {} END", "跨工具".repeat(21000))));
    let (projected, more) = crate::transcript::handoff::project_handoff(&items, 192, true);
    assert!(more && projected.len() <= 196);
    s.items = projected;
    s.has_more = more;
    assert_eq!(automatic_allowance(&s, 0), 196000);
    let (history, mut omissions) = extract(&s, 1024 * 1024, &Default::default()).unwrap();
    let chosen = select_history(history, 32000, &mut omissions);
    let rendered = chosen.iter().map(render_section).collect::<String>();
    for goal in [
        "Original goal",
        "Use vm2",
        "last diagnosis",
        "START ",
        " END",
        "assertion failed",
        "src/a/lib.rs",
        "exit 101",
    ] {
        assert!(rendered.contains(goal), "missing {goal}");
    }
    assert!(!rendered.contains("masked-token"));
    assert!(omissions.iter().any(|v| v == "Failure output truncated"));
    assert!(estimate(&rendered) <= 32000);
    assert_eq!(automatic_allowance(&snapshot(), 0), 32000);
}

fn long_task_items() -> Vec<arco_proto::Item> {
    use arco_proto::{ToolCall, ToolContent, ToolKind, ToolLocation, ToolStatus};
    let mut items = vec![user(1, "Original goal: migrate without losing threads")];
    for i in 2..700 {
        items.push(Item {
            kind: ItemKind::AgentMessage {
                text: "working".repeat(10),
                streaming: false,
            },
            ..user(i, "")
        });
    }
    let output = format!(
        "{}\nassertion failed at line 30\npassword=masked-token\n",
        "x".repeat(20 * 1024)
    );
    items.push(Item {
        kind: ItemKind::ToolCall(ToolCall {
            call_id: "fail".into(),
            kind: ToolKind::Execute,
            name: None,
            title: "test".into(),
            status: ToolStatus::Failed,
            input: None,
            output: None,
            locations: vec![ToolLocation {
                path: "/fixture/src/a/lib.rs".into(),
                line: Some(30),
            }],
            child_thread_ids: vec![],
            content: vec![ToolContent::Terminal {
                command: Some("cargo test".into()),
                cwd: None,
                output,
                output_deferred: None,
                exit_code: Some(101),
            }],
        }),
        ..user(700, "")
    });
    items
}

#[test]
fn complex_allowance_exceeds_old_transport_limit_but_never_overfills() {
    let mut s = snapshot();
    s.items = (1..110)
        .map(|n| user(n, &format!("task {n} {}", "x".repeat(7500))))
        .collect();
    let (history, mut gaps) = extract(&s, 1024 * 1024, &Default::default()).unwrap();
    let chosen = select_history(history.clone(), automatic_allowance(&s, 0), &mut gaps);
    let packet = format!(
        "{}{}\n",
        arco_proto::conversation::HANDOFF_HEADER,
        chosen.iter().map(render_section).collect::<String>()
    );
    assert!(estimate(&packet) > 160000 && estimate(&packet) <= 196000);
    assert!(arco_proto::conversation::split_handoff(&packet).is_some());
    let smaller = select_history(history, 520, &mut gaps);
    assert!(estimate(&smaller.iter().map(render_section).collect::<String>()) <= 520);
    assert!(gaps.iter().any(|v| v == "Token allowance"));
}

#[test]
fn matched_native_turn_does_not_take_the_newest_position() {
    let db = journal();
    let old = operation(&db, "old", "confirmed");
    let new = operation(&db, "new", "confirmed");
    db.execute_batch(
        "INSERT INTO awaiting VALUES(1,'b',1),(2,'b',2);
            INSERT INTO turn_binding VALUES(1,'first'),(2,'second');
            INSERT INTO turn_alias VALUES('b','native-first','first')",
    )
    .unwrap();
    let mut s = snapshot();
    s.thread.agent_id = "B".into();
    s.thread.id = "b".into();
    s.items.push(Item {
        turn_id: Some("native-first".into()),
        kind: ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage: Some(TokenUsage {
                input: Some(3),
                output: Some(4),
                ..Default::default()
            }),
            duration_ms: None,
        },
        ..user(5, "")
    });
    observe(&db, &s).unwrap();
    let billed = |seq| {
        db.query_row(
            "SELECT estimate+reserved FROM operation WHERE seq=?",
            [seq],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!((billed(old), billed(new)), (7, 120));
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let view = read_usage(&db, route(&db, "b", "B").unwrap(), "b", false).unwrap();
    assert_eq!(view.exposure, 127);
}
