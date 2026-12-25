use super::{Conversation, Files, Ui, View, assets};
use crate::application::Asked;
use arco_proto::{
    ToolContent,
    rpc::{RepositoryState, TurnChangesAction as Action, TurnChangesParams, TurnChangesResult},
};
use serde_json::json;
use std::collections::BTreeMap;

type Edits = BTreeMap<String, Vec<ToolContent>>;

pub(crate) struct Dialog {
    thread: String,
    cwd: String,
    edits: Edits,
    lines: (u64, u64),
    action: Action,
    title: String,
    phase: Phase,
    shown: bool,
}

/// The host has the repository, so it looks at it and changes it.
enum Phase {
    /// Asked about with the first frame.
    Checking(Option<Asked<RepositoryState>>),
    Ready(RepositoryState),
    Busy(Asked<TurnChangesResult>),
    Done(String),
}

const ID: &str = "turn-changes-confirm";

#[cfg(all(test, windows))]
#[test]
fn turn_confirmation_requires_a_title_and_can_be_cancelled() {
    use cpui::accesskit::Role;
    struct Page(Dialog);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&json!({"language":"zh"}), ui.theme().is_dark());
            self.0.show(ui);
        }
    }
    let cwd = "C:/projects/arco".to_owned();
    for action in [Action::Undo, Action::Publish] {
        let dialog = Dialog {
            thread: "test".into(),
            cwd: cwd.clone(),
            action,
            edits: Edits::from([
                (
                    "apps/windows-cpui/src/turn_changes/dialog.rs".into(),
                    Vec::new(),
                ),
                ("apps/windows-cpui/prepare-sdk.mjs".into(), Vec::new()),
                (
                    "third_party/cpui/selection-menu-0.3.patch".into(),
                    Vec::new(),
                ),
            ]),
            lines: (38, 7),
            title: String::new(),
            shown: false,
            phase: Phase::Ready(RepositoryState {
                cwd: cwd.clone(),
                branch: "main".into(),
                github: Some("example/arco".into()),
                head: "fixture".into(),
            }),
        };
        let mut d = crate::test_driver::Driver::with_size(Page(dialog), 640., 560.);
        for _ in 0..5 {
            d.frame();
        }
        if action == Action::Publish {
            assert!(d.node(Role::Button, "提交并创建 PR").is_disabled());
            assert!(d.node(Role::Button, "本地提交").is_disabled());
            d.click(Role::TextInput, "提交说明");
            d.type_text("优化提交窗口和文本菜单");
            d.frame();
            assert!(!d.node(Role::Button, "提交并创建 PR").is_disabled());
            assert!(!d.node(Role::Button, "本地提交").is_disabled());
            crate::render_tests::save(&d.r, "confirm-pr");
            let Phase::Ready(repo) = &mut d.app.0.phase else {
                unreachable!()
            };
            repo.github = None;
            repo.branch = "feature/very-long-branch-name-wrapping-test".repeat(3);
            d.frame();
            assert!(d.node(Role::Button, "提交并创建 PR").is_disabled());
            assert!(!d.node(Role::Button, "本地提交").is_disabled());
            crate::render_tests::save(&d.r, "confirm-local");
            d.ctx = cpui::Context::new(cpui::Theme {
                motion: 0.,
                ..cpui::Theme::dark()
            });
            d.app.0.shown = false;
            for _ in 0..5 {
                d.frame();
            }
            assert!(!d.node(Role::Button, "本地提交").is_disabled());
            crate::render_tests::save(&d.r, "confirm-dark");
        } else {
            d.node(Role::Button, "确认撤销");
            crate::render_tests::save(&d.r, "confirm-undo");
        }
        d.click(Role::Button, assets::t("common.cancel"));
        assert!(matches!(d.app.0.phase, Phase::Ready(_)));
    }
}

