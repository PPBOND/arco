use super::*;

#[test]
fn a_new_worktree_is_created_before_the_first_send_and_its_folder_starts_the_conversation() {
    for (dark, fail) in [(false, false), (true, false), (false, true)] {
        let (app, mut commands) = fixture(dark, "zh");
        let theme = if dark { "dark" } else { "light" };
        let mut d = driver(app, 1152., 720.);
        rpcs(&mut commands);
        open_repository_menu(&mut d, theme);
        choose_base(&mut d, &mut commands, theme);
        let id = begin_creation(&mut d, &mut commands, theme);
        if fail {
            d.app.0.reject_reply(
                id,
                "git".into(),
                "fatal: invalid reference: release/0.6".into(),
            );
            settle(&mut d);
            assert_eq!(d.app.0.drafts[""], "Fix the picker");
            assert_eq!(
                d.app.0.product.worktrees.draft.error.as_deref(),
                Some("fatal: invalid reference: release/0.6")
            );
            assert!(d.app.0.composer_enabled());
            assert!(rpcs(&mut commands).is_empty());
            save(&mut d, &format!("new-worktree-failed-{theme}"));
            continue;
        }
        if dark {
            d.app
                .0
                .product
                .composer
                .attachments
                .entry(String::new())
                .or_default()
                .push(arco_proto::ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some("late".into()),
                    uri: None,
                });
        }
        let (path, start) = created(&mut d, &mut commands, id);
        if dark {
            assert_eq!(d.app.0.product.composer.attachments[""].len(), 1);
            d.app.0.product.composer.attachments.remove("");
        }
        retry_start(&mut d, &mut commands, &path, start);
    }
}

/// Sends the first message of the page in the view, and gives the request for its worktree.
fn ask_for_worktree(
    app: &mut Conversation,
    commands: &mut UnboundedReceiver<Command>,
    base: &str,
) -> u64 {
    app.product.agent = "codex".into();
    app.product.new_options.begin("codex", CWD, None, false);
    let prefs = app.product.prefs.clone();
    app.product
        .new_options
        .accept(&prefs, "codex", CWD, &mut app.product.options, false);
    app.product.worktrees.draft.new = true;
    app.product.worktrees.draft.base = Some(base.into());
    app.drafts.insert(String::new(), "Fix the picker".into());
    rpcs(commands);
    app.send_draft();
    let asked = rpcs(commands);
    let mut asked = asked
        .iter()
        .filter(|(_, method, _)| *method == "workspace.createWorktree");
    let (id, _, params) = asked.next().expect("the send creates the worktree first");
    assert_eq!(params["base"], json!(base));
    assert!(asked.next().is_none());
    *id
}

#[test]
fn a_worktree_of_a_closed_pane_leaves_the_first_send_of_another_alone() {
    use crate::backend::Update;
    for made in [true, false] {
        let (mut app, mut commands) = fixture(false, "en");
        let closed = ask_for_worktree(&mut app, &mut commands, "main");
        app.open_beside("codex:fixture".into());
        app.close_pane(crate::split::pane_of(closed));
        app.start_beside();
        app.select_new_cwd(CWD.into());
        assert!(app.selected.is_empty() && app.split.many());
        let shown = ask_for_worktree(&mut app, &mut commands, "release/0.6");
        assert_ne!(
            crate::split::pane_of(closed),
            crate::split::pane_of(shown),
            "the two were asked for in different panes"
        );
        app.deliver(if made {
            Update::Reply(closed, json!({"path":"C:/worktrees/closed","head":"abc"}))
        } else {
            Update::Rejected(closed, "git".into(), "index.lock exists".into())
        });
        let asked = rpcs(&mut commands);
        assert!(
            !asked
                .iter()
                .any(|(_, method, _)| *method == "threads.start")
        );
        assert_eq!(
            asked
                .iter()
                .any(|(_, method, _)| *method == "workspace.worktrees"),
            made,
            "a worktree that exists now is listed: {asked:?}"
        );
        let draft = &app.product.worktrees.draft;
        assert_eq!(draft.creating, Some(shown));
        assert!(draft.first_send.is_some() && draft.error.is_none());
        app.deliver(Update::Reply(
            shown,
            json!({"path":"C:/worktrees/shown","head":"def"}),
        ));
        let starts: Vec<_> = rpcs(&mut commands)
            .into_iter()
            .filter(|(_, method, _)| *method == "threads.start")
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].2["cwd"], json!("C:/worktrees/shown"));
        assert!(app.product.worktrees.draft.creating.is_none());
    }
}

