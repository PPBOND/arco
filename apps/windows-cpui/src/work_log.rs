use crate::{application::ToolLoad, assets, document::Picture, tool_log::Tool};
use arco_proto::{ThreadSummary, ToolContent, ToolKind, ToolStatus};
use cpui::Ui;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Default)]
pub(crate) struct Disclosure {
    pub expanded: bool,
    pub raw: bool,
}
#[derive(Default)]
pub(crate) struct BodyResult {
    pub picture: Option<Rc<RefCell<Picture>>>,
    pub open_file: Option<String>,
    pub load: bool,
}

pub(crate) fn body(
    ui: &mut Ui<'_>,
    tool: &mut Tool,
    group: impl std::hash::Hash,
    load: Option<&ToolLoad>,
    options: crate::tool_log::Options<'_>,
    raw: bool,
) -> BodyResult {
    let mut result = BodyResult::default();
    if tool.call.content.iter().any(|c| {
        matches!(
            c,
            ToolContent::Terminal {
                output_deferred: Some(true),
                ..
            }
        )
    }) {
        match load {
            Some(ToolLoad::Failed(error)) => {
                ui.text(error).text_sm().w_fill().selectable();
                result.load = ui
                    .button(assets::t("common.retry"))
                    .ghost()
                    .small()
                    .disabled(!options.connected)
                    .clicked();
            }
            _ => {
                ui.text(if options.connected {
                    assets::t("common.loading")
                } else {
                    assets::t("native.reconnecting")
                })
                .text_sm()
                .muted();
                result.load = options.connected && load.is_none();
            }
        }
    }
    let shown = if raw {
        tool.show(ui, group, options)
    } else {
        tool.show_content(ui, group, false, options)
    };
    result.picture = shown.picture;
    result.open_file = shown.open_file;
    result
}

