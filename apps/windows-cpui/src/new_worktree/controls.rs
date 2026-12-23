use super::*;

impl Conversation {
    /// The controls after the project, as the original: the worktree to run in when the
    /// repository has several, then whether to run here or in a new worktree.
    pub(crate) fn worktree_controls(&mut self, ui: &mut Ui<'_>, budget: f32, row: f32) {
        let cwd = self.product.cwd.clone();
        if cwd.is_empty() {
            return;
        }
        self.ensure_worktrees(&cwd);
        // The cached answer is borrowed while the switcher draws; what it asks for is done after.
        let Some(info) = self.new_conversation_repository() else {
            return;
        };
        let look = look(ui);
        let mut budget = if budget < 96. { row } else { budget };
        let mut switch = None;
        if info.worktrees.len() > 1 {
            let (width, picked) = self.worktree_switcher(ui, &look, info, budget);
            switch = Some(picked);
            budget -= width + 4.;
            if budget < 96. {
                budget = row;
            }
        }
        match switch {
            Some(Switch::Opened) => self.request_worktrees(&cwd),
            Some(Switch::To(next)) => self.select_new_cwd(next),
            _ => {}
        }
        if self.can_create_worktree() {
            self.run_in(ui, &look, budget);
        }
    }

    /// The original `NewWorktreePicker`: here or a new worktree, and its base branch.
    pub(super) fn run_in(&mut self, ui: &mut Ui<'_>, look: &Look, budget: f32) {
        let new = self.product.worktrees.draft.new;
        if new {
            self.request_branches(false);
        }
        let cwd = &self.product.cwd;
        // Borrowed, not copied: a repository can have hundreds of branches and this runs every
        // frame the tray shows, open or not.
        let state = &self.product.worktrees.draft;
        let branches = state
            .branches
            .as_ref()
            .filter(|(owner, _)| owner == cwd)
            .map(|(_, branches)| branches);
        let current = branches
            .and_then(|branches| branches.as_ref().ok())
            .and_then(|branches| branches.current.as_deref());
        let chosen = state.base.as_deref().or(current);
        let mut open = state.menu;
        let trigger = Self::run_trigger(ui, look, new, chosen.unwrap_or("HEAD"), budget, open);
        // Opening asks again, once the borrowed branches are no longer shown.
        let refresh = trigger.clicked() && !open;
        if trigger.clicked() {
            open = !open;
        }
        let mut choose_new = None;
        let mut choose_base = None;
        ui.popover(&trigger)
            .open(&mut open)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(288)
            .compact()
            .dialog(assets::t("worktree.runIn"))
            .children(|ui| {
                ui.column().w_fill().p(4).gap(0).children(|ui| {
                    choose_new = Self::run_location(ui, look, new);
                    if new {
                        Self::base_branches(ui, look, branches, current, chosen, &mut choose_base);
                    }
                });
            });
        let base =
            choose_base.map(|branch: String| (Some(branch.as_str()) != current).then_some(branch));
        self.apply_run_location(choose_new, base, open);
        if refresh {
            self.request_worktrees(&self.product.cwd.clone());
            if new {
                self.request_branches(true);
            }
        }
    }