fn open_repository_menu(d: &mut Driver<Page>, theme: &str) {
    let project = d
        .node(Role::Button, t("composer.project"))
        .bounds()
        .unwrap();
    let run_in = d.node(Role::Button, t("worktree.runIn")).bounds().unwrap();
    assert!((run_in.height() - 28.).abs() < 0.5);
    assert!(run_in.x0 > project.x1 && (run_in.y0 - project.y0).abs() < 1.);
    d.click(Role::Button, t("worktree.runIn"));
    settle(d);
    assert!(has(d, Role::Button, t("worktree.local")));
    save(d, &format!("new-worktree-menu-{theme}"));
    d.click(Role::Button, t("worktree.new"));
    settle(d);
    assert!(d.app.0.product.worktrees.draft.new);
    assert!(
        has(d, Role::Button, t("worktree.local")),
        "choosing a new worktree keeps the menu open on its base branches"
    );
    assert!(
        has(d, Role::Button, t("worktree.switch")),
        "the switcher stays, as the original"
    );
}
fn choose_base(d: &mut Driver<Page>, commands: &mut UnboundedReceiver<Command>, theme: &str) {
    let asked = rpcs(commands);
    let branch_asks: Vec<_> = asked
        .iter()
        .filter(|(_, method, _)| *method == "workspace.gitBranches")
        .collect();
    assert_eq!(branch_asks.len(), 1, "{asked:?}");
    let (id, _, params) = branch_asks[0];
    assert_eq!(params, &json!({"cwd":CWD}));
    d.app.0.receive_reply(
        *id,
        json!({"isRepo":true,"current":"main","branches":["main","feature/picker","release/0.6"]}),
    );
    settle(d);
    assert!(has(d, Role::ListBoxOption, "main"));
    save(d, &format!("new-worktree-base-{theme}"));
    d.click(Role::ListBoxOption, "release/0.6");
    settle(d);
    assert!(
        !has(d, Role::ListBoxOption, "main"),
        "a base closes the menu"
    );
    assert_eq!(
        d.app.0.product.worktrees.draft.base.as_deref(),
        Some("release/0.6")
    );
    d.click(Role::MultilineTextInput, t("native.messageLabel"));
    d.type_text("Fix the picker");
    settle(d);
    save(d, &format!("new-worktree-mode-{theme}"));
}
fn begin_creation(
    d: &mut Driver<Page>,
    commands: &mut UnboundedReceiver<Command>,
    theme: &str,
) -> u64 {
    rpcs(commands);
    d.click(Role::Button, t("composer.send"));
    settle(d);
    let asked = rpcs(commands);
    assert!(
        !asked
            .iter()
            .any(|(_, method, _)| *method == "threads.start"),
        "the conversation waits for its worktree"
    );
    let (id, _, params) = asked
        .iter()
        .find(|(_, method, _)| *method == "workspace.createWorktree")
        .expect("the send creates the worktree first")
        .clone();
    assert_eq!(params, json!({"cwd":CWD,"base":"release/0.6"}));
    assert!(has(d, Role::Button, t("worktree.creating")));
    assert!(!d.app.0.composer_enabled());
    assert!(
        d.node(Role::MultilineTextInput, t("native.messageLabel"))
            .is_disabled(),
        "the message waits as it was sent while its worktree is made"
    );
    d.type_text(" later");
    settle(d);
    assert_eq!(d.app.0.drafts[""], "Fix the picker");
    save(d, &format!("new-worktree-creating-{theme}"));
    // A second Enter while it is created sends nothing.
    d.app.0.send_draft();
    assert!(rpcs(commands).is_empty());
    id
}
fn created(
    d: &mut Driver<Page>,
    commands: &mut UnboundedReceiver<Command>,
    id: u64,
) -> (String, u64) {
    let path = format!("{HOME}/.arco/worktrees/3f2a/arco");
    d.app
        .0
        .receive_reply(id, json!({"path":path,"head":"3f2a9c1d0b7e"}));
    let asked = rpcs(commands);
    assert!(
        asked
            .iter()
            .any(|(_, method, params)| *method == "workspace.worktrees"
                && params["cwd"] == json!(CWD)),
        "the project's worktrees are asked again: {asked:?}"
    );
    let (start, _, params) = asked
        .iter()
        .find(|(_, method, _)| *method == "threads.start")
        .expect("the conversation starts once the worktree exists")
        .clone();
    assert_eq!(params["cwd"], json!(path));
    assert_eq!(params["content"].as_array().unwrap().len(), 1);
    assert_eq!(
        params["content"][0],
        json!({"type":"text","text":"Fix the picker"})
    );
    assert_eq!(
        d.app.0.product.cwd, CWD,
        "the project stays the next default"
    );
    assert!(d.app.0.product.worktrees.draft.creating.is_none());
    (path, start)
}
fn retry_start(
    d: &mut Driver<Page>,
    commands: &mut UnboundedReceiver<Command>,
    path: &str,
    start: u64,
) {
    // The start fails; sending again reuses the worktree instead of making another.
    d.app
        .0
        .reject_reply(start, "agent_failed".into(), "agent exited".into());
    settle(d);
    assert!(d.app.0.product.worktrees.draft.new);
    d.app.0.send_draft();
    let asked = rpcs(commands);
    assert!(
        !asked
            .iter()
            .any(|(_, method, _)| *method == "workspace.createWorktree"),
        "{asked:?}"
    );
    let (start, _, params) = asked
        .iter()
        .find(|(_, method, _)| *method == "threads.start")
        .expect("the retry starts at once")
        .clone();
    assert_eq!(params["cwd"], json!(path));
    d.app.0.receive_reply(
            start,
            json!({"thread":{"id":"codex:started","nativeId":"started","agentId":"codex","title":"Fix the picker","cwd":path,"source":"cli","status":"idle","updatedAt":0,"live":true,"resumable":true,"childCount":0,"archived":false}}),
        );
    settle(d);
    assert!(
        !d.app.0.product.worktrees.draft.new,
        "a started conversation ends new worktree mode"
    );
    assert_eq!(d.app.0.product.worktrees.draft.base, None);
}