pub(crate) struct Tools<'a> {
    pub tools: &'a mut HashMap<String, Tool>,
    pub rows: &'a imbl::Vector<(u64, String)>,
    pub disclosures: &'a mut HashMap<String, Disclosure>,
    pub loads: &'a mut HashMap<String, ToolLoad>,
    pub requests: &'a mut Vec<(String, u64, u64)>,
    pub selected: &'a str,
    pub connected: bool,
    pub cwd: &'a str,
    pub wrap: bool,
    pub open_file: &'a mut Option<String>,
    pub catalog: &'a [ThreadSummary],
    pub catalog_ids: &'a HashMap<String, usize>,
    pub navigate: &'a mut Option<String>,
    pub active_child: Option<&'a str>,
    pub agents: &'a [arco_proto::AgentInfo],
    pub unobserved_before: Option<u64>,
}
pub(crate) fn cutoff(thread: Option<&ThreadSummary>, last_end: Option<u64>) -> Option<u64> {
    if thread.is_some_and(|t| {
        t.live
            || matches!(
                t.status,
                arco_proto::ThreadStatus::Running | arco_proto::ThreadStatus::AwaitingInput
            )
    }) {
        None
    } else {
        last_end
    }
}
pub(crate) fn is_running(status: ToolStatus, ordinal: u64, cutoff: Option<u64>) -> bool {
    status == ToolStatus::InProgress && cutoff.is_none_or(|end| ordinal > end)
}
impl Tools<'_> {
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        ordinal: u64,
        projection: &crate::work_projection::Projection,
    ) -> Option<Rc<RefCell<Picture>>> {
        let at = self
            .rows
            .binary_search_by(|(order, _)| order.cmp(&ordinal))
            .ok()?;
        let id = &self.rows[at].1;
        let tool = self.tools.get_mut(id)?;
        let state = self.disclosures.entry(id.clone()).or_default();
        let (icon, kind) = match tool.call.kind {
            ToolKind::Read => ("file-text", "read"),
            ToolKind::Edit => ("file-pen", "edit"),
            ToolKind::Delete => ("trash-2", "delete"),
            ToolKind::Move => ("folder-input", "move"),
            ToolKind::Search => ("search", "search"),
            ToolKind::Execute => ("terminal", "execute"),
            ToolKind::Think => ("lightbulb", "think"),
            ToolKind::Fetch => ("globe", "fetch"),
            ToolKind::Agent => ("bot", "agent"),
            ToolKind::Mcp => ("plug", "mcp"),
            ToolKind::Other => ("wrench", "other"),
        };
        let failed = tool.call.status == ToolStatus::Failed;
        let running = is_running(tool.call.status, ordinal, self.unobserved_before);
        let danger = assets::color(&assets::current_palette()["errorForeground"]);
        let command = tool.call.kind == ToolKind::Execute;
        let expandable = !tool.call.content.is_empty()
            || tool.call.input.is_some()
            || tool.call.output.is_some()
            || (command && !tool.call.title.is_empty());
        let summary = tool.summary();
        let numbered;
        let caption = if command {
            let label = assets::t("custom.command");
            if let Some(n) = projection.command_number(ordinal) {
                numbered = format!("{label} {n}");
                &numbered
            } else {
                label
            }
        } else {
            tool.caption()
        };
        let mut hint = if command {
            caption.to_owned()
        } else {
            tool.call.title.clone()
        };
        if running {
            hint.push_str(" · ");
            hint.push_str(assets::t("status.running"));
        }
        if summary.0 + summary.1 > 0 {
            hint.push_str(&format!(" · +{} −{}", summary.0, summary.1));
        }
        match tool.call.status {
            ToolStatus::Pending => {
                hint.push_str(" · ");
                hint.push_str(assets::t("item.pending"));
            }
            ToolStatus::Cancelled => {
                hint.push_str(" · ");
                hint.push_str(assets::t("item.stop.cancelled"));
            }
            ToolStatus::Failed => {
                hint.push_str(" · ");
                hint.push_str(assets::t("item.failed"));
                if let Some(code) = tool.call.content.iter().find_map(|c| {
                    if let ToolContent::Terminal { exit_code, .. } = c {
                        *exit_code
                    } else {
                        None
                    }
                }) {
                    hint.push_str(" · ");
                    hint.push_str(&assets::t("item.exitCode").replace("{code}", &code.to_string()));
                }
            }
            _ => {}
        }
        let response = crate::work_header::Header {
            hint: Some(&hint),
            name: &tool.call.title,
            shown: caption,
            icon,
            spinning: running,
            icon_color: crate::work_header::token(if failed { "error" } else { "iconMuted" }),
            expanded: expandable.then_some(state.expanded),
            clock: tool.clock.as_deref(),
        }
        .tool(
            ui,
            command,
            |ui| {
                let ink = ui.theme().foreground.mix(ui.theme().background, 0.16);
                ui.text(caption)
                    .text_size(14.)
                    .line_height(21.)
                    .text_color(if failed { danger } else { ink })
                    .w_fill()
                    .truncate();
            },
            |ui| {
                if summary.0 + summary.1 > 0 {
                    let addition = crate::work_header::token("diffAdditionForeground");
                    let deletion = crate::work_header::token("diffDeletionForeground");
                    ui.rich_text::<()>(|rich| {
                        rich.text(format!("+{}", summary.0)).text_color(addition);
                        rich.text(" ");
                        rich.text(format!("−{}", summary.1)).text_color(deletion);
                    })
                    .text_size(12.)
                    .font(cpui::FontKind::Mono)
                    .tabular_nums(true);
                }
                match tool.call.status {
                    ToolStatus::Completed if command => {
                        let scale = ui.theme().text_scale;
                        let color = crate::work_header::token("successForeground");
                        let check = assets::icon_color_at(ui, "check", false, color, 14. * scale);
                        ui.image(&check).size(14. * scale, 14. * scale);
                        ui.text(assets::t("notify.finished")).text_size(12.).muted();
                    }
                    ToolStatus::InProgress if running && command => {
                        ui.text(assets::t("status.running")).text_size(12.).muted();
                    }
                    ToolStatus::Pending => {
                        ui.text(assets::t("item.pending"))
                            .text_size(12.)
                            .text_color(crate::work_header::token("warningForeground"));
                    }
                    ToolStatus::Cancelled => {
                        ui.text(assets::t("item.stop.cancelled"))
                            .text_size(12.)
                            .muted();
                    }
                    ToolStatus::Failed => {
                        if let Some(code) = tool.call.content.iter().find_map(|c| {
                            if let ToolContent::Terminal { exit_code, .. } = c {
                                *exit_code
                            } else {
                                None
                            }
                        }) {
                            ui.text(
                                assets::t("item.exitCode").replace("{code}", &code.to_string()),
                            )
                            .text_size(12.)
                            .text_color(danger);
                        }
                        let scale = ui.theme().text_scale;
                        let icon = assets::icon_color_at(
                            ui,
                            "x",
                            false,
                            crate::work_header::token("error"),
                            12. * scale,
                        );
                        ui.image(&icon)
                            .size(12. * scale, 12. * scale)
                            .aria_label(assets::t("item.failed"));
                    }
                    _ => {}
                }
            },
        );
        if response.clicked() && expandable {
            state.expanded = !state.expanded;
        }
        let mut picture = None;
        if state.expanded && expandable {
            ui.column()
                .w_fill()
                .pl(if command {
                    0
                } else {
                    28
                })
                .pt(4)
                .pb(6)
                .gap(8)
                .children(|ui| {
                    // Some providers send only a title and output. Keep the script available
                    // on demand even when they omit the terminal command field.
                    if command && !tool.call.title.is_empty() && !tool.call.content.iter().any(|part|
                        matches!(part, ToolContent::Terminal {command: Some(text), ..} if !text.is_empty())) {
                        ui.text(&tool.call.title).mono().text_size(13.).line_height(21.).w_fill().selectable();
                    }
                    let result = body(
                        ui,
                        tool,
                        (self.selected, id, "inline"),
                        self.loads.get(id),
                        crate::tool_log::Options {
                            cwd: self.cwd,
                            wrap: self.wrap,
                            connected: self.connected,
                            running,
                            surface: crate::tool_log::Surface::Inline,
                        },
                        state.raw,
                    );
                    if result.load {
                        self.loads.insert(id.clone(), ToolLoad::Loading);
                        self.requests.push((id.clone(), ordinal, tool.revision));
                    }
                    picture = result.picture;
                    if result.open_file.is_some() {
                        *self.open_file = result.open_file;
                    }
                    if (tool.call.input.is_some() || tool.call.output.is_some())
                        && ui
                            .button(format!(
                                "{} ({})",
                                assets::t("item.raw"),
                                tool.call.name.as_deref().unwrap_or(kind)
                            ))
                            .ghost()
                            .small()
                            .expanded(state.raw)
                            .clicked()
                    {
                        state.raw = !state.raw;
                        ui.request_repaint_after(std::time::Duration::ZERO);
                    }
                });
        }
        for child in &tool.call.child_thread_ids {
            let summary = self
                .catalog_ids
                .get(child)
                .and_then(|at| self.catalog.get(*at));
            let title = summary.map(|s| s.title.as_str()).unwrap_or("");
            let agent_id = summary
                .map(|s| s.agent_id.as_str())
                .unwrap_or_else(|| child.split(':').next().unwrap_or("codex"));
            let agent_name = self
                .agents
                .iter()
                .find(|a| a.id == agent_id)
                .map(|a| a.name.as_str())
                .unwrap_or(agent_id);
            let delegated = assets::t("item.delegatedTo").replace("{agent}", agent_name);
            let name = format!("{delegated} · {title} · {}", assets::t("item.inspect"));
            let active = self.active_child == Some(child.as_str());
            ui.column().w_fill().pl(28).py(4).children(|ui| {
                if ui
                    .action_row(name, Some(active), |ui, response| {
                        let palette = assets::current_palette();
                        let bg = if active {
                            assets::color(&palette["accent"]).alpha(0.7)
                        } else if response.hovered() {
                            assets::color(&palette["accent"]).alpha(0.6)
                        } else {
                            assets::color(&palette["card"]).alpha(if ui.theme().is_dark() {
                                0.015
                            } else {
                                0.6
                            })
                        };
                        let border = if active {
                            assets::color(&palette["ring"]).alpha(0.5)
                        } else {
                            ui.theme().border
                        };
                        ui.row()
                            .w_fill()
                            .px(10)
                            .py(6)
                            .gap(8)
                            .items_center()
                            .border(1, border)
                            .rounded(8)
                            .bg(bg)
                            .children(|ui| {
                                let mark = assets::icon_color_at(
                                    ui,
                                    agent_id,
                                    true,
                                    ui.theme().muted_foreground,
                                    16.,
                                );
                                ui.image(&mark).size(16, 16);
                                ui.text(&delegated)
                                    .text_size(14.)
                                    .font_medium()
                                    .truncate()
                                    .tooltip(&delegated);
                                ui.text(title).text_size(14.).w_fill().truncate().muted();
                                crate::child::outcome_icon(
                                    ui,
                                    summary.map(|s| s.status),
                                    Some(&tool.call),
                                    running,
                                );
                                ui.text(assets::t("item.inspect")).text_size(12.).muted();
                            });
                    })
                    .clicked()
                {
                    *self.navigate = Some(child.clone());
                }
            });
        }
        picture
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{Conversation, application::Pending};
    use arco_proto::{Item, ItemKind, ToolCall};
    use cpui::{App, Ui, accesskit::Role};
    use serde_json::json;
    struct Fixture(Conversation);
    impl App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    fn summary(id: &str, title: &str) -> ThreadSummary {
        serde_json::from_value(json!({"id":id,"nativeId":id,"agentId":"codex","title":title,"cwd":"C:/fixture","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
    }
    fn fixture(call: ToolCall) -> Fixture {
        let mut app = Conversation::default();
        app.product.connected = true;
        app.product.ready = true;
        app.product.prefs = json!({"language":"zh","theme":"light","themeId":"default"});
        app.product.voice = json!({"ready":false});
        app.selected = "parent".into();
        let parent = summary("parent", "Parent fixture");
        app.product.thread = Some(parent.clone());
        app.upsert(vec![parent, summary("child", "Child fixture")]);
        app.timeline.set(Item {
            id: "tool".into(),
            ordinal: 1,
            ts: Some(1000000),
            turn_id: Some("turn".into()),
            kind: ItemKind::ToolCall(call),
        });
        Fixture(app)
    }
    fn call() -> ToolCall {
        ToolCall {
            call_id: "call".into(),
            kind: ToolKind::Execute,
            name: Some("shell".into()),
            title: "run fixture".into(),
            status: ToolStatus::Completed,
            input: None,
            output: None,
            content: vec![ToolContent::Terminal {
                command: Some("echo fixture".into()),
                cwd: None,
                output: String::new(),
                output_deferred: Some(true),
                exit_code: Some(0),
            }],
            locations: vec![],
            child_thread_ids: vec![],
        }
    }
    #[test]
    fn running_header_description_uses_the_history_cutoff() {
        for ended in [false, true] {
            let mut c = call();
            c.status = ToolStatus::InProgress;
            let mut f = fixture(c);
            if ended {
                f.0.timeline.last_end = Some(2);
            }
            let d = crate::test_driver::Driver::with_size(f, 1000., 720.);
            let n = d.node(Role::Button, "run fixture");
            assert_eq!(
                n.description()
                    .unwrap_or("")
                    .contains(assets::t("status.running")),
                !ended
            );
        }
    }
    #[test]
    fn header_status_and_diff_counts_are_readable_to_assistive_technology() {
        for status in [
            ToolStatus::Pending,
            ToolStatus::Cancelled,
            ToolStatus::Failed,
        ] {
            let mut c = call();
            c.status = status;
            c.content = vec![
                ToolContent::Terminal {
                    command: None,
                    cwd: None,
                    output: String::new(),
                    output_deferred: None,
                    exit_code: Some(23),
                },
                serde_json::from_value(
                    json!({"type":"diff","path":"sample.rs","oldText":"old","newText":"new"}),
                )
                .unwrap(),
            ];
            let d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
            let n = d.node(Role::Button, "run fixture");
            let description = n.description().unwrap();
            assert!(description.contains("+1 −1"));
            assert!(
                description.contains(match status {
                    ToolStatus::Pending => assets::t("item.pending"),
                    ToolStatus::Cancelled => assets::t("item.stop.cancelled"),
                    _ => "23",
                }),
                "{description}"
            );
        }
    }
    fn pending(app: &Conversation) -> usize {
        app.product
            .pending
            .values()
            .filter(|p| matches!(p, Pending::Tool { .. }))
            .count()
    }
    #[test]
    fn inline_disclosure_loads_deferred_output_once_and_requires_explicit_retry() {
        let mut d = crate::test_driver::Driver::with_size(fixture(call()), 1000., 720.);
        assert_eq!(pending(&d.app.0), 0);
        d.click(Role::Button, "run fixture");
        assert_eq!(pending(&d.app.0), 1);
        d.frame();
        assert_eq!(pending(&d.app.0), 1);
        let id = d.app.0.product.next;
        d.app
            .0
            .reject_reply(id, "offline".into(), "fixture failure".into());
        d.frame();
        assert_eq!(pending(&d.app.0), 0);
        d.frame();
        assert_eq!(pending(&d.app.0), 0);
        d.click(Role::Button, "重试");
        assert_eq!(pending(&d.app.0), 1);
        d.frame();
        assert_eq!(pending(&d.app.0), 1);
    }
    #[test]
    fn output_only_tools_are_inspectable_and_raw_json_is_explicit() {
        let mut c = call();
        c.content.clear();
        c.output = Some(json!({"proof":"output only"}));
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        d.click(Role::Button, "run fixture");
        assert!(!d.nodes().iter().any(
            |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
                || n.value().is_some_and(|s| s.contains("output only"))
        ));
        d.click(Role::Button, "原始数据 (shell)");
        d.frame();
        assert!(d.nodes().iter().any(
            |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
                || n.value().is_some_and(|s| s.contains("output only"))
        ));
        d.click(Role::Button, "原始数据 (shell)");
        d.frame();
        assert!(!d.nodes().iter().any(
            |(_, n)| n.label().is_some_and(|s| s.contains("output only"))
                || n.value().is_some_and(|s| s.contains("output only"))
        ));
    }
    #[test]
    fn unnamed_raw_toggle_uses_the_protocol_kind_instead_of_an_icon_identifier() {
        let mut c = call();
        c.name = None;
        c.content.clear();
        c.output = Some(json!({"proof":"output"}));
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        d.click(Role::Button, "run fixture");
        d.click(Role::Button, "原始数据 (execute)");
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value().is_some_and(|s| s.contains("proof")))
        );
    }
    #[test]
    fn child_sessions_remain_visible_without_tool_expansion() {
        let mut c = call();
        c.child_thread_ids.push("child".into());
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        assert_eq!(pending(&d.app.0), 0);
        let caption = format!(
            "{} · Child fixture · {}",
            assets::t("item.delegatedTo").replace("{agent}", "codex"),
            assets::t("item.inspect")
        );
        d.click(Role::Button, &caption);
        assert_eq!(d.app.0.selected, "parent");
        assert_eq!(d.app.0.child.id, "child");
    }
    #[test]
    fn native_diff_editor_button_uses_the_existing_backend_contract() {
        let mut c = call();
        c.content = vec![ToolContent::Diff {
            path: "C:/fixture/中文.rs".into(),
            old_text: Some("old".into()),
            new_text: Some("new".into()),
            unified: None,
        }];
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        d.click(Role::Button, "run fixture");
        for _ in 0..5 {
            d.frame();
        }
        d.click(Role::Button, assets::t("open.editor"));
        let actions: Vec<_> = d
            .app
            .0
            .product
            .pending
            .values()
            .filter_map(|pending| match pending {
                Pending::Action { method, params, .. } => Some((*method, params.clone())),
                _ => None,
            })
            .collect();
        assert!(
            actions
                .iter()
                .any(|(method, params)| *method == "workspace.openExternal"
                    && params["cwd"] == "C:/fixture"
                    && params["path"] == "C:/fixture/中文.rs"
                    && params["target"] == "editor"),
            "{actions:?}; {:?}",
            d.node(Role::Button, assets::t("open.editor")).bounds()
        );
    }
    #[test]
    fn large_tool_output_keeps_a_virtual_visible_text_window() {
        let mut c = call();
        c.content = vec![ToolContent::Terminal {
            command: None,
            cwd: None,
            output: (0..30000).map(|i| format!("line {i}\n")).collect(),
            output_deferred: None,
            exit_code: Some(0),
        }];
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
        d.click(Role::Button, "run fixture");
        assert!(d.nodes().len() < 240);
        d.app.0.timeline.delta("tool", "new tail\n");
        d.frame();
        assert!(d.nodes().len() < 240);
    }
    #[test]
    fn inline_and_raw_dialog_can_share_a_tool_without_continuous_repaint() {
        let mut c = call();
        c.content = vec![ToolContent::Terminal {
            command: Some("echo fixture".into()),
            cwd: None,
            output: "long word ".repeat(80),
            output_deferred: None,
            exit_code: Some(0),
        }];
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 1200., 1000.);
        d.click(Role::Button, "run fixture");
        d.app.0.product.raw_open = true;
        d.app.0.product.raw.loading = true;
        d.frame();
        d.frame();
        let raw = d
            .nodes()
            .into_iter()
            .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some("run fixture"))
            .unwrap()
            .1;
        d.click_node(&raw);
        for _ in 0..8 {
            d.frame();
        }
        assert!(d.app.0.product.tool_disclosures["tool"].expanded);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value() == Some("echo fixture"))
        );
        let nodes = d.nodes();
        let header = nodes
            .iter()
            .rfind(|(_, n)| n.role() == Role::Button && n.label() == Some("run fixture"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let command = nodes
            .iter()
            .rfind(|(_, n)| n.value() == Some("echo fixture"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(
            command.y0 >= header.y1,
            "raw body must follow its header: {header:?}, {command:?}"
        );
        // The hover highlight under the pointer fades in over 120 ms, and its tooltip then
        // fades in over 160 ms; let both settle.
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            d.frame();
        }
        for _ in 0..3 {
            assert!(!d.frame().repaint);
        }
    }
    #[test]
    fn raw_entry_clock_copy_control_and_text_are_stacked_vertically() {
        let mut f = fixture(call());
        f.0.timeline = crate::timeline::Timeline::default();
        f.0.product.raw.receive(arco_proto::rpc::ThreadRawResult {
            entries: vec![arco_proto::RawEntry {
                ts: 1000000,
                direction: arco_proto::RawDirection::Received,
                text: "first raw line\n中文尾行".into(),
            }],
            cursor: None,
            append: Some(false),
            prefix_len: None,
            retained: Some(2000),
        });
        f.0.product.raw.loading = true;
        f.0.product.raw_open = true;
        let mut d = crate::test_driver::Driver::with_size(f, 1000., 900.);
        for _ in 0..5 {
            d.frame();
        }
        let nodes = d.nodes();
        let bounds = |text: &str| {
            nodes
                .iter()
                .find(|(_, n)| n.value().or_else(|| n.label()) == Some(text))
                .unwrap()
                .1
                .bounds()
                .unwrap()
        };
        let clock = bounds(&crate::tool_log::clock(1000000));
        let copy = d
            .node(Role::Button, assets::t("common.copy"))
            .bounds()
            .unwrap();
        let first = bounds("first raw line");
        assert!(
            copy.y0 >= clock.y1 && first.y0 >= copy.y1,
            "{clock:?} {copy:?} {first:?}"
        );
    }
    #[test]
    fn late_deferred_receipts_do_not_revert_new_status_or_live_output() {
        for update in [false, true] {
            let mut c = call();
            c.status = ToolStatus::InProgress;
            let old = c.clone();
            let mut d = crate::test_driver::Driver::with_size(fixture(c), 1000., 720.);
            d.click(Role::Button, "run fixture");
            let request = d.app.0.product.next;
            if update {
                let mut newer = old.clone();
                newer.status = ToolStatus::Completed;
                newer.title = "new title".into();
                d.app.0.timeline.set(Item {
                    id: "tool".into(),
                    ordinal: 1,
                    ts: None,
                    turn_id: None,
                    kind: ItemKind::ToolCall(newer),
                });
            } else {
                d.app.0.timeline.delta("tool", "live tail");
            }
            d.app.0.receive_reply(request,json!({"items":[{"id":"tool","ordinal":1,"ts":null,"turnId":null,"type":"tool_call","callId":"call","kind":"execute","name":"shell","title":"old title","status":"pending","input":null,"output":null,"content":[],"locations":[],"childThreadIds":[]}],"hasMore":false}));
            let t = &d.app.0.timeline.tools["tool"].call;
            if update {
                assert_eq!(t.status, ToolStatus::Completed);
                assert_eq!(t.title, "new title");
            } else {
                assert!(
                    matches!(&t.content[0],ToolContent::Terminal {output,..} if output=="live tail")
                );
            }
            assert!(matches!(
                d.app.0.product.tool_loads.get("tool"),
                Some(ToolLoad::Failed(_))
            ));
        }
    }
    #[test]
    fn tool_caption_has_visible_foreground_in_both_default_appearances() {
        for appearance in ["light", "dark"] {
            let mut f = fixture(call());
            f.0.product.prefs["theme"] = json!(appearance);
            let d = crate::test_driver::Driver::with_size(f, 1000., 720.);
            let rect = d.node(Role::Button, "run fixture").bounds().unwrap();
            let frame = d.r.snapshot();
            let mut ink = 0;
            for y in rect.y0.max(0.) as u32..(rect.y1 as u32).min(frame.height) {
                for x in (rect.x0 + 30.).max(0.) as u32..((rect.x0 + 130.) as u32).min(frame.width)
                {
                    let p = frame.pixels[(y * frame.width + x) as usize];
                    let l = ((p >> 16) & 255) + ((p >> 8) & 255) + (p & 255);
                    if appearance == "light" && l < 450 || appearance == "dark" && l > 300 {
                        ink += 1;
                    }
                }
            }
            assert!(ink > 70, "{appearance} caption not visible: {ink}");
        }
    }
    #[test]
    fn completed_unobserved_turns_do_not_animate_stale_running_steps() {
        assert!(!is_running(ToolStatus::InProgress, 1, Some(2)));
        assert!(!is_running(ToolStatus::InProgress, 2, Some(2)));
        assert!(is_running(ToolStatus::InProgress, 3, Some(2)));
        assert!(is_running(ToolStatus::InProgress, 1, None));
        assert!(!is_running(ToolStatus::Completed, 3, None));
        let mut timeline = crate::timeline::Timeline::default();
        for ordinal in [100, 20] {
            timeline.set(Item {
                id: format!("end{ordinal}"),
                ordinal,
                ts: None,
                turn_id: None,
                kind: ItemKind::TurnEnd {
                    stop_reason: arco_proto::StopReason::EndTurn,
                    usage: None,
                    duration_ms: None,
                },
            });
        }
        assert_eq!(timeline.last_end, Some(100));
    }
    #[test]
    fn full_deferred_output_replaces_only_an_unchanged_tool() {
        let mut d = crate::test_driver::Driver::with_size(fixture(call()), 1000., 720.);
        d.click(Role::Button, "run fixture");
        let request = d.app.0.product.next;
        let mut c = call();
        c.content = vec![ToolContent::Terminal {
            command: None,
            cwd: None,
            output: "loaded fixture output".into(),
            output_deferred: None,
            exit_code: Some(0),
        }];
        let item = Item {
            id: "tool".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: ItemKind::ToolCall(c),
        };
        d.app
            .0
            .receive_reply(request, json!({"items":[item],"hasMore":false}));
        d.frame();
        assert!(!d.app.0.product.tool_loads.contains_key("tool"));
        assert_eq!(pending(&d.app.0), 0);
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value() == Some("loaded fixture output"))
        );
    }
    #[test]
    fn long_tool_headers_fit_narrow_columns_without_losing_their_accessible_name() {
        let mut c = call();
        c.title = "very long tool command with 中文🙂 ".repeat(100);
        let title = c.title.clone();
        let mut d = crate::test_driver::Driver::with_size(fixture(c), 640., 720.);
        for scale in [1., 1.5] {
            d.ctx.set_text_scale(cpui::TextScale::Fixed(scale));
            d.frame();
            let bounds = d.node(Role::Button, &title).bounds().unwrap();
            assert!(
                bounds.x0 >= 0. && bounds.x1 <= 640.,
                "caption overflow at {scale}: {bounds:?}"
            );
        }
    }
}

