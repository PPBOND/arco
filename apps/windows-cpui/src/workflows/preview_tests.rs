use super::*;
use crate::{
    backend::{Backend, Command, Update},
    render_tests::{conversation_fixture, unscaled},
    test_driver::Driver,
};
use cpui::{Key, accesskit::Role};

fn finished_run() -> WorkflowRun {
    let state = |id: &str| {
        json!({
            "stepId": id, "status": "done", "threadId": format!("codex:{id}"),
            "rounds": 1, "sentBack": 0, "sendBackUsed": 0, "feedback": [], "result": id
        })
    };
    // The middle step was added last. The other branch ends in human approval.
    serde_json::from_value(json!({
        "id": "preview-run", "cwd": "C:/fixture", "status": "done",
        "template": {"id":"custom", "name":"Preview team", "steps":[
            {"id":"start","title":"Start","kind":"agent","prompt":"","next":["middle","right"]},
            {"id":"left","title":"First report","kind":"agent","prompt":""},
            {"id":"right","title":"Second report","kind":"agent","prompt":"","next":["accept"]},
            {"id":"accept","title":"Acceptance","kind":"human","prompt":""},
            {"id":"middle","title":"Intermediate","kind":"agent","prompt":"","next":["left"]}
        ]},
        "steps":[state("right"), state("start"), state("accept"), state("left"), state("middle")],
        "team":{"mode":"custom","members":[],"preview":"fixture"},
        "sendBacks":{}, "attention":[], "archived":false, "createdAt":1, "updatedAt":2
    }))
    .unwrap()
}

#[test]
fn delivery_roles_lead_both_pickers_and_resolve_their_own_sessions() {
    let mut app = conversation_fixture();
    app.workflow_updated(finished_run());
    let roster = Roster::new(&app.product.workflows.runs["preview-run"]);
    let delivered: Vec<_> = roster
        .rows
        .iter()
        .filter(|r| r.delivery)
        .map(|r| roster.run.template.steps[r.definition].id.as_str())
        .collect();
    assert_eq!(delivered, ["left", "right"]);
    for (pick, expected) in [
        (None, "left"),
        (Some("right"), "right"),
        (Some("middle"), "middle"),
    ] {
        let row = roster.chosen(pick).unwrap();
        assert_eq!(roster.run.template.steps[row.definition].id, expected);
        assert_eq!(roster.run.steps[row.state].step_id, expected);
    }
    assert!(roster.chosen(Some("removed")).is_none());
}

struct Window(Conversation, Option<Target>);

impl cpui::App for Window {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(target) = self.1.take() {
            self.0.show_task_preview(ui, target);
        }
        self.0.render(ui);
    }
}

fn settle(d: &mut Driver<Window>) {
    for _ in 0..4 {
        d.frame();
    }
}

fn window() -> (
    Driver<Window>,
    tokio::sync::mpsc::UnboundedReceiver<Command>,
) {
    let mut app = unscaled(conversation_fixture());
    app.snapshot_ready = true;
    app.product.connected = true;
    for id in ["other", "left", "right", "drawer"] {
        let mut summary = app.catalog[0].clone();
        summary.id = format!("codex:{id}");
        summary.native_id = id.into();
        summary.title = id.into();
        summary.child_count = 0;
        app.upsert(vec![summary]);
    }
    app.workflow_updated(finished_run());
    let (backend, commands) = Backend::recording();
    app.backend = Some(backend);
    (Driver::with_size(Window(app, None), 1720., 880.), commands)
}