    fn run_trigger(
        ui: &mut Ui<'_>,
        look: &Look,
        new: bool,
        shown: &str,
        budget: f32,
        open: bool,
    ) -> Response {
        let label = assets::t(if new {
            "worktree.new"
        } else {
            "worktree.local"
        });
        let fonts = ui.font_system();
        let label_width = fonts
            .measure(Font::ui(look.caption).weight(FontWeight::MEDIUM), label)
            .ceil()
            + 1.;
        let base_width = fonts.measure(Font::mono(10.), shown).ceil() + 1.;
        // px-2, the 14-pixel icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + 14. + 6. + 6. + 12. + 8.;
        let room = (budget.min(RUN_IN_MAX) - chrome).max(24.);
        let label_width = label_width.min(room);
        let base_width = if new {
            Some(base_width.min(room - label_width - 6.))
                .filter(|width| *width >= base_width.min(24.))
        } else {
            None
        };
        let width = chrome + label_width + base_width.map_or(0., |width| width + 6.);
        trigger(ui, look, assets::t("worktree.runIn"), width, open, |ui| {
            let icon = assets::icon_color_at(
                ui,
                if new { "git-branch-plus" } else { "folder" },
                false,
                look.muted,
                14.,
            );
            ui.image(&icon).size(14, 14);
            ui.text(label)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(label_width);
            if let Some(width) = base_width {
                ui.text(shown)
                    .mono()
                    .text_size(10.)
                    .text_color(look.muted)
                    .truncate()
                    .w(width);
            }
            chevron(ui, look);
        })
    }
    fn run_location(ui: &mut Ui<'_>, look: &Look, new: bool) -> Option<bool> {
        let mut choose_new = None;
        ui.menu_label(assets::t("worktree.runIn"));
        for (value, key, hint) in [
            (false, "worktree.local", "worktree.localHint"),
            (true, "worktree.new", "worktree.newHint"),
        ] {
            let response = ui.action_row(assets::t(key), Some(value == new), |ui, response| {
                ui.row()
                    .w_fill()
                    .px(8)
                    .py(6)
                    .gap(8)
                    .items_center()
                    .rounded(4)
                    .bg(background(look, response.hovered()))
                    .children(|ui| {
                        ui.column().w_fill().gap(1).children(|ui| {
                            ui.text(assets::t(key)).text_size(look.size).w_fill();
                            ui.text(assets::t(hint))
                                .text_size(look.size * 12. / 14.)
                                .muted()
                                .w_fill();
                        });
                        if value == new {
                            check(ui, look);
                        }
                    });
            });
            if response.clicked() {
                choose_new = Some(value);
            }
        }
        choose_new
    }
    fn base_branches(
        ui: &mut Ui<'_>,
        look: &Look,
        branches: Option<&Result<GitBranchesResult, String>>,
        current: Option<&str>,
        chosen: Option<&str>,
        choose_base: &mut Option<String>,
    ) {
        ui.menu_separator();
        ui.menu_label(assets::t("worktree.base"));
        let branches = match &branches {
            None => return Self::branch_status(ui, look, assets::t("common.loading"), true),
            Some(Err(error)) => return Self::branch_status(ui, look, error.as_str(), false),
            Some(Ok(branches)) if branches.branches.is_empty() => {
                return Self::branch_status(ui, look, assets::t("worktree.noBranches"), false);
            }
            Some(Ok(branches)) => branches,
        };
        ui.scroll().w_fill().max_h(240).gap(0).children(|ui| {
            for branch in &branches.branches {
                let selected = chosen == Some(branch.as_str());
                // A menu row, so that Up and Down move through the branches.
                let response = ui.menu_option_row(branch, selected, |ui, lit| {
                    ui.row()
                        .w_fill()
                        .h(32)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(4)
                        .bg(background(look, lit))
                        .children(|ui| {
                            ui.text(branch).mono().text_size(12.).truncate();
                            if current == Some(branch.as_str()) {
                                ui.text(assets::t("worktree.current"))
                                    .text_size(10.)
                                    .muted();
                            }
                            ui.row().w_fill().children(|_| {});
                            if selected {
                                check(ui, look);
                            }
                        });
                });
                if response.clicked() {
                    *choose_base = Some(branch.clone());
                }
            }
        });
    }
    fn branch_status(ui: &mut Ui<'_>, look: &Look, text: &str, busy: bool) {
        ui.row()
            .w_fill()
            .px(10)
            .py(8)
            .gap(8)
            .items_center()
            .children(|ui| {
                if busy {
                    crate::activity::loading(ui, 14.);
                }
                ui.text(text)
                    .text_size(look.size * 12. / 14.)
                    .muted()
                    .w_fill();
            });
    }
    fn apply_run_location(
        &mut self,
        choose_new: Option<bool>,
        base: Option<Option<String>>,
        mut open: bool,
    ) {
        let state = &mut self.product.worktrees.draft;
        if let Some(value) = choose_new {
            if value != state.new {
                state.new = value;
                state.error = None;
                self.product.composer.request_focus = true;
            }
            // Local closes the menu; new keeps it open on its base branches, as the original.
            open = value;
            if value {
                self.request_branches(false);
            }
        }
        if let Some(branch) = base {
            // The project's own branch is the default, sent as no base at all.
            let state = &mut self.product.worktrees.draft;
            state.base = branch;
            state.error = None;
            self.product.composer.request_focus = true;
            open = false;
        }
        self.product.worktrees.draft.menu = open;
    }

