//! File and webpage comments share the composer and serialize as ordinary message text.
use crate::assets;
use arco_proto::rpc::{ReviewNote, ReviewSide};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TurnEdit {
    pub end: u64,
    pub ordinal: u64,
    pub part: usize,
}

impl TurnEdit {
    pub(crate) fn label(&self) -> String {
        if assets::current_language().starts_with("zh") {
            format!(
                "轮次结束位置 #{} · 编辑 #{} · 补丁 {}",
                self.end,
                self.ordinal,
                self.part.saturating_add(1)
            )
        } else {
            format!(
                "Turn ending at #{} · edit #{} · patch {}",
                self.end,
                self.ordinal,
                self.part.saturating_add(1)
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Draft {
    // Preserve the existing flattened file draft format on disk.
    File {
        #[serde(flatten)]
        note: ReviewNote,
        #[serde(rename = "agentPath")]
        agent_path: String,
        commit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<TurnEdit>,
    },
    Web {
        id: String,
        page: String,
        quote: WebQuote,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WebQuote {
    Text(String),
    Image(String),
}

impl WebQuote {
    pub fn preview(&self) -> &str {
        match self {
            Self::Text(s) | Self::Image(s) => s,
        }
    }
}

impl Draft {
    pub fn id(&self) -> &str {
        match self {
            Self::File { note, .. } => &note.id,
            Self::Web { id, .. } => id,
        }
    }
    pub fn text(&self) -> &str {
        match self {
            Self::File { note, .. } => &note.text,
            Self::Web { text, .. } => text,
        }
    }
    pub fn label(&self, agent: bool) -> String {
        match self {
            Self::File {
                note,
                agent_path,
                commit,
                turn,
            } => {
                let range = describe(note);
                let path = if agent { agent_path } else { &note.path };
                if let Some(turn) = turn {
                    return format!("{path}:{range} · {}", turn.label());
                }
                match commit {
                    Some(id) => format!("{path}:{range} @ {id:.7}"),
                    None => format!("{path}:{range}"),
                }
            }
            // A comment on a whole page quotes nothing.
            Self::Web { page, quote, .. } if quote.preview().is_empty() => page.clone(),
            Self::Web { page, quote, .. } if agent => match quote {
                WebQuote::Text(selection) => {
                    format!("{page}\n> {}", selection.replace('\n', "\n> "))
                }
                WebQuote::Image(source) => format!("{page}\n> {source}"),
            },
            Self::Web { page, quote, .. } => {
                let preview = quote
                    .preview()
                    .chars()
                    .take(70)
                    .collect::<String>()
                    .replace(['\r', '\n'], " ");
                format!("{preview} · {page}")
            }
        }
    }
    pub fn message(&self) -> String {
        format!("{}\n{}", self.label(true), self.text())
    }
}

pub(crate) enum Destination {
    Reply {
        focus: bool,
        editing: bool,
    },
    File {
        pending: bool,
    },
    Composer {
        focus: bool,
        hint: &'static str,
        editing: bool,
    },
}

pub(crate) enum Edit {
    Cancel,
    Save,
}
/// Web selections and message replies share a non-modal layer in the main window.
pub(crate) fn card<R>(
    ui: &mut cpui::Ui<'_>,
    anchor: cpui::Rect,
    follow: Option<&cpui::Response>,
    draw: impl FnOnce(&mut cpui::Ui<'_>) -> R,
) -> (R, cpui::Rect) {
    let mut theme = ui.theme();
    #[cfg(windows)]
    {
        theme = crate::browser::chrome_theme(theme);
    }
    theme.font_size = 13.;
    theme.radius = 8.;
    let (result, response) = ui.with_theme(theme, |ui| {
        let width = (ui.window_size().0 - 16.).clamp(1., 340.);
        let place = cpui::Place::Below(anchor);
        let overlay = match follow {
            Some(line) => ui.overlay_for(line, place),
            None => ui.overlay(place),
        };
        overlay
            .w(width)
            .p(10)
            .gap(10)
            .bg(theme.surface)
            .rounded(12)
            .border(1, theme.border)
            .shadow_md()
            .children_with_response(draw)
    });
    let bounds = response.rect();
    if bounds.w <= 0. || bounds.h <= 0. {
        ui.request_repaint();
    }
    (result, bounds)
}

pub(crate) fn describe(note: &ReviewNote) -> String {
    let end = if note.start_line == note.end_line {
        String::new()
    } else {
        format!("–{}", note.end_line)
    };
    let side = match note.side {
        ReviewSide::Source => String::new(),
        ReviewSide::Old => format!(" · {}", assets::t("review.old")),
        ReviewSide::New => format!(" · {}", assets::t("review.new")),
    };
    format!("{}{end}{side}", note.start_line)
}
pub(crate) fn path(root: &str, path: &str) -> String {
    if root.is_empty() || path.starts_with('/') {
        return path.into();
    }
    // Match tool_panel::relative_path on Unix hosts, where ':' and '\' are filename characters.
    if root.starts_with('/') && !root.starts_with("//") {
        return format!("{}/{path}", root.trim_end_matches('/'));
    }
    if path.starts_with('\\') || path.as_bytes().get(1) == Some(&b':') {
        return path.into();
    }
    let windows = root.as_bytes().get(1) == Some(&b':') || root.starts_with("\\\\");
    format!(
        "{}{}{}",
        root.trim_end_matches(['/', '\\']),
        if windows { "\\" } else { "/" },
        if windows {
            path.replace('/', "\\")
        } else {
            path.into()
        }
    )
}

/// Disjoint union intervals: O(n log n) once per reply, O(log n) per visible row.
#[derive(Default)]
pub(crate) struct Marks(BTreeMap<String, Vec<(u32, u32)>>);
impl Marks {
    pub fn rebuild(&mut self, review: &Value) {
        self.0.clear();
        for note in review["notes"].as_array().into_iter().flatten() {
            if note["snapshot"] != review["snapshot"] {
                continue;
            }
            if let (Some(side), Some(start), Some(end)) = (
                note["side"].as_str(),
                note["startLine"].as_u64(),
                note["endLine"].as_u64(),
            ) {
                self.0
                    .entry(side.into())
                    .or_default()
                    .push((start as u32, end as u32));
            }
        }
        for intervals in self.0.values_mut() {
            intervals.sort_unstable();
            let mut count = 0;
            for i in 0..intervals.len() {
                let next = intervals[i];
                if count > 0 && next.0 <= intervals[count - 1].1.saturating_add(1) {
                    intervals[count - 1].1 = intervals[count - 1].1.max(next.1);
                } else {
                    intervals[count] = next;
                    count += 1;
                }
            }
            intervals.truncate(count);
        }
    }
    pub fn contains(&self, side: &str, line: u32) -> bool {
        self.overlaps(side, line, line)
    }
    pub fn overlaps(&self, side: &str, start: u32, end: u32) -> bool {
        let Some(ranges) = self.0.get(side) else {
            return false;
        };
        let i = ranges.partition_point(|range| range.0 <= end);
        i > 0 && start <= ranges[i - 1].1
    }
}

pub(crate) fn chip(
    ui: &mut cpui::Ui<'_>,
    page: &str,
    quote: &str,
    text: &str,
) -> (cpui::Response, bool) {
    let theme = ui.theme().with_accent(ui.theme().foreground);
    let host = page
        .split_once("://")
        .map_or(page, |(_, rest)| rest.split('/').next().unwrap_or(rest));
    let body = text.lines().next().unwrap_or_default();
    let width = |ui: &mut cpui::Ui<'_>, s: &str, size: f32, max: f32| {
        (ui.font_system().measure(cpui::Font::ui(size), s).ceil() + 2.).min(max)
    };
    let host_width = width(ui, host, 11., 86.);
    let body_width = width(ui, body, 12.5, 205. - host_width);
    ui.row()
        .items_center()
        .h(28)
        .rounded(8)
        .gap(3)
        .pl(8)
        .pr(2)
        .bg(theme.foreground.alpha(0.045))
        .border(1, theme.border.alpha(0.65))
        .children(|ui| {
            let chip = ui.action_row(text, None, |ui, response| {
                let icon =
                    assets::icon_color_at(ui, "message-square-text", false, theme.accent, 14.);
                ui.row().gap(6).items_center().children(|ui| {
                    ui.image(&icon).size(14, 14);
                    ui.text(body)
                        .text_size(12.5)
                        .truncate()
                        .w(body_width)
                        .text_color(if response.hovered() {
                            theme.accent
                        } else {
                            theme.foreground
                        });
                    ui.text(host)
                        .text_size(11.)
                        .muted()
                        .truncate()
                        .w(host_width);
                });
            });
            ui.hover_card(&chip).side(cpui::Side::Top).children(|ui| {
                ui.column().w(280).gap(6).children(|ui| {
                    ui.text(page).text_sm().muted().truncate().w_fill();
                    ui.text(quote).text_sm().w_fill().line_clamp(4);
                    ui.separator();
                    ui.text(text).font_medium().w_fill().line_clamp(4);
                });
            });
            let close = assets::icon_color_at(ui, "x", false, theme.muted_foreground, 13.);
            let remove = ui
                .button(assets::t("common.close"))
                .icon(&close)
                .icon_only()
                .small()
                .ghost()
                .tooltip(assets::t("common.close"))
                .clicked();
            (chip, remove)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn note_marks_merge_overlaps_and_exclude_other_snapshots_and_sides() {
        let mut marks = Marks::default();
        marks.rebuild(&json!({"snapshot":"now","notes":[
            {"snapshot":"now","side":"old","startLine":2,"endLine":5},
            {"snapshot":"now","side":"old","startLine":4,"endLine":8},
            {"snapshot":"now","side":"new","startLine":20,"endLine":22},
            {"snapshot":"before","side":"old","startLine":30,"endLine":35}]}));
        assert_eq!(marks.0["old"], [(2, 8)]);
        assert!(marks.contains("old", 8));
        assert!(!marks.contains("old", 9));
        assert!(!marks.contains("new", 8));
        assert!(!marks.contains("old", 30));
        assert!(marks.overlaps("old", 1, 2));
        assert!(marks.overlaps("old", 3, 4));
        assert!(marks.overlaps("old", 8, 12));
        assert!(marks.overlaps("old", 1, 12));
        assert!(!marks.overlaps("old", 9, 12));
        assert!(!marks.overlaps("old", 1, 1));
        assert!(!marks.overlaps("new", 2, 8));
    }
    #[test]
    fn review_paths_keep_absolute_unc_and_old_rename_targets() {
        assert_eq!(path("C:\\repo", "old/name.rs"), "C:\\repo\\old\\name.rs");
        assert_eq!(path("C:\\repo", "D:\\elsewhere.rs"), "D:\\elsewhere.rs");
        assert_eq!(
            path("\\\\server\\repo", "src/file"),
            "\\\\server\\repo\\src\\file"
        );
        assert_eq!(path("/repo/", "src/file"), "/repo/src/file");
    }
    #[test]
    fn unix_turn_review_paths_round_trip_literal_backslashes_and_colons() {
        for (root, original) in [
            ("/repo", "/repo/a:b.rs"),
            ("/repo/", r"/repo/\name.rs"),
            (r"/repo\", r"/repo\/file.rs"),
            ("/repo", "/elsewhere/file.rs"),
        ] {
            let relative = crate::tool_panel::relative_path(original, root);
            assert_eq!(path(root, &relative), original);
        }
    }
    #[test]
    fn original_file_drafts_remain_compatible_with_web_comments() {
        let file = json!({"id":"first","snapshot":"snap","side":"source","path":"example.rs",
            "startLine":1,"endLine":2,"text":"check","agentPath":"C:/example.rs","commit":null});
        let draft: Draft = serde_json::from_value(file.clone()).unwrap();
        assert_eq!(draft.message(), "C:/example.rs:1–2\ncheck");
        assert_eq!(serde_json::to_value(draft).unwrap(), file);
    }

    #[test]
    fn review_only_send_preserves_newly_staged_notes_and_uses_original_owner() {
        let mut app = crate::Conversation::default();
        app.product.connected = true;
        app.selected = "chat".into();
        let note = |id: &str| json!({"id":id,"snapshot":"fixed","side":"old","path":"old.rs","startLine":4,"endLine":6,"text":"check 中文"});
        app.stage_review(
            ("chat".into(), "C:/repo".into(), Some("abcdef012345".into())),
            &note("first"),
        );
        app.stage_review(
            ("chat".into(), "C:/repo".into(), Some("abcdef012345".into())),
            &note("first"),
        );
        assert_eq!(app.product.composer.reviews["chat"].len(), 1);
        app.send_draft();
        let id = app.product.next;
        match &app.product.pending[&id] {
            crate::application::Pending::Sent { params, .. } => {
                let text = params["content"][0]["text"].as_str().unwrap();
                assert!(text.contains("C:/repo\\old.rs:4–6"));
                assert!(text.ends_with("@ abcdef0\ncheck 中文"));
            }
            _ => panic!("review-only send must be possible"),
        }
        app.stage_review(("chat".into(), "C:/repo".into(), None), &note("later"));
        app.selected = "other".into();
        app.drafts.insert("other".into(), "new draft".into());
        app.receive_reply(id, json!({}));
        assert_eq!(app.product.composer.reviews["chat"][0].id(), "later");
        assert_eq!(app.drafts["other"], "new draft");
    }
}
