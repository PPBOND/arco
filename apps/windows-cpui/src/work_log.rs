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
    pub navigate: &'a mut Option<crate::child::Navigation>,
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
    pub(crate) fn at(&self, ordinal: u64) -> Option<(usize, ToolStatus)> {
        let at = self
            .rows
            .binary_search_by(|(order, _)| order.cmp(&ordinal))
            .ok()?;
        Some((at, self.tools.get(&self.rows[at].1)?.call.status))
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        at: usize,
        projection: &crate::work_projection::Projection,
        images: &mut crate::inline_images::Images,
    ) -> Option<Rc<RefCell<Picture>>> {
        let ordinal = self.rows[at].0;
        let id = &self.rows[at].1;
        let tool = self.tools.get_mut(id)?;
        if crate::inline_images::is_image_tool(&tool.call) {
            return images.tool_row(ui, self.cwd, &tool.call, ordinal);
        }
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
                parent: self.selected,
                projection,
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

/// The waiting row disappears as soon as the turn has other visible progress.
pub(crate) fn working(ui: &mut Ui<'_>, inset: f32, since: std::time::Instant) {
    let elapsed = since.elapsed();
    let seconds = elapsed.as_secs();
    let lang = assets::current_language();
    let label = ui.local(("working", lang, seconds), || {
        let duration = crate::history_actions::format_duration(seconds * 1000);
        Rc::new(if lang == "zh" {
            format!("·  {duration}")
        } else {
            assets::t("item.working").replace("{duration}", &duration)
        })
    });
    let theme = ui.theme();
    let scale = theme.text_scale;
    ui.row()
        .w_fill()
        .pl(inset + 20.)
        .pr(inset + 24.)
        .pt(6)
        .min_h(32. * scale)
        .items_center()
        .gap(7. * scale)
        .children(|ui| {
            crate::work_header::running_ring(ui, 16. * scale);
            if lang == "zh" {
                ui.text("处理中")
                    .font_medium()
                    .text_size(13.)
                    .text_color(theme.foreground.mix(theme.muted_foreground, 0.28));
            }
            ui.text(label.as_str())
                .text_size(12.5)
                .tabular_nums(true)
                .muted()
                .w_fill()
                .truncate();
        });
    ui.request_repaint_after(std::time::Duration::from_millis(
        1000 - u64::from(elapsed.subsec_millis()),
    ));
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
    // Keep the spoken description and the visible counts together. CPUI drops
    // this row-local cache when the row scrolls out of the virtual window.
    let key = ("work-summary", assets::current_language(), live, stats);
    let summary = ui.local(key, || Rc::new(Summary::new(live, stats)));
    let completed = live && stats.failed == 0;
    let theme = ui.theme();
    crate::work_header::Header {
        hint: None,
        name: &summary.label,
        shown: &summary.title,
        icon: if completed { "circle-check" } else { "layers" },
        spinning: false,
        icon_color: if completed {
            crate::work_header::token("successForeground")
        } else {
            theme.muted_foreground
        },
        expanded: Some(expanded),
        clock: None,
    }
    .activity(ui, |ui| summary.counters(ui))
    .clicked()
}

struct Summary {
    title: String,
    label: String,
    failure: Option<String>,
    counts: [Option<(&'static str, String)>; 4],
    changes: Option<(String, String)>,
}

impl Summary {
    fn new(live: bool, stats: crate::work_projection::Totals) -> Self {
        let title = if live {
            counted(stats.items, "group.completedOne", "group.completed")
        } else {
            counted(stats.items, "group.workedOne", "group.worked")
        };
        let mut label = title.clone();
        let failure =
            (stats.failed > 0).then(|| counted(stats.failed, "group.failedOne", "group.failed"));
        if let Some(text) = &failure {
            label.push_str(" · ");
            label.push_str(text);
        }
        let changes = (!live && stats.edits > 0 && (stats.additions > 0 || stats.deletions > 0))
            .then(|| {
                (
                    format!("+{}", stats.additions),
                    format!("−{}", stats.deletions),
                )
            });
        let counts = [
            ("file-text", stats.read, "group.readOne", "group.read"),
            ("file-pen", stats.edits, "group.editedOne", "group.edited"),
            (
                "square-terminal",
                stats.commands,
                "group.ranOne",
                "group.ran",
            ),
            ("globe", stats.web, "group.webOne", "group.web"),
        ]
        .map(|(icon, n, single, multiple)| {
            if live || n == 0 {
                return None;
            }
            label.push_str(" · ");
            label.push_str(&counted(n, single, multiple));
            if icon == "file-pen"
                && let Some((plus, minus)) = &changes
            {
                label.push_str(&format!(" ({plus} {minus})"));
            }
            Some((icon, n.to_string()))
        });
        Self {
            title,
            label,
            failure,
            counts,
            changes,
        }
    }

    fn counters(&self, ui: &mut Ui<'_>) {
        if self.failure.is_none() && self.counts.iter().all(Option::is_none) {
            return;
        }
        let theme = ui.theme();
        let px = 14. * theme.text_scale;
        let marks = self.counts.each_ref().map(|count| {
            count.as_ref().map(|(icon, n)| {
                (
                    assets::icon_color_at(ui, icon, false, theme.muted_foreground, px),
                    n,
                    *icon,
                )
            })
        });
        ui.rich_text::<()>(|rich| {
            if let Some(failed) = &self.failure {
                let ink = crate::work_header::token("errorForeground").mix(theme.foreground, 0.16);
                rich.text(failed).text_color(ink);
            }
            for (glyph, n, icon) in marks.into_iter().flatten() {
                rich.text("   ");
                rich.inline_image("\u{2060}", &glyph, px, px, px * 0.8);
                rich.text(" ");
                rich.text(n)
                    .tabular_nums(true)
                    .text_color(theme.muted_foreground);
                if icon == "file-pen"
                    && let Some((plus, minus)) = &self.changes
                {
                    rich.text("  ");
                    rich.text(plus)
                        .text_color(crate::work_header::token("diffAdditionForeground"));
                    rich.text(" ");
                    rich.text(minus)
                        .text_color(crate::work_header::token("diffDeletionForeground"));
                }
            }
        })
        .text_size(12.5)
        .line_height(20.)
        .w_fill()
        .truncate();
    }
}
