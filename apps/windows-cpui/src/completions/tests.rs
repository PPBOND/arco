use super::*;
#[test]
#[ignore = "repeated keyboard and layout checks for an unchanged long draft"]
fn perf_mention_context() {
    use std::hint::black_box;
    let prefix = "正文 `src/lib.rs` and more text ".repeat(1024);
    for cached in [false, true, true, false] {
        let mut state = MentionContext::default();
        assert!(state.outside_code(&prefix));
        let start = Instant::now();
        let mut outside = 0;
        for _ in 0..256 {
            let input = black_box(prefix.as_str());
            let allowed = if cached {
                state.outside_code(input)
            } else {
                input.matches('`').count().is_multiple_of(2)
            };
            outside += usize::from(black_box(allowed));
        }
        let ns = start.elapsed().as_nanos();
        assert_eq!(outside, 256);
        println!(
            "MENTION cached={cached} bytes={} checks=256 ns={ns}",
            prefix.len()
        );
    }
}

#[test]
fn mention_context_rechecks_same_length_edits_and_bounds_retained_text() {
    let mut context = MentionContext::default();
    let mut draft = "a".repeat(8192);
    assert!(context.outside_code(&draft));
    assert!(context.outside_code(&draft));
    draft.replace_range(0..1, "`");
    assert!(!context.outside_code(&draft));
    draft.replace_range(1..2, "`");
    assert!(context.outside_code(&draft));
    assert!(!context.outside_code(&format!("`{}", "字".repeat(65536))));
    assert_eq!(context.prefix, draft);
    assert!(matches(r"SRC\文档\Name.RS", "src/文/n.rs"));
    assert!(matches(r"src\Path\A.RS", "p/a.rs"));
}

#[test]
fn triggers_use_utf8_byte_carets_and_match_the_original_command_boundaries() {
    let input = "中文 @src/文件.rs rest";
    let caret = input.find(" rest").unwrap();
    let found = trigger(input, caret).unwrap();
    assert!(!found.command);
    assert_eq!(&input[found.start..found.end], "@src/文件.rs");
    assert!(trigger("mail@host", 9).is_none());
    assert!(trigger("x /help", 7).is_none());
    assert!(trigger("/help args", 10).is_none());
    assert!(trigger("@@", 2).is_none());
    let command = trigger("/rev", 4).unwrap();
    assert!(command.command);
    assert_eq!(command.query, "rev");
    assert!(trigger("中文", 1).is_none());
}
#[test]
fn a_mention_replaces_only_its_own_utf8_span() {
    let mut text = "  目标 @同名\r\n正文  ".to_owned();
    let caret = text.find('\r').unwrap();
    let t = trigger(&text, caret).unwrap();
    text.replace_range(t.start..t.end, "");
    assert_eq!(text, "  目标 \r\n正文  ");
    for input in ["address@example", "@@same", r"\@same"] {
        assert!(trigger(input, input.len()).is_none());
    }
}

#[test]
fn agents_of_one_name_are_called_by_their_ids() {
    let agent = |id: &str, name: &str| {
        serde_json::from_value(json!({"id":id,"name":name,"kind":"codex","installed":true,
            "auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,
            "midTurnInput":true,"resume":true,"listSessions":true}}))
        .unwrap()
    };
    let mut app = Conversation::default();
    app.product.agents = vec![
        agent("codex", "Codex"),
        agent("codex-0123456789abcdef", "codex"),
        agent("claude", "Claude Code"),
    ];
    let inserts = |query: &str| -> Vec<_> {
        let choices = app.agent_choices("codex", query);
        choices.into_iter().map(|choice| choice.insert).collect()
    };
    assert_eq!(
        inserts(""),
        ["@codex-0123456789abcdef ", "@Claude Code ", "@codex "]
    );
    // Enter takes the first, so that is one whose name begins like this.
    let named = ["@codex-0123456789abcdef ", "@codex ", "@Claude Code "];
    assert_eq!(inserts("cod"), named);
    // A name ends at the first space while it is typed.
    assert_eq!(inserts("claudec"), ["@Claude Code "]);
    assert!(inserts("agy").is_empty());
}

