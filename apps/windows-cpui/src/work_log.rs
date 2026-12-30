use crate::{application::ToolLoad, assets, inline_images::Opening, tool_log::Tool};
use arco_proto::{ThreadSummary, ToolContent, ToolKind, ToolStatus};
use cpui::Ui;
use std::{collections::HashMap, rc::Rc};
mod cards;
mod children;
mod pictures;
mod tool_header;
pub(crate) mod words;
#[derive(Default)]
pub(crate) struct Disclosure {
    pub expanded: bool,
    pub raw: bool,
}
#[derive(Default)]
pub(crate) struct BodyResult {
    pub picture: Option<Opening>,
    pub open_file: Option<String>,
    pub load: bool,
}

fn completion_placeholder(call: &arco_proto::ToolCall) -> bool {
    call.status == ToolStatus::Completed
        && matches!(call.kind, ToolKind::Mcp | ToolKind::Fetch)
        && matches!(call.content.as_slice(), [ToolContent::Text { text }] if text.trim() == "Action completed.")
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
    let left_out = tool.left_out_images();
    if left_out
        || tool.call.content.iter().any(|c| {
            matches!(
                c,
                ToolContent::Terminal {
                    output_deferred: Some(true),
                    ..
                }
            )
        })
    {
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
    // Drawing an image takes its data out of the call, and here there is none yet.
    if left_out {
        return result;
    }
    let shown = if raw {
        tool.show(ui, group, options)
    } else if !completion_placeholder(&tool.call) {
        tool.show_content(ui, group, false, options)
    } else {
        return result;
    };
    result.picture = shown.picture;
    result.open_file = shown.open_file;
    result
}

pub(crate) struct Tools<'a> {
    pub tools: &'a mut HashMap<String, Tool>,
    pub rows: &'a imbl::Vector<(u64, String)>,
    pub summary_revision: u64,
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
    pub chosen: &'a mut Option<crate::child::Action>,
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
        step: bool,
    ) -> Option<Opening> {
        let ordinal = self.rows[at].0;
        let id = &self.rows[at].1;
        let tool = self.tools.get(id)?;
        if crate::inline_images::is_image_tool(&tool.call) {
            let running = is_running(tool.call.status, ordinal, self.unobserved_before);
            return self.picture_step(ui, tool, ordinal, (running, step), images);
        }
        let tool = self.tools.get_mut(id)?;
        let state = if let Some(state) = self.disclosures.get_mut(id) {
            state
        } else {
            self.disclosures.entry(id.clone()).or_default()
        };
        let running = is_running(tool.call.status, ordinal, self.unobserved_before);
        let picture = crate::work_header::step_card(ui, state.expanded, |ui| {
            // The session that a step starts has the step's name, and its own line says how it goes.
            let details = !crate::child::is_start(&tool.call)
                && tool_header::toggle(ui, tool, projection, ordinal, (running, step), state);
            let mut picture = None;
            if details {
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
                    state,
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
            picture
        });
        if tool.call.child_thread_ids.is_empty() {
            return picture;
        }
        let tool = &self.tools[id];
        let links = self.links(ordinal, projection);
        let mut chosen = None;
        if step {
            // In a card of steps its line starts where the others do.
            let inset = crate::work_header::STEP_INSET;
            let row = ui.column().w_fill().px(inset);
            row.children(|ui| links.show(ui, tool, running, &mut chosen));
        } else {
            links.show(ui, tool, running, &mut chosen);
        }
        if chosen.is_some() {
            *self.chosen = chosen;
        }
        picture
    }

    fn links<'b>(
        &'b self,
        ordinal: u64,
        projection: &'b crate::work_projection::Projection,
    ) -> children::Links<'b> {
        children::Links {
            parent: self.selected,
            settled: self.unobserved_before.is_some_and(|end| ordinal <= end),
            projection,
            catalog: self.catalog,
            catalog_ids: self.catalog_ids,
            agents: self.agents,
            active_child: self.active_child,
        }
    }
}
#[path = "work_log/tests.rs"]
#[cfg(all(test, windows))]
mod tests;

/// What the running turn does now.
pub(crate) struct Now {
    pub text: String,
    pub detail: String,
    /// The step to open, if it has more to show.
    pub step: Option<u64>,
}

/// The turn's own line above the composer: what the agent does now, and for how long the turn has
/// run. Its mark is the only one that moves in the conversation. Returns whether the reader wants
/// to see the step itself.
pub(crate) fn working(ui: &mut Ui<'_>, inset: f32, since: std::time::Instant, now: &Now) -> bool {
    use crate::work_header::RAIL;
    // As wide as the mark of the agent above its answer, whose name starts where this line does.
    const MARK: f32 = 24.;
    const GAP: f32 = 8.;
    let elapsed = since.elapsed();
    let seconds = elapsed.as_secs();
    let time = ui.local(("working", seconds), || {
        Rc::new(format!(
            "·  {}",
            crate::history_actions::format_duration(seconds * 1000)
        ))
    });
    let theme = ui.theme();
    let scale = theme.text_scale;
    let line = |ui: &mut Ui<'_>, hot: bool| {
        // The time stays beside a long name.
        let room = (ui.available_width() - (MARK + GAP + 96.) * scale).max(64.);
        let name = if now.detail.is_empty() { 1. } else { 0.6 };
        ui.row()
            .w_fill()
            .h(WORKING * scale)
            .items_center()
            .gap(GAP * scale)
            .children(|ui| {
                let mark = ui.row().size(MARK * scale, MARK * scale).center();
                mark.children(|ui| crate::activity::working(ui, RAIL * scale));
                ui.row().max_w(room * name).children(|ui| {
                    ui.text(&now.text)
                        .font_medium()
                        .text_size(13.)
                        .text_color(if hot {
                            theme.foreground
                        } else {
                            theme.foreground.mix(theme.muted_foreground, 0.28)
                        })
                        .truncate();
                });
                if !now.detail.is_empty() {
                    ui.row().max_w(room * (1. - name)).children(|ui| {
                        ui.text(&now.detail).text_size(12.5).muted().truncate();
                    });
                }
                ui.text(time.as_str())
                    .text_size(12.5)
                    .tabular_nums(true)
                    .muted();
            });
    };
    let mut open = false;
    ui.column()
        .w_fill()
        .pl(inset + crate::conversation_view::ROW_PAD)
        .pr(inset + crate::conversation_view::ROW_PAD)
        .children(|ui| {
            if now.step.is_none() {
                line(ui, false);
                return;
            }
            let row = ui.action_row(&now.text, None, |ui, row| {
                line(ui, row.hovered() || row.focused());
            });
            let detail = now.detail.as_str();
            ui.aria_description(&row, format!("{detail} {}", time.as_str()).trim());
            open = row.clicked();
        });
    ui.request_repaint_after(std::time::Duration::from_millis(
        1000 - u64::from(elapsed.subsec_millis()),
    ));
    open
}

