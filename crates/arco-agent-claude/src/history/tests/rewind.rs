use super::*;

#[test]
fn rewound_first_prompt_is_removed_from_session_preview() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let path = project.join("01a07c95-7d45-7983-a759-ad414c92947e.jsonl");
    let mut first = user("one", None, "Removed prompt");
    first["cwd"] = json!(project);
    let rows = [
        first,
        json!({"type":"ai-title","aiTitle":"Removed prompt"}),
        cut("one"),
    ];
    let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
    fs::write(path, rows.join("\n")).unwrap();
    let catalog = list(root.path()).unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].preview, None);
    assert_eq!(catalog[0].title, "Claude session");
    assert!(catalog[0].resumable);
}

#[test]
fn rewound_turns_leave_the_transcript_and_keep_their_tokens() {
    let conversation = [
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        json!({"type":"attachment","uuid":"between","parentUuid":"one-a"}),
        user("two", Some("between"), "Second"),
        answer("two-a", "two", "Second answer"),
        json!({"type":"system","subtype":"informational","uuid":"two-note","parentUuid":"two-a","content":"Second notice"}),
        user("three", Some("two-note"), "Third"),
        answer("three-a", "three", "Third answer"),
    ];
    let mut rows = conversation.to_vec();
    rows.extend([cut("three"), cut("two")]);
    let transcript = read_rows(&rows);
    assert_eq!(texts(&transcript), ["First", "First answer"]);
    assert!(
        !transcript
            .items
            .iter()
            .any(|item| matches!(item.kind, ItemKind::Notice { .. }))
    );
    assert_eq!(transcript.usage.total.as_ref().unwrap().input, Some(30));
    assert_eq!(transcript.usage.last_turn.unwrap().input, Some(10));

    rows.extend([
        user("again", Some("between"), "Second, edited"),
        answer("again-a", "again", "Edited answer"),
    ]);
    assert_eq!(
        texts(&read_rows(&rows)),
        ["First", "First answer", "Second, edited", "Edited answer"]
    );

    rows.extend([cut("one"), user("fresh", None, "Restarted")]);
    assert_eq!(texts(&read_rows(&rows)), ["Restarted"]);

    let mut untouched = conversation.to_vec();
    untouched.push(cut("not-in-this-file"));
    assert_eq!(texts(&read_rows(&untouched)).len(), 6);
    let mut quoted = conversation.to_vec();
    quoted.push(user("quote", Some("three-a"), &cut("one").to_string()));
    assert_eq!(texts(&read_rows(&quoted)).len(), 7);
    let mut unmarked = conversation.to_vec();
    unmarked.push(json!({"type":"last-prompt","leafUuid":"one-a","cutUuid":"two"}));
    assert_eq!(texts(&read_rows(&unmarked)).len(), 6);
}

#[test]
fn a_message_built_on_a_removed_row_restores_the_branch_below_it() {
    let transcript = read_rows(&[
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        user("two", Some("one-a"), "Second"),
        answer("two-a", "two", "Second answer"),
        user("three", Some("two-a"), "Third"),
        cut("two"),
        json!({"type":"attachment","uuid":"late","parentUuid":"three"}),
        user("elsewhere", Some("two-a"), "From another window"),
    ]);
    assert_eq!(
        texts(&transcript),
        [
            "First",
            "First answer",
            "Second",
            "Second answer",
            "From another window"
        ]
    );
}

#[test]
fn a_cut_before_compaction_removes_the_compacted_part_too() {
    let transcript = read_rows(&[
        user("one", None, "First"),
        answer("one-a", "one", "First answer"),
        user("two", Some("one-a"), "Second"),
        answer("two-a", "two", "Second answer"),
        json!({"type":"system","subtype":"compact_boundary","uuid":"compact","parentUuid":null,"logicalParentUuid":"two-a"}),
        user("three", Some("compact"), "Third"),
        cut("two"),
    ]);
    assert_eq!(texts(&transcript), ["First", "First answer"]);
}