#[test]
fn a_call_is_read_with_its_model_and_its_effort() {
    let names = [
        ("codex", "Codex"),
        ("work", "Codex · Work"),
        ("claude", "Claude Code"),
    ];
    // The bar is the caret. Also returns what stands behind the call.
    let read = |text: &str| {
        let caret = text.find('|').unwrap();
        let text = text.replace('|', "");
        let trigger = call(&text, caret, names.into_iter())?;
        assert!(text[trigger.start..].starts_with('@'));
        let rest = text[trigger.end..].to_owned();
        Some((trigger.call.unwrap(), trigger.query, rest))
    };
    let complete = |text: &str, agent: &str, model: Option<&str>, effort: Option<&str>| {
        let (call, query, rest) = read(text).unwrap();
        let said = (call.model.as_deref(), call.effort.as_deref());
        assert_eq!((&*call.agent, said), (agent, (model, effort)), "{text}");
        assert_eq!((call.typing, &*query, &*rest), (None, "", ""), "{text}");
    };
    complete("@Codex |", "codex", None, None);
    complete("改接口，再让@codex |", "codex", None, None);
    complete("@Codex · Work |", "work", None, None);
    complete("@Codex (GPT-6) |", "codex", Some("GPT-6"), None);
    complete(
        "@Codex (GPT-6, High) |",
        "codex",
        Some("GPT-6"),
        Some("High"),
    );

    let typing = |text: &str, model: Option<&str>, part: Part, typed: &str, behind: &str| {
        let (call, query, rest) = read(text).unwrap();
        assert_eq!(
            (call.model.as_deref(), call.effort),
            (model, None),
            "{text}"
        );
        assert_eq!(
            (call.typing, &*query, &*rest),
            (Some(part), typed, behind),
            "{text}"
        );
    };
    typing("@Claude Code (Op|", None, Part::Model, "op", "");
    typing("@Codex (GPT-6, h|", Some("GPT-6"), Part::Effort, "h", "");
    // What is chosen now replaces all of the brackets that the caret stands in.
    typing(
        "@Codex (GP|T-6, High) 补测试",
        None,
        Part::Model,
        "gp",
        "补测试",
    );
    typing("@Codex (GP| 补测试", None, Part::Model, "gp", " 补测试");
    typing(
        "@Codex (GP| @Codex (GPT-6) ",
        None,
        Part::Model,
        "gp",
        " @Codex (GPT-6) ",
    );
    for text in [
        "@Codex|",
        "@Codex 补测试 |",
        "@Codex (GPT-6)|",
        "@Codex (GPT-6) 补测试|",
        "@Codex (GPT-6, High, Fast) |",
        "@Codex · Wo|",
        "mail@Codex |",
        "@Codexes |",
        "@Pi |",
        "Codex |",
    ] {
        assert!(read(text).is_none(), "{text}");
    }
}

#[test]
fn every_call_in_a_text_is_found_with_its_brackets() {
    let names = ["Codex", "Codex · Work", "Claude Code", "Pi"];
    let found = |text: &str| {
        let calls = calls_in(text, names.into_iter());
        let calls = calls.into_iter();
        let calls = calls.map(|(range, name)| (text[range].to_owned(), names[name]));
        calls.collect::<Vec<_>>()
    };
    let call = |said: &str, name| (said.to_owned(), name);
    assert_eq!(
        found("@claude code 改接口，让@Codex · Work (GPT-6, High) 评审，@pi。"),
        [
            call("@claude code", "Claude Code"),
            call("@Codex · Work (GPT-6, High)", "Codex · Work"),
            call("@pi", "Pi"),
        ]
    );
    assert_eq!(found("@Codex (看 (这个)) "), [call("@Codex", "Codex")]);
    assert_eq!(
        found("@Codex ( @Pi (M)"),
        [call("@Codex", "Codex"), call("@Pi (M)", "Pi")]
    );
    assert_eq!(found("@Codex (a, b, c)"), [call("@Codex", "Codex")]);
    assert_eq!(found("@Codex补测试"), [call("@Codex", "Codex")]);
    for text in [
        "`@Codex` 是写法",
        "```\n@Codex\n```",
        "mail@Codex",
        "@Codexes",
        "@pi/notes.md",
        "@pi.toml",
        "@Codex-mini",
        "@",
    ] {
        assert_eq!(found(text), [], "{text}");
    }
}

