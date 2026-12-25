use super::*;

pub(super) fn rich_steps() -> Vec<StepRow> {
    let image = Enc::new()
        .str(1, "image/png")
        .str(5, "C:/shot.png")
        .bytes(6, b"PNG");
    let user = Enc::new().str(2, "fix it").msg(9, image);
    let planner = Enc::new()
        .str(3, "thinking hard")
        .str(1, "On it.")
        .str(8, "On it.")
        .msg(
            7,
            call(
                "call_1",
                "run_command",
                r#"{"CommandLine":"cargo test","toolSummary":"run tests"}"#,
            ),
        );
    let run = terminal_result();
    let edit = edit_result();
    let (read, sub) = read_and_subagent();
    let error = Enc::new().str(2, "file not found").str(3, "stack").build();
    let failed = Enc::new().msg(1, Enc::new().str(1, "Path").str(2, "C:/missing"));
    vec![
        (0, 14, 3, step(14, 3, meta(T0), 19, user), None),
        (1, 15, 3, step(15, 3, meta(T0 + 1000), 20, planner), None),
        tool_row(2, "call_1", "run_command", "{}", run, None),
        tool_row(3, "call_2", "edit_file", "", edit, None),
        tool_row(4, "call_3", "read_file", "", read, None),
        tool_row(
            5,
            "call_4",
            "invoke_subagent",
            r#"{"Role":"Helper"}"#,
            sub,
            None,
        ),
        tool_row(6, "call_5", "read_file", "", failed, Some(error)),
        notice_row(
            7,
            17,
            24,
            Enc::new().msg(3, Enc::new().str(2, "please continue")),
        ),
        notice_row(8, 23, 30, Enc::new().str(5, "summary text")),
        notice_row(
            9,
            101,
            114,
            Enc::new().str(3, "task_notification").msg(
                2,
                Enc::new()
                    .str(1, "Task finished")
                    .msg(10, Enc::new().str(1, "output")),
            ),
        ),
        notice_row(10, 999, 77, Enc::new().uint(1, 5).str(2, "Mystery step")),
    ]
}

fn terminal_result() -> Enc {
    let terminal = Enc::new()
        .str(1, "cargo test")
        .str(2, "D:\\w")
        .uint(3, 1)
        .str(4, "1 failed");
    let render = Enc::new()
        .str(5, "Ran")
        .str(7, "terminal")
        .msg(9, Enc::new().str(1, "run tests"))
        .msg(10, Enc::new().msg(3, terminal));
    Enc::new().msg(
        2,
        Enc::new()
            .str(1, "Created At: x\nCompleted At: y\n1 failed")
            .msg(3, render),
    )
}
fn edit_result() -> Enc {
    let lines = [(3, "a"), (2, "b"), (1, "B"), (3, "c")]
        .into_iter()
        .fold(Enc::new(), |e, (op, t)| {
            e.msg(3, Enc::new().str(1, t).uint(2, op))
        });
    let file_edit = Enc::new()
        .uint(1, 3)
        .str(2, "C:/w/f.txt")
        .msg(3, Enc::new().msg(3, lines))
        .msg(4, Enc::new().uint(1, 1).uint(2, 1));
    Enc::new()
        .msg(1, Enc::new().str(1, "Path").str(2, "C:/w/f.txt"))
        .msg(
            2,
            Enc::new().msg(
                6,
                Enc::new()
                    .str(1, "type.googleapis.com/x.FileEdit")
                    .msg(2, file_edit),
            ),
        )
}
fn read_and_subagent() -> (Enc, Enc) {
    let read = Enc::new().msg(
        2,
        Enc::new()
            .str(1, "1: hello")
            .msg(
                6,
                Enc::new()
                    .str(1, "t/ReadFile")
                    .msg(2, Enc::new().str(3, "C:/w/r.txt").uint(4, 7)),
            )
            .msg(4, Enc::new().str(1, "image/png").bytes(2, b"img")),
    );
    let sub = Enc::new().msg(
        2,
        Enc::new().msg(
            6,
            Enc::new()
                .str(1, "t/InvokeSubagent")
                .msg(2, Enc::new().msg(2, Enc::new().str(1, "child-1"))),
        ),
    );
    (read, sub)
}
fn tool_row(
    index: i64,
    id: &str,
    name: &str,
    args: &str,
    body: Enc,
    error: Option<Vec<u8>>,
) -> StepRow {
    let status = if error.is_some() { 7 } else { 3 };
    let metadata = meta(T0 + index * 1000).msg(4, call(id, name, args));
    (
        index,
        132,
        status,
        step(132, status as u64, metadata, 140, body),
        error,
    )
}
fn notice_row(index: i64, kind: i64, field: u32, body: Enc) -> StepRow {
    (
        index,
        kind,
        3,
        step(kind as u64, 3, meta(T0 + index * 1000), field, body),
        None,
    )
}