    /// The original `WorktreePicker`: branch or short commit, with a "Worktree" tag off the main
    /// checkout. Returns its width and what the user did with it.
    pub(super) fn worktree_switcher(
        &self,
        ui: &mut Ui<'_>,
        look: &Look,
        info: &WorktreesResult,
        budget: f32,
    ) -> (f32, Switch) {
        let key = path_key(&self.product.cwd);
        let current = self.product.worktrees.cache.current(&key);
        let (width, trigger) = Self::worktree_trigger(ui, look, current, budget);
        let mut next = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(320)
            .compact()
            .dialog(assets::t("worktree.switch"))
            .children(|ui| {
                ui.column().w_fill().p(4).gap(0).children(|ui| {
                    let home = self
                        .product
                        .host
                        .app_info
                        .as_ref()
                        .map(|info| info.home_dir.as_str())
                        .unwrap_or_default();
                    let current_path = current.map(|worktree| path_key(&worktree.path));
                    ui.menu_label(assets::t("worktree.switch"));
                    ui.scroll().w_fill().max_h(320).gap(0).children(|ui| {
                        for worktree in &info.worktrees {
                            let selected =
                                current_path.as_deref() == Some(&path_key(&worktree.path));
                            let response = Self::worktree_row(ui, look, worktree, home, selected);
                            if response.clicked() {
                                if !selected {
                                    next = Some(worktree.path.clone());
                                }
                                ui.close_popover();
                            }
                        }
                    });
                });
            });
        let switch = match next {
            Some(next) => Switch::To(next),
            None if trigger.clicked() => Switch::Opened,
            None => Switch::Idle,
        };
        (width, switch)
    }

    fn worktree_trigger(
        ui: &mut Ui<'_>,
        look: &Look,
        current: Option<&WorktreeInfo>,
        budget: f32,
    ) -> (f32, Response) {
        let label = current
            .map(worktree_label)
            .unwrap_or_else(|| assets::t("worktree.badge").into());
        let badge = current.is_some_and(|worktree| !worktree.is_main);
        let fonts = ui.font_system();
        let badge_text = assets::t("worktree.badge");
        let badge_width = if badge {
            fonts.measure(Font::ui(10.), badge_text).ceil() + 1. + 6.
        } else {
            0.
        };
        // px-2, the 14-pixel icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + 14. + 6. + 6. + 12. + 8. + badge_width;
        let label_width = (fonts
            .measure(Font::ui(look.caption).weight(FontWeight::MEDIUM), &label)
            .ceil()
            + 1.)
            .min((budget.min(SWITCHER_MAX) - chrome).max(24.));
        let width = chrome + label_width;
        let trigger = trigger(ui, look, assets::t("worktree.switch"), width, false, |ui| {
            let icon = assets::icon_color_at(ui, "folder-git-2", false, look.muted, 14.);
            ui.image(&icon).size(14, 14);
            ui.text(&label)
                .text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7))
                .truncate()
                .w(label_width);
            if badge {
                ui.text(badge_text).text_size(10.).muted();
            }
            chevron(ui, look);
        });
        (width, trigger)
    }

    fn worktree_row(
        ui: &mut Ui<'_>,
        look: &Look,
        worktree: &WorktreeInfo,
        home: &str,
        selected: bool,
    ) -> Response {
        let label = worktree_label(worktree);
        let path = super::super::project_picker::tilde(&worktree.path, home);
        let response = ui.menu_option_row(&label, selected, |ui, lit| {
            ui.row()
                .w_fill()
                .px(8)
                .py(6)
                .gap(8)
                .items_center()
                .rounded(4)
                .bg(background(look, lit))
                .children(|ui| {
                    ui.column().w_fill().gap(1).children(|ui| {
                        Self::worktree_name(ui, worktree, &label);
                        ui.text(&path)
                            .mono()
                            .text_size(11.)
                            .muted()
                            .truncate()
                            .w_fill();
                    });
                    if selected {
                        check(ui, look);
                    }
                });
        });
        // The row's 8-pixel insets, and the check beside the current one.
        let room = response.rect().w - 16. - if selected { 22. } else { 0. };
        assets::tooltip_if_clipped(
            ui,
            &response,
            &path,
            cpui::Font::mono(ui.theme().text_size(11.)),
            room,
        );
        response
    }
    fn worktree_name(ui: &mut Ui<'_>, worktree: &WorktreeInfo, label: &str) {
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.text(label).mono().text_size(12.).truncate();
            for (shown, key) in [
                (worktree.is_main, "worktree.main"),
                (worktree.detached, "worktree.detached"),
            ] {
                if shown {
                    ui.text(assets::t(key)).text_size(10.).muted();
                }
            }
        });
    }
}
