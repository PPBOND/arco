//! Check explicit quits once, away from rendering. Never poll the OS for each chat frame.
use crate::{Conversation, assets};
use arco_core::ExitWork;
use cpui::Ui;
use serde_json::{Value, json};
use std::{cell::Cell, sync::mpsc};

#[derive(Default)]
pub(super) enum Check {
    #[default]
    Idle,
    Requested,
    Waiting {
        rx: mpsc::Receiver<Vec<ExitWork>>,
        saw_send: Cell<bool>,
    },
    SavingPreferences {
        deadline: std::time::Instant,
        retried: bool,
    },
}

impl Conversation {
    pub(super) fn check_quit(&mut self) {
        if matches!(self.quit_check, Check::Idle)
            && !matches!(self.product.dialogs.confirm, Some(("quit", ..)))
        {
            self.quit_check = Check::Requested;
        }
    }

    pub(super) fn poll_quit(&mut self, ui: &mut Ui<'_>) -> bool {
        let result = match &self.quit_check {
            Check::Idle | Check::SavingPreferences { .. } => return false,
            Check::Requested => {
                if let Some(core) = self.core.upgrade() {
                    let (tx, rx) = mpsc::channel();
                    let wake = ui.waker();
                    self.quit_check = Check::Waiting {
                        rx,
                        saw_send: Cell::new(!self.product.pending_sends.is_empty()),
                    };
                    // A process query must not wait behind long history indexing jobs.
                    let started =
                        std::thread::Builder::new()
                            .name("arco-quit".into())
                            .spawn(move || {
                                let _ = tx.send(core.exit_work());
                                wake.wake();
                            });
                    if started.is_ok() {
                        ui.request_repaint_after(std::time::Duration::from_millis(100));
                        return false;
                    }
                    None
                } else {
                    #[cfg(windows)]
                    if crate::remote_project::link::target().is_some() {
                        self.quit_check = Check::Idle;
                        return self.finish_quit_check(None);
                    }
                    Some(Vec::new())
                }
            }
            Check::Waiting { rx, saw_send } => match rx.try_recv() {
                // The send receipt can arrive after the core took an empty snapshot.
                Ok(work)
                    if work.is_empty()
                        && saw_send.get()
                        && self.product.pending_sends.is_empty() =>
                {
                    self.quit_check = Check::Requested;
                    ui.request_repaint();
                    return false;
                }
                Ok(work) => Some(work),
                Err(mpsc::TryRecvError::Disconnected) => None,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                    return false;
                }
            },
        };
        self.quit_check = Check::Idle;
        self.finish_quit_check(result)
    }

    fn finish_quit_check(&mut self, result: Option<Vec<ExitWork>>) -> bool {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let tr = |cn, en| if zh { cn } else { en };
        let mut rows = Vec::new();
        let mut add = |icon: &str, title: &str, reason: &str| {
            rows.push(json!({"icon":icon,"title":title,"reason":reason}));
        };
        self.quit_reasons(result, zh, &mut add);
        #[cfg(windows)]
        for title in self.ssh.live_titles() {
            add("square-terminal", title, tr("终端已连接", "Open terminal"));
        }
        #[cfg(windows)]
        if self.has_external_window() {
            add(
                "globe",
                tr("独立浏览器窗口", "Temporary browser windows"),
                tr(
                    "退出将关闭窗口，请先保存网页内容",
                    "Save your work before quitting. These windows will close.",
                ),
            );
        }
        if self.pending_delivery() {
            add(
                "arrow-up",
                tr("消息发送或编辑", "Message delivery or edit"),
                tr("等待回执", "Unconfirmed"),
            );
        }
        if rows.is_empty() {
            self.request_shutdown();
            return true;
        }
        self.product.dialogs.confirm = Some((
            "quit",
            json!({"work":rows}),
            tr("退出 Arco？", "Quit Arco?").into(),
        ));
        false
    }

    fn quit_reasons(
        &self,
        result: Option<Vec<ExitWork>>,
        zh: bool,
        add: &mut impl FnMut(&str, &str, &str),
    ) {
        let tr = |cn, en| if zh { cn } else { en };
        if result.is_none() {
            add(
                "triangle-alert",
                "Arco",
                tr("无法核实后台任务", "Could not verify active tasks"),
            );
        }
        for work in result.unwrap_or_default() {
            match work {
                ExitWork::Running(name) => add("layers", &name, tr("正在执行", "Running")),
                ExitWork::AwaitingInput(name) => {
                    add("hand", &name, tr("等待确认", "Waiting for input"))
                }
                ExitWork::Queued(name, n) => add(
                    "layers",
                    &name,
                    &format!("{} · {n}", tr("排队消息", "Queued messages")),
                ),
                ExitWork::SideQuestions(name, n) => add(
                    "layers",
                    &name,
                    &format!("{} · {n}", tr("追问中", "Side questions")),
                ),
                ExitWork::Background { agent, pid, count } => {
                    let agent = self
                        .product
                        .agents
                        .iter()
                        .find(|a| a.id == agent)
                        .map_or(agent.as_str(), |a| a.name.as_str());
                    let title =
                        pid.map_or_else(|| agent.to_owned(), |pid| format!("{agent} · PID {pid}"));
                    let reason = count.map_or_else(
                        || tr("进程状态未知", "Process status unknown").to_owned(),
                        |n| format!("{} · {n}", tr("后台进程", "Background processes")),
                    );
                    add("square-terminal", &title, &reason);
                }
            }
        }
    }
}

