use super::*;

impl Conversation {
    /// Returns the trigger's width.
    pub(super) fn project_picker(&mut self, ui: &mut Ui<'_>, available: f32) -> f32 {
        let (trigger, width) = self.project_trigger(ui, available);
        if trigger.clicked() {
            if self.product.worktrees.project_picker.open {
                self.product.worktrees.project_picker.open = false;
            } else {
                self.open_project_picker();
            }
        }
        let mut state = std::mem::take(&mut self.product.worktrees.project_picker);
        let (chosen, add_folder, open) =
            Self::picker_menu(ui, &trigger, &mut state, &self.product.cwd);
        let choice = chosen.and_then(|index| match state.entries.get(index) {
            Some(Entry::Quick) => Some(String::new()),
            Some(Entry::Project(at)) => state.candidates.get(*at).map(|c| c.path.clone()),
            _ => None,
        });
        state.open = open && choice.is_none() && !add_folder;
        if !state.open {
            state.candidates = Vec::new();
            state.entries = Vec::new();
            state.built = None;
        }
        self.product.worktrees.project_picker = state;
        if let Some(next) = choice {
            self.select_new_cwd(next);
        }
        // The system's folder dialog runs beside the window, which keeps drawing; the folder
        // arrives in a later frame.
        if add_folder {
            #[cfg(windows)]
            self.choose_project(ui, ADD_FOLDER);
            #[cfg(not(windows))]
            ui.show_file_dialog(ADD_FOLDER, cpui::FileDialog::open_folder());
        }
        #[cfg(windows)]
        let here = self.guest.is_none();
        #[cfg(not(windows))]
        let here = true;
        if here && let Some([path]) = ui.file_dialog_result(ADD_FOLDER) {
            let path = path.to_string_lossy().into_owned();
            self.action("projects.add", json!({"path":path}));
            self.select_new_cwd(path);
        }
        width
    }

    fn picker_menu(
        ui: &mut Ui<'_>,
        trigger: &Response,
        state: &mut State,
        directory: &str,
    ) -> (Option<usize>, bool, bool) {
        let mut chosen = None;
        let mut add_folder = false;
        let mut open = state.open;
        let (window_width, window_height) = ui.window_size();
        ui.popover(trigger)
            .open(&mut open)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w((window_width - 32.).clamp(0., WIDTH))
            .compact()
            .dialog(assets::t("composer.project"))
            .children(|ui| {
                ui.column().w_fill().gap(0).children(|ui| {
                    let quick_label = assets::t("composer.quickChat");
                    if state.built.as_deref() != Some(state.query.as_str()) {
                        state.entries = entries(&state.candidates, &state.query, quick_label);
                        state.built = Some(state.query.clone());
                        state.active = if state.query.trim().is_empty() {
                            None
                        } else {
                            step(&state.entries, None, true)
                        };
                        state.reveal = true;
                    }
                    let cwd = path_key(directory);
                    let look = look(ui);
                    if Self::project_query(ui, state, &look) {
                        chosen = state.active;
                    }
                    if state.entries.is_empty() {
                        ui.column()
                            .w_fill()
                            .px(12)
                            .py(12)
                            .items_center()
                            .children(|ui| {
                                ui.text(assets::t("composer.noProjects"))
                                    .text_size(look.size * 12. / 14.)
                                    .muted();
                            });
                    } else {
                        Self::project_list(ui, state, &look, &cwd, window_height, &mut chosen);
                    }
                    add_folder = Self::add_folder(ui, &look);
                });
            });
        (chosen, add_folder, open)
    }