fn commit_form(
    ui: &mut Ui<'_>,
    repo: &RepositoryState,
    title: &mut String,
    edits: &Edits,
    lines: (u64, u64),
    zh: bool,
) {
    let theme = ui.theme();
    let t = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let muted = theme.muted_foreground;
    let fill = theme
        .background
        .mix(theme.foreground, if theme.is_dark() { 0.075 } else { 0.04 });
    ui.row().w_fill().gap(7).items_center().children(|ui| {
        let name = repo
            .cwd
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&repo.cwd);
        assets::project_folder(ui, 16.);
        ui.row().max_w(200).children(|ui| {
            ui.text(name).font_medium().truncate().tooltip(&repo.cwd);
        });
        ui.text("/").muted();
        let icon = assets::icon_color_at(ui, "git-branch", false, muted, 14.);
        ui.image(&icon).size(14, 14);
        ui.text(&repo.branch)
            .text_sm()
            .muted()
            .w_fill()
            .truncate()
            .tooltip(&repo.branch);
    });
    ui.column().w_fill().gap(7).children(|ui| {
        let label = t("提交说明", "Commit message");
        ui.text(label).text_sm().font_medium();
        let focused = ui.local("commit-focus", || true);
        let border = if focused {
            theme.accent.mix(theme.surface, 0.38)
        } else {
            theme.border
        };
        let (input, field) = ui
            .column()
            .w_fill()
            .px(12)
            .py(12)
            .rounded(10)
            .border(1, border)
            .children_with_response(|ui| {
                ui.text_input(title)
                    .w_fill()
                    .autofocus()
                    .max_length(200)
                    .unframed()
                    .aria_label(label)
                    .placeholder(t("简述本次更改…", "Summarize your changes…"))
                    .response()
            });
        if field.clicked() {
            ui.focus(&input);
        }
        if focused != input.focused() {
            ui.local_mut("commit-focus", || true, |value| *value = input.focused());
            ui.request_repaint();
        }
    });
    ui.column()
        .w_fill()
        .rounded(10)
        .bg(fill)
        .px(12)
        .py(9)
        .gap(7)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                let n = edits.len();
                let unit = if zh {
                    "个文件有改动"
                } else if n == 1 {
                    "file changed"
                } else {
                    "files changed"
                };
                ui.text(format_args!("{n} {unit}"))
                    .text_sm()
                    .font_medium()
                    .w_fill();
                super::counts(ui, lines.0, lines.1);
            });
            ui.scroll().w_fill().max_h(90).gap(3).children(|ui| {
                for path in edits.keys() {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(7)
                        .py(3)
                        .children(|ui| {
                            let icon = assets::file_icon(ui, path, 15., 0.)
                                .unwrap_or_else(|| assets::icon(ui, "file", false));
                            ui.image(&icon).size(15, 15);
                            ui.text(path)
                                .text_size(13.)
                                .truncate()
                                .w_fill()
                                .tooltip(path)
                                .selectable();
                        });
                }
            });
        });
    if let Some(remote) = &repo.github {
        ui.column().w_fill().gap(4).children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let icon = assets::icon_color_at(ui, "git-branch-plus", false, muted, 14.);
                ui.image(&icon).size(14, 14);
                ui.text(t("新分支推送至", "Push new branch to"))
                    .muted()
                    .text_sm();
                ui.text(remote)
                    .text_sm()
                    .font_medium()
                    .w_fill()
                    .truncate()
                    .tooltip(format_args!("github.com/{remote}"));
            });
            ui.text(t(
                "创建 PR 需登录 gh，当前提交须与远端默认分支一致。",
                "A PR requires gh sign-in and HEAD at the tip of the remote default branch.",
            ))
            .text_size(12.)
            .muted()
            .w_fill();
        });
    } else {
        ui.text(t(
            "未找到 GitHub origin，仍可在当前分支本地提交。",
            "No GitHub origin. You can still commit to the current branch.",
        ))
        .text_sm()
        .muted()
        .w_fill();
    }
}

impl Dialog {
    pub(super) fn new(view: &View<'_>, files: &Files, action: Action) -> Self {
        let mut lines = (0, 0);
        let edits = files
            .iter()
            .map(|(path, file)| {
                lines.0 += file.added;
                lines.1 += file.deleted;
                let parts = file
                    .parts
                    .iter()
                    .map(|&(i, j)| view.tools.tools[&view.tools.rows[i].1].call.content[j].clone())
                    .collect();
                (path.clone(), parts)
            })
            .collect();
        Self {
            thread: view.group.to_owned(),
            cwd: view.cwd.to_owned(),
            edits,
            lines,
            action,
            title: String::new(),
            shown: false,
            phase: Phase::Checking(None),
        }
    }

