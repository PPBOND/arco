//! Global conversation search. Decode the index's marked snippets once per
//! response. The frame loop only lays out visible results.
use crate::{Conversation, assets};
use arco_proto::rpc::{SearchHit, SearchResult};
use cpui::{Key, Ui};
use serde_json::json;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Search {
    pub(crate) query: String,
    open: bool,
    due: Option<Instant>,
    pub(crate) waiting: bool,
    results: Vec<ResultRow>,
    active: usize,
    limit: usize,
    more: bool,
    navigated: bool,
    reset_scroll: bool,
}

struct ResultRow {
    hit: SearchHit,
    // Plain text and byte ranges. Escaped user markup remains literal.
    text: String,
    marks: Vec<std::ops::Range<usize>>,
}

fn plain(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

impl ResultRow {
    fn new(mut hit: SearchHit) -> Self {
        let source = std::mem::take(&mut hit.snippet);
        if !source.contains(['&', '<', '\r', '\n', '\t']) {
            return Self {
                hit,
                text: source,
                marks: Vec::new(),
            };
        }
        let mut text = String::with_capacity(source.len());
        let mut marks = Vec::new();
        let mut rest = source.as_str();
        while let Some((before, after)) = rest.split_once("<mark>") {
            let Some((matched, tail)) = after.split_once("</mark>") else {
                break;
            };
            let prefix = plain(before);
            // Put the first hit in view even after a long unbroken path or code block.
            if marks.is_empty() {
                if let Some((at, _)) = prefix.char_indices().rev().nth(13) {
                    text.push('…');
                    text.push_str(&prefix[at..]);
                } else {
                    text.push_str(&prefix);
                }
            } else {
                text.push_str(&prefix);
            }
            let at = text.len();
            text.push_str(&plain(matched));
            if text.len() > at {
                marks.push(at..text.len());
            }
            rest = tail;
        }
        text.push_str(&plain(rest));
        let text = if text.contains(['\r', '\n', '\t']) {
            text.replace(['\r', '\n', '\t'], " ")
        } else {
            text
        };
        Self { hit, text, marks }
    }

    fn highlighted(&self, ui: &mut Ui<'_>, title: bool) {
        let theme = ui.theme();
        let highlight = theme
            .background
            .mix(theme.accent, if theme.is_dark() { 0.32 } else { 0.13 });
        ui.rich_text::<()>(|rich| {
            let mut start = 0;
            for span in &self.marks {
                if start < span.start {
                    rich.text(&self.text[start..span.start]);
                }
                rich.bold(&self.text[span.clone()])
                    .text_color(theme.foreground.mix(theme.accent, 0.65))
                    .bg(highlight);
                start = span.end;
            }
            if start < self.text.len() {
                rich.text(&self.text[start..]);
            }
        })
        .text_size(if title { 14. } else { 12. })
        .text_color(if title {
            theme.foreground
        } else {
            theme.muted_foreground
        })
        .w_fill()
        .truncate();
    }
}

/// Preserve the original spelling and byte boundaries of a name.
pub(crate) fn matched_label(ui: &mut Ui<'_>, text: &str, query: &str, size: f32) {
    let theme = ui.theme();
    let query = query.trim_matches('"');
    let matched = if query.is_empty() {
        None
    } else {
        text.char_indices().find_map(|(at, _)| {
            let end = at + query.len();
            text.get(at..end)
                .filter(|s| s.eq_ignore_ascii_case(query))
                .map(|_| at..end)
        })
    };
    if let Some(span) = matched {
        ui.rich_text::<()>(|rich| {
            if span.start > 0 {
                rich.text(&text[..span.start]);
            }
            rich.bold(&text[span.clone()])
                .text_color(theme.foreground.mix(theme.accent, 0.65))
                .bg(theme.background.mix(theme.accent, 0.15));
            if span.end < text.len() {
                rich.text(&text[span.end..]);
            }
        })
        .text_size(size)
        .w_fill()
        .truncate();
    } else {
        ui.text(text)
            .text_size(size)
            .font_medium()
            .w_fill()
            .truncate();
    }
}

impl Search {
    pub(crate) fn receive(&mut self, result: SearchResult) {
        let selected = self
            .results
            .get(self.active)
            .filter(|_| self.navigated)
            .map(|r| r.hit.thread.id.clone());
        self.more = self.due.is_none()
            && self.limit > 0
            && self.limit < 100
            && result.hits.len() == self.limit;
        self.results.clear();
        self.results
            .extend(result.hits.into_iter().map(ResultRow::new));
        self.active = selected
            .and_then(|id| self.results.iter().position(|r| r.hit.thread.id == id))
            .unwrap_or(0);
        self.waiting = false;
    }
}

impl Conversation {
    fn reset_search(&mut self) {
        if self.product.search.waiting
            && (!self.product.search.open || self.product.search.query.trim().is_empty())
        {
            self.fetch(
                "search.threads",
                json!({"query":"","interactive":true}),
                "search",
            );
        }
        self.supersede_fetch("search");
        let search = &mut self.product.search;
        search.results.clear();
        search.active = 0;
        search.waiting = false;
        search.due = None;
        search.limit = 0;
        search.navigated = false;
        search.more = false;
        search.reset_scroll = true;
    }

    fn request_search(&mut self, titles: bool, limit: usize) {
        let search = &mut self.product.search;
        search.limit = limit;
        search.waiting = true;
        let params = json!({
            "query":search.query.trim(),
            "interactive":true,
            "titlesOnly":titles,
            "limit":limit,
            "includeHidden":self.product.prefs["filters"]["showHidden"]==true,
            "includeInternal":self.product.prefs["filters"]["showInternal"]==true
        });
        self.fetch("search.threads", params, "search");
    }

    pub(crate) fn search_dialog(&mut self, ui: &mut Ui<'_>) {
        let open = ui.is_dialog_open("search");
        let first = open && !self.product.search.open;
        let closed = !open && self.product.search.open;
        self.product.search.open = open;
        if closed {
            self.reset_search();
        }
        let height = ((ui.window_size().1 - 162.) / 58.).floor().clamp(1., 6.) * 58.;
        let selected = ui
            .dialog("search")
            .title(assets::t("sidebar.search"))
            .w(580)
            .compact()
            .children(|ui| {
                let mut selected = None;
                ui.column().w_fill().gap(0).children(|ui| {
                    selected = self.search_panel(ui, first, height);
                });
                selected
            })
            .flatten();
        if let Some(at) = selected {
            self.open_search_result(at);
            ui.close_dialog("search");
        }
    }

    fn search_panel(&mut self, ui: &mut Ui<'_>, first: bool, height: f32) -> Option<usize> {
        let theme = ui.theme();
        let mut move_to = None;
        let visible = (height / 58.).ceil() as usize;
        let search = &mut self.product.search;
        if ui.input().preedit.is_empty() && !search.results.is_empty() {
            if ui.take_key(Key::Down) {
                search.active = (search.active + 1).min(search.results.len() - 1);
                search.navigated = true;
                move_to = Some(search.active);
            }
            if ui.take_key(Key::Up) {
                search.active = search.active.saturating_sub(1);
                search.navigated = true;
                move_to = Some(search.active);
            }
        }
        let mut changed = false;
        let mut submitted = false;
        ui.row()
            .w_fill()
            .h(52)
            .px(16)
            .items_center()
            .gap(9)
            .children(|ui| {
                let icon = assets::icon_color_at(ui, "search", false, theme.muted_foreground, 18.);
                ui.image(&icon).size(18, 18);
                let input = ui
                    .text_input(&mut search.query)
                    .unframed()
                    .w_fill()
                    .max_length(256)
                    .placeholder(assets::t("palette.placeholder"))
                    .aria_label(assets::t("sidebar.search"))
                    .response();
                if first {
                    ui.focus(&input);
                }
                changed = input.changed();
                submitted = input.submitted() && ui.input().preedit.is_empty();
                if search.waiting {
                    ui.spinner().size(14);
                }
                if !search.query.is_empty() && assets::button(ui, "x", assets::t("common.close")) {
                    search.query.clear();
                    changed = true;
                    ui.focus(&input);
                }
            });
        if changed || first {
            self.reset_search();
            if self.product.search.query.trim().is_empty() {
                // Only suggest threads already visible in the current sidebar.
                let mut seen = std::collections::HashSet::new();
                let mut recent = self
                    .product
                    .sidebar
                    .iter()
                    .filter_map(|row| match row {
                        crate::sidebar::Row::Thread(t, ..) if seen.insert(&t.id) => {
                            Some(t.as_ref())
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                recent.sort_unstable_by_key(|t| std::cmp::Reverse(t.updated_at));
                self.product.search.receive(SearchResult {
                    hits: recent
                        .into_iter()
                        .take(6)
                        .map(|t| SearchHit {
                            thread: t.clone(),
                            item_id: None,
                            snippet: String::new(),
                        })
                        .collect(),
                });
            } else {
                // A small title-only query also interrupts any obsolete full-text scan.
                let query = self.product.search.query.trim();
                let delay = if query.is_ascii() && query.len() <= 2 {
                    110
                } else {
                    40
                };
                self.product.search.due = Some(Instant::now() + Duration::from_millis(delay));
                self.request_search(true, visible);
            }
        }
        if submitted && !changed && !self.product.search.results.is_empty() {
            return Some(self.product.search.active);
        }
        if let Some(due) = self.product.search.due {
            if submitted || Instant::now() >= due {
                self.product.search.due = None;
                self.request_search(false, visible);
            } else {
                ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
            }
        }
        ui.row().w_fill().h(1).bg(theme.border).children(|_| {});
        let reset = std::mem::take(&mut self.product.search.reset_scroll);
        let search = &self.product.search;
        if search.results.is_empty() {
            let loading = search.waiting || search.due.is_some();
            let label = if loading {
                "common.loading"
            } else {
                "palette.empty"
            };
            let room = if loading {
                height + 40.
            } else {
                height.min(98.)
            };
            ui.row().w_fill().h(room).center().children(|ui| {
                ui.text(assets::t(label)).text_sm().muted();
            });
            return None;
        }
        self.search_results(ui, height, move_to, reset)
    }

    fn search_results(
        &mut self,
        ui: &mut Ui<'_>,
        height: f32,
        move_to: Option<usize>,
        reset: bool,
    ) -> Option<usize> {
        let theme = ui.theme();
        let search = &self.product.search;
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_millis() as i64);
        ui.row()
            .w_fill()
            .h(32)
            .px(18)
            .items_center()
            .gap(6)
            .children(|ui| {
                ui.text(assets::t(if search.query.trim().is_empty() {
                    "palette.recent"
                } else {
                    "palette.results"
                }))
                .text_size(12.)
                .muted();
                let suffix = if search.more || search.due.is_some() {
                    "+"
                } else {
                    ""
                };
                ui.text(format!("{}{suffix}", search.results.len()))
                    .text_size(12.)
                    .muted();
                ui.spacer();
                ui.text("↑  ↓    ↵").text_size(12.).muted();
            });
        let count = search.results.len() + usize::from(search.more);
        let available = height.min(count as f32 * 58.);
        let mut expand = false;
        let mut selected = None;
        ui.column().w_fill().px(8).pb(8).children(|ui| {
            let list = ui
                .list(count)
                .row_height(58)
                .fill()
                .h(available)
                .row_key(|i| {
                    search
                        .results
                        .get(i)
                        .map_or("search-more", |r| r.hit.thread.id.as_str())
                })
                .show(|ui, i| {
                    let Some(row) = search.results.get(i) else {
                        ui.row().w_fill().h(56).center().children(|ui| {
                            ui.spinner().size(14);
                        });
                        return;
                    };
                    let thread = &row.hit.thread;
                    let active = i == search.active;
                    let meta = self.search_meta(thread, epoch);
                    let response = ui.action_row(&thread.title, None, |ui, response| {
                        let fill = if active {
                            theme
                                .background
                                .mix(theme.accent, if theme.is_dark() { 0.24 } else { 0.095 })
                        } else if response.hovered() {
                            theme.muted
                        } else {
                            theme.muted.alpha(0.)
                        };
                        ui.row()
                            .w_fill()
                            .h(56)
                            .rounded(9)
                            .px(11)
                            .items_center()
                            .gap(10)
                            .bg(fill)
                            .children(|ui| {
                                let icon = assets::sidebar_agent_icon(ui, &thread.agent_id);
                                ui.image(&icon).size(16, 16);
                                ui.column().w_fill().gap(3).justify_center().children(|ui| {
                                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                                        if row.hit.item_id.is_none() && !row.marks.is_empty() {
                                            row.highlighted(ui, true);
                                        } else {
                                            matched_label(
                                                ui,
                                                &thread.title,
                                                search.query.trim(),
                                                14.,
                                            );
                                        }
                                        if row.hit.item_id.is_some() && ui.available_width() > 300.
                                        {
                                            ui.row().max_w(154).children(|ui| {
                                                ui.text(&meta).text_size(11.).muted().truncate();
                                            });
                                        }
                                    });
                                    if row.hit.item_id.is_some() {
                                        row.highlighted(ui, false);
                                    } else {
                                        ui.text(&meta).text_size(12.).muted().w_fill().truncate();
                                    }
                                });
                            });
                    });
                    if response.clicked() {
                        selected = Some(i);
                    }
                });
            let (top, offset) = ui.top_row(&list);
            let visible = (available / 58.).ceil() as usize;
            expand = search.more
                && !search.waiting
                && (top + visible > search.results.len()
                    || (top + visible == search.results.len() && offset != 0.)
                    || move_to.is_some_and(|i| i + 1 >= search.results.len())
                    || visible > search.limit);
            if let Some(at) = move_to {
                ui.set_top_row(&list, at.saturating_sub((available / 116.) as usize), 0.);
            } else if reset {
                ui.set_top_row(&list, 0, 0.);
            }
        });
        let next = (search.limit * 2).clamp(12, 100);
        if expand && selected.is_none() {
            self.request_search(false, next);
        }
        selected
    }

    fn open_search_result(&mut self, at: usize) {
        let Some(row) = self.product.search.results.get(at) else {
            return;
        };
        let thread = row.hit.thread.clone();
        let target = row.hit.item_id.clone().zip(
            row.marks
                .first()
                .map(|span| row.text[span.clone()].to_owned()),
        );
        let id = thread.id.clone();
        self.cancel_find_reveal();
        self.upsert(vec![thread]);
        self.product.settings_page = None;
        self.open(id);
        self.search_jump = target;
        if self.snapshot_ready {
            self.resolve_search_jump();
        }
    }

    // Let threads.open establish a paged session before requesting a deep
    // lookup. Starting both at once can force the entire history into memory.
    pub(crate) fn resolve_search_jump(&mut self) {
        let Some((item, needle)) = self.search_jump.take() else {
            return;
        };
        if let Some(ordinal) = self.timeline.ordinal(&item) {
            self.reveal_search_item(ordinal, &needle);
        } else if self.has_more {
            self.search_jump = Some((item, needle.clone()));
            self.fetch(
                "threads.find",
                json!({"threadId":self.selected,"query":needle}),
                "search-item",
            );
        }
    }

    pub(crate) fn reveal_search_item(&mut self, ordinal: u64, needle: &str) {
        let part = self.timeline.find_part(ordinal, needle, 0);
        self.find_reveal = Some(ordinal);
        self.restore = Some((ordinal, part, 0.));
        self.pinned = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

    fn hits(app: &Conversation) -> SearchResult {
        let rows = [
            ("nas的设置", None, "<mark>nas</mark>的设置"),
            (
                "配置开发环境",
                Some("answer"),
                "请将编译任务交给 <mark>NAS</mark>，保留本地的配置。",
            ),
            (
                "检查 GitHub 构建",
                Some("third"),
                "远端 <mark>nas</mark> 节点可以连接。",
            ),
            (
                "Storage backups",
                Some("fourth"),
                "Back up to <mark>nas</mark> every night.",
            ),
            (
                "调试连接",
                Some("fifth"),
                "连接 <mark>nas</mark> 后同步文件。",
            ),
            (
                "项目构建计划",
                Some("sixth"),
                "局域网中的 <mark>NAS</mark> 正在工作。",
            ),
            ("日志", Some("seventh"), "检查 <mark>NAS</mark> 上的日志。"),
        ];
        SearchResult {
            hits: rows
                .into_iter()
                .enumerate()
                .map(|(index, (title, id, snippet))| {
                    let mut thread = app.product.thread.clone().unwrap();
                    if index != 1 {
                        thread.id = format!("test-{index}");
                    }
                    thread.title = title.into();
                    thread.updated_at = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_millis() as i64
                        - (index as i64 + 1) * 3_600_000;
                    thread.cwd = Some(format!(
                        "C:/projects/{}",
                        ["方案预研", "arco", "flexdb_frostkv", "docs"][index % 4]
                    ));
                    thread.agent_id = ["codex", "claude", "antigravity"][index % 3].into();
                    SearchHit {
                        thread,
                        item_id: id.map(String::from),
                        snippet: snippet.into(),
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn snippets_decode_escaped_text_once_and_mark_only_real_hits() {
        let app = crate::render_tests::conversation_fixture();
        let mut hit = hits(&app).hits.remove(1);
        hit.snippet = "&lt;mark&gt;<mark>中文</mark> &amp;lt; <mark>NAS</mark>".into();
        let row = ResultRow::new(hit);
        assert_eq!(row.text, "<mark>中文 &lt; NAS");
        assert_eq!(
            row.marks
                .iter()
                .map(|r| &row.text[r.clone()])
                .collect::<Vec<_>>(),
            ["中文", "NAS"]
        );
    }

    #[test]
    fn opening_a_body_hit_reveals_the_known_message_and_clears_old_results() {
        let mut app = crate::render_tests::conversation_fixture();
        app.snapshot_ready = true;
        app.product.search.receive(hits(&app));
        app.open_search_result(1);
        assert_eq!(app.find_reveal, Some(3));
        app.reset_search();
        assert!(app.product.search.results.is_empty());
    }

    #[test]
    fn search_pages_preserve_selection_and_reject_late_title_replies() {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.search.query = "nas".into();
        app.request_search(true, 6);
        let preview = app.product.next;
        app.request_search(false, 6);
        let full = app.product.next;
        let mut first = hits(&app);
        first.hits.truncate(6);
        app.receive_reply(full, serde_json::to_value(first).unwrap());
        assert!(app.product.search.more);
        app.receive_reply(preview, json!({"hits":[]}));
        assert_eq!(app.product.search.results.len(), 6);
        app.product.search.navigated = true;
        app.product.search.active = 2;
        app.request_search(false, 12);
        let mut next = hits(&app);
        next.hits.swap(2, 3);
        app.receive_reply(app.product.next, serde_json::to_value(next).unwrap());
        assert_eq!(app.product.search.active, 3);
        assert!(!app.product.search.more);
    }

    #[test]
    fn outdated_results_and_cancelled_jumps_are_ignored() {
        let mut app = crate::render_tests::conversation_fixture();
        let result = hits(&app);
        app.fetch("search.threads", json!({"query":"old"}), "search");
        let old = app.product.next;
        app.reset_search();
        app.receive_reply(old, serde_json::to_value(result).unwrap());
        assert!(app.product.search.results.is_empty());
        app.search_jump = Some(("remote".into(), "nas".into()));
        app.has_more = true;
        app.resolve_search_jump();
        let pending = app.product.next;
        app.cancel_find_reveal();
        app.receive_reply(
            pending,
            json!({"matches":[{"ordinal":5,"itemId":"remote","count":1}]}),
        );
        assert_eq!(app.find_reveal, None);
    }

    struct Page(Conversation, bool);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
            if std::mem::take(&mut self.1) {
                ui.open_dialog("search");
            }
            self.0.search_dialog(ui);
        }
    }
    #[test]
    fn global_search_layout_and_keyboard() {
        for (width, height, dark, name) in [
            (900., 610., false, "search-light"),
            (900., 610., true, "search-dark"),
            (375., 500., false, "search-narrow"),
        ] {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.search.query = "nas".into();
            let fonts = assets::fonts(&app.product.prefs);
            let mut frame = Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap();
            let mut ctx = Context::new(Theme {
                motion: 0.,
                ..if dark { Theme::dark() } else { Theme::light() }
            });
            let mut page = Page(app, true);
            ctx.frame(&mut frame, &mut page);
            page.0.product.search.due = None;
            page.0.product.search.receive(hits(&page.0));
            for _ in 0..4 {
                ctx.frame(&mut frame, &mut page);
            }
            crate::render_tests::save(&frame, name);
            let tree = ctx.accessibility();
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.role() == Role::Button && n.label() == Some("nas的设置"))
            );
            ctx.input.keys.push(Key::Down);
            ctx.frame(&mut frame, &mut page);
            assert_eq!(page.0.product.search.active, 1);
        }
    }
}