/// The original's working row: a spinner and the turn's running time, until the first thought,
/// tool or answer shows its own progress.
pub(crate) fn working(ui: &mut Ui<'_>, inset: f32, since: std::time::Instant) {
    let elapsed = since.elapsed();
    let label = assets::t("item.working").replace(
        "{duration}",
        &crate::history_actions::format_duration(elapsed.as_millis() as u64),
    );
    ui.column()
        .w_fill()
        .pl(inset + 20.)
        .pr(inset + 24.)
        .pt(8)
        .children(|ui| {
            crate::work_header::Header {
                hint: None,
                name: &label,
                shown: &label,
                icon: "loader-circle",
                spinning: true,
                icon_color: crate::work_header::token("iconMuted"),
                expanded: None,
                clock: None,
            }
            .show(
                ui,
                |ui| {
                    ui.text(&label)
                        .text_size(14.)
                        .line_height(22.75)
                        .tabular_nums(true)
                        .text_color(crate::work_header::token("secondaryLabel"))
                        .w_fill()
                        .truncate();
                },
                |_| {},
            );
        });
    // The label counts whole seconds; wake when the next one starts.
    let next = 1000 - u64::from(elapsed.subsec_millis());
    ui.request_repaint_after(std::time::Duration::from_millis(next));
}
fn counted(n: usize, single: &'static str, multiple: &'static str) -> String {
    assets::t(if n == 1 { single } else { multiple }).replace("{n}", &n.to_string())
}
pub(crate) fn group(
    ui: &mut Ui<'_>,
    expanded: bool,
    live: bool,
    stats: crate::work_projection::Totals,
) -> bool {
    let muted = crate::work_header::token("secondaryLabel");
    let error = crate::work_header::token("errorForeground");
    let addition = crate::work_header::token("diffAdditionForeground");
    let deletion = crate::work_header::token("diffDeletionForeground");
    let mut parts = vec![(
        if live {
            counted(stats.items, "group.completedOne", "group.completed")
        } else {
            counted(stats.items, "group.workedOne", "group.worked")
        },
        muted,
        false,
    )];
    if stats.failed > 0 {
        parts.push((
            format!(
                " · {}",
                counted(stats.failed, "group.failedOne", "group.failed")
            ),
            error,
            false,
        ));
    }
    if !live {
        if stats.read > 0 {
            parts.push((
                format!(" · {}", counted(stats.read, "group.readOne", "group.read")),
                muted,
                false,
            ));
        }
        if stats.edits > 0 {
            parts.push((
                format!(
                    " · {}",
                    counted(stats.edits, "group.editedOne", "group.edited")
                ),
                muted,
                false,
            ));
            if stats.additions + stats.deletions > 0 {
                parts.push((" (".into(), muted, true));
                parts.push((format!("+{}", stats.additions), addition, true));
                parts.push((" ".into(), muted, true));
                parts.push((format!("−{}", stats.deletions), deletion, true));
                parts.push((")".into(), muted, true));
            }
        }
        for (n, single, multiple) in [
            (stats.commands, "group.ranOne", "group.ran"),
            (stats.web, "group.webOne", "group.web"),
        ] {
            if n > 0 {
                parts.push((format!(" · {}", counted(n, single, multiple)), muted, false));
            }
        }
    }
    let label = parts.iter().map(|p| p.0.as_str()).collect::<String>();
    crate::work_header::Header {
        hint: None,
        name: &label,
        shown: &label,
        icon: if stats.commands > 0 {
            "square-terminal"
        } else if stats.edits > 0 {
            "file-pen"
        } else if stats.web > 0 {
            "globe"
        } else {
            "layers"
        },
        spinning: false,
        icon_color: crate::work_header::token(if stats.failed > 0 {
            "error"
        } else {
            "iconMuted"
        }),
        expanded: Some(expanded),
        clock: None,
    }
    .summary(ui, |ui| {
        ui.rich_text::<()>(|rich| {
            for (text, color, mono) in &parts {
                let span = rich.text(text).text_color(*color);
                if *mono {
                    span.mono().text_size(12.).tabular_nums(true);
                }
            }
        })
        .text_size(14.)
        .line_height(22.75)
        .w_fill()
        .truncate();
    })
    .clicked()
}
