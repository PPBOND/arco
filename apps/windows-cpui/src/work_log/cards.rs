//! The agents that work for a conversation, as cards. Those that started one after the other stand
//! in a grid.
use super::*;
use crate::child::Outcome;

impl Tools<'_> {
    /// Whether this step started an agent that Arco runs.
    pub(crate) fn is_card(&self, ordinal: u64) -> bool {
        let at = self.at(ordinal).map(|(at, _)| at);
        let tool = at.and_then(|at| self.tools.get(&self.rows[at].1));
        tool.is_some_and(|tool| {
            tool.call.name.as_deref() == Some(arco_proto::START_CHILD_TOOL)
                && crate::child::is_start(&tool.call)
        })
    }

    pub(crate) fn cards(
        &mut self,
        ui: &mut Ui<'_>,
        steps: &[u64],
        projection: &crate::work_projection::Projection,
    ) {
        let mut cards = Vec::new();
        // While the conversation itself works, its own mark moves.
        let parent = self.catalog_ids.get(self.selected);
        let parent = parent.and_then(|at| self.catalog.get(*at));
        let mut still = crate::work_projection::at_work(parent);
        for ordinal in steps {
            let Some((at, status)) = self.at(*ordinal) else {
                continue;
            };
            let Some(tool) = self.tools.get(&self.rows[at].1) else {
                continue;
            };
            let running = is_running(status, *ordinal, self.unobserved_before);
            let links = self.links(*ordinal, projection);
            for child in &tool.call.child_thread_ids {
                let mut who = links.who(child, tool, running);
                // The list of sessions can come in later than the step.
                if who.summary.is_none() && !tool.call.title.trim().is_empty() {
                    who.title = tool.call.title.trim();
                }
                // One that has yet to start has no session that says which agent it is.
                if who.agent.0 == "starting" {
                    let name = asked(&tool.call, "agent").unwrap_or_default();
                    let agent = self.agents.iter().find(|agent| {
                        agent.id.eq_ignore_ascii_case(name) || agent.name.eq_ignore_ascii_case(name)
                    });
                    who.agent = agent.map_or(("", name), |agent| (&agent.id, &agent.name));
                }
                let runs_on = runs_on(who.summary, &tool.call);
                let moves = !still && who.outcome == Some(Outcome::Running);
                still |= moves;
                let active = self.active_child == Some(child.as_str());
                let card = Card {
                    who,
                    runs_on,
                    active,
                    moves,
                };
                cards.push((child, card, &tool.call));
            }
        }
        let scale = ui.theme().text_scale;
        let room = ui.available_width();
        // The columns do not depend on the number of agents, so another one moves none.
        let columns = ((room + GAP) / (NARROWEST * scale + GAP)).floor();
        let columns = columns.clamp(1., 3.) as usize;
        let width = ((room - GAP * (columns - 1) as f32) / columns as f32).floor();
        let width = width.min(WIDEST * scale);
        let mut chosen = None;
        ui.column().w_fill().py(6).gap(GAP).children(|ui| {
            for line in cards.chunks(columns) {
                ui.row().w_fill().gap(GAP).children(|ui| {
                    for (child, card, call) in line {
                        if let Some(asked) = ui.key(child, |ui| card.show(ui, width, call)) {
                            chosen = Some(asked.of((*child).clone()));
                        }
                    }
                });
            }
        });
        if chosen.is_some() {
            *self.chosen = chosen;
        }
    }
}

/// What the user did with a card.
enum Asked {
    Open,
    Stop,
    Preview,
}

impl Asked {
    fn of(self, child: String) -> crate::child::Action {
        match self {
            Self::Open => crate::child::Action::Open(child),
            Self::Stop => crate::child::Action::Stop(child),
            Self::Preview => crate::child::Action::Preview(child),
        }
    }
}

/// What the task of a child says under this key.
fn asked<'a>(call: &'a arco_proto::ToolCall, key: &str) -> Option<&'a str> {
    let input = call.input.as_ref()?;
    let nested = ["arguments", "args", "input"].map(|part| &input[part][key]);
    let mut said = std::iter::once(&input[key]).chain(nested);
    let said = said.find_map(|value| value.as_str())?.trim();
    (!said.is_empty()).then_some(said)
}

/// The model and the effort of a child. The task has them as people call them, and the session has
/// the ID of the model that it really runs on.
fn runs_on(summary: Option<&ThreadSummary>, call: &arco_proto::ToolCall) -> String {
    let plain = |name: &str| {
        let name = name.chars().filter(|c| c.is_alphanumeric());
        name.flat_map(char::to_lowercase).collect::<String>()
    };
    let used = summary.and_then(|summary| summary.model.as_deref());
    let model = match (asked(call, "model"), used.filter(|used| !used.is_empty())) {
        (Some(asked), Some(used)) if !plain(used).contains(&plain(asked)) => used,
        (Some(asked), _) => asked,
        (None, used) => used.unwrap_or_default(),
    };
    let effort = asked(call, "effort").map(crate::chat::capitalized);
    let parts = [model.to_owned(), effort.unwrap_or_default()];
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(" · ")
}

