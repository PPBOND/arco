use super::*;

impl Conversation {
    pub(super) fn reset_search(&mut self) {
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

    pub(super) fn request_search(&mut self, titles: bool, limit: usize) {
        let search = &mut self.product.search;
        search.limit = limit;
        search.waiting = true;
        // Only a successful full page can trigger another expansion.
        search.more = false;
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

    pub(super) fn search_panel(
        &mut self,
        ui: &mut Ui<'_>,
        first: bool,
        height: f32,
    ) -> Option<usize> {
        let theme = ui.theme();
        let visible = (height / 58.).ceil() as usize;
        let (move_to, changed, submitted) = self.search_input(ui, first);
        if changed || first {
            self.start_search(visible);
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
        let reset = std::mem::take(&mut self.product.search.reset_scroll);
        self.search_results(ui, height, move_to, reset)
    }

    fn search_input(&mut self, ui: &mut Ui<'_>, first: bool) -> (Option<usize>, bool, bool) {
        let theme = ui.theme();
        let mut move_to = None;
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
                    crate::activity::loading(ui, 14.);
                }
                if !search.query.is_empty() && assets::button(ui, "x", assets::t("common.close")) {
                    search.query.clear();
                    changed = true;
                    ui.focus(&input);
                }
            });
        (move_to, changed, submitted)
    }

    fn start_search(&mut self, visible: usize) {
        self.reset_search();
        if self.product.search.query.trim().is_empty() {
            // Only suggest threads already visible in the current sidebar.
            let mut seen = std::collections::HashSet::new();
            let mut recent = self
                .product
                .sidebar
                .rows
                .iter()
                .filter_map(|row| match row {
                    crate::sidebar::Row::Thread(t, ..) if seen.insert(&t.id) => Some(t.as_ref()),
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

    pub(super) fn search_results(
        &mut self,
        ui: &mut Ui<'_>,
        height: f32,
        move_to: Option<usize>,
        reset: bool,
    ) -> Option<usize> {
        let search = &self.product.search;
        let epoch = crate::wall_time::now_ms();
        Self::search_header(ui, search);
        let count = search.results.len() + usize::from(search.more || search.waiting);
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
                            crate::activity::loading(ui, 14.);
                        });
                        return;
                    };
                    if self.search_row(ui, row, i == search.active, epoch) {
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

    fn search_header(ui: &mut Ui<'_>, search: &Search) {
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
                let suffix = if search.more || search.waiting || search.due.is_some() {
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
    }

    fn search_row(&self, ui: &mut Ui<'_>, row: &ResultRow, active: bool, epoch: i64) -> bool {
        let theme = ui.theme();
        let thread = &row.hit.thread;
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
                    self.search_description(ui, row, &meta);
                });
        });
        response.clicked()
    }
    fn search_description(&self, ui: &mut Ui<'_>, row: &ResultRow, meta: &str) {
        let search = &self.product.search;
        let thread = &row.hit.thread;
        ui.column().w_fill().gap(3).justify_center().children(|ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                if row.hit.item_id.is_none() && !row.marks.is_empty() {
                    row.highlighted(ui, true);
                } else {
                    matched_label(ui, &thread.title, search.query.trim(), 14.);
                }
                if row.hit.item_id.is_some() && ui.available_width() > 300. {
                    ui.row().max_w(154).children(|ui| {
                        ui.text(meta).text_size(11.).muted().truncate();
                    });
                }
            });
            if row.hit.item_id.is_some() {
                row.highlighted(ui, false);
            } else {
                ui.text(meta).text_size(12.).muted().w_fill().truncate();
            }
        });
    }

    pub(super) fn open_search_result(&mut self, at: usize) {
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
        self.upsert(vec![thread]);
        self.product.settings_page = None;
        self.open(id);
        // Opening a hit may have moved focus to a different pane.
        if self.selected != self.product.search.results[at].hit.thread.id {
            return;
        }
        self.cancel_find_reveal();
        self.supersede_fetch("find");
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
            let params = json!({"threadId":self.selected,"query":needle});
            self.search_jump = Some((item, needle));
            self.fetch("threads.find", params, "search-item");
        }
    }

    pub(crate) fn reveal_search_item(&mut self, ordinal: u64, needle: &str) {
        self.reveal_match(ordinal, Some(needle), 0);
    }
}