    /// Whether it stays open, and what the user confirmed.
    fn show(&mut self, ui: &mut Ui<'_>) -> (bool, Option<Action>) {
        let zh = assets::current_language().starts_with("zh");
        let t = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let busy = matches!(self.phase, Phase::Busy(_));
        if !self.shown {
            ui.open_dialog(ID);
            self.shown = true;
        } else if !ui.is_dialog_open(ID) && !busy {
            return (false, None);
        }
        let undo = self.action == Action::Undo;
        let mut close = false;
        let mut submit = None;
        let title = if undo {
            t("撤销本轮更改", "Undo turn changes")
        } else {
            t("提交更改", "Commit changes")
        };
        ui.dialog(ID)
            .title(title)
            .w(if undo { crate::settings::DIALOG_WIDTH } else { 492. })
            .dismissible(!busy)
            .children(|ui| {
                let ready = match &self.phase {
                    Phase::Ready(repo) => Some(repo),
                    _ => None,
                };
                if let Some(repo) = ready {
                    if undo {
                        ui.text(&self.cwd).text_sm().muted().w_fill().selectable();
                        ui.scroll().w_fill().max_h(132).children(|ui| {
                            for path in self.edits.keys() {
                                ui.text(path).text_sm().w_fill().selectable();
                            }
                        });
                        ui.text(format_args!("Git · {}",repo.branch)).w_fill();
                        ui.text(t(
                            "将还原以上文件，本轮新增文件将被删除。若文件已另行修改，将停止操作。",
                            "Restores these files and removes files added in this turn. Other edits block undo.",
                        )).w_fill();
                    } else {
                        commit_form(ui, repo, &mut self.title, &self.edits, self.lines, zh);
                    }
                } else if let Phase::Done(message) = &self.phase {
                    ui.text(message).w_fill().selectable();
                } else {
                    ui.row().items_center().gap(8).children(|ui| {
                        crate::activity::loading(ui, 16.);
                        ui.text(if busy { t("正在处理更改…", "Applying changes…") }
                                else { t("正在检查仓库…", "Checking repository…") })
                            .muted().text_sm();
                    });
                }
                crate::settings::dialog_footer(ui, |ui| {
                    let label = if matches!(self.phase, Phase::Done(_)) { "common.close" } else { "common.cancel" };
                    close = ui.button(assets::t(label)).ghost().disabled(busy).clicked();
                    if let Some(repo) = ready {
                        if undo {
                            if ui.button(t("确认撤销","Confirm undo")).danger().clicked() {
                                submit = Some(Action::Undo);
                            }
                        } else {
                            let empty = self.title.trim().is_empty();
                            if ui.button(t("本地提交", "Commit locally")).outline().disabled(empty).clicked() {
                                submit = Some(Action::Commit);
                            }
                            let icon = assets::icon_color_at(ui, "git-branch-plus", false, ui.theme().accent_foreground, 15.);
                            if ui.button(t("提交并创建 PR", "Commit & create PR"))
                                .icon(&icon).primary().disabled(empty || repo.github.is_none()).clicked() {
                                submit = Some(Action::Publish);
                            }
                        }
                    }
                });
            });
        (!close, submit.filter(|_| !close))
    }

    /// What the host has to do about the repository that the user saw.
    fn request(&mut self, action: Action) -> Option<TurnChangesParams> {
        let done = Phase::Done(String::new());
        let Phase::Ready(repository) = std::mem::replace(&mut self.phase, done) else {
            return None;
        };
        self.action = action;
        Some(TurnChangesParams {
            repository,
            action,
            title: self.title.trim().to_owned(),
            edits: std::mem::take(&mut self.edits),
        })
    }
}

impl Conversation {
    pub(crate) fn changes_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(mut dialog) = self.product.dialogs.changes.take() else {
            return;
        };
        if let Phase::Checking(asked) = &mut dialog.phase {
            let asked = asked.get_or_insert_with(|| {
                self.ask("workspace.repository", json!({"cwd": dialog.cwd}))
            });
            match asked.poll() {
                Some(Ok(repository)) => dialog.phase = Phase::Ready(repository),
                Some(Err(refusal)) => dialog.phase = Phase::Done(refusal.message),
                None => {}
            }
        }
        if let Phase::Busy(asked) = &mut dialog.phase
            && let Some(result) = asked.poll()
        {
            self.refresh_workspace_after_history(&dialog.cwd);
            let zh = assets::current_language().starts_with("zh");
            let msg = match result {
                Ok(TurnChangesResult { outcome }) => match dialog.action {
                    Action::Undo => if zh {
                        "已撤销本轮更改"
                    } else {
                        "Turn changes undone"
                    }
                    .to_owned(),
                    Action::Commit => {
                        format!("{} {outcome}", if zh { "已提交" } else { "Committed" })
                    }
                    Action::Publish => format!("PR · {outcome}"),
                },
                Err(refusal) => format!(
                    "{} · {}",
                    if zh {
                        "操作未完成"
                    } else {
                        "Operation incomplete"
                    },
                    refusal.message
                ),
            };
            self.report(msg.clone());
            dialog.phase = Phase::Done(msg);
        }
        let there = self.changes_allowed()
            && self.selected == dialog.thread
            && self.product.thread.as_ref().and_then(|t| t.cwd.as_deref())
                == Some(dialog.cwd.as_str());
        let (open, submit) = if there || matches!(dialog.phase, Phase::Busy(_)) {
            dialog.show(ui)
        } else {
            (false, None)
        };
        if let Some(request) = submit.and_then(|action| dialog.request(action)) {
            dialog.phase = Phase::Busy(self.ask("workspace.applyTurnChanges", json!(request)));
        }
        if open {
            self.product.dialogs.changes = Some(dialog);
        } else {
            ui.close_dialog(ID);
        }
    }
}