    fn project_query(ui: &mut Ui<'_>, state: &mut State, look: &Look) -> bool {
        let mut submitted = false;
        if state
            .input
            .as_ref()
            .is_some_and(|input| ui.is_focused(input))
            && ui.input().preedit.is_empty()
        {
            for (key, forward) in [(Key::Down, true), (Key::Up, false)] {
                if ui.take_key(key) {
                    state.active = step(&state.entries, state.active, forward);
                    state.reveal = true;
                }
            }
        }
        ui.row()
            .w_fill()
            .h(36)
            .px(12)
            .gap(8)
            .items_center()
            .children(|ui| {
                let icon = assets::icon_color_at(ui, "search", false, look.muted, 14.);
                ui.image(&icon).size(14, 14);
                let input = ui
                    .text_input(&mut state.query)
                    .unframed()
                    .placeholder(format!("{}…", assets::t("composer.project")))
                    .aria_label(assets::t("sidebar.search"))
                    .w_fill()
                    .response();
                if std::mem::take(&mut state.focus) {
                    ui.focus(&input);
                }
                state.input = Some(input);
                submitted = input.submitted();
            });
        ui.separator();
        submitted
    }
    fn list_height(state: &State, window_height: f32) -> f32 {
        let content: f32 = state.entries.iter().map(|entry| entry.height()).sum();
        let room = (MAX_HEIGHT - SEARCH - FOOTER - LIST_PADDING)
            .min(window_height * 0.6 - SEARCH - FOOTER)
            .max(PROJECT_ROW * 2.);
        // At rest end the menu on a whole project, never half a second line.
        let mut visible = 0.;
        let mut list_height = 0.;
        for entry in &state.entries {
            visible += entry.height();
            if visible > room {
                break;
            }
            if entry.selectable() {
                list_height = visible;
            }
        }
        if content <= room || list_height == 0. {
            content.min(room)
        } else {
            list_height
        }
    }

    fn project_list(
        ui: &mut Ui<'_>,
        state: &mut State,
        look: &Look,
        cwd: &str,
        window_height: f32,
        chosen: &mut Option<usize>,
    ) {
        let height = Self::list_height(state, window_height);
        let pointer = ui.pointer();
        let moved = pointer != state.pointer;
        state.pointer = pointer;
        ui.column().w_fill().p(4).children(|ui| {
            let entries = &state.entries;
            let candidates = &state.candidates;
            let active = state.active;
            let mut hovered = None;
            let list = ui
                .list(entries.len())
                .estimated_row_height(PROJECT_ROW)
                .h(height)
                .row_key(|index| match entries[index] {
                    Entry::Project(at) => candidates[at].path.as_str(),
                    Entry::Quick => "\0quick",
                    Entry::Separator => "\0separator",
                    Entry::Older(_) => "\0older",
                })
                .show(|ui, index| {
                    let entry = entries[index];
                    let Some(response) =
                        Self::project_row(ui, entry, look, candidates, cwd, active == Some(index))
                    else {
                        return;
                    };
                    if moved && response.hovered() {
                        hovered = Some(index);
                    }
                    if response.clicked() {
                        *chosen = Some(index);
                    }
                });
            if let Some(index) = hovered {
                state.active = Some(index);
            }
            if std::mem::take(&mut state.reveal)
                && let Some(index) = state.active
            {
                ui.scroll_to_row(&list, index);
            }
        });
    }

    fn project_row(
        ui: &mut Ui<'_>,
        entry: Entry,
        look: &Look,
        candidates: &[Candidate],
        cwd: &str,
        active: bool,
    ) -> Option<Response> {
        let quick_label = assets::t("composer.quickChat");
        Some(match entry {
            Entry::Separator => {
                ui.row()
                    .w_fill()
                    .h(SEPARATOR_ROW)
                    .items_center()
                    .children(|ui| {
                        ui.row().w_fill().h(1).bg(look.border).children(|_| {});
                    });
                return None;
            }
            Entry::Older(count) => {
                ui.row()
                    .w_fill()
                    .h(LABEL_ROW)
                    .px(8)
                    .pt(6)
                    .pb(4)
                    .children(|ui| {
                        ui.text(
                            assets::t("sidebar.olderProjects").replace("{n}", &count.to_string()),
                        )
                        .text_size(look.size * 12. / 14.)
                        .font_medium()
                        .muted()
                        .truncate()
                        .w_fill();
                    });
                return None;
            }
            Entry::Quick => quick_entry(ui, look, quick_label, active, cwd.is_empty()),
            Entry::Project(at) => {
                let candidate = &candidates[at];
                project_entry(
                    ui,
                    look,
                    candidate,
                    active,
                    path_key(&candidate.path) == cwd,
                )
            }
        })
    }
    fn add_folder(ui: &mut Ui<'_>, look: &Look) -> bool {
        let mut add_folder = false;
        ui.separator();
        ui.column().w_fill().p(4).children(|ui| {
            let response = ui.action_row(assets::t("composer.addFolder"), None, |ui, response| {
                ui.row()
                    .w_fill()
                    .h(32)
                    .px(8)
                    .gap(8)
                    .items_center()
                    .rounded(4)
                    .bg(if response.hovered() {
                        look.hover
                    } else {
                        look.hover.alpha(0.)
                    })
                    .children(|ui| {
                        let icon = assets::icon_color_at(ui, "folder-plus", false, look.muted, 16.);
                        ui.image(&icon).size(16, 16);
                        ui.text(assets::t("composer.addFolder"))
                            .text_size(look.size)
                            .truncate()
                            .w_fill();
                    });
            });
            add_folder = response.clicked();
        });
        add_folder
    }