#[test]
fn desktop_native_step_envelope_keeps_user_and_planner_content() {
    let tmp = TempDir::new("native-step-envelope");
    let path = tmp.0.join("conversations/adef-10.db");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let prompt = Enc::new()
        .str(2, "Name a fruit.")
        .msg(3, Enc::new().str(1, "Name a fruit."));
    let answer = Enc::new()
        .str(1, "Peach.")
        .str(3, "Choose a fruit.")
        .str(8, "Peach.");
    let completed = Enc::new().msg(1, Enc::new().uint(1, 3).ts(2, T0 + 2400));
    let planner_meta = meta(T0 + 1000).msg(26, completed);
    drop(create_conversation(
        &path,
        None,
        &[
            (1, 14, 3, step(14, 3, meta(T0), 19, prompt), None),
            (2, 15, 3, step(15, 3, planner_meta, 20, answer), None),
        ],
    ));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_millis((T0 + 50_000) as u64))
        .unwrap();
    let store = Store::open(&tmp.0);
    let list = store.list_with_native_activity().unwrap();
    assert_eq!(list[0].0.updated_at, T0 + 2400);
    assert_eq!(list[0].1, Some(T0 + 2400));
    assert!(
        super::super::modified_ms(&fs::metadata(&path).unwrap()).unwrap() > list[0].0.updated_at
    );
    let transcript = store.read("adef-10").unwrap();
    let [user, thought, answer, end] = transcript.items.as_slice() else {
        panic!("expected user input, planner thought, answer, and completion");
    };
    assert!(
        matches!(&user.kind, ItemKind::UserMessage { content, .. } if content == &[ContentBlock::Text { text: "Name a fruit.".into() }])
    );
    assert!(
        matches!(&thought.kind, ItemKind::Reasoning { text, streaming: false } if text == "Choose a fruit.")
    );
    assert!(
        matches!(&answer.kind, ItemKind::AgentMessage { text, streaming: false } if text == "Peach.")
    );
    assert!(matches!(
        &end.kind,
        ItemKind::TurnEnd {
            duration_ms: Some(2400),
            usage: None,
            ..
        }
    ));
}