pub(super) fn details(ui: &mut Ui<'_>, params: &Value, zh: bool) {
    let Some(rows) = params["work"].as_array() else {
        return;
    };
    let theme = ui.theme();
    let height = (ui.window_size().1 * 0.38).clamp(64., 240.);
    ui.column().w_fill().gap(12).pb(12).children(|ui| {
        ui.text(if zh {
            "退出可能中断以下任务或连接。"
        } else {
            "Quitting may interrupt these tasks or connections."
        })
        .w_fill()
        .text_size(14.)
        .line_height(21.)
        .muted();
        ui.column()
            .w_fill()
            .rounded(10)
            .bg(theme.background.mix(theme.foreground, 0.045))
            .clip_children()
            .children(|ui| {
                ui.scroll().w_fill().max_h(height).gap(0).children(|ui| {
                    for (i, row) in rows.iter().enumerate() {
                        if i > 0 {
                            crate::settings::divider(ui);
                        }
                        ui.row()
                            .w_fill()
                            .px(12)
                            .py(10)
                            .items_center()
                            .gap(9)
                            .children(|ui| {
                                let icon = assets::icon_color_at(
                                    ui,
                                    row["icon"].as_str().unwrap_or("layers"),
                                    false,
                                    theme.muted_foreground,
                                    15.,
                                );
                                ui.image(&icon).size(15, 15);
                                let title = row["title"].as_str().unwrap_or_default();
                                ui.text(title)
                                    .w_fill()
                                    .text_size(13.)
                                    .truncate()
                                    .tooltip(title);
                                ui.text(row["reason"].as_str().unwrap_or_default())
                                    .text_size(12.)
                                    .muted();
                            });
                    }
                });
            });
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::{App, accesskit::Role};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    fn fixture(width: f32) -> Driver<Page> {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        app.snapshot_ready = true;
        app.product.prefs["sidebarCollapsed"] = json!(true);
        let mut d = Driver::with_size(Page(app), width, 680.);
        for _ in 0..4 {
            d.frame();
        }
        d
    }

    #[test]
    fn only_actual_work_needs_confirmation_and_cancel_is_safe() {
        let mut d = fixture(1060.);
        assert!(!d.app.0.finish_quit_check(Some(vec![
            ExitWork::Running("检查程序升级与历史版本兼容性".into()),
            ExitWork::Queued("重建会话索引".into(), 2),
            ExitWork::AwaitingInput("核对依赖项并同步配置".repeat(8)),
            ExitWork::Background {
                agent: "Codex".into(),
                pid: Some(8392),
                count: Some(1)
            }
        ])));
        for _ in 0..5 {
            d.frame();
        }
        crate::render_tests::save(&d.r, "quit-detail");
        let confirm = d.node(Role::Button, "仍要退出").bounds().unwrap();
        assert!(confirm.x1 < 1060. && confirm.y1 < 680.);
        d.app.0.check_quit();
        d.click(Role::Button, "取消");
        d.frame();
        assert!(matches!(d.app.0.quit_check, Check::Idle));
        assert!(!d.app.0.shutting_down() && d.app.0.product.dialogs.confirm.is_none());
        assert!(d.app.0.finish_quit_check(Some(Vec::new())));
        assert!(d.app.0.shutting_down());
    }

    #[test]
    fn a_send_confirmed_during_an_empty_quit_check_requires_a_fresh_check() {
        let mut app = Conversation::default();
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let (tx, rx) = mpsc::channel();
        app.quit_check = Check::Waiting {
            rx,
            saw_send: Cell::new(false),
        };
        tx.send(Vec::new()).unwrap();
        app.send_workflow_text("thread".into(), "continue".into(), "queue");
        assert!(app.pending_delivery());
        app.receive_reply(app.product.next, json!({}));
        assert!(!app.pending_delivery());
        // A frame can run multiple layout passes. Observe the transition before the next
        // pass starts another check against the fixture's absent core.
        struct CheckOnce(Conversation);
        impl App for CheckOnce {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if matches!(self.0.quit_check, Check::Waiting { .. }) {
                    assert!(!self.0.poll_quit(ui));
                }
            }
        }
        let d = Driver::new(CheckOnce(app));
        assert!(matches!(d.app.0.quit_check, Check::Requested));
        assert!(!d.app.0.shutting_down());
    }

    #[test]
    fn an_unverified_check_or_unconfirmed_send_keeps_the_window_open() {
        let mut d = fixture(760.);
        assert!(!d.app.0.finish_quit_check(None));
        d.app.0.product.pending_sends.insert("sending".into());
        assert!(!d.app.0.finish_quit_check(Some(vec![])));
        let (_, params, _) = d.app.0.product.dialogs.confirm.as_ref().unwrap();
        assert_eq!(params["work"][0]["reason"], "等待回执");
    }

    #[test]
    fn composing_chinese_text_keeps_the_input_at_the_same_position() {
        for (zoom, name) in [(1.0, "caret-normal"), (1.25, "caret-zoom")] {
            let mut d = fixture(1100.);
            d.app.0.product.prefs["uiZoom"] = json!(zoom);
            d.app.0.product.composer.request_focus = true;
            for _ in 0..5 {
                d.frame();
            }
            let input = |d: &Driver<Page>| {
                d.node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                    .bounds()
                    .unwrap()
            };
            let before = input(&d);
            d.type_text("继续核对");
            d.ctx.input.preedit = "shu".into();
            d.frame();
            assert_eq!(input(&d), before);
            crate::render_tests::save(&d.r, name);
        }
    }

    #[test]
    fn files_and_changes_reserve_the_closed_terminal_only_on_the_right() {
        use crate::ssh::Footer;
        let mut d = fixture(1280.);
        d.app.0.product.prefs["sidebarCollapsed"] = json!(false);
        let usage = |d: &Driver<Page>| d.node(Role::Button, "用量").bounds().unwrap();
        for _ in 0..4 {
            d.frame();
        }
        let baseline = usage(&d);
        assert_eq!(d.app.0.ssh.footer, Footer::Gutter);
        for tab in ["files", "changes"] {
            d.app.0.workspace.open = true;
            d.app.0.workspace.tab = tab.into();
            for _ in 0..4 {
                d.frame();
            }
            assert_eq!(d.app.0.ssh.footer, Footer::Workspace);
            let terminal = d
                .node(Role::Button, assets::t("ssh.title"))
                .bounds()
                .unwrap();
            let current = usage(&d);
            assert!(
                (baseline.y1 - current.y1).abs() <= 1.,
                "{baseline:?} {current:?}"
            );
            assert!(terminal.x0 > current.x1 && terminal.y0 < current.y1);
            crate::render_tests::save(&d.r, &format!("split-footer-{tab}"));
        }
        d.click(Role::Button, assets::t("ssh.title"));
        d.frame();
        assert!(d.app.0.ssh.open);
        assert_eq!(d.app.0.ssh.footer, Footer::Below);
        assert!(usage(&d).y1 < baseline.y1 - 100.);

        let mut narrow = fixture(740.);
        narrow.app.0.workspace.open = true;
        narrow.app.0.workspace.tab = "changes".into();
        for _ in 0..4 {
            narrow.frame();
        }
        assert_eq!(narrow.app.0.ssh.footer, Footer::Below);
    }

    #[test]
    fn compact_queue_and_terminal_share_the_gutter_only_when_there_is_room() {
        for (width, overlay) in [(1280., true), (690., false)] {
            let mut d = fixture(width);
            d.app.0.product.queue.push(arco_proto::QueuedMessage {
                id: "next".into(),
                content: vec![arco_proto::ContentBlock::Text {
                    text: "继续检查这部分代码".into(),
                }]
                .into(),
            });
            d.app.0.product.composer.request_focus = true;
            for _ in 0..5 {
                d.frame();
            }
            d.type_text("下一步");
            for _ in 0..2 {
                d.frame();
            }
            crate::render_tests::save(
                &d.r,
                if overlay {
                    "compact-wide"
                } else {
                    "compact-narrow"
                },
            );
            assert_eq!(d.app.0.ssh.footer == crate::ssh::Footer::Gutter, overlay);
            let exit = d
                .node(Role::Button, assets::t("ssh.title"))
                .bounds()
                .unwrap();
            let input = d
                .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                .bounds()
                .unwrap();
            let edit = d
                .node(Role::Button, assets::t("composer.editQueued"))
                .bounds()
                .unwrap();
            let usage = d.node(Role::Button, "用量").bounds().unwrap();
            assert!(
                edit.y1 < input.y0 && input.y0 - edit.y1 < 38. && edit.height() >= 24.,
                "{edit:?} {input:?}"
            );
            if overlay {
                let bottom_gap = 680. - usage.y1 * f64::from(d.ctx.zoom());
                assert!(
                    exit.x0 > usage.x1 && (0.0..22.0).contains(&bottom_gap),
                    "{exit:?} {usage:?}"
                );
            } else {
                assert!(exit.y0 >= usage.y1, "{exit:?} {usage:?}");
            }
            d.click(Role::Button, assets::t("ssh.title"));
            d.frame();
            assert!(d.app.0.ssh.open);
        }
    }
}