#[test]
fn a_name_can_follow_text_that_is_written_without_spaces() {
    for text in ["让@co", "接口，@co", "これを@co", "이걸@co"] {
        assert_eq!(trigger(text, text.len()).unwrap().query, "co", "{text}");
    }
    assert!(trigger("me@co", 5).is_none());
}

#[test]
fn a_conversation_that_knows_no_options_yet_follows_the_settings() {
    let mut app = Conversation::default();
    for (setting, calls) in [
        (None, Calls::Allowed),
        (Some(true), Calls::Allowed),
        (Some(false), Calls::Never),
    ] {
        app.product.child_sessions = setting;
        assert!(app.calls() == calls, "{setting:?}");
    }
}

#[test]
fn old_file_queries_and_new_conversation_targets_reject_late_receipts() {
    let mut app = Conversation::default();
    app.generation = 7;
    app.product.agent = "a".into();
    app.product.cwd = "C:/work".into();
    app.product.completions.owner = Some(app.completion_owner());
    app.product.completions.epoch = 2;
    app.product.completions.request = 4;
    app.completion_reply(2, 3, true, Ok(json!({"paths":["old.rs"]})));
    assert!(app.product.completions.files.is_empty());
    app.completion_reply(2, 0, false, Err("skills".into()));
    app.completion_reply(2, 4, true, Err("files".into()));
    assert_eq!(app.product.completions.file_error, "files");
    app.completion_reply(2, 4, true, Ok(json!({"paths":["current.rs"]})));
    assert_eq!(app.product.completions.files, ["current.rs"]);
    assert!(app.product.completions.file_error.is_empty());
    assert_eq!(app.product.completions.error, "skills");
    app.completion_reply(2, 0, false, Ok(json!({"targets":[]})));
    assert!(app.product.completions.error.is_empty());
    app.product.cwd = "C:/other".into();
    app.completion_reply(2, 4, true, Ok(json!({"paths":["wrong.rs"]})));
    assert_eq!(app.product.completions.files, ["current.rs"]);
    assert!(matches("src/文件.rs", "s文件"));
    assert!(!matches("src/old.rs", "new"));
}

#[test]
fn reopened_usage_ignores_an_earlier_history_page_for_the_same_thread() {
    use crate::application::{Pending, SuggestionsRequest};
    let mut app = Conversation::default();
    app.selected = "codex:thread".into();
    let page = SuggestionsRequest::ConversationPage(app.selected.clone(), app.generation);
    app.rpc("conversations.page", json!({}), Pending::Suggestions(page));
    let old = app.product.next;
    app.show_route_resolution();
    app.receive_reply(app.product.next, json!({"status":"ready"}));
    app.receive_reply(app.product.next, json!({"exposure":1}));
    app.receive_reply(old, json!({"segment":4}));
    let (_, usage) = app.product.continuity.usage.as_ref().unwrap();
    assert!(usage.get("page").is_none());
}

#[cfg(windows)]
#[test]
fn ledger_reset_keeps_usage_open_for_a_refusal() {
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.usage_button(ui, false);
        }
    }
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["language"] = json!("zh");
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 620.);
    d.click(Role::Button, "用量");
    let health = d.app.0.product.next;
    d.app.0.receive_reply(
        health,
        json!({"status":"recovery","affected":1,"challenge":"fixture"}),
    );
    for _ in 0..3 {
        d.frame();
    }
    d.click(Role::Button, "归档并重置用量记录");
    let app = &mut d.app.0;
    let reset = app.product.next;
    assert!(reset > health && app.product.continuity.usage.is_none());
    app.reject_reply(reset, "busy".into(), "still in use".into());
    assert_eq!(app.product.usage_view.error, "still in use");
}