#[test]
fn reads_every_step_kind() {
    let tmp = TempDir::new("read");
    let root = tmp.0.join("antigravity");
    fs::create_dir_all(root.join("conversations")).unwrap();
    drop(create_conversation(
        &root.join("conversations/eeee-5.db"),
        None,
        &rich_steps(),
    ));
    let before = snapshot(&tmp.0);
    let items = Store::open(&root).read("eeee-5").unwrap().items;
    assert_eq!(snapshot(&tmp.0), before, "reading must not touch any file");

    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "step-0",
            "step-1-thinking",
            "step-1-text",
            "call_1",
            "call_2",
            "call_3",
            "call_4",
            "call_5",
            "step-7",
            "step-8",
            "step-9",
            "step-10"
        ]
    );
    assert!(items.iter().all(|i| i.turn_id.as_deref() == Some("turn-0")));
    assert_eq!(items[0].ts, Some(T0));

    let ItemKind::UserMessage { content, .. } = &items[0].kind else {
        panic!()
    };
    assert_eq!(
        content[0],
        ContentBlock::Text {
            text: "fix it".into()
        }
    );
    assert_eq!(
        content[1],
        ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("UE5H".into()),
            uri: None
        }
    );
    assert!(matches!(&items[1].kind, ItemKind::Reasoning { text, .. } if text == "thinking hard"));
    assert!(matches!(&items[2].kind, ItemKind::AgentMessage { text, .. } if text == "On it."));

    assert_tool_results(&items);
    assert_other_steps(&items);
}

fn assert_tool_results(items: &[arco_agent_api::ItemDraft]) {
    let tool = |i: usize| match &items[i].kind {
        ItemKind::ToolCall(t) => t,
        other => panic!("{other:?}"),
    };
    let run = tool(3);
    let input = run.input.as_ref().unwrap();
    assert_eq!(input["startedAtMs"], T0 + 2000);
    assert_eq!(input["toolSummary"], "run tests");
    assert_eq!(
        items[3].ts,
        Some(T0 + 1000),
        "the call keeps the planner's position and time"
    );
    assert_eq!(
        (run.kind, run.status, run.title.as_str()),
        (ToolKind::Execute, ToolStatus::Completed, "Ran run tests")
    );
    assert_eq!(
        run.content,
        [ToolContent::Terminal {
            command: Some("cargo test".into()),
            cwd: Some("D:\\w".into()),
            output: "1 failed".into(),
            output_deferred: None,
            exit_code: Some(1)
        }]
    );

    let edit = tool(4);
    assert_eq!(edit.kind, ToolKind::Edit);
    let ToolContent::Diff {
        unified: Some(unified),
        ..
    } = &edit.content[0]
    else {
        panic!("{:?}", edit.content)
    };
    assert!(
        unified.contains("@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n"),
        "{unified}"
    );
}
fn assert_other_steps(items: &[arco_agent_api::ItemDraft]) {
    let tool = |i: usize| match &items[i].kind {
        ItemKind::ToolCall(t) => t,
        other => panic!("{other:?}"),
    };
    let read = tool(5);
    assert_eq!(read.kind, ToolKind::Read);
    assert_eq!(read.locations[0].line, Some(7));
    assert!(read.content.contains(&ToolContent::Text {
        text: "1: hello".into()
    }));
    assert!(read.content.contains(&ToolContent::Image {
        mime_type: "image/png".into(),
        data: "aW1n".into()
    }));

    let sub = tool(6);
    assert_eq!((sub.kind, sub.title.as_str()), (ToolKind::Agent, "Helper"));
    assert_eq!(sub.child_thread_ids, ["antigravity:child-1"]);

    let failed = tool(7);
    assert_eq!(failed.status, ToolStatus::Failed);
    assert!(failed.content.contains(&ToolContent::Text {
        text: "file not found\n\nstack".into()
    }));
    assert_eq!(failed.title, "read_file missing");

    assert!(
        matches!(&items[8].kind, ItemKind::Notice { level: NoticeLevel::Info, text, .. } if text == "please continue")
    );
    assert!(
        matches!(&items[9].kind, ItemKind::Notice { text, detail: Some(_), .. } if text == "Context compacted")
    );
    assert!(matches!(&items[10].kind, ItemKind::Notice { text, .. } if text == "Task finished"));
    let unknown = tool(11);
    assert_eq!(
        unknown.name.as_deref(),
        Some(&*format!("{UNKNOWN_STEP_PREFIX}999"))
    );
    assert_eq!(
        (unknown.kind, unknown.title.as_str()),
        (ToolKind::Other, "Mystery step")
    );
}
