//! Messages that the user did not write. Arco tells a conversation how turns of its child sessions
//! ended, and the agent of a conversation writes to a child that it started. Neither looks like the
//! bubble of the user, and both lead to the session that they come from.
use crate::{
    assets,
    child::{Action, Outcome, draw_outcome},
    work_header::token,
    work_log::Tools,
};
use arco_proto::{ChildTurn, ChildTurnResult, ContentBlock, MessageSource};
use cpui::Ui;

/// Room for the icon, the state and the turn beside a long name.
const BESIDE_NAME: f32 = 120.;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// Turns that ended, in place of the words in which the agent reads of them.
    News(Vec<News>),
    /// The conversation whose agent wrote the text below this.
    Parent(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct News {
    pub about: ChildTurn,
    /// What the message calls the child, for one that is gone or that never started.
    pub name: Option<String>,
}

impl Source {
    pub fn of(from: &MessageSource, content: &[ContentBlock]) -> Self {
        let children = match from {
            MessageSource::Parent { thread_id } => return Self::Parent(thread_id.clone()),
            MessageSource::Arco { children } => children,
        };
        let news = children.iter().map(|about| News {
            about: about.clone(),
            name: content.iter().find_map(|block| match block {
                ContentBlock::Text { text } => called(text, &about.thread_id),
                _ => None,
            }),
        });
        Self::News(news.collect())
    }

    pub fn bytes(&self) -> usize {
        match self {
            Self::Parent(id) => id.capacity(),
            Self::News(news) => news
                .iter()
                .map(|news| {
                    let name = news.name.as_ref().map_or(0, String::capacity);
                    size_of::<News>() + news.about.thread_id.capacity() + name
                })
                .sum(),
        }
    }
}

/// The name that a message of Arco has in quotes before the ID of a child.
fn called(text: &str, id: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (before, _) = line.split_once(id)?;
        let before = before.trim_end_matches(['(', '（', ' ']);
        let quoted = before.strip_suffix(['"', '」'])?;
        let (_, name) = quoted.split_once(['"', '「'])?;
        (!name.is_empty()).then(|| name.to_owned())
    })
}

fn outcome(result: ChildTurnResult) -> Outcome {
    match result {
        ChildTurnResult::Ended => Outcome::Completed,
        ChildTurnResult::Stopped => Outcome::Cancelled,
        ChildTurnResult::Failed => Outcome::ChildError,
    }
}

/// The agent and the title of a session, as far as they are known.
fn session<'a>(tools: &Tools<'a>, id: &'a str) -> (&'a str, Option<&'a str>) {
    let at = tools.catalog_ids.get(id);
    let summary = at.and_then(|at| tools.catalog.get(*at));
    let agent = summary.map_or_else(
        || id.split_once(':').map_or("", |(agent, _)| agent),
        |summary| summary.agent_id.as_str(),
    );
    let title = summary.map(|summary| crate::child::task_title(Some(summary), None));
    (agent, title.filter(|title| !title.is_empty()))
}

/// The mark of an agent and the name of its session.
struct Name<'a> {
    agent: &'a str,
    title: &'a str,
    /// It leads to the session, and says whether the pointer is there.
    link: Option<bool>,
}

impl Name<'_> {
    fn draw(&self, ui: &mut Ui<'_>, room: f32) {
        let theme = ui.theme();
        let mark = if self.agent.is_empty() || self.agent == "starting" {
            assets::icon_color_at(ui, "corner-down-right", false, theme.muted_foreground, 16.)
        } else {
            assets::icon_color_at(ui, self.agent, true, theme.muted_foreground, 16.)
        };
        ui.image(&mark).size(16, 16);
        ui.row().max_w(room.max(48.)).children(|ui| {
            let ink = match self.link {
                Some(true) => token("infoForeground").mix(theme.foreground, 0.35),
                Some(false) => token("infoForeground"),
                None => theme.foreground,
            };
            ui.text(self.title)
                .text_size(13.)
                .font_medium()
                .text_color(ink)
                .truncate()
                .tooltip(self.title);
        });
    }
}