    /// The trigger: folder, name and chevron, or the quick chat icon; the name is in its
    /// tooltip only when cut short.
    pub(super) fn project_trigger(&mut self, ui: &mut Ui<'_>, available: f32) -> (Response, f32) {
        let look = look(ui);
        let quick = self.product.cwd.is_empty();
        let (name, missing) = self.project_caption();
        // The tray under the card speaks quieter than the card: 13-pixel muted captions.
        let size = ui.theme().text_size(13.);
        let name_font = if quick {
            Font::ui(size)
        } else {
            Font::ui(size).weight(FontWeight::MEDIUM)
        };
        let icon_size = 14.;
        // px-2, the icon, gap-1.5 between the parts, and the 12-pixel chevron.
        let chrome = 8. + icon_size + 6. + 6. + 12. + 8.;
        let fonts = ui.font_system();
        let mut name_width = fonts.measure(name_font, &name).ceil() + 1.;
        if !quick {
            name_width = name_width.min(PROJECT_NAME_MAX);
        }
        name_width = name_width.min((available - chrome).max(16.));
        let width = chrome + name_width;
        let open = self.product.worktrees.project_picker.open;
        let mut trigger = None;
        ui.row().w(width).children(|ui| {
            trigger = Some(
                ui.action_row(assets::t("composer.project"), None, |ui, response| {
                    ui.row()
                        .w_fill()
                        .h(28)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(6)
                        .bg(if open || response.hovered() {
                            look.hover
                        } else {
                            look.hover.alpha(0.)
                        })
                        .children(|ui| {
                            Self::project_button_label(
                                ui, &look, &name, name_width, icon_size, quick, missing,
                            );
                        });
                }),
            );
        });
        let trigger = trigger.expect("the trigger row runs its children");
        assets::tooltip_if_clipped(ui, &trigger, &name, name_font, name_width);
        (trigger, width)
    }

    fn project_caption(&self) -> (std::borrow::Cow<'_, str>, bool) {
        let cwd = &self.product.cwd;
        if cwd.is_empty() {
            return (assets::t("composer.quickChat").into(), false);
        }
        if let Some(project) = self.project_by_key(&path_key(cwd)) {
            return (project.name.as_str().into(), !project.exists);
        }
        let name = basename(cwd);
        if name.is_empty() {
            (tilde(cwd, self.project_home()).into(), false)
        } else {
            (name.into(), false)
        }
    }

    fn project_button_label(
        ui: &mut Ui<'_>,
        look: &Look,
        name: &str,
        name_width: f32,
        icon_size: f32,
        quick: bool,
        missing: bool,
    ) {
        if !quick && !missing {
            assets::project_folder(ui, icon_size);
        } else {
            let icon = assets::icon_color_at(
                ui,
                if missing {
                    "folder-x"
                } else {
                    "message-square"
                },
                false,
                if missing {
                    look.muted.alpha(0.7)
                } else {
                    look.muted
                },
                icon_size,
            );
            ui.image(&icon).size(icon_size, icon_size);
        }
        let text = ui.text(name).truncate().w(name_width);
        if quick {
            text.text_size(13.).text_color(look.muted);
        } else {
            text.text_size(13.)
                .font_medium()
                .text_color(look.foreground.alpha(0.7));
        }
        let chevron = assets::icon_color_at(ui, "chevron-down", false, look.muted.alpha(0.7), 12.);
        ui.image(&chevron).size(12, 12);
    }
}