/// An agent that works for this conversation: who it is, what it runs on, and below that its task or
/// how its last answer begins. The steps of its work stay in its own session. The card always has
/// the same height, so an answer that comes in moves nothing that somebody reads.
struct Card<'a> {
    who: super::children::Who<'a>,
    runs_on: String,
    active: bool,
    /// Its mark turns, for all that work here.
    moves: bool,
}

/// How much of a task the card reads. It shows three lines.
const TASK_CHARS: usize = 400;
/// Agents that work at the same time stand beside each other as soon as each has this room.
const NARROWEST: f32 = 300.;
/// A card alone in a line keeps its shape instead of turning into a strip.
const WIDEST: f32 = 400.;
const GAP: f32 = 12.;
const CARD_PAD: f32 = 14.;
const LINES: u32 = 3;
const LINE: f32 = 21.;

impl Card<'_> {
    fn show(&self, ui: &mut Ui<'_>, width: f32, call: &arco_proto::ToolCall) -> Option<Asked> {
        let theme = ui.theme();
        let edge = if self.active {
            theme.accent.alpha(0.5)
        } else {
            theme
                .foreground
                .alpha(if theme.is_dark() { 0.13 } else { 0.1 })
        };
        let (words, kind) = self.words(ui, call);
        let mut asked = None;
        let open = assets::t("drawer.openFull");
        let name = format!("{} · {} · {open}", self.who.title, self.who.agent.1);
        let card = ui.column().w(width).gap(0).rounded(14);
        let card = card.border(1, edge).bg(theme.surface);
        card.children(|ui| {
            let mut round = theme;
            round.radius = 14.;
            let mut state = None;
            let row = ui.with_theme(round, |ui| {
                ui.action_row(name, Some(self.active), |ui, row| {
                    let lit = row.hovered() || row.focused();
                    let body = ui.column().w_fill().gap(0).px(CARD_PAD).pt(CARD_PAD);
                    body.children(|ui| {
                        state = self.head(ui, call);
                        self.body(ui, (&words, kind), lit);
                    });
                })
            });
            let said = [state.unwrap_or_default(), &self.runs_on, &words];
            let said = said.into_iter().filter(|said| !said.is_empty());
            ui.aria_description(&row, said.collect::<Vec<_>>().join(" · "));
            if row.clicked() {
                asked = Some(Asked::Open);
            }
            self.foot(ui, &mut asked);
        });
        asked
    }

    /// Who works, on what, and how that goes. Returns the state in words.
    fn head(&self, ui: &mut Ui<'_>, call: &arco_proto::ToolCall) -> Option<&'static str> {
        const TILE: f32 = 34.;
        let theme = ui.theme();
        let scale = theme.text_scale;
        let tile = TILE * scale;
        // The state keeps its place beside a long name.
        let label = self.who.outcome.map_or("", crate::child::outcome_name);
        let font = cpui::Font::ui(theme.text_size(12.)).weight(cpui::FontWeight::MEDIUM);
        let label = ui.font_system().measure(font, label).ceil() + 2.;
        let pill = label + 14. + 5. + 7. + 10.;
        let room = (ui.available_width() - tile - 2. * 10. - pill).max(48.);
        let mut state = None;
        let row = ui.row().w_fill().gap(10).items_center();
        row.children(|ui| {
            let side = 18. * scale;
            let mark = assets::icon_color_at(ui, self.who.agent.0, true, theme.foreground, side);
            let square = ui.row().size(tile, tile).rounded(10).center();
            let square = square.bg(theme.foreground.alpha(0.04));
            square
                .border(1, theme.foreground.alpha(0.05))
                .children(|ui| {
                    ui.image(&mark).size(side, side);
                });
            ui.column().w(room).gap(0).children(|ui| {
                let name = ui.text(self.who.agent.1).text_size(14.).font_semibold();
                name.line_height(19.).w_fill().truncate();
                if !self.runs_on.is_empty() {
                    let model = ui.text(&self.runs_on).text_size(12.).muted();
                    model.line_height(15.).w_fill().truncate();
                }
            });
            if let Some(outcome) = self.who.outcome {
                state = self.state(ui, (outcome, label), call);
            }
        });
        state
    }

    fn state(
        &self,
        ui: &mut Ui<'_>,
        (outcome, width): (Outcome, f32),
        call: &arco_proto::ToolCall,
    ) -> Option<&'static str> {
        use crate::work_header::token;
        let theme = ui.theme();
        let ink = match outcome {
            Outcome::Completed => token("successForeground"),
            Outcome::Failed | Outcome::ChildError => token("errorForeground"),
            Outcome::Waiting | Outcome::CutShort | Outcome::Refused => token("warningForeground"),
            Outcome::Running | Outcome::Cancelled => theme.muted_foreground,
        };
        let why = crate::child::failure(self.who.summary);
        let pill = ui.row().h(24. * theme.text_scale).pl(7).pr(10).gap(5);
        let pill = pill.items_center().rounded(12).bg(ink.alpha(0.1));
        pill.children(|ui| {
            let label = crate::child::draw_outcome(ui, outcome, Some(call), why, !self.moves);
            if let Some(label) = label {
                let label = ui.text(label).text_size(12.).font_medium();
                label.text_color(ink).w(width).truncate();
            }
            label
        })
    }

    /// When it answered, and what the user can do with it.
    fn foot(&self, ui: &mut Ui<'_>, asked: &mut Option<Asked>) {
        let theme = ui.theme();
        let end = self
            .who
            .summary
            .and_then(|summary| summary.last_turn.as_ref());
        let end = end.filter(|_| self.who.outcome != Some(Outcome::Running));
        let row = ui.row().w_fill().h(38. * theme.text_scale).items_center();
        row.pl(CARD_PAD).pr(8).pb(4).gap(4).children(|ui| {
            if let Some(turn) = end {
                let time = ui.text(hour(turn.ended_at)).text_size(12.);
                time.tabular_nums(true).muted();
            }
            ui.spacer();
            if self.who.summary.is_some_and(crate::child::stoppable)
                && crate::child::stop_button(ui)
            {
                *asked = Some(Asked::Stop);
            }
            let mut quiet = theme;
            quiet.font_size_sm = 12.5;
            quiet.foreground = theme.foreground.mix(theme.muted_foreground, 0.5);
            quiet.muted = theme.foreground.alpha(0.06);
            quiet.radius = 8.;
            let inspect = ui.with_theme(quiet, |ui| {
                let button = ui.button(assets::t("item.inspect"));
                button.ghost().small().clicked()
            });
            if inspect {
                *asked = Some(Asked::Preview);
            }
        });
    }

    /// What the agent answered or what went wrong, and before that its task. The second value says
    /// which of them it is.
    fn words(&self, ui: &mut Ui<'_>, call: &arco_proto::ToolCall) -> (Rc<String>, Words) {
        // A moving status mark repaints even when the Markdown stays the same.
        let mut excerpt = |text: &str| {
            ui.local(("child-excerpt", text), || {
                Rc::new(crate::child::excerpt(text))
            })
        };
        let preview = self
            .who
            .summary
            .and_then(|summary| summary.preview.as_deref());
        if matches!(
            self.who.outcome,
            Some(Outcome::Completed | Outcome::CutShort)
        ) && let Some(answer) = preview.map(&mut excerpt).filter(|text| !text.is_empty())
        {
            return (answer, Words::Answer);
        }
        let failed = matches!(
            self.who.outcome,
            Some(Outcome::Failed | Outcome::ChildError)
        );
        if let Some(why) = crate::child::failure(self.who.summary).filter(|_| failed) {
            let reason = ui.local(("child-failure", why), || Rc::new(why.to_owned()));
            return (reason, Words::Failure);
        }
        let task = asked(call, "prompt").unwrap_or_default();
        let end = task
            .char_indices()
            .nth(TASK_CHARS)
            .map_or(task.len(), |(at, _)| at);
        (excerpt(&task[..end]), Words::Task)
    }

    /// The name of the session and the beginning of these words.
    fn body(&self, ui: &mut Ui<'_>, (words, kind): (&str, Words), lit: bool) {
        use crate::work_header::token;
        let theme = ui.theme();
        ui.column().w_fill().pt(12).gap(4).children(|ui| {
            let title = ui.text(self.who.title).text_size(13.5).font_medium();
            let ink = if lit {
                token("infoForeground")
            } else {
                theme.foreground
            };
            title.line_height(20.).text_color(ink).w_fill().truncate();
            let height = LINES as f32 * LINE * theme.text_scale;
            ui.column().w_fill().h(height).children(|ui| {
                if words.is_empty() {
                    return;
                }
                let color = match kind {
                    Words::Answer => theme.foreground.mix(theme.background, 0.24),
                    Words::Failure => token("errorForeground"),
                    Words::Task => theme.muted_foreground,
                };
                let text = ui.text(words).text_size(13.).line_height(LINE);
                text.text_color(color).w_fill().line_clamp(LINES);
            });
        });
    }
}

#[derive(Clone, Copy)]
enum Words {
    Answer,
    Failure,
    Task,
}

/// When an answer came: the time of day, or how long ago that was after a day.
fn hour(ts: i64) -> String {
    let now = crate::wall_time::now_ms();
    #[cfg(windows)]
    if now.saturating_sub(ts) < 24 * 3_600_000
        && let Some(local) = crate::tool_log::local_time(ts)
    {
        return format!("{:02}:{:02}", local.wHour, local.wMinute);
    }
    let language = serde_json::json!({"language": assets::current_language()});
    crate::child::relative_time(ts, now, &language)
}