/// One line for each child whose turn ended. The state is an icon, and the name opens the child.
pub(crate) fn news(ui: &mut Ui<'_>, news: &[News], tools: &mut Tools<'_>) {
    let theme = ui.theme();
    let scale = theme.text_scale;
    let widest = ui.available_width();
    ui.column()
        .max_w(widest)
        .p(3)
        .gap(0)
        .rounded(12)
        .border(1, theme.border)
        .children(|ui| {
            for (at, one) in news.iter().enumerate() {
                let id = &one.about.thread_id;
                let (agent, title) = session(tools, id);
                let known = tools.catalog_ids.contains_key(id);
                let title = title
                    .or(one.name.as_deref())
                    .unwrap_or_else(|| assets::t("drawer.child"));
                let turn = one.about.turn.filter(|turn| *turn > 1);
                let line = |ui: &mut Ui<'_>, link: Option<bool>| {
                    let row = ui.row().w_fill().min_h(30. * scale).px(8).gap(8);
                    let row = row.items_center().rounded(9);
                    let lit = if link == Some(true) { 0.05 } else { 0. };
                    row.bg(theme.foreground.alpha(lit)).children(|ui| {
                        let name = Name { agent, title, link };
                        name.draw(ui, widest - BESIDE_NAME * scale);
                        let state = draw_outcome(ui, outcome(one.about.result), None, None, true);
                        if let Some(turn) = turn {
                            let label = assets::t("item.childTurn");
                            ui.text(label.replace("{n}", &turn.to_string()))
                                .text_size(12.)
                                .muted();
                        }
                        state
                    })
                };
                ui.key((at, id), |ui| {
                    if !known {
                        line(ui, None);
                        return;
                    }
                    let mut state = None;
                    let row = ui.action_row(title, None, |ui, row| {
                        state = line(ui, Some(row.hovered() || row.focused()));
                    });
                    if let Some(state) = state {
                        ui.aria_description(&row, state);
                    }
                    if row.clicked() {
                        *tools.chosen = Some(Action::Open(id.clone()));
                    }
                });
            }
        });
}

/// Names the conversation whose agent wrote the message below.
pub(crate) fn parent(ui: &mut Ui<'_>, id: &str, tools: &mut Tools<'_>) {
    let (agent, title) = session(tools, id);
    let title = title.unwrap_or_else(|| assets::t("thread.parent"));
    let scale = ui.theme().text_scale;
    let widest = ui.available_width() * 0.8;
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column().max_w(widest).children(|ui| {
            let row = ui.action_row(title, None, |ui, row| {
                let link = Some(row.hovered() || row.focused());
                let line = ui.row().min_h(24. * scale).gap(7).items_center();
                line.children(|ui| Name { agent, title, link }.draw(ui, widest - 24.));
            });
            ui.aria_description(&row, assets::t("thread.openParent"));
            if row.clicked() {
                *tools.chosen = Some(Action::Open(id.to_owned()));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str) -> ChildTurn {
        ChildTurn {
            thread_id: id.into(),
            turn: Some(2),
            result: ChildTurnResult::Failed,
        }
    }

    #[test]
    fn a_child_that_never_started_has_the_name_that_its_parent_gave_it() {
        let several = "Arco：2 个子会话有了结果。用 arco_read_child 逐个读取：\n\
            - 「核对 \"README\"（中文）」（starting:1a2b）这一轮失败了\n- codex:x 第 2 轮已结束";
        let single = "Arco: the child session \"Read (all) files\" (starting:1a2b) failed.";
        for (text, id, name) in [
            (several, "starting:1a2b", Some("核对 \"README\"（中文）")),
            (several, "codex:x", None),
            (single, "starting:1a2b", Some("Read (all) files")),
            (single, "codex:y", None),
        ] {
            assert_eq!(called(text, id).as_deref(), name, "{id}");
        }
        let content = [ContentBlock::Text {
            text: single.into(),
        }];
        let children = vec![turn("starting:1a2b")];
        let source = Source::of(&MessageSource::Arco { children }, &content);
        let news = News {
            about: turn("starting:1a2b"),
            name: Some("Read (all) files".into()),
        };
        assert_eq!(source, Source::News(vec![news]));
        let parent = MessageSource::Parent {
            thread_id: "codex:parent".into(),
        };
        assert_eq!(
            Source::of(&parent, &content),
            Source::Parent("codex:parent".into())
        );
    }
}