/// How tall that line is.
pub(crate) const WORKING: f32 = 34.;

fn counted(n: usize, single: &'static str, multiple: &'static str) -> String {
    assets::t(if n == 1 { single } else { multiple }).replace("{n}", &n.to_string())
}

/// One line for a run of steps, which says what they did. `single` names the only step of a kind.
pub(crate) fn group(
    ui: &mut Ui<'_>,
    expanded: bool,
    live: bool,
    stats: crate::work_projection::Totals,
    revision: u64,
    single: impl Fn(usize) -> Option<String>,
) -> bool {
    // A file or command can change without changing its count. Count-only rows
    // stay cached even when tools elsewhere in the conversation change.
    let named = stats.read == 1 || stats.edits == 1 || stats.commands == 1;
    let key = (
        "work-summary",
        assets::current_language(),
        live,
        stats,
        named.then_some(revision),
    );
    let summary = ui.local(key, || Rc::new(Summary::new(live, stats, single)));
    crate::work_header::Header {
        hint: None,
        name: &summary.label,
        icon: None,
        expanded: Some(expanded),
        clock: None,
    }
    .show_step(ui, true, 0., |ui, ink| summary.show(ui, ink), |_| {})
    .clicked()
}

struct Summary {
    /// What a screen reader hears, with the number of steps.
    label: String,
    title: String,
    parts: Vec<words::Part>,
    /// The group only thought.
    thoughts: bool,
    failure: Option<String>,
}

impl Summary {
    fn new(
        live: bool,
        stats: crate::work_projection::Totals,
        single: impl Fn(usize) -> Option<String>,
    ) -> Self {
        let title = if live {
            counted(stats.items, "group.completedOne", "group.completed")
        } else {
            counted(stats.items, "group.workedOne", "group.worked")
        };
        let failure =
            (stats.failed > 0).then(|| counted(stats.failed, "group.failedOne", "group.failed"));
        let parts = words::parts(stats, single);
        let mut label = title.clone();
        if let Some(text) = &failure {
            label.push_str(" · ");
            label.push_str(text);
        }
        for part in &parts {
            label.push_str(" · ");
            label.push_str(&part.text);
            if let Some((plus, minus)) = &part.changes {
                label.push_str(&format!(" ({plus} {minus})"));
            }
        }
        let thoughts = stats.thoughts == stats.items;
        let title = if thoughts {
            assets::t("item.thought").to_owned()
        } else {
            title
        };
        Self {
            label,
            title,
            parts,
            thoughts,
            failure,
        }
    }

    fn show(&self, ui: &mut Ui<'_>, ink: cpui::Color) {
        let theme = ui.theme();
        let quiet = theme.muted_foreground;
        // Steps that no part counts, such as thoughts, go by their number.
        let other = if self.thoughts { "sparkles" } else { "wrench" };
        let names = self.parts.iter().map(|part| part.icon);
        let names = names.chain(self.parts.is_empty().then_some(other));
        let side = 14. * theme.text_scale;
        let icons = names.map(|name| assets::icon_color_at(ui, name, false, quiet, side));
        let icons = icons.collect::<Vec<_>>();
        ui.rich_text::<()>(|rich| {
            let mark = |rich: &mut cpui::RichTextUi<'_, '_, ()>, at: usize| {
                // A word joiner holds the icon and copies as nothing visible.
                rich.inline_image("\u{2060}", &icons[at], side, side, side * 0.82);
                rich.text("  ");
            };
            if self.parts.is_empty() {
                mark(rich, 0);
                rich.text(&self.title);
            }
            for (at, part) in self.parts.iter().enumerate() {
                if at > 0 {
                    rich.text("     ");
                }
                mark(rich, at);
                rich.text(&part.text);
                if let Some((plus, minus)) = &part.changes {
                    rich.text("  ");
                    rich.text(plus)
                        .tabular_nums(true)
                        .text_color(crate::work_header::token("diffAdditionForeground"));
                    rich.text(" ");
                    rich.text(minus)
                        .tabular_nums(true)
                        .text_color(crate::work_header::token("diffDeletionForeground"));
                }
            }
            if let Some(failed) = &self.failure {
                rich.text("     ");
                rich.text(failed)
                    .text_color(crate::work_header::token("errorForeground"));
            }
        })
        .text_size(13.)
        .line_height(20.)
        .text_color(ink)
        .truncate();
    }
}