#[test]
fn task_dialog_keeps_the_other_panes_files_and_closes_to_its_origin() {
    let (mut d, mut wire) = window();
    let app = &mut d.app.0;
    let files = app.selected.clone();
    app.show_workspace("files");
    let revision = app.workspace.revision;
    app.open_beside("codex:other".into());
    let owner = app.view;
    assert_ne!(crate::split::pane_of(owner), 0);
    app.drafts.insert("codex:other".into(), "original".into());
    d.app.1 = Some(Target::Team("preview-run".into()));
    settle(&mut d);
    assert_eq!(d.app.0.task_preview_owner(), Some(owner));
    assert_eq!(d.app.0.child.id, "codex:left");
    let requests: Vec<_> = std::iter::from_fn(|| wire.try_recv().ok())
        .filter_map(|command| match command {
            Command::Rpc(id, "threads.open", p) => Some((id, p["threadId"].clone())),
            _ => None,
        })
        .collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        crate::split::pane_of(requests[0].0),
        crate::split::pane_of(owner)
    );
    assert_eq!(requests[0].1, "codex:left");
    let check_files = |app: &mut Conversation| {
        app.with_panel(|panel| {
            assert_eq!(panel.selected, files);
            assert!(panel.workspace.open);
            assert_eq!(panel.workspace.tab, "files");
            assert_eq!(panel.workspace.revision, revision);
            assert!(!panel.child.visible());
        })
    };
    check_files(&mut d.app.0);
    d.key(Key::Escape);
    settle(&mut d);
    assert!(d.app.0.task_preview_owner().is_none());
    assert_eq!(d.app.0.selected, "codex:other");
    assert!(!d.app.0.child.visible());
    assert_eq!(d.app.0.drafts["codex:other"], "original");
    check_files(&mut d.app.0);
}

#[test]
fn switching_reports_keeps_drafts_recipient_queue_and_follow_up_in_short_windows() {
    let (mut d, mut wire) = window();
    d.app
        .0
        .open_child("codex:drawer".into(), Some("codex:fixture".into()));
    d.app
        .0
        .drafts
        .insert("codex:left".into(), "first draft".into());
    d.app
        .0
        .drafts
        .insert("codex:right".into(), "second draft".into());
    d.app.1 = Some(Target::Team("preview-run".into()));
    settle(&mut d);
    assert_eq!(d.app.0.child.id, "codex:left");
    d.click(Role::Button, "Second report");
    settle(&mut d);
    assert_eq!(d.app.0.child.id, "codex:right");
    let mut last = Vec::new();
    let mut first = None;
    while let Ok(command) = wire.try_recv() {
        match command {
            Command::Subscriptions(ids) => {
                if ids
                    .iter()
                    .any(|id| id == "codex:left" || id == "codex:right")
                {
                    assert!(ids.iter().any(|id| id == "codex:drawer"));
                }
                last = ids;
            }
            Command::Rpc(id, "threads.open", p) if p["threadId"] == "codex:left" => {
                first = Some(id)
            }
            _ => {}
        }
    }
    assert!(last.iter().any(|id| id == "codex:right"));
    assert!(!last.iter().any(|id| id == "codex:left"));
    let late = json!({
        "thread": d.app.0.catalog[d.app.0.product.catalogue.ids["codex:left"]],
        "items":[], "seq":73, "hasMore":false, "options":[], "commands":[],
        "queue":[], "usage":arco_proto::ThreadUsage::default()
    });
    d.app.0.deliver(Update::Reply(first.unwrap(), late));
    assert_eq!(d.app.0.child.id, "codex:right");
    assert_eq!(d.app.0.child_history_seq(), 0);
    d.app.0.child.queued = 2;
    d.r = cpui::Offscreen::new(620., 460., 1.25).unwrap();
    settle(&mut d);
    d.node(Role::ComboBox, assets::t("team.rolesTitle"));
    d.node(Role::MultilineTextInput, assets::t("composer.send"));
    let nodes = d.nodes();
    for text in [
        format!("{} · Second report", assets::t("workflow.onlyTo")),
        format!("{} · 2", assets::t("composer.queued")),
        assets::t("workflow.followUp").to_owned(),
    ] {
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label().or(node.value()) == Some(text.as_str())),
            "{text}"
        );
    }
    d.click(Role::Button, assets::t("common.close"));
    settle(&mut d);
    assert_eq!(d.app.0.selected, "codex:fixture");
    assert_eq!(d.app.0.child.id, "codex:drawer");
    assert_eq!(d.app.0.child.from_parent.as_deref(), Some("codex:fixture"));
    assert_eq!(d.app.0.drafts["codex:left"], "first draft");
    assert_eq!(d.app.0.drafts["codex:right"], "second draft");
    assert!(d.app.0.split.covered_drawer.is_none());
}
