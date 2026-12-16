use crate::{application::ToolLoad, assets, document::Picture, tool_log::Tool};
use arco_proto::{ThreadSummary, ToolContent, ToolKind, ToolStatus};
use cpui::Ui;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
mod children;
mod tool_header;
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
        let state = if let Some(state) = self.disclosures.get_mut(id) {
            state
        } else {
            self.disclosures.entry(id.clone()).or_default()
        };
        let running = is_running(tool.call.status, ordinal, self.unobserved_before);
        let details = tool_header::toggle(ui, tool, projection, ordinal, running, state);
        let mut picture = None;
        if let Some((kind, command)) = details {
            let result = tool_header::details(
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
                (state, kind, command),
            );
            if result.load {
                self.loads.insert(id.clone(), ToolLoad::Loading);
                self.requests.push((id.clone(), ordinal, tool.revision));
            }
            picture = result.picture;
            if result.open_file.is_some() {
                *self.open_file = result.open_file;
            }
        }
        Self::show_children(
            ui,
            tool,
            running,
            children::Links {
                catalog: self.catalog,
                catalog_ids: self.catalog_ids,
                agents: self.agents,
                active_child: self.active_child,
                navigate: self.navigate,
            },
        );
        picture
    }

    fn show_children(ui: &mut Ui<'_>, tool: &Tool, running: bool, mut links: children::Links<'_>) {
        if !tool.call.child_thread_ids.is_empty() {
            links.show(ui, tool, running);
        }
    }
}
#[path = "work_log/tests.rs"]
#[cfg(all(test, windows))]
mod tests;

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
    let parts = summary_parts(live, stats);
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

type SummaryPart = (String, cpui::Color, bool);
fn summary_parts(live: bool, stats: crate::work_projection::Totals) -> Vec<SummaryPart> {
    let muted = crate::work_header::token("secondaryLabel");
    let error = crate::work_header::token("errorForeground");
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
        append_details(&mut parts, stats, muted);
    }
    parts
}
fn append_details(
    parts: &mut Vec<SummaryPart>,
    stats: crate::work_projection::Totals,
    muted: cpui::Color,
) {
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
            let addition = crate::work_header::token("diffAdditionForeground");
            let deletion = crate::work_header::token("diffDeletionForeground");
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
