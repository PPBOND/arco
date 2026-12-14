use crate::{Conversation, application::Pending, assets};
use arco_proto::{ContentBlock, Question, RequestBody, RequestResolution, ThreadStatus};
use cpui::{Key, Ui};
use serde_json::json;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct SwitchMenu {
    // None opens the native picker, an empty ID lists agents, other IDs list models.
    page: Option<String>,
    search: String,
    // Set before requesting provider options. An empty reply must not restart discovery.
    prepared_for: Option<String>,
    pub(crate) owner: String,
    pub(crate) generation: u64,
    pub(crate) request: u64,
    pub(crate) loading: bool,
    pub(crate) targets: Vec<arco_proto::conversation::Target>,
    pub(crate) error: String,
}

pub(crate) fn switch_row_link(
    ui: &mut Ui<'_>,
    label: &str,
    detail: &str,
    icon: &str,
    agent: bool,
) -> bool {
    let muted = ui.theme().muted_foreground;
    let mark = assets::icon_color_at(ui, icon, agent, muted, 16.);
    let next = assets::icon_color_at(ui, "chevron-right", false, muted, 14.);
    ui.action_row(label, None, |ui, response| {
        let color = if response.hovered() {
            assets::color(&assets::current_palette()["accent"])
        } else {
            muted.alpha(0.)
        };
        ui.row()
            .w_fill()
            .h(if detail.is_empty() { 34 } else { 46 })
            .px(8)
            .gap(9)
            .items_center()
            .rounded(6)
            .bg(color)
            .children(|ui| {
                ui.image(&mark).size(16, 16);
                ui.column().w_fill().gap(1).children(|ui| {
                    ui.text(label)
                        .text_size(13.)
                        .font_medium()
                        .truncate()
                        .w_fill();
                    if !detail.is_empty() {
                        ui.text(detail).text_size(11.).muted().truncate().w_fill();
                    }
                });
                if icon != "arrow-left" {
                    ui.image(&next).size(14, 14);
                }
            });
    })
    .clicked()
}

impl Conversation {
    pub(crate) fn request_switch_targets(&mut self, prepare: Option<String>) {
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_default();
        let state = &mut self.product.switch_menu;
        state.owner = self.selected.clone();
        state.generation = self.generation;
        state.request += 1;
        let request = state.request;
        if let Some(id) = &prepare {
            state.prepared_for = Some(id.clone());
        }
        state.error.clear();
        state.loading = false;
        if cwd.is_empty() {
            state.error = if assets::language(&self.product.prefs).starts_with("zh") {
                "此会话没有工作目录"
            } else {
                "No workspace for this conversation"
            }
            .into();
            return;
        }
        state.loading = true;
        if let Some(id) = prepare {
            self.rpc(
                "agents.options",
                json!({"agentId":id,"cwd":cwd,"prepare":true}),
                Pending::PrepareSwitch(request),
            );
        } else {
            self.rpc(
                "conversations.targets",
                json!({"cwd":cwd}),
                Pending::SwitchTargets(request),
            );
        }
    }

    fn open_switch_menu(&mut self) {
        let state = &mut self.product.switch_menu;
        state.page = Some(String::new());
        state.prepared_for = None;
        state.search.clear();
        state.targets.clear();
        self.request_switch_targets(None);
    }

    fn switch_menu_ui(&mut self, ui: &mut Ui<'_>, direct: bool, look: &PickerLook) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let agents: Vec<_> = self
            .product
            .usable_agents()
            .map(|agent| {
                (
                    agent.id.clone(),
                    agent.name.clone(),
                    agent.auth.account.clone(),
                    agent.auth.state,
                )
            })
            .collect();
        let current = self
            .product
            .thread
            .as_ref()
            .map(|t| t.agent_id.as_str())
            .unwrap_or_default();
        let busy = self.product.pending_sends.contains(&self.selected)
            || self.product.recovery.contains_key(&self.selected)
            || self
                .product
                .pending
                .values()
                .any(|p| matches!(p,Pending::RoutePreview(id,_) if id==&self.selected));
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let draft_target = self.product.routes.get(&self.selected).map(|r| &r.target);
        let native_model = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.model.as_deref());
        let width = picker_width(ui).min(360.);
        let state = &mut self.product.switch_menu;
        if state.owner != self.selected || state.generation != self.generation {
            return;
        }
        let page = state.page.clone().unwrap_or_default();
        let mut picked = None;
        let mut prepare = None;
        let can_restore = self
            .product
            .routes
            .get(&self.selected)
            .is_some_and(|s| !s.query.1.is_empty());
        let mut restore = false;
        let mut reload = false;
        ui.column().w_fill().p(5).gap(2).children(|ui| {
            if busy {
                ui.text(if zh {
                    "当前消息正在处理，请稍后再切换"
                } else {
                    "A message is pending"
                })
                .text_sm()
                .w_fill();
                return;
            }
            if page.is_empty() {
                if !direct
                    && switch_row_link(
                        ui,
                        if zh { "返回模型" } else { "Back to models" },
                        "",
                        "arrow-left",
                        false,
                    )
                {
                    state.page = None;
                }

                ui.menu_label(if zh {
                    "切换智能体"
                } else {
                    "Switch agent"
                });
                ui.scroll().w_fill().max_h(300).children(|ui| {
                    for (id, name, account, auth) in &agents {
                        let mut detail = account.clone().unwrap_or_default();
                        if id != current
                            && !state.loading
                            && !state.targets.iter().any(|t| t.agent_id == *id)
                        {
                            if !detail.is_empty() {
                                detail.push_str(" · ");
                            }
                            detail.push_str(tr(
                                "首次打开可能启动智能体",
                                "May start agent on first open",
                            ));
                        }
                        let badge = if draft_target.is_some_and(|t| t.agent_id == *id) {
                            tr("已选择", "Selected")
                        } else if id == current {
                            tr("当前", "Current")
                        } else {
                            ""
                        };
                        if !badge.is_empty() {
                            if !detail.is_empty() {
                                detail.push_str(" · ");
                            }
                            detail.push_str(badge);
                        }
                        if *auth == arco_proto::AuthState::Required {
                            let icon = assets::icon_color_at(
                                ui,
                                id,
                                true,
                                ui.theme().muted_foreground,
                                16.,
                            );
                            ui.menu_item(name)
                                .icon(&icon)
                                .description(assets::t("composer.needsSignIn"))
                                .disabled(true)
                                .clicked();
                        } else if ui.key(("switch-agent", id), |ui| {
                            switch_row_link(ui, name, &detail, id, true)
                        }) {
                            if id == current && !direct {
                                state.page = None;
                            } else {
                                state.page = Some(id.clone());
                                state.search.clear();
                                if state.prepared_for.as_ref().is_some_and(|p| p != id) {
                                    state.request += 1;
                                    state.loading = false;
                                    state.error.clear();
                                    state.prepared_for = None;
                                }
                            }
                        }
                    }
                    if agents.is_empty() {
                        ui.text(if zh {
                            "暂无可用智能体，请检查设置"
                        } else {
                            "No available agents. Check settings."
                        })
                        .text_sm()
                        .w_fill();
                    }
                });
                if can_restore {
                    ui.separator();
                    let undo = assets::icon_color_at(
                        ui,
                        "undo-2",
                        false,
                        ui.theme().muted_foreground,
                        14.,
                    );
                    if ui
                        .button(tr("撤销 @ 选择", "Restore @ mention"))
                        .icon(&undo)
                        .icon_size(14.)
                        .small()
                        .ghost()
                        .clicked()
                    {
                        restore = true;
                        ui.close_popover();
                    }
                }
            } else {
                let Some((_, name, account, auth)) = agents.iter().find(|a| a.0 == page) else {
                    state.page = Some(String::new());
                    return;
                };
                let models: Vec<_> = state
                    .targets
                    .iter()
                    .filter(|m| m.agent_id == page)
                    .collect();
                let profile = models
                    .first()
                    .and_then(|m| m.account.as_deref())
                    .or(account.as_deref());
                let mark = assets::icon_color_at(ui, &page, true, look.strong, 16.);
                let back = assets::icon_color_at(ui, "arrow-left", false, look.secondary, 14.);
                let close = assets::icon_color_at(ui, "x", false, look.secondary, 14.);
                ui.row()
                    .w_fill()
                    .items_center()
                    .px(3)
                    .py(3)
                    .gap(7)
                    .children(|ui| {
                        let previous = tr("返回智能体", "Back to agents");
                        if ui
                            .button(previous)
                            .ghost()
                            .small()
                            .icon(&back)
                            .icon_size(14.)
                            .icon_only()
                            .tooltip(previous)
                            .clicked()
                        {
                            state.page = Some(String::new());
                            state.search.clear();
                        }
                        ui.text(name).font_medium().text_size(14.).truncate();
                        if let Some(profile) = profile.filter(|a| !a.is_empty() && width > 300.) {
                            ui.row()
                                .max_w((width * 0.36).floor())
                                .rounded(10)
                                .bg(look.strong.alpha(0.055))
                                .px(8)
                                .py(3)
                                .children(|ui| {
                                    ui.text(profile).text_size(11.).muted().truncate();
                                });
                        }
                        ui.spacer();
                        let done = tr("关闭模型菜单", "Close model menu");
                        if ui
                            .button(done)
                            .small()
                            .ghost()
                            .icon(&close)
                            .icon_size(14.)
                            .icon_only()
                            .tooltip(done)
                            .clicked()
                        {
                            ui.close_popover();
                        }
                    });
                ui.separator();
                if state.page.as_deref() != Some(page.as_str()) {
                    return;
                }
                if *auth == arco_proto::AuthState::Required {
                    ui.text(assets::t("composer.needsSignIn")).text_sm().muted();
                    return;
                }
                if state.error.is_empty() && models.is_empty() {
                    let tried = state.prepared_for.as_deref() == Some(page.as_str());
                    if !state.loading && !tried {
                        prepare = Some(page.clone());
                    }
                    if state.loading || !tried {
                        ui.column().w_fill().p(10).gap(10).children(|ui| {
                            ui.row().w_fill().items_center().gap(8).children(|ui| {
                                ui.image(&mark).size(16, 16);
                                ui.text(tr("正在获取可用模型…", "Looking up available models…"))
                                    .text_sm()
                                    .muted();
                            });
                            for percent in [0.42, 0.6, 0.5] {
                                ui.row()
                                    .w_fill()
                                    .h(22)
                                    .items_center()
                                    .gap(10)
                                    .children(|ui| {
                                        ui.column()
                                            .w(16)
                                            .h(16)
                                            .rounded(8)
                                            .bg(look.bar_off)
                                            .children(|_| {});
                                        ui.column()
                                            .w(width * percent)
                                            .h(9)
                                            .rounded(4)
                                            .bg(look.bar_off)
                                            .children(|_| {});
                                    });
                            }
                        });
                    } else {
                        ui.row().w_fill().items_center().p(8).gap(8).children(|ui| {
                            ui.text(tr(
                                "此智能体未返回可用模型",
                                "No models reported by this agent",
                            ))
                            .text_sm()
                            .muted()
                            .w_fill();
                            if ui.button(assets::t("common.retry")).small().clicked() {
                                prepare = Some(page.clone());
                            }
                        });
                    }
                } else if state.error.is_empty() {
                    if models.len() > 6 || !state.search.is_empty() {
                        ui.column().p(4).w_fill().children(|ui| {
                            ui.text_input(&mut state.search)
                                .placeholder(assets::t("composer.searchModels"))
                                .w_fill()
                                .response();
                        });
                    }
                    let query = state.search.trim().to_lowercase();
                    let look = PickerLook {
                        row: width - 26.,
                        compact: true,
                        meters: width >= 330.
                            && models
                                .iter()
                                .any(|m| model_rating(&m.model, &m.label).is_some()),
                        ..*look
                    };
                    picker_head(ui, &look, assets::t("composer.model"));
                    let mut shown = 0;
                    let mut caption = None;
                    ui.scroll().w_fill().max_h(306).gap(0).children(|ui| {
                        for model in models {
                            if !query.is_empty()
                                && !model.label.to_lowercase().contains(&query)
                                && !model.model.to_lowercase().contains(&query)
                            {
                                continue;
                            }
                            let checked = draft_target.map_or_else(
                                || current == page && native_model == Some(model.model.as_str()),
                                |t| t == model,
                            );
                            let choice = arco_proto::ConfigChoice {
                                value: model.model.clone(),
                                name: model.label.clone(),
                                description: None,
                                group: None,
                                danger: false,
                            };
                            let detail = if model.model.eq_ignore_ascii_case(&model.label) {
                                ""
                            } else {
                                &model.model
                            };
                            let row =
                                ui.key((&model.agent_id, &model.option_id, &model.model), |ui| {
                                    picker_row(
                                        ui,
                                        &look,
                                        &mark,
                                        &choice,
                                        PickerEntry::Model(detail),
                                        checked,
                                    )
                                });
                            if row.lit {
                                caption = Some(model.model.as_str());
                            }
                            if row.chosen {
                                picked = Some(model.clone());
                                ui.close_popover();
                            }
                            shown += 1;
                        }
                        if shown == 0 {
                            ui.text(assets::t("find.noResults")).text_sm().muted();
                        }
                    });
                    ui.separator();
                    picker_foot(
                        ui,
                        &look,
                        caption
                            .unwrap_or(tr("选择后，下次发送时切换", "Switches on your next send")),
                        width - 10.,
                    );
                }
            }
            if !state.error.is_empty() {
                ui.text(&state.error).text_sm().w_fill();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    if !page.is_empty() {
                        prepare = Some(page.clone());
                    } else {
                        reload = true;
                    }
                }
            }
        });
        if restore && let Some(route) = self.product.routes.get_mut(&self.selected) {
            route.undo = true;
            self.product.focus_composer = true;
            return;
        }
        if let Some(target) = picked {
            self.product.routes.insert(
                self.selected.clone(),
                crate::completions::Selection::new(target, 0, String::new()),
            );
            self.mark_draft(&self.selected.clone());
            self.product.focus_composer = true;
        } else if reload || prepare.is_some() {
            self.request_switch_targets(prepare);
        }
    }
}

pub(crate) struct DraftWarmup {
    generation: u64,
    agent: String,
    cwd: String,
    options: std::collections::BTreeMap<String, String>,
    at: Instant,
}

impl Conversation {
    /// Start only the runtime the user is composing for, never every installed agent.
    fn warm_typed_draft(&mut self) {
        let (Some(runtime), Some(core)) = (&self.core_runtime, self.core.upgrade()) else {
            return;
        };
        let Some(agent) = self.composer_agent() else {
            return;
        };
        let thread = self.product.thread.as_ref();
        if !self.product.connected
            || self.opening
            || self.selecting_codex()
            || self.wants_new_worktree()
            || self.product.pending_sends.contains(&self.selected)
            || self.product.recovery.contains_key(&self.selected)
            || !agent.installed
            || agent.error.is_some()
            || agent.auth.state == arco_proto::AuthState::Required
            || thread.is_some_and(|t| t.live || !t.resumable || t.id != self.selected)
            || !matches!(agent.id.as_str(), "claude" | "antigravity" | "codex")
                && !arco_core::registry::is_codex_profile(&agent.id)
        {
            return;
        }
        let cwd = thread
            .and_then(|t| t.cwd.as_ref())
            .unwrap_or(&self.product.cwd);
        // A new scratch directory is only known after Send. Never resume a saved Claude
        // session or start inside a worktree that has not yet been created.
        if agent.id == "claude"
            && (thread.is_some() || cwd.is_empty() || self.product.new_options.loading())
        {
            return;
        }
        let options = if agent.id == "claude" {
            self.product.new_options.submitted(&self.product.options)
        } else {
            Default::default()
        };
        if self.draft_warmup.as_ref().is_some_and(|last| {
            last.generation == self.generation
                && last.agent == agent.id
                && last.cwd == *cwd
                && last.options == options
                && last.at.elapsed() < Duration::from_secs(30)
        }) {
            return;
        }
        let id = agent.id.clone();
        let native = thread.map(|t| t.native_id.clone());
        let cwd = cwd.clone();
        self.draft_warmup = Some(DraftWarmup {
            generation: self.generation,
            agent: id.clone(),
            cwd: cwd.clone(),
            options: options.clone(),
            at: Instant::now(),
        });
        runtime.spawn(async move {
            let _ = tokio::time::timeout(
                Duration::from_secs(10),
                core.warm_draft(&id, &cwd, native.as_deref(), &options),
            )
            .await;
        });
    }
}

#[path = "composer_style.rs"]
mod composer_style;
#[path = "new_worktree.rs"]
pub(crate) mod new_worktree;
#[path = "project_picker.rs"]
pub(crate) mod project_picker;

#[cfg(test)]
thread_local! {
    /// What the next attachment dialog picks in tests, which have no system dialog.
    static PICKED_ATTACHMENT_FILES: std::cell::RefCell<Option<Vec<std::path::PathBuf>>> = const { std::cell::RefCell::new(None) };
    static ATTACHMENT_DIALOG_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Opens the system's file dialog for `owner`'s attachments; it runs beside the window, which
/// keeps drawing, and [`picked_attachment_files`] returns the files in a later frame.
fn pick_attachment_files(ui: &mut Ui<'_>, owner: &str) {
    #[cfg(test)]
    ATTACHMENT_DIALOG_SHOWN.set(true);
    ui.show_file_dialog(("composer-attach", owner), cpui::FileDialog::open_files());
}

/// The files picked for `owner` in the dialog that closed this frame; one opened for another
/// conversation stays there.
fn picked_attachment_files(ui: &Ui<'_>, owner: &str) -> Vec<std::path::PathBuf> {
    #[cfg(test)]
    if ATTACHMENT_DIALOG_SHOWN.replace(false)
        && let Some(paths) = PICKED_ATTACHMENT_FILES.with_borrow_mut(Option::take)
    {
        return paths;
    }
    ui.file_dialog_result(("composer-attach", owner))
        .map(<[_]>::to_vec)
        .unwrap_or_default()
}

/// The original's usage chip: 24 high, `px-2 gap-1.5`, 12-pixel text, radius 8 and an `accent`
/// hover, in `color`.
struct ModelChip {
    agent: String,
    model: String,
    effort: Option<String>,
    new: bool,
    loading: bool,
}
impl ModelChip {
    fn label(&self) -> String {
        match &self.effort {
            Some(effort) => format!("{} {effort}", self.model),
            None => self.model.clone(),
        }
    }
    /// 14 for the icon, 12 for the chevron, 12 of padding and 6 between the parts, after a
    /// spinner while a new conversation's options load.
    fn width(&self, ui: &Ui<'_>, maximum: f32) -> f32 {
        let (model, effort) = self.text_widths(ui);
        let effort = if effort > 0. { effort + 6. } else { 0. };
        let spinner = if self.loading { 20. } else { 0. };
        (14. + 6. + model + effort + 6. + 12. + 12.).min(maximum) + spinner
    }
    /// The model's and the effort's measured widths, each rounded up with a pixel to spare; 0
    /// without an effort.
    fn text_widths(&self, ui: &Ui<'_>) -> (f32, f32) {
        let size = ui.theme().text_size(13.);
        let fonts = ui.font_system();
        let medium = cpui::Font::ui(size).weight(cpui::FontWeight::MEDIUM);
        let model = fonts.measure(medium, &self.model).ceil() + 1.;
        let effort = self.effort.as_ref().map_or(0., |effort| {
            fonts.measure(cpui::Font::ui(size), effort).ceil() + 1.
        });
        (model, effort)
    }
}
/// A heading over a group of menu items, at the original's `text-xs`: the composer's menus raise
/// small text to the items' size, which would make a heading look like one more grey item.
fn group_label(ui: &mut Ui<'_>, text: &str) {
    let mut theme = ui.theme();
    theme.font_size_sm = 12.;
    ui.with_theme(theme, |ui| ui.menu_label(text));
}

/// "Sonnet (1M context)" splits into "Sonnet" and "1M context": the chip and the picker's titles
/// show the first, and the picker's description starts with the second.
fn name_parts(name: &str) -> (&str, &str) {
    let name = name.trim();
    let (open, close) = if name.ends_with(')') {
        (name.rfind(" ("), ')')
    } else if name.ends_with('）') {
        (name.rfind('（'), '）')
    } else {
        (None, ')')
    };
    match open.filter(|at| *at > 0) {
        Some(at) => {
            let inner = &name[at..name.len() - close.len_utf8()];
            let inner = inner.trim_start_matches([' ', '(', '（']).trim();
            (name[..at].trim_end(), inner)
        }
        None => (name, ""),
    }
}

fn chip_model(name: &str) -> &str {
    name_parts(name).0
}

/// The picker lists the first four models, or the first three and the current one; the rest
/// open from "More models". Five or fewer are all listed, as a submenu of one would be noise.
fn split_models(count: usize, current: Option<usize>) -> (Vec<usize>, Vec<usize>) {
    const SHOWN: usize = 4;
    if count <= SHOWN + 1 {
        return ((0..count).collect(), Vec::new());
    }
    let mut main: Vec<usize> = (0..SHOWN).collect();
    if let Some(current) = current.filter(|current| (SHOWN..count).contains(current)) {
        main[SHOWN - 1] = current;
    }
    let more = (0..count).filter(|index| !main.contains(index)).collect();
    (main, more)
}

/// A model's second line: what its name's brackets said, then the agent's description.
fn model_description(suffix: &str, description: Option<&str>) -> String {
    [suffix, description.unwrap_or_default().trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Whether `word` appears in `text` with no letter, digit or underscore on either side.
fn has_word(text: &str, word: &str) -> bool {
    let edge = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(word).any(|(at, _)| {
        edge(text[..at].chars().next_back()) && edge(text[at + word.len()..].chars().next())
    })
}

/// Speed, quality and cost from 1 to 5. Agents do not report them, so they are read from the
/// family in a model's name: the first family that matches wins, and a 1M context window costs
/// one step more. Unknown names have none, and their rows show no meters.
fn model_rating(value: &str, name: &str) -> Option<[u8; 3]> {
    let text = format!("{value} {name}").to_lowercase();
    let has = |part: &str| text.contains(part);
    let gpt = |tail: fn(&str) -> bool| {
        text.match_indices("gpt").any(|(at, _)| {
            let rest = &text[at + 3..];
            tail(rest.strip_prefix('-').unwrap_or(rest))
        })
    };
    let families = [
        (has("fable"), [1, 5, 5]),
        (has("opus"), [2, 5, 4]),
        (has("sonnet"), [4, 4, 3]),
        (has("haiku"), [5, 3, 1]),
        (has_word(&text, "sol"), [2, 5, 4]),
        (has("astra"), [1, 5, 5]),
        (has("terra"), [3, 4, 3]),
        (has("luna"), [5, 3, 2]),
        (has("flash") || has("lite") || has("turbo"), [5, 3, 1]),
        (has("gemini"), [3, 5, 3]),
        (has("minimax"), [3, 4, 1]),
        (has("nano"), [5, 2, 1]),
        (has("mini"), [5, 3, 1]),
        (has("deepseek"), [3, 4, 1]),
        (has("kimi") || has_word(&text, "k2"), [3, 4, 2]),
        (has("qwen") || has("glm"), [3, 4, 2]),
        (has("grok"), [3, 4, 3]),
        (gpt(|rest| rest.starts_with("oss")), [4, 3, 1]),
        (has("codex"), [3, 4, 3]),
        (
            gpt(|rest| rest.starts_with(|c: char| c.is_ascii_digit())),
            [3, 4, 3],
        ),
        (
            ["o1", "o3", "o4"].iter().any(|word| has_word(&text, word)),
            [2, 5, 4],
        ),
    ];
    let [speed, quality, cost] = families.into_iter().find(|(hit, _)| *hit)?.1;
    let long = has_word(&text, "1m");
    Some([speed, quality, (cost + u8::from(long)).min(5)])
}

#[derive(Clone, Copy)]
struct PickerLook {
    fill: cpui::Color,
    strong: cpui::Color,
    secondary: cpui::Color,
    muted: cpui::Color,
    accent: cpui::Color,
    /// A meter's lit and unlit segments.
    bar: cpui::Color,
    bar_off: cpui::Color,
    /// The room inside a row: the picker's width less the card's 4-pixel inset and a row's 8 on
    /// both sides.
    row: f32,
    /// Whether the listed models carry speed, quality and cost meters.
    meters: bool,
    compact: bool,
}

/// Three 40-pixel columns 8 apart, for the meters and their headings.
const METERS_WIDTH: f32 = 3. * 40. + 2. * 8.;

/// The picker is 420 wide, room for a model's name and what it is for beside the meters, or the
/// window less 16 on each side when that is narrower.
fn picker_width(ui: &Ui<'_>) -> f32 {
    420_f32.min(ui.window_size().0 - 32.).max(160.)
}

/// "More models" opens beside the picker, 260 wide when the window has room.
fn flyout_width(ui: &Ui<'_>) -> f32 {
    260_f32.min(ui.window_size().0 - 32.).max(160.)
}

/// A small uppercase heading at the top of the picker, over the meters' column names when the
/// models have meters.
fn picker_head(ui: &mut Ui<'_>, look: &PickerLook, text: &str) {
    ui.row()
        .w_fill()
        .h(28)
        .px(8)
        .pt(4)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.text(text.to_uppercase())
                .text_size(10.)
                .font_medium()
                .text_color(look.muted);
            ui.spacer();
            if !look.meters {
                return;
            }
            ui.row().w(METERS_WIDTH).gap(8).children(|ui| {
                for key in ["composer.speed", "composer.quality", "composer.cost"] {
                    ui.row().w(40).justify_center().children(|ui| {
                        ui.text(assets::t(key).to_uppercase())
                            .text_size(10.)
                            .font_medium()
                            .text_color(look.muted);
                    });
                }
            });
        });
}

/// Speed, quality and cost as three meters of five segments; a lit row's are in the accent.
fn rating_meters(ui: &mut Ui<'_>, look: &PickerLook, rating: Option<[u8; 3]>, lit: bool) {
    ui.row()
        .w(METERS_WIDTH)
        .gap(8)
        .items_center()
        .children(|ui| {
            let Some(rating) = rating else {
                return;
            };
            let on = if lit { look.accent } else { look.bar };
            for level in rating {
                ui.row().w(40).h(4).gap(2).children(|ui| {
                    for segment in 0..5 {
                        let color = if segment < level { on } else { look.bar_off };
                        ui.row().w_fill().h(4).rounded(1).bg(color).children(|_| {});
                    }
                });
            }
        });
}

/// What a model row reports: whether it was chosen, and whether the pointer or the keyboard is
/// on it.
struct RowState {
    chosen: bool,
    lit: bool,
}

enum PickerEntry<'a> {
    Model(&'a str),
    Access,
}

fn picker_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    mark: &cpui::Bitmap,
    choice: &arco_proto::ConfigChoice,
    entry: PickerEntry<'_>,
    checked: bool,
) -> RowState {
    let name = &choice.name;
    let (title, description) = match entry {
        PickerEntry::Model(summary) => (name_parts(name).0, summary),
        PickerEntry::Access => (
            name.as_str(),
            choice.description.as_deref().unwrap_or_default().trim(),
        ),
    };
    let font = cpui::Font::ui(ui.theme().text_size(13.)).weight(cpui::FontWeight::MEDIUM);
    // The 20-pixel mark and the 10-pixel gap after it, the check with its gap, and the meters.
    let check = if checked { 18. } else { 0. };
    let meters = if look.meters { METERS_WIDTH + 10. } else { 0. };
    let text = (look.row - 30. - meters).max(0.);
    let width = (ui.font_system().measure(font, title).ceil() + 1.).min((text - check).max(0.));
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    let rating = look
        .meters
        .then(|| model_rating(&choice.value, name))
        .flatten();
    let mut lit_now = false;
    let chosen = ui
        .menu_option_row(name, checked, |ui, lit| {
            lit_now = lit;
            let background = match (lit, checked) {
                (true, _) => look.fill,
                (false, true) => look.fill.alpha(0.6),
                (false, false) => look.fill.alpha(0.),
            };
            ui.row()
                .w_fill()
                .min_h(if look.compact { 34 } else { 44 })
                .px(8)
                .py(if look.compact { 4 } else { 6 })
                .gap(10)
                .items_center()
                .rounded(6)
                .bg(background)
                .children(|ui| {
                    ui.row()
                        .w(20)
                        .h(20)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            ui.image(mark).size(16, 16);
                        });
                    ui.column().w(text).children(|ui| {
                        ui.row().w_fill().gap(4).items_center().children(|ui| {
                            ui.text(title)
                                .text_size(13.)
                                .font_medium()
                                .text_color(look.strong)
                                .w(width)
                                .truncate();
                            if let Some(check) = &check {
                                ui.image(check).size(14, 14);
                            }
                        });
                        if !description.is_empty() {
                            let body = ui
                                .text(description)
                                .text_size(12.)
                                .text_color(look.secondary)
                                .w(text);
                            if matches!(entry, PickerEntry::Model(_)) {
                                body.truncate();
                            }
                        }
                    });
                    if look.meters {
                        rating_meters(ui, look, rating, lit || checked);
                    }
                });
        })
        .clicked();
    RowState {
        chosen,
        lit: lit_now,
    }
}

/// One line of "More models": the agent's mark, the name and a check when chosen, filled as the
/// picker's rows are. What the model is for shows under the list while the row is lit.
fn more_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    mark: &cpui::Bitmap,
    name: &str,
    checked: bool,
    width: f32,
) -> (cpui::Response, bool) {
    let font = cpui::Font::ui(ui.theme().text_size(13.)).weight(cpui::FontWeight::MEDIUM);
    // The flyout's 4-pixel inset and a row's 8 on both sides, the 20-pixel mark and its gap,
    // and the check with its gap.
    let check = if checked { 18. } else { 0. };
    let room = (width - 24. - 30. - check).max(0.);
    let text = (ui.font_system().measure(font, name).ceil() + 1.).min(room);
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    let mut lit_now = false;
    let row = ui.menu_option_row(name, checked, |ui, lit| {
        lit_now = lit;
        let background = match (lit, checked) {
            (true, _) => look.fill,
            (false, true) => look.fill.alpha(0.6),
            (false, false) => look.fill.alpha(0.),
        };
        ui.row()
            .w_fill()
            .min_h(32)
            .px(8)
            .gap(10)
            .items_center()
            .rounded(6)
            .bg(background)
            .children(|ui| {
                ui.row()
                    .w(20)
                    .h(20)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        ui.image(mark).size(16, 16);
                    });
                ui.row().gap(4).items_center().children(|ui| {
                    ui.text(name)
                        .text_size(13.)
                        .font_medium()
                        .text_color(look.strong)
                        .w(text)
                        .truncate();
                    if let Some(check) = &check {
                        ui.image(check).size(14, 14);
                    }
                });
            });
    });
    (row, lit_now)
}

/// One line of a list: the name, and a check when chosen; the description shows as a tooltip.
/// Returns whether it was chosen.
fn flyout_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    name: &str,
    description: Option<&str>,
    checked: bool,
    width: f32,
) -> bool {
    let font = cpui::Font::ui(ui.theme().text_size(13.));
    let check = if checked { 18. } else { 0. };
    let room = (width - 16. - check).max(0.);
    let text = (ui.font_system().measure(font, name).ceil() + 1.).min(room);
    let check = checked.then(|| assets::icon_color_at(ui, "check", false, look.accent, 14.));
    let row = ui.menu_option_row(name, checked, |ui, lit| {
        let background = if lit { look.fill } else { look.fill.alpha(0.) };
        ui.row()
            .w_fill()
            .min_h(32)
            .px(8)
            .gap(4)
            .items_center()
            .rounded(6)
            .bg(background)
            .children(|ui| {
                ui.text(name)
                    .text_size(13.)
                    .text_color(look.strong)
                    .w(text)
                    .truncate();
                if let Some(check) = &check {
                    ui.image(check).size(14, 14);
                }
            });
    });
    if let Some(description) = description.filter(|description| !description.is_empty()) {
        ui.tooltip(&row, description);
    }
    row.clicked()
}

const MORE_ROW: f32 = 32.;
const MORE_HEADING: f32 = 22.;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum MoreRow {
    Heading(usize),
    Model(usize),
}

#[derive(Default)]
pub(crate) struct ModelCatalog {
    names: Vec<String>,
    value: Option<String>,
    current: Option<usize>,
    main: Vec<usize>,
    more: Vec<usize>,
    query: Option<String>,
    rows: Vec<MoreRow>,
    height: f32,
    focus: Option<usize>,
}

impl crate::application::Product {
    pub(crate) fn replace_options(&mut self, options: Vec<arco_proto::ConfigOption>) {
        self.model_catalog = ModelCatalog::default();
        self.options = options;
    }
}

impl ModelCatalog {
    fn prepare(&mut self, option: &arco_proto::ConfigOption) {
        if self.value.is_some()
            && self.names.len() == option.choices.len()
            && self.value.as_deref() == Some(option.current_value.as_str())
        {
            return;
        }
        if self.value.is_none() || self.names.len() != option.choices.len() {
            self.names = option
                .choices
                .iter()
                .map(|choice| choice.name.to_lowercase())
                .collect();
        }
        self.value = Some(option.current_value.clone());
        self.current = option
            .choices
            .iter()
            .position(|choice| choice.value == option.current_value);
        (self.main, self.more) = split_models(option.choices.len(), self.current);
        self.query = None;
        self.focus = None;
    }

    fn filter(&mut self, option: &arco_proto::ConfigOption, query: &str) -> bool {
        if self.query.as_deref() == Some(query) {
            return false;
        }
        self.query = Some(query.into());
        let query = query.to_lowercase();
        self.rows.clear();
        self.height = 0.;
        self.focus = None;
        let mut group = None;
        for &at in &self.more {
            if !self.names[at].contains(&query) {
                continue;
            }
            let next = option.choices[at]
                .group
                .as_deref()
                .filter(|name| !name.is_empty());
            if next.is_some() && next != group {
                self.rows.push(MoreRow::Heading(at));
                self.height += MORE_HEADING;
            }
            group = next;
            self.rows.push(MoreRow::Model(at));
            self.height += MORE_ROW;
        }
        true
    }

    fn neighbor(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.rows.len();
        if count == 0 {
            return None;
        }
        let step = |at| {
            if down {
                (at + 1) % count
            } else {
                (at + count - 1) % count
            }
        };
        let at = step(from.unwrap_or(if down { count - 1 } else { 0 }));
        Some(if matches!(self.rows[at], MoreRow::Heading(_)) {
            step(at)
        } else {
            at
        })
    }
}

struct MoreModels<'a> {
    mark: &'a cpui::Bitmap,
    option: &'a arco_proto::ConfigOption,
    width: f32,
}

fn more_models(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    list: &MoreModels<'_>,
    catalog: &mut ModelCatalog,
    search: &mut String,
) -> Option<usize> {
    let searchable = catalog.more.len() > 12;
    let mut picked = None;
    let mut lit = None;
    ui.column().w(list.width).children(|ui| {
        let navigating = ui.input().preedit.is_empty();
        let down = navigating && ui.take_key(Key::Down);
        let up = navigating && ui.take_key(Key::Up);
        if searchable {
            ui.column().w_fill().px(6).pb(6).children(|ui| {
                ui.text_input(search)
                    .placeholder(assets::t("composer.searchModels"))
                    .w_fill()
                    .autofocus();
            });
        }
        let filtered = catalog.filter(list.option, if searchable { search.as_str() } else { "" });
        if catalog.rows.is_empty() {
            ui.row().w_fill().h(32).px(8).items_center().children(|ui| {
                ui.text(assets::t("find.noResults"))
                    .text_size(12.)
                    .text_color(look.muted);
            });
            return;
        }
        let target = catalog.focus;
        let mut focused = None;
        let shown = ui
            .list(catalog.rows.len())
            .estimated_row_height(MORE_ROW)
            .h(catalog.height.min(240.))
            .row_key(|index| catalog.rows[index])
            .show(|ui, index| match catalog.rows[index] {
                MoreRow::Heading(at) => {
                    let heading = list.option.choices[at].group.as_deref().unwrap_or_default();
                    ui.row()
                        .w_fill()
                        .h(MORE_HEADING)
                        .px(8)
                        .items_end()
                        .children(|ui| {
                            ui.text(heading)
                                .text_size(11.)
                                .font_medium()
                                .text_color(look.muted)
                                .w_fill()
                                .truncate();
                        });
                }
                MoreRow::Model(at) => {
                    let (row, highlighted) = more_row(
                        ui,
                        look,
                        list.mark,
                        &list.option.choices[at].name,
                        false,
                        list.width,
                    );
                    if target == Some(index) {
                        ui.focus(&row);
                    }
                    if ui.is_focused(&row) {
                        focused = Some(index);
                    }
                    if row.clicked() {
                        picked = Some(at);
                    }
                    if highlighted {
                        lit = Some(at);
                    }
                }
            });
        if down || up {
            catalog.focus = catalog.neighbor(target.or(focused), down);
        } else if focused == target {
            catalog.focus = None;
        }
        if let Some(index) = catalog.focus.or(target) {
            ui.scroll_to_row(&shown, index);
            if catalog.focus.is_some() {
                ui.waker().wake();
            }
        } else if filtered {
            ui.set_top_row(&shown, 0, 0.);
        }
        if let Some(note) = lit
            .and_then(|at| list.option.choices[at].description.as_deref())
            .filter(|note| !note.is_empty())
        {
            ui.separator();
            ui.column().w_fill().px(8).pt(6).pb(4).children(|ui| {
                ui.text(note)
                    .text_size(12.)
                    .text_color(look.muted)
                    .w(list.width - 16.)
                    .line_clamp(2);
            });
        }
    });
    picked
}

/// The reasoning effort: its name on a line of its own, then the levels as segments that share
/// the row; a segment's tooltip says what its level is for. Levels whose names do not fit side
/// by side are listed instead. Returns the level picked this frame.
fn effort_control(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    option: &arco_proto::ConfigOption,
) -> Option<String> {
    let mut value = option.current_value.clone();
    let names: Vec<String> = option
        .choices
        .iter()
        .map(|choice| capitalized(&choice.name))
        .collect();
    // A small segment pads its name with 10/14 of 1.25 spacings on each side, and the track
    // keeps 2 pixels around and between the segments.
    let segment = cpui::Font::ui(ui.theme().text_size(12.)).weight(cpui::FontWeight::MEDIUM);
    let padding = 2. * ui.theme().spacing * 1.25 * 10. / 14.;
    let fonts = ui.font_system();
    let natural: f32 = names
        .iter()
        .map(|name| fonts.measure(segment, name).ceil() + padding)
        .sum();
    let fits = natural + 2. * (names.len() + 1) as f32 <= look.row;
    let mut changed = false;
    // The card's 4-pixel inset and a row's 8, as the model rows above.
    ui.column()
        .w_fill()
        .px(12)
        .pt(8)
        .pb(10)
        .gap(8)
        .children(|ui| {
            ui.text(&option.name)
                .text_size(13.)
                .text_color(look.secondary)
                .w_fill()
                .truncate();
            if !fits {
                for (choice, name) in option.choices.iter().zip(&names) {
                    let checked = choice.value == option.current_value;
                    let description = choice.description.as_deref();
                    if flyout_row(ui, look, name, description, checked, look.row) {
                        value = choice.value.clone();
                        changed = !checked;
                    }
                }
                return;
            }
            let mut theme = ui.theme();
            theme.control_height_sm = 28.;
            theme.font_size_sm = ui.theme().text_size(12.);
            theme.radius = 8.;
            theme.radius_sm = 6.;
            // The track is the rows' hover fill; in dark themes the default surface would sink
            // into it, so the chosen segment's card is lifted with the foreground instead.
            theme.muted = look.fill;
            if theme.is_dark() {
                theme.surface = look.strong.alpha(0.16);
            }
            ui.with_theme(theme, |ui| {
                changed = ui
                    .segmented(&mut value)
                    .small()
                    .inset(2.)
                    .w_fill()
                    .aria_label(&option.name)
                    .children(|group| {
                        for (choice, name) in option.choices.iter().zip(&names) {
                            let item = group.item(choice.value.clone(), name);
                            if let Some(description) = choice
                                .description
                                .as_deref()
                                .filter(|description| !description.is_empty())
                            {
                                item.tooltip(description);
                            }
                        }
                    });
            });
        });
    changed.then_some(value)
}

/// A speed tier as a switch beside `icon`, named after
/// the choice at `on`. Returns the choice made this frame.
fn switch_row(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    option: &arco_proto::ConfigOption,
    icon: &str,
    off: usize,
    on: usize,
) -> Option<String> {
    let (Some(off), Some(on)) = (option.choices.get(off), option.choices.get(on)) else {
        return None;
    };
    let mut enabled = option.current_value == on.value;
    let icon = assets::icon_color_at(ui, icon, false, look.secondary, 16.);
    let mut changed = false;
    let (_, row) = ui
        .row()
        .w_fill()
        .h(32)
        .px(8)
        .gap(10)
        .items_center()
        .children_with_response(|ui| {
            ui.row()
                .w(20)
                .h(20)
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.image(&icon).size(16, 16);
                });
            ui.text(&on.name)
                .text_size(13.)
                .text_color(look.strong)
                .w_fill()
                .truncate();
            changed = ui
                .switch(&mut enabled, "")
                .size(26, 16)
                .aria_label(&on.name)
                .changed();
        });
    // The whole row toggles, as the rows above it choose; a click on the switch is its own.
    if row.clicked() && !changed {
        enabled = !enabled;
        changed = true;
    }
    let description = on.description.as_deref().or(option.description.as_deref());
    if let Some(description) = description.filter(|description| !description.is_empty()) {
        ui.tooltip(&row, description);
    }
    changed.then(|| if enabled { &on.value } else { &off.value }.clone())
}

fn access_control(
    ui: &mut Ui<'_>,
    options: &[arco_proto::ConfigOption],
    access: &[usize],
    plan: Option<composer_style::Plan<'_>>,
    shown: usize,
    room: f32,
) -> (Option<(String, String)>, f32) {
    let palette = assets::current_palette();
    let red = assets::color(&palette["errorForeground"]);
    let option = &options[shown];
    let shared_plan = plan.is_some_and(|p| p.index == shown && p.active);
    let current = composer_style::current(option).filter(|_| !shared_plan);
    let danger = current.is_some_and(|choice| choice.danger);
    let label = if shared_plan {
        assets::t("settings.permissions")
    } else {
        composer_style::label(option)
    };
    let mut natural = composer_style::width(ui, label, 200.);
    // A shared mode relabels access while planning. Keep the switch in place on return.
    if let Some(plan) = plan.filter(|p| p.index == shown) {
        natural = natural
            .max(composer_style::width(ui, &plan.off.name, 200.))
            .max(composer_style::width(
                ui,
                assets::t("settings.permissions"),
                200.,
            ));
    }
    let mut theme = ui.theme();
    if danger {
        theme.foreground = red;
        theme.muted_foreground = red;
    }
    let icon = assets::icon_color_at(
        ui,
        current.map_or("hand", composer_style::level_icon),
        false,
        theme.muted_foreground,
        16.,
    );
    let trigger = ui.with_theme(theme, |ui| {
        if room < 72. {
            ui.with_theme(composer_style::controls(ui), |ui| {
                ui.button(label)
                    .icon(&icon)
                    .icon_only()
                    .small()
                    .ghost()
                    .tooltip(label)
                    .response()
            })
        } else {
            composer_style::trigger(
                ui,
                label,
                &icon,
                natural.min(room),
                (room < natural).then_some(label),
            )
        }
    });
    let (window_width, window_height) = ui.window_size();
    let panel = 384_f32.min((window_width - 24.).max(160.));
    let max_height = (window_height - 180.).clamp(128., 440.);
    let muted = ui.theme().muted_foreground;
    let line = ui.theme().foreground;
    let look = PickerLook {
        fill: assets::color(&palette["accent"]),
        strong: line,
        secondary: muted,
        muted: muted.alpha(0.8),
        accent: assets::color(&palette["primary"]),
        bar: line.alpha(0.28),
        bar_off: line.alpha(0.08),
        row: panel - 2. * (4. + 8.) - 4.,
        meters: false,
        compact: false,
    };
    let mut picked = None;
    ui.popover(&trigger)
        .side(cpui::Side::Top)
        .w(panel)
        .compact()
        .children(|ui| {
            ui.scroll()
                .w_fill()
                .max_h(max_height)
                .gap(0)
                .children(|ui| {
                    for (group, &index) in access.iter().enumerate() {
                        if group > 0 {
                            ui.separator();
                        }
                        let option = &options[index];
                        ui.column().w_fill().p(4).children(|ui| {
                            if access.len() > 1 {
                                picker_head(ui, &look, &option.name);
                            }
                            for choice in &option.choices {
                                if plan
                                    .is_some_and(|p| p.index == index && p.on.value == choice.value)
                                {
                                    continue;
                                }
                                let mut row = look;
                                if choice.danger {
                                    row.strong = red;
                                }
                                let tint = if choice.danger { red } else { look.secondary };
                                let mark = assets::icon_color_at(
                                    ui,
                                    composer_style::level_icon(choice),
                                    false,
                                    tint,
                                    16.,
                                );
                                let checked = choice.value == option.current_value;
                                if picker_row(ui, &row, &mark, choice, PickerEntry::Access, checked)
                                    .chosen
                                {
                                    if !checked {
                                        picked = Some((option.id.clone(), choice.value.clone()));
                                    }
                                    ui.close_popover();
                                }
                            }
                        });
                    }
                });
        });
    (picked, if room < 72. { 28. } else { natural.min(room) })
}

/// The picker's last line: the model under the pointer or the keyboard, else the chosen one, with
/// what it is for; then the keys that move through the list and choose.
fn picker_foot(ui: &mut Ui<'_>, look: &PickerLook, caption: &str, width: f32) {
    let mut keys = ui.theme();
    keys.font_size_sm = ui.theme().text_size(11.);
    keys.muted = look.fill;
    keys.muted_foreground = look.secondary;
    // 12 on the left, 8 on the right, the gap before the keys, the panel's border, and the keys:
    // each pads its glyphs with 5 on both sides and is at least as wide as it is tall.
    let fonts = ui.font_system();
    let key = cpui::Font::ui(keys.font_size_sm).weight(cpui::FontWeight::MEDIUM);
    let cap = keys.font_size_sm + 8.;
    let keys_width: f32 = ["↑↓", "↵"]
        .iter()
        .map(|glyphs| (fonts.measure(key, glyphs).ceil() + 10.).max(cap))
        .sum::<f32>()
        + 4.;
    let room = (width - 12. - 8. - 12. - 2. - keys_width).max(0.);
    let font = cpui::Font::ui(ui.theme().text_size(12.));
    let text = (ui.font_system().measure(font, caption).ceil() + 1.).min(room);
    ui.row()
        .w_fill()
        .min_h(36)
        .pl(12)
        .pr(8)
        .py(6)
        .gap(12)
        .items_center()
        .children(|ui| {
            ui.text(caption)
                .text_size(12.)
                .text_color(look.secondary)
                .w(text)
                .truncate();
            ui.spacer();
            ui.with_theme(keys, |ui| {
                ui.row().gap(4).items_center().children(|ui| {
                    ui.kbd("↑↓");
                    ui.kbd("↵");
                });
            });
        });
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

// Rate-limit windows are provider data. Keep them separate from the conversation budget.
fn quota_parts(label: &str) -> (&str, &str) {
    let s = label.trim();
    let duration = |x: &str| {
        let Some((unit, n)) = x.as_bytes().split_last() else {
            return false;
        };
        matches!(*unit, b'h' | b'd' | b'm' | b'w')
            && !n.is_empty()
            && n.iter().all(u8::is_ascii_digit)
    };
    if let Some((group, span)) = s.strip_suffix(')').and_then(|v| v.rsplit_once(" ("))
        && duration(span)
    {
        return (group.trim_end(), span);
    }
    ("", s)
}

fn quota_card(
    ui: &mut Ui<'_>,
    limits: &[arco_proto::RateLimit],
    used: bool,
    zh: bool,
    width: f32,
) -> Option<bool> {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_millis() as i64);
    let mut groups = Vec::<(&str, Vec<(&str, &arco_proto::RateLimit)>)>::new();
    for limit in limits {
        let (group, span) = quota_parts(&limit.label);
        if let Some((_, windows)) = groups.iter_mut().find(|(key, _)| *key == group) {
            windows.push((span, limit));
        } else {
            groups.push((group, vec![(span, limit)]));
        }
    }
    let mut view = used;
    let theme = ui.theme();
    let muted = theme.muted_foreground;
    let dark = theme.is_dark();
    let clock = assets::icon_color_at(ui, "history", false, muted, 12.);
    let height = (ui.window_size().1 - 148.).clamp(102., 330.);
    ui.column().w_fill().gap(7).children(|ui| {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(tr("套餐额度", "Plan limits"))
                .font_medium()
                .text_size(13.);
            ui.spacer();
            let mut tabs = crate::settings::segmented_theme(ui);
            tabs.font_size = 11.;
            tabs.control_height = 24.;
            ui.with_theme(tabs, |ui| {
                ui.segmented(&mut view)
                    .aria_label(tr("额度显示方式", "Display limits as"))
                    .children(|group| {
                        group.item(false, tr("剩余", "Left"));
                        group.item(true, tr("已用", "Used"));
                    })
            });
        });
        ui.scroll().max_h(height).w_fill().gap(8).children(|ui| {
            for (index, (group, rows)) in groups.into_iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                ui.column().w_fill().gap(4).children(|ui| {
                    if !group.is_empty() {
                        let heading = if zh {
                            match group {
                                "Gemini Models" | "Gemini models" => "Gemini 系列",
                                "Claude and GPT models" | "Claude and GPT Models" => {
                                    "Claude 和 GPT 系列"
                                }
                                _ => group,
                            }
                        } else {
                            group
                        };
                        ui.row().w_fill().gap(5).items_center().children(|ui| {
                            let logos: &[&str] = match group {
                                "Gemini Models" | "Gemini models" => &["gemini"],
                                "Claude and GPT models" | "Claude and GPT Models" => {
                                    &["claude", "codex"]
                                }
                                _ => &[],
                            };
                            for id in logos {
                                let logo =
                                    assets::icon_color_at(ui, id, true, theme.foreground, 14.);
                                ui.image(&logo).size(14, 14);
                            }
                            ui.text(heading).font_medium().text_size(12.).w_fill();
                        });
                    }
                    let columns =
                        if width >= 270. && rows.iter().all(|(s, _)| s.chars().count() <= 8) {
                            2
                        } else {
                            1
                        };
                    for chunk in rows.chunks(columns) {
                        let has_reset = chunk.iter().any(|(_, limit)| limit.resets_at.is_some());
                        ui.row().w_fill().gap(18).children(|ui| {
                            for &(span, limit) in chunk {
                                let value = if view {
                                    limit.used_percent
                                } else {
                                    100. - limit.used_percent
                                }
                                .clamp(0., 100.)
                                .round();
                                let fill = if limit.used_percent >= 100. {
                                    if dark { 0xfa7777 } else { 0xd84643 }
                                } else if limit.used_percent >= 80. {
                                    if dark { 0xf3ba62 } else { 0xcc7a1a }
                                } else if dark {
                                    0x72b6ff
                                } else {
                                    0x4987ed
                                };
                                let tint = cpui::Color::hex(fill);
                                let reset =
                                    crate::settings::agents::limit_reset(limit.resets_at, now);
                                let window = if zh {
                                    match span {
                                        "7d" => "7 天",
                                        "5h" => "5 小时",
                                        "1d" => "1 天",
                                        "24h" => "24 小时",
                                        _ => span,
                                    }
                                } else {
                                    span
                                };
                                ui.column().w_fill().gap(4).children(|ui| {
                                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                                        ui.text(window).text_size(11.).muted().w_fill().truncate();
                                        ui.text(format!("{value:.0}%"))
                                            .text_size(13.)
                                            .font_medium()
                                            .text_color(if limit.used_percent >= 80. {
                                                tint
                                            } else {
                                                theme.foreground
                                            });
                                    });
                                    // A static track uses only the current reported fraction.
                                    ui.canvas(cpui::Sizing::FILL, 4).paint(|p| {
                                        let (w, h) = p.size();
                                        p.rounded(
                                            cpui::Rect::new(0., 0., w, h),
                                            2.,
                                            theme.foreground.alpha(0.085),
                                        );
                                        if value > 0. {
                                            p.rounded(
                                                cpui::Rect::new(
                                                    0.,
                                                    0.,
                                                    (w * value as f32 / 100.).max(h).min(w),
                                                    h,
                                                ),
                                                2.,
                                                tint,
                                            );
                                        }
                                    });
                                    if has_reset {
                                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                                            ui.image(&clock).size(12, 12);
                                            ui.text(if reset.is_empty() {
                                                tr("暂无重置时间", "No reset time")
                                            } else {
                                                reset.as_str()
                                            })
                                            .text_size(11.)
                                            .muted()
                                            .w_fill()
                                            .truncate();
                                        });
                                    }
                                    if let Some(detail) =
                                        limit.detail.as_deref().filter(|v| !v.is_empty())
                                    {
                                        ui.text(detail).text_size(11.).muted().w_fill();
                                    }
                                });
                            }
                        });
                    }
                });
            }
        });
    });
    (view != used).then_some(view)
}

// Keep formatting the operands and building the details off the streaming path.
fn speed_card(ui: &mut Ui<'_>, speed: arco_proto::OutputSpeed, label: &str, hint: &str, zh: bool) {
    use arco_proto::OutputSpeedBasis;
    let theme = ui.theme();
    let tr = |cn, en| if zh { cn } else { en };
    let elapsed = speed
        .elapsed_micros
        .map_or(speed.ms as f64 / 1000., |us| us as f64 / 1_000_000.);
    let duration = if elapsed < 0.001 {
        format!("{} µs", speed.elapsed_micros.unwrap_or_default())
    } else if elapsed < 1. {
        format!("{:.2} ms", elapsed * 1000.)
    } else {
        format!("{elapsed:.2} s")
    };
    let (interval, note) = match speed.basis {
        Some(OutputSpeedBasis::TurnAverage) => (
            tr("整轮耗时", "Full turn"),
            tr(
                "按整轮输出量估算，耗时包含等待和工具执行。",
                "Includes time spent waiting and running tools during the turn.",
            ),
        ),
        Some(OutputSpeedBasis::CounterWindow) => (
            tr("观测时长", "Sample time"),
            tr(
                "按原生计数的增量估算。输出量可能包含推理和工具参数。",
                "Based on observed counter changes. Output may include reasoning and tool arguments.",
            ),
        ),
        None => (tr("耗时", "Elapsed"), hint),
    };
    let number = |ui: &mut Ui<'_>, caption: &str, value: &str| {
        ui.column().w_fill().gap(4).items_center().children(|ui| {
            ui.text(caption).text_size(12.).line_height(18.).muted();
            ui.text(value)
                .text_size(15.)
                .line_height(22.)
                .font_medium()
                .tabular_nums(true);
        });
    };
    ui.column().w_fill().gap(12).children(|ui| {
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            let icon = assets::icon_color_at(ui, "output-speed", false, theme.accent, 18.);
            ui.image(&icon).size(18, 18);
            ui.text(tr("输出速度", "Output rate"))
                .text_size(14.)
                .font_medium();
            ui.spacer();
            ui.text(label)
                .text_size(15.)
                .font_medium()
                .tabular_nums(true);
        });
        ui.row()
            .w_fill()
            .items_center()
            .py(11)
            .px(8)
            .gap(6)
            .rounded(10)
            .bg(theme
                .foreground
                .alpha(if theme.is_dark() { 0.08 } else { 0.045 }))
            .children(|ui| {
                number(
                    ui,
                    tr("输出增量", "Output"),
                    &format!("{} tokens", speed.tokens),
                );
                ui.text("÷").text_size(19.).muted();
                number(ui, interval, &duration);
            });
        ui.text(note)
            .w_fill()
            .text_size(13.)
            .line_height(21.)
            .muted();
    });
}

fn speed_meter(ui: &mut Ui<'_>, speed: arco_proto::OutputSpeed, rate: f64, zh: bool) {
    let hint = assets::t(match speed.basis {
        Some(arco_proto::OutputSpeedBasis::CounterWindow) => "composer.speedCounter",
        Some(arco_proto::OutputSpeedBasis::TurnAverage) => "composer.speedTurn",
        None if speed.approximate => "composer.speedApprox",
        None => "composer.speedStreamed",
    });
    let label = format!("{rate:.1} t/s");
    let gauge = assets::speed_icon(ui);
    let mut theme = ui.theme();
    theme.font_size_sm = 12.;
    theme.foreground = theme.muted_foreground;
    theme.control_height_sm = 24.;
    theme.spacing = 4.;
    let trigger = ui.with_theme(theme, |ui| {
        ui.button(&label)
            .icon(&gauge)
            .icon_size(16.)
            .small()
            .ghost()
            .response()
    });
    ui.aria_description(&trigger, hint);
    let width = (ui.window_size().0 - 32.)
        .min(320. * theme.text_scale)
        .max(200.);
    let card = ui
        .popover(&trigger)
        .side(cpui::Side::Top)
        .align(cpui::Align::End)
        .w(width)
        .compact()
        .dialog(&label)
        .children(|ui| {
            ui.column()
                .w_fill()
                .p(16)
                .children(|ui| speed_card(ui, speed, &label, hint, zh));
        });
    if card.is_none() {
        ui.hover_card(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(width)
            .children(|ui| speed_card(ui, speed, &label, hint, zh));
    }
}

/// Match the bar to the displayed percentage. Return its anchor for the quota card.
/// The context ring keeps its independent text tooltip.
fn usage_meter(
    ui: &mut Ui<'_>,
    used: f32,
    color: cpui::Color,
    bar: bool,
    value: &str,
    label: &str,
    tip: &str,
) -> Option<cpui::Response> {
    let palette = assets::current_palette();
    let hover = assets::color(&palette["accent"]);
    let track = assets::color(&palette["border"]);
    let muted = ui.theme().muted_foreground;
    let size = ui.theme().text_size(12.);
    let font = cpui::Font::ui(size).weight(cpui::FontWeight::MEDIUM);
    let value_width = ui.font_system().measure(font, value);
    let icon = if bar { 19. } else { 12. };
    // px-1.5 on both sides, the icon and a 4-pixel gap after it.
    let width = (12. + icon + 4. + value_width).ceil() + 1.;
    let used = used.clamp(0., 1.);
    let mut meter = None;
    ui.row().w(width).children(|ui| {
        meter = Some(ui.action_row(label, None, |ui, response| {
            let background = if response.hovered() {
                hover
            } else {
                hover.alpha(0.)
            };
            ui.row()
                .w_fill()
                .h(24)
                .px(6)
                .gap(4)
                .items_center()
                .rounded(6)
                .bg(background)
                .children(|ui| {
                    if bar {
                        ui.canvas(19, 12).paint(|p| {
                            let ink = if used > 0. && color == muted {
                                cpui::Color::hex(if p.theme().is_dark() {
                                    0x55c6a3
                                } else {
                                    0x119170
                                })
                            } else {
                                color
                            };
                            for i in 0..4 {
                                let x = i as f32 * 5.;
                                let fill = (4. * used - i as f32).clamp(0., 1.);
                                p.rounded(cpui::Rect::new(x, 2., 3.5, 8.), 1.5, track);
                                if fill > 0. {
                                    p.rounded(
                                        cpui::Rect::new(x, 2., (3.5 * fill).max(1.), 8.),
                                        1.5,
                                        ink,
                                    );
                                }
                            }
                        });
                    } else {
                        ui.canvas(12, 12).paint(|p| {
                            p.circle((6., 6.), 4.5, 1.5, track);
                            let angle = |at: f32| {
                                at.min(used) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2
                            };
                            for step in 0..(used * 40.).ceil() as usize {
                                let a = angle(step as f32 / 40.);
                                let b = angle((step + 1) as f32 / 40.);
                                p.line(
                                    (6. + a.cos() * 4.5, 6. + a.sin() * 4.5),
                                    (6. + b.cos() * 4.5, 6. + b.sin() * 4.5),
                                    1.5,
                                    color,
                                );
                            }
                        });
                    }
                    ui.text(value)
                        .text_size(12.)
                        .font_medium()
                        .tabular_nums(true)
                        .text_color(muted);
                });
        }));
    });
    if bar {
        return meter;
    }
    if let Some(meter) = meter {
        ui.tooltip(&meter, tip);
        // Clicked or pressed, the details stay open, for touch and the keyboard.
        ui.popover(&meter)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(260)
            .compact()
            .dialog(label)
            .children(|ui| {
                ui.column().w_fill().px(12).py(8).children(|ui| {
                    ui.text(tip).text_size(12.).w_fill();
                });
            });
    }
    None
}

fn append_path_hint(draft: &mut String, path: &str) {
    if !draft.is_empty() && !draft.chars().next_back().is_some_and(char::is_whitespace) {
        draft.push(' ');
    }
    draft.push('@');
    draft.push_str(path);
    draft.push(' ');
}

/// What a queued message carries besides its text, such as "Image ×2 · notes.md", so that one
/// with no text can still be told apart.
fn attachment_summary(content: &[ContentBlock]) -> Option<String> {
    let images = content
        .iter()
        .filter(|part| matches!(part, ContentBlock::Image { .. }))
        .count();
    let mut parts = Vec::new();
    match images {
        0 => {}
        1 => parts.push(assets::t("item.image").to_owned()),
        n => parts.push(format!("{} ×{n}", assets::t("item.image"))),
    }
    for part in content {
        if let ContentBlock::File { name, path } = part {
            let name = name
                .as_deref()
                .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path));
            parts.push(name.to_owned());
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn question_answers(
    questions: &[Question],
    selected: &std::collections::BTreeMap<String, Vec<String>>,
    free: &std::collections::HashMap<String, String>,
) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    questions
        .iter()
        .map(|question| {
            let mut answer = selected.get(&question.id).cloned().unwrap_or_default();
            if question.allow_free_text
                && let Some(text) = free
                    .get(&question.id)
                    .map(|text| text.trim())
                    .filter(|text| !text.is_empty())
            {
                answer.push(text.into());
            }
            (!answer.is_empty()).then(|| (question.id.clone(), answer))
        })
        .collect()
}

impl Conversation {
    pub(crate) fn can_steer(&self) -> bool {
        crate::work_projection::running(self.product.thread.as_ref())
            && self.product.thread.as_ref().is_some_and(|thread| {
                self.product
                    .agents
                    .iter()
                    .any(|agent| agent.id == thread.agent_id && agent.capabilities.mid_turn_input)
            })
    }
    pub(crate) fn default_send_mode(&self) -> &'static str {
        if self.can_steer() && self.product.prefs["runningSendMode"] == "steer" {
            "steer"
        } else {
            "queue"
        }
    }
    pub(crate) fn new_view(&mut self, ui: &mut Ui<'_>) {
        let width = ui.available_width();
        let maximum = match self.product.prefs["chatWidth"].as_str() {
            Some("wide") => 960.,
            Some("full") => width,
            _ => 736.,
        };
        let inset = ((width - maximum) * 0.5).max(20.);
        let project = self
            .product
            .projects
            .iter()
            .find(|project| project.path == self.product.cwd)
            .filter(|_| !self.product.cwd.is_empty());
        let exists = project.map(|project| project.exists);
        let title = project
            .map(|project| project.name.clone())
            .unwrap_or_else(|| assets::t("new.title").into());
        ui.column()
            .fill()
            .justify_center()
            .pb(16)
            .gap(12)
            .children(|ui| {
                // The original's `mb-6` under the heading, with the 12-pixel gap.
                let row = ui.row().w_fill().px(inset).pb(12).gap(10);
                row.justify_center().items_center().children(|ui| {
                    match exists {
                        Some(true) => assets::project_folder(ui, 28.),
                        Some(false) => {
                            let muted = ui.theme().muted_foreground.alpha(0.7);
                            let icon = assets::icon_color_at(ui, "folder-x", false, muted, 28.);
                            ui.image(&icon).size(28, 28);
                        }
                        None => {}
                    }
                    ui.text(&title).text_size(30.).truncate();
                });
                if self.product.usable_agents().next().is_none() {
                    let loading = self
                        .product
                        .pending
                        .values()
                        .any(|pending| matches!(pending, Pending::Data("agents", ..)));
                    ui.row()
                        .w_fill()
                        .px(inset)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            ui.text(assets::t(if loading {
                                "composer.detectingAgents"
                            } else {
                                "composer.noAgentsFound"
                            }))
                            .text_sm()
                            .muted()
                            .w_fill();
                            if ui
                                .button(assets::t("common.retry"))
                                .small()
                                .ghost()
                                .disabled(loading || !self.product.connected)
                                .clicked()
                            {
                                self.fetch("agents.list", json!({}), "agents");
                            }
                        });
                }
                if let Some(agent) = self
                    .product
                    .agents
                    .iter()
                    .find(|agent| {
                        agent.id == self.product.agent
                            && agent.auth.state == arco_proto::AuthState::Required
                    })
                    .cloned()
                {
                    ui.column().w_fill().px(inset).children(|ui| {
                        let warning = ui.theme().warning;
                        ui.column()
                            .w_fill()
                            .p(12)
                            .gap(8)
                            .rounded(12)
                            .border(1, warning.alpha(0.4))
                            .children(|ui| {
                                ui.text(assets::t("composer.needsSignIn")).font_medium();
                                ui.text(
                                    assets::t("composer.signInHint")
                                        .replace("{agent}", &agent.name),
                                )
                                .text_sm()
                                .muted()
                                .w_fill();
                                ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                                    for method in &agent.auth.methods {
                                        if ui
                                            .button(&method.name)
                                            .small()
                                            .disabled(!self.product.connected)
                                            .clicked()
                                        {
                                            self.action(
                                                "agents.authenticate",
                                                json!({"agentId":agent.id,"methodId":method.id}),
                                            );
                                        }
                                    }
                                });
                            });
                    });
                }
                let option_error = self.product.new_options.failure().map(str::to_owned);
                if self.product.new_options.unavailable() || option_error.is_some() {
                    ui.column().w_fill().px(inset).gap(6).children(|ui| {
                        ui.text(
                            option_error
                                .as_deref()
                                .unwrap_or(assets::t("composer.modelUnavailable")),
                        )
                        .text_sm()
                        .muted()
                        .w_fill();
                        ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                            if ui
                                .button(assets::t("composer.useDefaultModel"))
                                .small()
                                .ghost()
                                .disabled(!self.new_agent_can_send())
                                .clicked()
                            {
                                self.product.new_options.use_default();
                                if option_error.as_ref() == Some(&self.status)
                                    || self.status
                                        == assets::text(
                                            &self.product.prefs,
                                            "composer.modelUnavailable",
                                        )
                                {
                                    self.status.clear();
                                }
                            }
                            if ui
                                .button(assets::t(if option_error.is_some() {
                                    "common.retry"
                                } else {
                                    "composer.loadOptions"
                                }))
                                .small()
                                .ghost()
                                .clicked()
                            {
                                self.load_options(true);
                            }
                        });
                    });
                }
                self.composer(ui, inset);
            });
    }
    pub(crate) fn read_only_thread(&self) -> Option<&arco_proto::ThreadSummary> {
        self.product.thread.as_ref().filter(|thread| {
            !self.selected.is_empty()
                && thread.id == self.selected
                && !thread.live
                && !thread.resumable
        })
    }

    fn read_only_footer(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let Some(thread) = self.read_only_thread() else {
            return;
        };
        let name = self
            .composer_agent()
            .map_or(thread.agent_id.as_str(), |agent| &agent.name);
        let hint = assets::t("thread.readOnlyHint").replace("{agent}", name);
        let project = self.header_place().and_then(|(_, name)| name);
        let label = project
            .as_ref()
            .map(|name| assets::t("sidebar.newThreadIn").replace("{name}", name))
            .unwrap_or_else(|| assets::t("sidebar.newThread").to_owned());
        let theme = ui.theme();
        let width = (ui.available_width() - 2. * inset - 32.).max(80.);
        let lock = assets::icon_color_at(ui, "lock", false, theme.muted_foreground, 16.);
        let mut start = false;
        ui.column().w_fill().px(inset).pb(16).children(|ui| {
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .rounded(12)
                .bg(theme.muted)
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.image(&lock).size(16, 16);
                        ui.text(assets::t("composer.readOnly")).font_medium();
                    });
                    ui.text(&hint).text_sm().muted().w_fill();
                    let natural = ui
                        .font_system()
                        .measure(cpui::Font::ui(theme.font_size_sm), &label)
                        .ceil()
                        + 2.5 * theme.spacing
                        + 2.;
                    let button = ui
                        .button(&label)
                        .small()
                        .outline()
                        .w(natural.min(width))
                        .truncate();
                    start = if natural > width {
                        button.tooltip(&label).clicked()
                    } else {
                        button.clicked()
                    };
                });
        });
        if start {
            let agent = thread.agent_id.clone();
            let cwd = thread.cwd.clone().unwrap_or_default();
            if self
                .product
                .usable_agents()
                .any(|candidate| candidate.id == agent)
            {
                self.product.agent = agent;
            }
            self.new_thread(Some(cwd));
        }
    }

    pub(crate) fn composer_enabled(&self) -> bool {
        let sending = self.product.pending_sends.contains(&self.selected)
            || self.product.recovery.contains_key(&self.selected)
            || self.product.pending.values().any(|pending| {
                matches!(pending,
                Pending::Attachment { thread, .. } if thread == &self.selected)
            });
        let target_can_send = if self.selected.is_empty() {
            !self.product.new_options.loading() && self.new_agent_can_send()
        } else {
            self.product
                .thread
                .as_ref()
                .is_some_and(|thread| thread.resumable || thread.live)
        };
        self.product.connected
            && !self.opening
            && !(self.selected.is_empty() && self.product.new_worktree.creating)
            && !self.drafts_send_blocked(&self.selected)
            && !sending
            && target_can_send
            && (!self.selected.is_empty() || self.product.new_thread_open)
    }
    pub(crate) fn composer(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.read_only_thread().is_some() {
            self.read_only_footer(ui, inset);
            return;
        }
        let owner = (
            self.generation,
            self.selected.clone(),
            self.product.agent.clone(),
            self.product.cwd.clone(),
        );
        let height =
            (self.conversation_height(ui) - 48. - if self.product.find_open { 36. } else { 0. })
                .max(32.);
        ui.key(("composer", owner), |ui| {
            ui.scroll()
                .w_fill()
                .max_h(height)
                .stick_to_end()
                .children(|ui| self.composer_inner(ui, inset, height));
        });
    }
    fn composer_inner(&mut self, ui: &mut Ui<'_>, inset: f32, height: f32) {
        let selected = self.selected.clone();
        if selected.is_empty()
            && let Some(error) = self.product.new_worktree.error.clone()
        {
            ui.column().w_fill().px(inset).gap(2).children(|ui| {
                let danger = ui.theme().danger;
                ui.text(assets::t("worktree.createFailed"))
                    .text_sm()
                    .font_medium()
                    .text_color(danger)
                    .w_fill();
                ui.text(error)
                    .text_size(11.)
                    .mono()
                    .text_color(danger.alpha(0.85))
                    .w_fill()
                    .selectable();
            });
        }
        if let Some(error) = self.draft_error().map(str::to_owned) {
            ui.row().w_fill().mx(inset).gap(4).children(|ui| {
                ui.text(error).text_sm().w_fill();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    self.retry_drafts();
                }
            });
        }
        // The first message of a conversation waiting for its new worktree is sent as it was
        // when the user sent it, so the card stays as it is until then.
        let creating = selected.is_empty() && self.product.new_worktree.creating;
        let mut picked = picked_attachment_files(ui, &selected);
        if !creating {
            picked.extend_from_slice(ui.dropped_files());
        }
        if !picked.is_empty() {
            for path in self.attach_paths(picked) {
                self.attach_path_hint(&selected, &path);
            }
        }
        self.approvals(ui);
        self.incomplete_turn(ui, inset);
        self.queued(ui, inset);
        if self.product.pending.values().any(|pending| {
            matches!(pending,
            Pending::Attachment { thread, .. } if thread == &selected)
        }) {
            ui.row().w_fill().mx(inset).gap(4).children(|ui| {
                ui.spinner().size(12);
                ui.text(assets::t("common.loading")).text_sm().muted();
            });
        }
        let mut draft = self.drafts.remove(&selected).unwrap_or_default();
        let can_send = self.composer_enabled();
        let mut send = false;
        let mut send_mode = None;
        let mut stop = false;
        let mut attachments = self.product.attachments.take_for_view(&selected);
        let mut remove_attachment = None;
        let mut preview = None;
        let mut draft_changed = false;
        let mut composer_input = None;
        let reviews = self
            .product
            .reviews
            .get(&selected)
            .cloned()
            .unwrap_or_default();
        let mut remove_review = None;
        let has_replies = self
            .product
            .replies
            .get(&selected)
            .is_some_and(|replies| !replies.is_empty());
        let theme = ui.theme();
        let metrics = ui.font_system().metrics(cpui::Font::ui(theme.font_size));
        let line = (metrics.ascent + metrics.descent).ceil();
        let advance = (theme.font_size * 1.5).max(line).round().max(1.);
        // Margins, input padding, the card's toolbar, border, and the place and usage row the card
        // rests on.
        let reserve = 24.
            + 20.
            + 4.
            + 32.
            + 8.
            + 2.
            + 39.
            + if attachments.is_empty() {
                0.
            } else {
                theme.control_height_sm + theme.spacing
            };
        let max_rows =
            (((height - reserve - line).max(0.) / advance).floor() as u32 + 1).clamp(1, 10);
        let destination = self.product.routes.get(&selected);
        let switching = destination.is_some();
        let can_cancel = switching
            && !self.product.pending_sends.contains(&selected)
            && !self
                .product
                .pending
                .values()
                .any(|p| matches!(p,Pending::RoutePreview(id,_) if id==&selected));
        let agent_id = destination
            .map(|s| s.target.agent_id.as_str())
            .or_else(|| self.product.thread.as_ref().map(|t| t.agent_id.as_str()))
            .unwrap_or(&self.product.agent);
        let agent_name = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.name.as_str())
            .unwrap_or(agent_id);
        let placeholder = assets::t(if selected.is_empty() {
            "composer.placeholderNew"
        } else {
            "composer.placeholder"
        })
        .replace(
            "{agent}",
            if agent_name.is_empty() {
                assets::t("composer.agent")
            } else {
                agent_name
            },
        );
        // A terminal docked right below has its own rule and header: the composer's usual
        // breathing room above the window edge would only widen the gap between them.
        #[cfg(windows)]
        let docked = self.ssh.open;
        #[cfg(not(windows))]
        let docked = false;
        // An opaque tray avoids blending or repainting a shadow on each keystroke.
        // Release both side insets when the compact Plan switch needs the last two pixels.
        let tray_width = ui.available_width() - 2. * inset;
        let compact_usage =
            tray_width < 540. * theme.text_scale && self.product.usage.output_speed.is_some();
        let tray_padding = if tray_width < 360. { 0 } else { 1 };
        let tray = theme
            .background
            .mix(theme.foreground, if theme.is_dark() { 0.05 } else { 0.035 });
        let edge = if ui.files_hovering() && !creating {
            theme.accent
        } else {
            theme.border_strong
        };
        ui.column()
            .w_fill()
            .mx(inset)
            .mt(12)
            .mb(if docked { 4 } else { 12 })
            .bg(tray)
            .py(1)
            .px(tray_padding)
            .rounded(18)
            .gap(0)
            .children(|ui| {
                let (_, card) = ui
                    .column()
                    .w_fill()
                    .disabled(creating)
                    .border(1, edge)
                    .rounded(16)
                    .bg(theme.surface)
                    .gap(0)
                    .children_with_response(|ui| {
                        if has_replies {
                            ui.column()
                                .w_fill()
                                .px(12)
                                .pt(12)
                                .children(|ui| self.composer_replies(ui, &selected));
                        }
                        if !reviews.is_empty() {
                            ui.scroll().w_fill().px(12).pt(8).max_h(128).children(|ui| {
                                for note in &reviews {
                                    ui.row().w_fill().gap(4).children(|ui| {
                                        ui.text(note.label(false))
                                            .text_sm()
                                            .truncate()
                                            .w_fill()
                                            .tooltip(&note.note.text);
                                        if assets::button(ui, "x", assets::t("common.close")) {
                                            remove_review = Some(note.note.id.clone());
                                        }
                                    });
                                }
                            });
                        }
                        if !attachments.is_empty() {
                            ui.row()
                                .w_fill()
                                .px(12)
                                .pt(12)
                                .gap(8)
                                .flex_wrap()
                                .children(|ui| {
                                    // Images are numbered in order and open in the viewer; the
                                    // cross beside each removes it.
                                    let mut images = 0;
                                    for (i, attachment) in attachments.iter().enumerate() {
                                        ui.row().gap(0).items_center().children(|ui| {
                                            if let ContentBlock::Image {
                                                mime_type, data, ..
                                            } = attachment
                                            {
                                                images += 1;
                                                let icon = assets::icon(ui, "image", false);
                                                let label =
                                                    format!("{} {images}", assets::t("item.image"));
                                                if ui
                                                    .button(&label)
                                                    .icon(&icon)
                                                    .ghost()
                                                    .small()
                                                    .clicked()
                                                    && let Some(data) = data
                                                {
                                                    preview =
                                                        Some(crate::document::Picture::Encoded {
                                                            mime: mime_type.clone(),
                                                            data: data.clone(),
                                                        });
                                                }
                                            } else {
                                                let label = match attachment {
                                                    ContentBlock::File { name, path } => {
                                                        name.as_deref().unwrap_or_else(|| {
                                                            path.rsplit(['/', '\\'])
                                                                .next()
                                                                .unwrap_or(path)
                                                        })
                                                    }
                                                    ContentBlock::Text { text } => text,
                                                    ContentBlock::Image { .. } => "",
                                                };
                                                let font = cpui::Font::ui(ui.theme().font_size_sm);
                                                let width =
                                                    (ui.font_system().measure(font, label).ceil()
                                                        + 1.)
                                                        .min(200.);
                                                ui.text(label).text_sm().w(width).truncate();
                                            }
                                            if assets::button(
                                                ui,
                                                "x",
                                                assets::t("composer.removeAttachment"),
                                            ) {
                                                remove_attachment = Some(i);
                                            }
                                        });
                                    }
                                });
                        }
                        ui.column()
                            .w_fill()
                            .px(16)
                            .pt(16)
                            .pb(4)
                            .min_h(if switching { 50 } else { 76 })
                            .children(|ui| {
                                self.route_panel(ui, &mut draft, &mut draft_changed);
                                self.completion_keys(ui);
                                let alternate = ui.input().command;
                                let enter = self.composer_owns_keys(ui)
                                    && !ui.input().shift
                                    && ui.input().preedit.is_empty()
                                    && ui.take_key(Key::Enter);
                                let response = ui
                                    .text_input(&mut draft)
                                    .multiline(1)
                                    .max_rows(max_rows)
                                    .unframed()
                                    .w_fill()
                                    .placeholder(&placeholder)
                                    .aria_label(assets::t("native.messageLabel"))
                                    .response();
                                if self.product.focus_composer {
                                    ui.focus(&response);
                                    self.product.focus_composer = false;
                                }
                                self.product.composer_focused = response.focused();
                                draft_changed |= response.changed();
                                // A copied screenshot has no text for the input to paste; it is
                                // attached instead, read once for this paste.
                                if response.pasted()
                                    && ui.clipboard_text().is_none()
                                    && let Some(image) = ui.clipboard_image()
                                {
                                    self.attach_pasted(&image, &mut attachments);
                                    draft_changed = true;
                                }
                                #[cfg(windows)]
                                self.voice_insert(ui, &response, &draft);
                                send = enter && can_send;
                                if send && alternate && self.can_steer() {
                                    send_mode = Some(
                                        if self.default_send_mode() == "queue" {
                                            "steer"
                                        } else {
                                            "queue"
                                        }
                                        .to_owned(),
                                    );
                                }
                                self.completion_ui(ui, &response, &draft);
                                composer_input = Some(response);
                            });
                        let has_content = !draft.trim().is_empty()
                            || !attachments.is_empty()
                            || !reviews.is_empty()
                            || has_replies;
                        ui.row()
                            .w_fill()
                            .px(12)
                            .pt(4)
                            .pb(10)
                            .gap(6)
                            .items_end()
                            .children(|ui| {
                                let can_steer = self.can_steer();
                                let running = self.product.thread.as_ref().is_some_and(|t| {
                                    t.status == ThreadStatus::Running
                                        || t.status == ThreadStatus::AwaitingInput
                                });
                                let show_send = !running || has_content;
                                let chip = self.model_chip_text(&selected);
                                // A transcription names its stage only in a wide card.
                                #[cfg(windows)]
                                let voice_status = ui.available_width() >= 600.;
                                #[cfg(windows)]
                                let voice_width = self.voice_width(ui, voice_status);
                                #[cfg(not(windows))]
                                let voice_width = 28.;
                                // Voice and the send options are 28-pixel small buttons, stop and
                                // send are 32; each after the first follows a 6-pixel gap.
                                let action_buttons = voice_width
                                    + if can_cancel { 32. } else { 0. }
                                    + if running { 38. } else { 0. }
                                    + if show_send {
                                        38. + if can_steer { 34. } else { 0. }
                                    } else {
                                        0.
                                    };
                                let available = ui.available_width();
                                let chip_width = chip.as_ref().map_or(0., |chip| {
                                    let mut room = (available * 0.42).clamp(96., 240.);
                                    // Keep add, access and planning on one line before expanding the model.
                                    let spare = available
                                        - action_buttons
                                        - 12.
                                        - (2. * 30. + composer_style::COMPACT_PLAN);
                                    if !switching
                                        && spare < room
                                        && composer_style::plan(&self.product.options).is_some()
                                    {
                                        room = room.min(spare.floor().max(96.));
                                    }
                                    chip.width(ui, room) + 6.
                                });
                                let available =
                                    (available - chip_width - action_buttons - 6.).max(28.);
                                // The send button is 32 pixels and the controls 28, so the 2 below
                                // keeps their middles on one line.
                                ui.row()
                                    .w_fill()
                                    .pb(2)
                                    .gap_x(2)
                                    .gap_y(4)
                                    .flex_wrap()
                                    .items_center()
                                    .children(|ui| {
                                        // The estimate holds the line before the first layout;
                                        // after it, the row's own width is exact.
                                        let available = available.min(ui.available_width());
                                        let plus = assets::icon_color_at(
                                            ui,
                                            "plus",
                                            false,
                                            ui.theme().muted_foreground,
                                            16.,
                                        );
                                        let add =
                                            ui.with_theme(composer_style::controls(ui), |ui| {
                                                ui.button(assets::t("composer.add"))
                                                    .icon(&plus)
                                                    .icon_size(16.)
                                                    .icon_only()
                                                    .small()
                                                    .ghost()
                                                    .tooltip(assets::t("composer.add"))
                                                    .response()
                                            });
                                        ui.dropdown_menu(&add).side(cpui::Side::Top).children(
                                            |ui| {
                                                let icon = assets::icon(ui, "image", false);
                                                if ui
                                                    .menu_item(assets::t("composer.attach"))
                                                    .icon(&icon)
                                                    .clicked()
                                                {
                                                    pick_attachment_files(ui, &selected);
                                                }
                                                let cwd = self
                                                    .product
                                                    .thread
                                                    .as_ref()
                                                    .and_then(|thread| thread.cwd.as_deref())
                                                    .unwrap_or(&self.product.cwd);
                                                let file = assets::icon(ui, "file", false);
                                                let terminal =
                                                    assets::icon(ui, "square-terminal", false);
                                                let mention = !cwd.is_empty()
                                                    && ui
                                                        .menu_item(assets::t(
                                                            "composer.mentionFile",
                                                        ))
                                                        .icon(&file)
                                                        .clicked();
                                                let command = !self.product.commands.is_empty()
                                                    && ui
                                                        .menu_item(assets::t(
                                                            "composer.slashCommand",
                                                        ))
                                                        .icon(&terminal)
                                                        .clicked();
                                                if mention || command {
                                                    let token = if mention { "@" } else { "/" };
                                                    if let Some(input) = composer_input {
                                                        let range = ui
                                                            .text_selection(&input)
                                                            .map(|selection| selection.range())
                                                            .unwrap_or(draft.len()..draft.len());
                                                        ui.replace_text(&input, range, token);
                                                    } else {
                                                        draft.push_str(token);
                                                        draft_changed = true;
                                                    }
                                                    self.product.focus_composer = true;
                                                }
                                            },
                                        );
                                        if !switching {
                                            self.option_controls(ui, (available - 30.).max(28.));
                                        }
                                    });
                                ui.row().gap(6).items_center().children(|ui| {
                                    if let Some(chip) = &chip {
                                        self.model_chip(ui, chip, chip_width - 6.);
                                    }
                                    if can_cancel {
                                        let label = if assets::language(&self.product.prefs)
                                            .starts_with("zh")
                                        {
                                            "取消切换"
                                        } else {
                                            "Cancel switch"
                                        };
                                        let x = assets::icon_color_at(
                                            ui,
                                            "x",
                                            false,
                                            ui.theme().muted_foreground,
                                            13.,
                                        );
                                        if ui
                                            .button(label)
                                            .icon(&x)
                                            .icon_size(13.)
                                            .icon_only()
                                            .ghost()
                                            .small()
                                            .tooltip(label)
                                            .clicked()
                                        {
                                            self.product.routes.remove(&selected);
                                            self.mark_draft(&selected);
                                            self.product.focus_composer = true;
                                            send = false;
                                        }
                                    }
                                    #[cfg(windows)]
                                    ui.with_theme(composer_style::controls(ui), |ui| {
                                        self.voice_controls(ui, can_send, voice_status)
                                    });
                                    if running {
                                        stop = composer_style::send(
                                            ui,
                                            assets::t("composer.stop"),
                                            true,
                                            true,
                                        );
                                    }
                                    let creating =
                                        selected.is_empty() && self.product.new_worktree.creating;
                                    let mode = self.default_send_mode();
                                    let label = assets::t(if can_steer && mode == "queue" {
                                        "composer.queue"
                                    } else if can_steer {
                                        "composer.steer"
                                    } else {
                                        "composer.send"
                                    });
                                    if creating {
                                        composer_style::busy(ui, assets::t("worktree.creating"));
                                    } else if show_send
                                        && self.product.pending_sends.contains(&selected)
                                    {
                                        composer_style::busy(ui, &format!("{label}…"));
                                    } else if show_send
                                        && composer_style::send(
                                            ui,
                                            label,
                                            can_send && has_content,
                                            false,
                                        )
                                    {
                                        send = true;
                                    }
                                    if show_send && can_steer {
                                        let icon = assets::icon(ui, "chevron-down", false);
                                        let trigger = ui
                                            .button(assets::t("composer.sendOptions"))
                                            .icon(&icon)
                                            .icon_only()
                                            .ghost()
                                            .small()
                                            .tooltip(assets::t("composer.sendOptions"))
                                            .disabled(!can_send || !has_content)
                                            .response();
                                        ui.dropdown_menu(&trigger)
                                            .side(cpui::Side::Top)
                                            .align(cpui::Align::End)
                                            .children(|ui| {
                                                for mode in ["queue", "steer"] {
                                                    if ui
                                                        .menu_item(assets::t(if mode == "queue" {
                                                            "composer.queue"
                                                        } else {
                                                            "composer.steer"
                                                        }))
                                                        .disabled(!can_send || !has_content)
                                                        .clicked()
                                                    {
                                                        send = true;
                                                        send_mode = Some(mode.into());
                                                    }
                                                }
                                            });
                                    }
                                });
                            });
                    });
                // Child controls handle their own hits. The card receives only the empty
                // space around the editor, including padding below a single line.
                if card.clicked()
                    && !creating
                    && let Some(input) = composer_input
                {
                    ui.focus(&input);
                    self.product.composer_focused = true;
                }
                // Where the conversation runs on the left, what it uses on the right; the first
                // icon lines up with the card's add button.
                ui.row()
                    .w_fill()
                    .min_h(39)
                    .px(8)
                    .pt(2)
                    .pb(3)
                    .gap(if compact_usage { 4 } else { 12 })
                    .items_center()
                    .children(|ui| {
                        self.place_controls(ui, selected.is_empty());
                        self.usage_footer(ui);
                        if !selected.is_empty() {
                            self.usage_button(ui, compact_usage);
                        }
                    });
            });
        draft_changed |= remove_review.is_some() || remove_attachment.is_some();
        if let Some(id) = remove_review
            && let Some(notes) = self.product.reviews.get_mut(&selected)
        {
            notes.retain(|note| note.note.id != id);
        }
        if let Some(index) = remove_attachment {
            attachments.remove(index);
        }
        if let Some(picture) = preview {
            self.viewer
                .open(ui, std::rc::Rc::new(std::cell::RefCell::new(picture)));
        }
        self.product
            .attachments
            .restore_view(&selected, attachments, remove_attachment.is_some());
        if draft_changed
            && !send
            && !creating
            && !draft.trim().is_empty()
            && !draft.trim_start().starts_with(['/', '@'])
            && !self.product.completions.completing()
            && !switching
            && selected == self.selected
        {
            self.warm_typed_draft();
        }
        self.drafts.insert(selected.clone(), draft);
        if draft_changed {
            self.mark_draft(&selected);
        }
        // The editable body and attachments live in local frame state until restored above.
        let approved = self.product.routes.get_mut(&selected).is_some_and(|route| {
            if selected != self.selected {
                route.approved = false;
            }
            route.approved
        });
        if (send || approved) && selected == self.selected {
            if let Some(mode) = send_mode {
                self.send_draft_mode(Some(mode));
            } else {
                self.send_draft();
            }
        }
        if let Some(route) = self.product.routes.get_mut(&selected) {
            route.approved = false;
        }
        if stop {
            self.action("threads.interrupt", json!({"threadId":self.selected}));
        }
    }
    /// What the model control shows: the agent's icon, then the model, then the effort.
    fn model_chip_text(&mut self, selected: &str) -> Option<ModelChip> {
        let new = selected.is_empty();
        let agent = if new {
            self.product.agent.clone()
        } else {
            let thread = self.product.thread.as_ref();
            thread.map_or_else(|| self.product.agent.clone(), |t| t.agent_id.clone())
        };
        let switchable = !new && self.product.thread.as_ref().is_some_and(|t| t.resumable);
        if switchable && let Some(selection) = self.product.routes.get(selected) {
            return Some(ModelChip {
                agent: selection.target.agent_id.clone(),
                model: selection.target.label.clone(),
                effort: None,
                new: false,
                loading: false,
            });
        }
        let composer_style::Chip {
            model,
            effort: thought,
            ..
        } = composer_style::chip(&self.product.options);
        if let Some(index) = model {
            self.product
                .model_catalog
                .prepare(&self.product.options[index]);
        }
        let label = |index: Option<usize>| {
            index.map(|index| composer_style::label(&self.product.options[index]).to_owned())
        };
        let name = self
            .product
            .agents
            .iter()
            .find(|info| info.id == agent)
            .map(|info| info.name.clone());
        let can_load = self.product.options.is_empty()
            && self
                .product
                .thread
                .as_ref()
                .is_some_and(|t| t.resumable || t.live);
        // Without a model option the chip still carries the effort, under the agent's name, as
        // `option_controls` leaves the effort to it.
        let model = model
            .map(|index| {
                let option = &self.product.options[index];
                self.product
                    .model_catalog
                    .current
                    .map(|at| &option.choices[at].name)
                    .unwrap_or(&option.name)
                    .clone()
            })
            .or_else(|| {
                if switchable && thought.is_none() {
                    return Some(
                        if assets::language(&self.product.prefs).starts_with("zh") {
                            "切换模型"
                        } else {
                            "Switch model"
                        }
                        .into(),
                    );
                }
                (new || can_load || thought.is_some())
                    .then(|| name.unwrap_or_else(|| agent.clone()))
            })
            .filter(|model| !model.is_empty())?;
        let model = chip_model(&model).to_owned();
        let effort = label(thought)
            .filter(|effort| !effort.eq_ignore_ascii_case("default") && *effort != model)
            .map(|effort| capitalized(&effort));
        Some(ModelChip {
            agent,
            model,
            effort,
            new,
            loading: if new {
                self.product.new_options.fetching()
            } else {
                can_load && self.product.pending.values().any(|pending| matches!(pending,
                    Pending::Data("options", epoch, revision)
                    if *epoch == self.generation && self.product.revisions.get("options") == Some(revision)))
            },
        })
    }
    /// The agent, model and reasoning effort in one control, such as "Opus high": its menu lists
    /// each model with what it is for, then the efforts.
    fn model_chip(&mut self, ui: &mut Ui<'_>, chip: &ModelChip, width: f32) {
        let palette = assets::current_palette();
        let hover = assets::color(&palette["accent"]);
        let muted = ui.theme().muted_foreground;
        let switching = self.product.routes.contains_key(&self.selected);
        let accent = assets::color(&palette["primary"]);
        let foreground = if switching {
            accent
        } else {
            ui.theme().foreground.alpha(0.8)
        };
        let icon = assets::icon_color_at(ui, &chip.agent, true, muted, 14.);
        let chevron = assets::icon_color_at(ui, "chevron-down", false, muted.alpha(0.7), 12.);
        let label = chip.label();
        let mut trigger = None;
        let width = if chip.loading {
            ui.spinner().size(14);
            width - 20.
        } else {
            width
        };
        // The model takes what the icon, the effort, the chevron, their gaps and padding leave.
        let (model_width, effort_width) = chip.text_widths(ui);
        let effort = chip
            .effort
            .as_deref()
            .filter(|_| width >= 50. + model_width.min(52.) + 6. + effort_width);
        let effort_room = if effort.is_some() {
            effort_width + 6.
        } else {
            0.
        };
        let text_room = (width - 50. - effort_room).max(0.);
        let shortened = model_width > text_room || effort != chip.effort.as_deref();
        let model_width = model_width.min(text_room);
        ui.row().w(width).children(|ui| {
            trigger = Some(ui.action_row(&label, None, |ui, response| {
                let background = if switching {
                    accent.alpha(if response.hovered() { 0.14 } else { 0.075 })
                } else if response.hovered() {
                    hover
                } else {
                    hover.alpha(0.)
                };
                ui.row()
                    .w_fill()
                    .h(28)
                    .px(6)
                    .gap(6)
                    .items_center()
                    .rounded(6)
                    .bg(background)
                    .children(|ui| {
                        ui.image(&icon).size(14, 14);
                        ui.text(&chip.model)
                            .text_size(13.)
                            .font_medium()
                            .text_color(foreground)
                            .w(model_width)
                            .truncate();
                        if let Some(effort) = effort {
                            ui.text(effort)
                                .text_size(13.)
                                .text_color(muted)
                                .w(effort_width);
                        }
                        ui.image(&chevron).size(12, 12);
                    });
            }));
        });
        let Some(trigger) = trigger else {
            return;
        };
        if let Some(route) = self.product.routes.get(&self.selected) {
            let target = &route.target;
            ui.tooltip(
                &trigger,
                format!(
                    "{} · {} · {} · {} · {}",
                    target.label,
                    target.model,
                    target.option_id,
                    target.agent_id,
                    target.account.as_deref().unwrap_or("—")
                ),
            );
        } else if shortened {
            ui.tooltip(&trigger, &label);
        }
        let parts = composer_style::chip(&self.product.options);
        let enabled = !chip.new && self.product.thread.as_ref().is_some_and(|t| t.resumable);
        let direct = enabled
            && (self.product.routes.contains_key(&self.selected)
                || (parts.model.is_none() && parts.effort.is_none() && parts.settings.is_empty()));
        if trigger.clicked() {
            self.product.switch_menu.page = direct.then(String::new);
            self.product.switch_menu.search.clear();
            if direct {
                self.open_switch_menu();
            }
        }
        let options = std::mem::take(&mut self.product.options);
        let search_key = "composer-model".to_owned();
        let mut search = self.product.fields.remove(&search_key).unwrap_or_default();
        if trigger.clicked() {
            search.clear();
        }
        let mut changed = None;
        let width = if enabled && self.product.switch_menu.page.is_some() {
            picker_width(ui).min(360.)
        } else {
            picker_width(ui)
        };
        let flyout = flyout_width(ui);
        let models = parts.model.map(|index| &options[index]);
        let mut catalog = std::mem::take(&mut self.product.model_catalog);
        if trigger.clicked() {
            catalog.query = None;
            catalog.focus = None;
        }
        let current = catalog.current;
        // The meters show when one listed model has a known family, and fit beside the names when
        // the picker is at least 300 wide.
        let meters = width >= 300.
            && models.is_some_and(|option| {
                catalog.main.iter().any(|&at| {
                    let choice = &option.choices[at];
                    model_rating(&choice.value, &choice.name).is_some()
                })
            });
        let line = ui.theme().foreground;
        let dark = ui.theme().is_dark();
        let look = PickerLook {
            fill: hover,
            strong: line,
            secondary: muted,
            muted: muted.alpha(0.8),
            accent: assets::color(&palette["primary"]),
            bar: line.alpha(if dark { 0.32 } else { 0.28 }),
            bar_off: line.alpha(if dark { 0.1 } else { 0.08 }),
            row: width - 2. * (4. + 8.),
            meters,
            compact: false,
        };
        // A model's caption: its short name, then what its brackets and the agent say of it.
        let caption = |choice: &arco_proto::ConfigChoice| {
            let (title, suffix) = name_parts(&choice.name);
            let description = model_description(suffix, choice.description.as_deref());
            model_description(title, Some(&description))
        };
        // The panel's corners are rounder than a menu's; what is inside keeps the theme's.
        let inner = ui.theme();
        let mut panel = inner;
        panel.radius = 10.;
        ui.with_theme(panel, |ui| {
            ui.popover(&trigger)
                .side(cpui::Side::Top)
                .align(cpui::Align::End)
                .w(width)
                .compact()
                .children(|ui| {
                    ui.with_theme(inner, |ui| {
                        if enabled && self.product.switch_menu.page.is_some() {
                            self.switch_menu_ui(ui, direct, &look);
                            return;
                        }
                        let mut lit = None;
                        if let Some(index) = parts.model {
                            let option = &options[index];
                            let mark =
                                assets::icon_color_at(ui, &chip.agent, true, foreground, 16.);
                            let mut picked = None;
                            ui.column().w_fill().p(4).children(|ui| {
                                picker_head(ui, &look, assets::t("composer.model"));
                                ui.scroll().w_fill().max_h(360).gap(0).children(|ui| {
                                    for &at in &catalog.main {
                                        let choice = &option.choices[at];
                                        let (_, suffix) = name_parts(&choice.name);
                                        let description = model_description(
                                            suffix,
                                            choice.description.as_deref(),
                                        );
                                        // The provider first, so that models of the same name
                                        // from two providers can be told apart.
                                        let description = model_description(
                                            choice.group.as_deref().unwrap_or_default(),
                                            Some(&description),
                                        );
                                        let checked = Some(at) == current;
                                        let row = picker_row(
                                            ui,
                                            &look,
                                            &mark,
                                            choice,
                                            PickerEntry::Model(&description),
                                            checked,
                                        );
                                        if row.chosen {
                                            picked = Some(at);
                                        }
                                        if row.lit {
                                            lit = Some(at);
                                        }
                                    }
                                });
                                if catalog.more.is_empty() {
                                    return;
                                }
                                let mut row = ui.theme();
                                row.font_size = ui.theme().text_size(13.);
                                ui.with_theme(row, |ui| {
                                    ui.submenu(assets::t("composer.moreModels"))
                                        .detail(catalog.more.len())
                                        .children(|ui| {
                                            let list = MoreModels {
                                                mark: &mark,
                                                option,
                                                width: flyout,
                                            };
                                            if let Some(at) = more_models(
                                                ui,
                                                &look,
                                                &list,
                                                &mut catalog,
                                                &mut search,
                                            ) {
                                                picked = Some(at);
                                            }
                                        });
                                });
                            });
                            if let Some(at) = picked {
                                let value = option.choices[at].value.clone();
                                changed = Some((option.id.clone(), value));
                                ui.close_popover();
                                self.product.focus_composer = true;
                            }
                        }
                        if let Some(index) = parts.effort {
                            if parts.model.is_some() {
                                ui.separator();
                            }
                            let option = &options[index];
                            if let Some(value) = effort_control(ui, &look, option) {
                                changed = Some((option.id.clone(), value));
                            }
                        }
                        // The model's own settings: a two-way speed as a switch, any other as
                        // segments like the efforts.
                        if !parts.settings.is_empty() {
                            ui.separator();
                        }
                        for &index in &parts.settings {
                            let option = &options[index];
                            let value = match composer_style::switch_parts(option) {
                                Some((off, on)) => {
                                    let mut value = None;
                                    ui.column().w_fill().p(4).children(|ui| {
                                        value = switch_row(ui, &look, option, "zap", off, on);
                                    });
                                    value
                                }
                                None => effort_control(ui, &look, option),
                            };
                            if let Some(value) = value {
                                changed = Some((option.id.clone(), value));
                            }
                        }
                        if !chip.new
                            && options.is_empty()
                            && ui
                                .menu_item(assets::t("composer.loadOptions"))
                                .disabled(chip.loading)
                                .clicked()
                        {
                            self.load_options(true);
                        }
                        if chip.new {
                            ui.separator();
                            ui.column().w_fill().p(4).children(|ui| {
                                if ui.menu_item(assets::t("composer.loadOptions")).clicked() {
                                    self.load_options(true);
                                }
                                let option_error =
                                    self.product.new_options.failure().map(str::to_owned);
                                if (self.product.new_options.unavailable()
                                    || option_error.is_some())
                                    && ui
                                        .menu_item(assets::t("composer.useDefaultModel"))
                                        .disabled(!self.new_agent_can_send())
                                        .clicked()
                                {
                                    self.product.new_options.use_default();
                                    if option_error.as_ref() == Some(&self.status)
                                        || self.status
                                            == assets::text(
                                                &self.product.prefs,
                                                "composer.modelUnavailable",
                                            )
                                    {
                                        self.status.clear();
                                    }
                                }
                            });
                        }
                        let shown = parts
                            .model
                            .zip(lit.or(current))
                            .map(|(index, at)| caption(&options[index].choices[at]));
                        if let Some(shown) = shown.filter(|shown| !shown.is_empty()) {
                            ui.separator();
                            picker_foot(ui, &look, &shown, width);
                        }
                        if enabled {
                            ui.separator();
                            let zh = assets::language(&self.product.prefs).starts_with("zh");
                            ui.column().w_fill().p(4).children(|ui| {
                                if switch_row_link(
                                    ui,
                                    if zh {
                                        "切换智能体"
                                    } else {
                                        "Switch agent"
                                    },
                                    "",
                                    "refresh-cw",
                                    false,
                                ) {
                                    self.open_switch_menu();
                                }
                            });
                        }
                    });
                });
        });
        self.product.fields.insert(search_key, search);
        if self.product.options.is_empty() {
            self.product.options = options;
            self.product.model_catalog = catalog;
        }
        if let Some((id, value)) = changed {
            self.change_option(&id, &value);
        }
    }
    /// A new conversation's agent in the tray, as its icon and name; the list of agents opens
    /// above it.
    pub(crate) fn agent_picker(&mut self, ui: &mut Ui<'_>) {
        self.discover_codex_profiles(ui, None);
        let switching = self.selecting_codex();
        let agents: Vec<_> = self.product.usable_agents().cloned().collect();
        let Some(current) = agents
            .iter()
            .find(|agent| agent.id == self.product.agent)
            .or(agents.first())
        else {
            return;
        };
        let muted = ui.theme().muted_foreground;
        let hover = assets::color(&assets::current_palette()["accent"]);
        let size = ui.theme().text_size(13.);
        let name = if switching {
            assets::t("common.loading").to_owned()
        } else {
            current.name.clone()
        };
        let text = ui.font_system().measure(cpui::Font::ui(size), &name).ceil() + 1.;
        // px-2, the 16-pixel icon and a 6-pixel gap.
        let width = (8. + 16. + 6. + text + 8.).min(220.);
        let icon = assets::icon_color_at(ui, &current.id, true, muted, 16.);
        let mut trigger = None;
        ui.row().w(width).children(|ui| {
            trigger = Some(
                ui.action_row(assets::t("composer.agent"), None, |ui, response| {
                    let background = if response.hovered() {
                        hover
                    } else {
                        hover.alpha(0.)
                    };
                    ui.row()
                        .w_fill()
                        .h(28)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(6)
                        .bg(background)
                        .children(|ui| {
                            ui.image(&icon).size(16, 16);
                            ui.text(&name)
                                .text_size(13.)
                                .text_color(muted)
                                .truncate()
                                .w_fill();
                        });
                }),
            );
        });
        let Some(trigger) = trigger else {
            return;
        };
        if switching {
            return;
        }
        let mut next = None;
        let mut enable = None;
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(280)
            .compact()
            .children(|ui| {
                group_label(ui, assets::t("composer.agent"));
                for agent in &agents {
                    let icon = assets::icon_color_at(ui, &agent.id, true, muted, 16.);
                    let mut item = ui
                        .menu_item(&agent.name)
                        .icon(&icon)
                        .checked(agent.id == self.product.agent);
                    if agent.auth.state == arco_proto::AuthState::Required {
                        item = item.description(assets::t("composer.needsSignIn"));
                    }
                    if item.clicked() {
                        next = Some(agent.id.clone());
                        ui.close_popover();
                    }
                    if agent.id == "codex" {
                        // Offer discovered homes here too, before they have been registered.
                        for profile in self.available_codex_profiles() {
                            if ui
                                .menu_item(&profile.name)
                                .icon(&icon)
                                .description(assets::t("settings.enabled"))
                                .tooltip(profile.home.to_string_lossy())
                                .clicked()
                            {
                                enable = Some((profile.id.clone(), profile.home.clone()));
                                ui.close_popover();
                            }
                        }
                    }
                }
            });
        if let Some((profile, home)) = enable {
            self.rpc(
                "settings.update",
                json!({"patch":{"agents":{(&profile):{"enabled":true,"env":{"CODEX_HOME":home}}}}}),
                Pending::EnableCodex {
                    profile,
                    generation: self.generation,
                },
            );
        } else if let Some(next) = next.filter(|next| *next != self.product.agent) {
            self.select_new_agent(next);
        }
    }
    pub(crate) fn select_new_agent(&mut self, next: String) {
        #[cfg(windows)]
        self.cancel_voice();
        self.product.agent = next;
        self.product.focus_composer = true;
        self.pref("lastAgent", json!(self.product.agent));
        self.load_options(false);
    }
    fn option_controls(&mut self, ui: &mut Ui<'_>, budget: f32) {
        let options = std::mem::take(&mut self.product.options);
        let chip = composer_style::chip(&options);
        let plan = composer_style::plan(&options);
        let access = composer_style::access(&options, plan);
        let rest: Vec<usize> = (0..options.len())
            .filter(|&index| {
                !chip.contains(index) && options[index].category != arco_proto::ConfigCategory::Mode
            })
            .collect();
        let mut changed = None;
        let room = budget - if rest.is_empty() { 0. } else { 30. };
        let shown = composer_style::access_shown(&options, &access);
        let mut reserve = 0.;
        if let Some(index) = shown {
            let available = room
                - if plan.is_some() {
                    composer_style::COMPACT_PLAN + 2.
                } else {
                    0.
                };
            let (change, used) = access_control(ui, &options, &access, plan, index, available);
            changed = change;
            reserve = used + 2.;
        }
        if let Some(plan) = plan
            && composer_style::plan_switch(ui, plan, room - reserve)
        {
            changed = Some((options[plan.index].id.clone(), plan.target().value.clone()));
        }
        if !rest.is_empty() {
            let icon = assets::icon_color_at(
                ui,
                "sliders-horizontal",
                false,
                ui.theme().muted_foreground,
                16.,
            );
            let response = ui.with_theme(composer_style::controls(ui), |ui| {
                ui.button(crate::assets::t("composer.moreOptions"))
                    .icon(&icon)
                    .icon_size(16.)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip(crate::assets::t("composer.moreOptions"))
                    .response()
            });
            ui.popover(&response)
                .side(cpui::Side::Top)
                .w(320)
                .compact()
                .children(|ui| {
                    ui.scroll().w_fill().max_h(320).gap(0).children(|ui| {
                        for (group, &index) in rest.iter().enumerate() {
                            if group > 0 {
                                ui.menu_separator();
                            }
                            let option = &options[index];
                            group_label(ui, &option.name);
                            for choice in &option.choices {
                                if ui
                                    .menu_item(&choice.name)
                                    .checked(choice.value == option.current_value)
                                    .clicked()
                                {
                                    changed = Some((option.id.clone(), choice.value.clone()));
                                    ui.close_popover();
                                }
                            }
                        }
                    });
                });
        }
        self.product.options = options;
        if let Some((id, value)) = changed {
            self.product.focus_composer = true;
            self.change_option(&id, &value);
        }
    }
    fn usage_footer(&mut self, ui: &mut Ui<'_>) {
        let mut changed = None;
        let prefs = &self.product.prefs;
        let empty = arco_proto::ThreadUsage::default();
        let usage = if self.selected.is_empty() {
            &empty
        } else {
            &self.product.usage
        };
        let id = if self.selected.is_empty() {
            self.product.agent.as_str()
        } else {
            self.product
                .thread
                .as_ref()
                .map(|thread| thread.agent_id.as_str())
                .unwrap_or(&self.product.agent)
        };
        // The core already chose the newest reading across this agent's conversations and the
        // feed; the conversation's own one stands in only until the agent has any.
        let limits = match self.product.agents.iter().find(|agent| agent.id == id) {
            Some(agent) if !agent.rate_limits.is_empty() => agent.rate_limits.as_slice(),
            _ => usage.rate_limits.as_slice(),
        };
        let context = usage
            .last_turn
            .as_ref()
            .and_then(|turn| {
                Some((
                    turn.context_used.or(turn.input)?,
                    turn.context_window
                        .or_else(|| usage.total.as_ref().and_then(|total| total.context_window))?,
                ))
            })
            .filter(|(used, window)| *used > 0 && *window > 0);
        let show_limits = prefs["composerShowLimits"] != false && !limits.is_empty();
        let show_context = prefs["composerShowContext"] != false && context.is_some();
        let speed = usage.output_speed.and_then(|s| Some((s, s.per_second()?)));
        if !show_limits && !show_context && speed.is_none() {
            return;
        }
        let palette = assets::current_palette();
        ui.row().gap(2).items_center().children(|ui| {
            if show_limits {
                // Format reset times and group windows only inside the visible card.
                let tightest = (0..limits.len())
                    .max_by(|a, b| limits[*a].used_percent.total_cmp(&limits[*b].used_percent));
                if let Some(limit) = tightest.map(|index| &limits[index]) {
                    let value = if prefs["usageDisplay"] == "used" {
                        limit.used_percent
                    } else {
                        100. - limit.used_percent
                    }
                    .clamp(0., 100.)
                    .round();
                    let color = assets::color(
                        &palette[if limit.used_percent >= 100. {
                            "errorForeground"
                        } else if limit.used_percent >= 80. {
                            "warningForeground"
                        } else {
                            "mutedForeground"
                        }],
                    );
                    let label = format!("{} {value:.0}%", limit.label);
                    if let Some(trigger) = usage_meter(
                        ui,
                        (value / 100.) as f32,
                        color,
                        true,
                        &format!("{value:.0}%"),
                        &label,
                        "",
                    ) {
                        let width = (ui.window_size().0 - 32.).clamp(208., 282.);
                        let zh = assets::language(prefs).starts_with("zh");
                        let used = prefs["usageDisplay"] == "used";
                        let pinned = ui
                            .popover(&trigger)
                            .side(cpui::Side::Top)
                            .align(cpui::Align::End)
                            .w(width)
                            .compact()
                            .dialog(&label)
                            .children(|ui| {
                                ui.column().w_fill().p(12).children(|ui| {
                                    changed = quota_card(ui, limits, used, zh, width);
                                });
                            });
                        if pinned.is_none() {
                            let normal = ui.theme();
                            let mut card = normal;
                            card.spacing = 6.;
                            ui.with_theme(card, |ui| {
                                ui.hover_card(&trigger)
                                    .side(cpui::Side::Top)
                                    .align(cpui::Align::End)
                                    .w(width)
                                    .children(|ui| {
                                        changed = ui.with_theme(normal, |ui| {
                                            quota_card(ui, limits, used, zh, width)
                                        });
                                    })
                            });
                        }
                    }
                }
            }
            if show_context && let Some((used, window)) = context {
                let ratio = (used as f32 / window as f32).min(1.);
                let percent = (ratio * 100.).round();
                let color = assets::color(
                    &palette[if ratio >= 0.9 {
                        "errorForeground"
                    } else if ratio >= 0.8 {
                        "warningForeground"
                    } else {
                        "primary"
                    }],
                );
                let summary = assets::text(prefs, "composer.contextUsed")
                    .replace("{n}", &format!("{percent:.0}"));
                let details = assets::text(prefs, "composer.contextTokens")
                    .replace("{used}", &used.to_string())
                    .replace("{window}", &window.to_string());
                let _ = usage_meter(
                    ui,
                    ratio,
                    color,
                    false,
                    &format!("{percent:.0}%"),
                    &summary,
                    &details,
                );
            }
            if let Some((speed, rate)) = speed {
                speed_meter(ui, speed, rate, assets::language(prefs).starts_with("zh"));
            }
        });
        if let Some(used) = changed {
            self.pref(
                "usageDisplay",
                json!(if used { "used" } else { "remaining" }),
            );
        }
    }
    /// The requests of `thread` whose answer is on its way: their forms stay disabled until the
    /// core replies, so a second click on a slow connection sends nothing more, and a failed
    /// answer can be sent again.
    fn responding(&self, thread: &str) -> Vec<String> {
        self.product
            .pending
            .values()
            .filter_map(|pending| match pending {
                Pending::Action {
                    method: "threads.respond",
                    params,
                    ..
                } if params["threadId"] == thread => {
                    params["requestId"].as_str().map(str::to_owned)
                }
                _ => None,
            })
            .collect()
    }
    fn approvals(&mut self, ui: &mut Ui<'_>) {
        let mut requests: Vec<_> = self
            .timeline
            .requests
            .iter()
            .filter(|(_, r)| r.resolution.is_none())
            .map(|(id, request)| (id.clone(), request.clone()))
            .collect();
        requests.sort_unstable_by_key(|(id, _)| self.timeline.ordinal(id));
        let owner = self.selected.clone();
        let responding = self.responding(&owner);
        for (item_id, request) in requests {
            if let Some(resolution) = request_form(
                ui,
                (owner.clone(), item_id),
                &request,
                &mut self.product.question_drafts,
                !self.product.connected || responding.contains(&request.request_id),
            ) {
                self.action("threads.respond",json!({"threadId":owner,"requestId":request.request_id,"resolution":resolution}));
            }
        }
    }
    fn queued(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.product.queue.is_empty() {
            return;
        }
        let queue = std::mem::take(&mut self.product.queue);
        let can_steer = self.product.thread.is_some()
            && self
                .composer_agent()
                .is_some_and(|a| a.capabilities.mid_turn_input);
        let theme = ui.theme();
        // Use the same column as the editor, including in split and wide conversations.
        ui.column()
            .w_fill()
            .mx(inset)
            .rounded(14)
            .border(1, theme.border)
            .bg(theme.background.mix(theme.foreground, 0.025))
            .clip_children()
            .children(|ui| {
                ui.scroll().w_fill().max_h(176).gap(0).children(|ui| {
                    for (i, message) in queue.iter().enumerate() {
                        if i > 0 {
                            ui.column()
                                .w_fill()
                                .mx(12)
                                .h(1)
                                .bg(theme.border)
                                .children(|_| {});
                        }
                        ui.key(&message.id, |ui| self.queued_row(ui, message, can_steer));
                    }
                });
            });
        self.product.queue = queue;
    }

    fn queued_row(
        &mut self,
        ui: &mut Ui<'_>,
        message: &arco_proto::QueuedMessage,
        can_steer: bool,
    ) {
        let mut parts = message.content.iter().filter_map(|c| match c {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        });
        let mut text = std::borrow::Cow::Borrowed(parts.next().unwrap_or_default());
        for part in parts {
            let text = text.to_mut();
            text.push('\n');
            text.push_str(part);
        }
        let attached = attachment_summary(&message.content);
        let editing = self.product.pending.values().any(|pending| {
            matches!(pending, Pending::EditQueue {thread, queue_id, ..}
                if thread == &self.selected && queue_id == &message.id)
        });
        let theme = ui.theme();
        let compact = ui.available_width() < 480. * theme.text_scale;
        ui.row()
            .w_fill()
            .pl(14)
            .pr(8)
            .py(8)
            .gap(10)
            .items_center()
            .children(|ui| {
                let label = assets::t("composer.queued");
                let icon = assets::icon_color_at(ui, "layers", false, theme.muted_foreground, 15.);
                ui.image(&icon).size(15, 15).aria_label(label);
                if !compact {
                    ui.text(label).text_size(12.).muted();
                }
                ui.column().w_fill().gap(2).children(|ui| {
                    let empty = text.trim().is_empty();
                    let preview = if empty {
                        attached.as_deref().unwrap_or_default()
                    } else {
                        text.as_ref()
                    };
                    ui.text(preview)
                        .w_fill()
                        .text_size(14.)
                        .line_height(21.)
                        .line_clamp(2);
                    if !empty && let Some(attached) = &attached {
                        ui.text(attached).text_size(12.).muted().w_fill().truncate();
                    }
                });
                ui.row()
                    .gap(2)
                    .items_center()
                    .disabled(editing)
                    .children(|ui| {
                        self.queue_actions(ui, message, can_steer, compact);
                    });
            });
    }

    fn queue_actions(
        &mut self,
        ui: &mut Ui<'_>,
        message: &arco_proto::QueuedMessage,
        can_steer: bool,
        compact: bool,
    ) {
        let params = |thread: &str| json!({"threadId": thread, "queueId": message.id});
        if assets::button(ui, "pencil", assets::t("composer.editQueued")) {
            if message.content.iter().any(|part| {
                matches!(part, ContentBlock::Image { data, .. } if data.as_ref().is_none_or(String::is_empty))
            }) {
                self.status = assets::t("composer.editQueuedImageUnavailable").to_owned();
            } else {
                let owner = self.selected.clone();
                self.rpc(
                    "threads.editQueued",
                    params(&self.selected),
                    Pending::EditQueue {
                        thread: owner.clone(),
                        queue_id: message.id.clone(),
                        content: message.content.clone(),
                    },
                );
                self.mark_draft(&owner);
            }
        }
        if assets::button(ui, "x", assets::t("composer.cancelQueued")) {
            self.action("threads.cancelQueued", params(&self.selected));
        }
        if can_steer {
            let label = assets::t("composer.steer");
            let mut tint = composer_style::controls(ui);
            tint.foreground = tint.accent;
            tint.font_size_sm = 13.;
            let icon = assets::icon_color_at(ui, "arrow-up", false, tint.accent, 14.);
            let send = ui.with_theme(tint, |ui| {
                let button = ui.button(label).icon(&icon).icon_size(14.).small().ghost();
                if compact {
                    button.icon_only().tooltip(label).clicked()
                } else {
                    button.clicked()
                }
            });
            if send {
                self.action("threads.steerQueued", params(&self.selected));
            }
        }
    }

    /// The agent the composer sends to: the open conversation's, else the new one's.
    pub(crate) fn composer_agent(&self) -> Option<&arco_proto::AgentInfo> {
        let agent = self
            .product
            .thread
            .as_ref()
            .map(|thread| thread.agent_id.as_str())
            .unwrap_or(&self.product.agent);
        self.product.agents.iter().find(|entry| entry.id == agent)
    }
    pub(crate) fn attachment_agent(&self) -> Option<&arco_proto::AgentInfo> {
        if let Some(selection) = self.product.routes.get(&self.selected) {
            return self
                .product
                .agents
                .iter()
                .find(|a| a.id == selection.target.agent_id);
        }
        self.composer_agent()
    }
    /// Files picked or dropped for the composer: images the agent takes are read and attached,
    /// anything else is mentioned by path in the message. Returns the paths to mention.
    fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>) -> Vec<String> {
        let inline_images = self
            .attachment_agent()
            .is_some_and(|entry| entry.capabilities.image_input);
        let mut hints = Vec::new();
        for path in paths {
            let image_name = path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|extension| {
                    ["png", "jpg", "jpeg", "gif", "webp"]
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                });
            let path = path.to_string_lossy().into_owned();
            if !inline_images || !image_name {
                hints.push(path);
                continue;
            }
            self.rpc(
                "workspace.readFile",
                json!({"cwd":"","path":path}),
                Pending::Attachment {
                    thread: self.selected.clone(),
                    path,
                    inline_images,
                },
            );
        }
        hints
    }
    /// An image pasted into the message, attached when the agent takes images.
    fn attach_pasted(&mut self, image: &cpui::ClipboardImage, attachments: &mut Vec<ContentBlock>) {
        use base64::Engine;
        if !self
            .attachment_agent()
            .is_some_and(|entry| entry.capabilities.image_input)
        {
            self.status = self.no_images();
            return;
        }
        attachments.push(ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(base64::engine::general_purpose::STANDARD.encode(image.png())),
            uri: None,
        });
    }
    pub(crate) fn no_images(&self) -> String {
        let name = self
            .composer_agent()
            .map_or(assets::t("composer.agent"), |agent| agent.name.as_str());
        assets::t("composer.noImages").replace("{agent}", name)
    }
    pub(crate) fn attach_path_hint(&mut self, owner: &str, path: &str) {
        let draft = self.drafts.entry(owner.into()).or_default();
        append_path_hint(draft, path);
        self.product
            .mentioned
            .entry(owner.into())
            .or_default()
            .insert(path.into());
        self.mark_draft(owner);
        if owner == self.selected {
            self.product.focus_composer = true;
        }
    }
    pub(crate) fn find_bar(&mut self, ui: &mut Ui<'_>) {
        if !self.product.find_open {
            return;
        }
        ui.row()
            .w_fill()
            .px(16)
            .h(36)
            .gap(8)
            .items_center()
            .children(|ui| {
                let response = ui
                    .text_input(&mut self.product.find)
                    .placeholder(crate::assets::t("find.placeholder"))
                    .w_fill()
                    .autofocus()
                    .response();
                if response.changed() {
                    self.forget_find();
                }
                if response.submitted() {
                    if self.product.find_total == 0 {
                        self.submit_find();
                    } else {
                        self.step_find(!ui.input().shift);
                    }
                }
                if ui.key_pressed_on(&response, Key::Escape) {
                    self.close_find();
                    return;
                }
                let count = self.product.find_total;
                ui.text(format!(
                    "{}/{}",
                    if count == 0 {
                        0
                    } else {
                        self.product.find_at + 1
                    },
                    count
                ))
                .text_sm()
                .muted();
                if assets::button(ui, "arrow-up", crate::assets::t("find.previous")) {
                    self.step_find(false);
                }
                if assets::button(ui, "arrow-down", crate::assets::t("find.next")) {
                    self.step_find(true);
                }
                if assets::button(ui, "x", crate::assets::t("find.close")) {
                    self.close_find();
                }
            });
    }
    fn load_raw(&mut self) {
        if !self.product.connected || self.selected.is_empty() || self.product.raw.loading {
            return;
        }
        self.product.raw.loading = true;
        self.product.raw.dirty = false;
        self.product.raw.last_fetch = Some(std::time::Instant::now());
        self.fetch("threads.raw", json!({"threadId":self.selected,"limit":crate::tool_log::RAW_LIMIT,"cursor":self.product.raw.cursor}), "raw");
    }
    pub(crate) fn raw_dialog(&mut self, ui: &mut Ui<'_>) {
        if self.product.raw_open {
            ui.open_dialog("raw");
            self.product.raw_open = false;
            self.product.raw.dirty = true;
        }
        if ui.is_dialog_open("raw")
            && self.product.visible
            && self.product.connected
            && self.product.raw.dirty
            && !self.product.raw.loading
        {
            let wait = std::time::Duration::from_millis(150).saturating_sub(
                self.product
                    .raw
                    .last_fetch
                    .map_or(std::time::Duration::MAX, |at| at.elapsed()),
            );
            if wait.is_zero() {
                self.load_raw();
            } else {
                ui.request_repaint_after(wait);
            }
        }
        let mut navigate = None;
        let mut editor_path = None;
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.as_deref())
            .unwrap_or(&self.product.cwd)
            .to_owned();
        ui.dialog("raw")
            .title(crate::assets::t("raw.title"))
            .children(|ui| {
                let tools = self.timeline.tool_rows.clone();
                let mut raw = std::mem::take(&mut self.product.raw);
                raw.controls(ui);
                ui.list(tools.len() + raw.shown.len())
                    .estimated_row_height(36)
                    .h(500)
                    .row_key(|i| {
                        if i < tools.len() {
                            (0, tools[i].0)
                        } else {
                            (1, raw.entries[raw.shown[i - tools.len()]].key)
                        }
                    })
                    .show(|ui, i| {
                        ui.column().w_fill().gap(8).children(|ui| {
                            if i >= tools.len() {
                                let entry = &raw.entries[raw.shown[i - tools.len()]];
                                entry.show(ui, (&self.selected, "raw", entry.key));
                                return;
                            }
                            let (ordinal, id) = &tools[i];
                            let Some(mut tool) = self.timeline.tools.remove(id) else {
                                return;
                            };
                            ui.collapsible(&tool.call.title).children(|ui| {
                                let running = crate::work_log::is_running(
                                    tool.call.status,
                                    *ordinal,
                                    crate::work_log::cutoff(
                                        self.product.thread.as_ref(),
                                        self.timeline.last_end,
                                    ),
                                );
                                let result = crate::work_log::body(
                                    ui,
                                    &mut tool,
                                    (&self.selected, id, "raw"),
                                    self.product.tool_loads.get(id),
                                    crate::tool_log::Options {
                                        cwd: &cwd,
                                        wrap: self.product.prefs["codeWrap"] != false,
                                        connected: self.product.connected,
                                        running,
                                        surface: crate::tool_log::Surface::Raw,
                                    },
                                    true,
                                );
                                if result.load {
                                    self.product
                                        .tool_loads
                                        .insert(id.clone(), crate::application::ToolLoad::Loading);
                                    self.rpc(
                                    "threads.items",
                                    json!({"threadId":self.selected,"before":ordinal+1,"limit":1}),
                                    Pending::Tool {
                                        generation: self.generation,
                                        id: id.clone(),
                                        ordinal: *ordinal,
                                        revision: tool.revision,
                                    },
                                );
                                }
                                if let Some(picture) = result.picture {
                                    self.viewer.open(ui, picture);
                                }
                                if result.open_file.is_some() {
                                    editor_path = result.open_file;
                                }
                                for id in &tool.call.child_thread_ids {
                                    if ui.button(id).ghost().clicked() {
                                        navigate = Some(id.clone());
                                    }
                                }
                            });
                            self.timeline.tools.insert(id.clone(), tool);
                        });
                    });
                self.product.raw = raw;
                if ui
                    .button(assets::t("raw.refresh"))
                    .ghost()
                    .disabled(self.product.raw.loading || !self.product.connected)
                    .clicked()
                {
                    self.load_raw();
                }
            });
        if let Some(id) = navigate {
            self.open(id);
            ui.close_dialog("raw");
        }
        if let Some(path) = editor_path {
            self.action(
                "workspace.openExternal",
                json!({"cwd":cwd,"target":"editor","path":path}),
            );
        }
    }
}

/// Request controls are shared by the main dock and an inspector's timeline.
pub(crate) fn request_form(
    ui: &mut Ui<'_>,
    key: (String, String),
    request: &arco_proto::InteractionRequest,
    forms: &mut std::collections::HashMap<(String, String), crate::application::AnswerDraft>,
    disabled: bool,
) -> Option<RequestResolution> {
    let mut resolution = None;
    ui.global_key(("request-form", &key), |ui| {
        ui.card()
            .w_fill()
            .mx(16)
            .p(16)
            .gap(8)
            .disabled(disabled)
            .children(|ui| {
                ui.text(&request.title).font_medium().selectable();
                // A long command or patch scrolls inside the card, so the title and the choices
                // stay in view.
                if let Some(detail) = &request.detail {
                    ui.scroll().w_fill().max_h(240).children(|ui| {
                        ui.text(detail).w_fill().selectable();
                    });
                }
                match &request.body {
                    RequestBody::Permission { options } => {
                        ui.row().w_fill().gap(8).flex_wrap().children(|ui| {
                            for option in options {
                                if ui.button(&option.label).clicked() {
                                    resolution = Some(RequestResolution::Selected {
                                        option_id: option.id.clone(),
                                    });
                                }
                            }
                        });
                    }
                    RequestBody::Questions { questions } => {
                        let mut draft = forms.remove(&key).unwrap_or_default();
                        for question in questions {
                            ui.text(&question.text).w_fill();
                            let chosen = draft.selected.entry(question.id.clone()).or_default();
                            for choice in &question.choices {
                                let mut value = chosen.contains(&choice.label);
                                if ui.checkbox(&mut value, &choice.label).changed() {
                                    if !question.multi_select {
                                        chosen.clear();
                                    }
                                    if value {
                                        chosen.push(choice.label.clone());
                                    } else {
                                        chosen.retain(|s| s != &choice.label);
                                    }
                                }
                                if let Some(description) = &choice.description {
                                    ui.text(description).text_sm().muted();
                                }
                            }
                            if question.allow_free_text {
                                ui.text_input(draft.free.entry(question.id.clone()).or_default())
                                    .placeholder(crate::assets::t("request.otherPlaceholder"))
                                    .w_fill();
                            }
                        }
                        let answers = question_answers(questions, &draft.selected, &draft.free);
                        if ui
                            .button(crate::assets::t("request.submit"))
                            .disabled(answers.is_none())
                            .clicked()
                            && let Some(answers) = answers
                        {
                            resolution = Some(RequestResolution::Answered { answers });
                        }
                        if ui
                            .button(crate::assets::t("common.cancel"))
                            .ghost()
                            .clicked()
                        {
                            resolution = Some(RequestResolution::Cancelled);
                        }
                        forms.insert(key.clone(), draft);
                    }
                }
            });
    });
    resolution
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumable_session_keeps_a_model_trigger_during_option_discovery_and_retry() {
        let mut app = Conversation::default();
        app.selected = "antigravity:id".into();
        app.product.thread = Some(
            serde_json::from_value(serde_json::json!({
                "id":app.selected,"nativeId":"id","agentId":"antigravity","title":"test",
                "updatedAt":2,"source":"cli","status":"idle","live":false,
                "resumable":true,"childCount":0,"archived":false
            }))
            .unwrap(),
        );
        let id = app.selected.clone();
        app.load_options(false);
        let chip = app.model_chip_text(&id).unwrap();
        assert!(chip.loading && !chip.new);
        assert_eq!(chip.agent, "antigravity");
        app.receive_reply(
            app.product.next,
            serde_json::json!({"options":[],"commands":[],"needsSession":true}),
        );
        assert!(!app.model_chip_text(&id).unwrap().loading);
        app.product.thread.as_mut().unwrap().resumable = false;
        assert!(app.model_chip_text(&id).is_none());
    }
    #[test]
    fn a_queued_message_without_text_is_named_by_what_it_carries() {
        let image = || ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("AA==".into()),
            uri: None,
        };
        let text = ContentBlock::Text {
            text: "look".into(),
        };
        assert_eq!(attachment_summary(std::slice::from_ref(&text)), None);
        assert_eq!(
            attachment_summary(&[image()]).as_deref(),
            Some(assets::t("item.image"))
        );
        let file = ContentBlock::File {
            path: "C:/work/notes.md".into(),
            name: None,
        };
        assert_eq!(
            attachment_summary(&[text, image(), image(), file]),
            Some(format!("{} ×2 · notes.md", assets::t("item.image")))
        );
    }
    #[test]
    fn an_answer_on_its_way_holds_its_request_until_the_core_replies() {
        let mut app = crate::render_tests::conversation_fixture();
        let thread = app.selected.clone();
        app.action(
            "threads.respond",
            json!({"threadId":thread,"requestId":"request","resolution":{"type":"cancelled"}}),
        );
        assert_eq!(app.responding(&thread), vec!["request".to_owned()]);
        assert!(app.responding("other").is_empty());
        let id = app.product.next;
        app.reject_reply(id, "failed".into(), "The answer was lost.".into());
        assert!(app.responding(&thread).is_empty());
    }
    #[test]
    fn composer_labels_drop_what_the_menu_and_tooltip_already_say() {
        assert_eq!(chip_model("Opus 5.5 (default)"), "Opus 5.5");
        assert_eq!(chip_model("Sonnet（1M）"), "Sonnet");
        assert_eq!(chip_model("GPT-6.1-Sol"), "GPT-6.1-Sol");
        assert_eq!(chip_model("(beta)"), "(beta)");
        assert_eq!(capitalized("high"), "High");
        assert_eq!(name_parts("Sonnet (1M context)"), ("Sonnet", "1M context"));
        assert_eq!(name_parts("Sonnet（1M）"), ("Sonnet", "1M"));
        assert_eq!(name_parts("GPT-6.1-Sol"), ("GPT-6.1-Sol", ""));
        assert_eq!(
            model_description("1M context", Some("For long tasks")),
            "1M context · For long tasks"
        );
        assert_eq!(model_description("", None), "");
    }

    #[test]
    fn model_catalog_caches_queries_and_resets_on_equal_length_replacement() {
        let mut option = arco_proto::ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            category: arco_proto::ConfigCategory::Model,
            current_value: "0".into(),
            choices: (0..2000)
                .map(|i| arco_proto::ConfigChoice {
                    name: format!("Test {i}"),
                    value: i.to_string(),
                    description: None,
                    group: Some(format!("Group {}", i / 500)),
                    danger: false,
                })
                .collect(),
        };
        let mut app = crate::Conversation::default();
        app.product.replace_options(vec![option.clone()]);
        let catalog = &mut app.product.model_catalog;
        catalog.prepare(&option);
        assert!(catalog.filter(&option, "tEsT 1999"));
        assert!(!catalog.filter(&option, "tEsT 1999"));
        assert!(matches!(
            catalog.rows.as_slice(),
            [MoreRow::Heading(_), MoreRow::Model(1999)]
        ));
        assert_eq!(catalog.neighbor(None, true), Some(1));
        assert_eq!(catalog.neighbor(Some(1), false), Some(1));
        option.choices[1999].name = "Renamed".into();
        app.product.replace_options(vec![option.clone()]);
        let catalog = &mut app.product.model_catalog;
        catalog.prepare(&option);
        catalog.filter(&option, "Test 1999");
        assert_eq!(catalog.neighbor(None, true), None);
        catalog.filter(&option, "renamed");
        assert_eq!(catalog.neighbor(None, false), Some(1));
    }
    #[test]
    fn the_model_picker_lists_four_models_and_keeps_the_current_one_in_view() {
        assert_eq!(split_models(5, Some(4)), (vec![0, 1, 2, 3, 4], vec![]));
        assert_eq!(
            split_models(8, Some(1)),
            (vec![0, 1, 2, 3], vec![4, 5, 6, 7])
        );
        assert_eq!(
            split_models(8, Some(6)),
            (vec![0, 1, 2, 6], vec![3, 4, 5, 7])
        );
        assert_eq!(split_models(8, None), (vec![0, 1, 2, 3], vec![4, 5, 6, 7]));
    }

    #[test]
    fn model_meters_come_from_the_family_in_the_name() {
        assert_eq!(model_rating("gpt-6.1-sol", "GPT-6.1-Sol"), Some([2, 5, 4]));
        assert_eq!(
            model_rating("gpt-6.1-mini", "GPT-6.1-Mini"),
            Some([5, 3, 1])
        );
        assert_eq!(
            model_rating("gemini-3-pro", "Gemini 3 Pro"),
            Some([3, 5, 3])
        );
        assert_eq!(model_rating("gpt-6", "GPT-6"), Some([3, 4, 3]));
        assert_eq!(model_rating("o3", "o3"), Some([2, 5, 4]));
        // A 1M context window costs a step more, up to 5.
        assert_eq!(
            model_rating("gpt-6-codex", "GPT-6-Codex (1M context)"),
            Some([3, 4, 4])
        );
        assert_eq!(model_rating("opus[1m]", "Opus (1M)"), Some([2, 5, 5]));
        assert_eq!(model_rating("default", "Default"), None);
        assert_eq!(model_rating("console", "Console"), None);
    }

    #[test]
    fn every_speed_joins_the_model_control_only_beside_a_model_or_effort() {
        let option = |id: &str, category, choices: &[&str]| arco_proto::ConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category,
            current_value: choices[0].into(),
            choices: choices
                .iter()
                .map(|value| arco_proto::ConfigChoice {
                    value: (*value).into(),
                    name: (*value).into(),
                    description: None,
                    group: None,
                    danger: false,
                })
                .collect(),
        };
        use arco_proto::ConfigCategory::{Model, Other};
        let speed = option("speed", Other, &["standard", "fast"]);
        let options = [option("model", Model, &["a", "b"]), speed.clone()];
        let chip = composer_style::chip(&options);
        assert_eq!((chip.model, chip.settings.as_slice()), (Some(0), &[1][..]));
        assert!(chip.contains(1));
        assert_eq!(composer_style::switch_parts(&speed), Some((0, 1)));
        assert!(
            composer_style::chip(std::slice::from_ref(&speed))
                .settings
                .is_empty()
        );
        // Three tiers join it too, as segments rather than a switch.
        let tiers = option("serviceTier", Other, &["default", "flex", "priority"]);
        assert_eq!(composer_style::switch_parts(&tiers), None);
        let options = [option("model", Model, &["a"]), tiers];
        assert!(composer_style::chip(&options).contains(1));
    }
    #[cfg(windows)]
    #[test]
    fn new_conversation_focuses_the_rendered_composer_before_the_first_keystroke() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.new_thread(None);
        assert!(app.product.focus_composer);
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        for _ in 0..4 {
            driver.frame();
        }
        assert_eq!(
            driver.ctx.accessibility().focus,
            driver.id(Role::MultilineTextInput, assets::t("native.messageLabel"))
        );
        driver.type_text("visible first draft");
        assert_eq!(driver.app.0.drafts[""], "visible first draft");
    }
    #[cfg(windows)]
    #[test]
    fn picked_file_paths_survive_the_composer_frame_and_reach_the_send_request() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let owner = app.selected.clone();
        app.drafts
            .insert(owner.clone(), "Keep the existing draft".into());
        PICKED_ATTACHMENT_FILES.with_borrow_mut(|paths| {
            *paths = Some(vec![
                "C:/fixture/first.txt".into(),
                "C:/fixture/second.txt".into(),
            ])
        });
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        driver.click(Role::Button, assets::t("composer.add"));
        driver.click(Role::MenuItem, assets::t("composer.attach"));
        driver.frame();
        let visible = "Keep the existing draft @C:/fixture/first.txt @C:/fixture/second.txt ";
        assert_eq!(driver.app.0.drafts[&owner], visible);
        assert_eq!(
            driver
                .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                .value(),
            Some(visible)
        );
        driver.click(Role::Button, assets::t("composer.send"));
        let mut sent = None;
        while let Ok(command) = commands.try_recv() {
            if let crate::backend::Command::Rpc(_, "threads.send", params) = command {
                sent = Some(params);
            }
        }
        let sent = sent.expect("The composer queues a send after the picker returns");
        assert_eq!(sent["content"][0], json!({"type":"text","text":visible}));
        let files: std::collections::BTreeSet<_> = sent["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|part| part["type"] == "file")
            .filter_map(|part| part["path"].as_str())
            .collect();
        assert_eq!(
            files,
            std::collections::BTreeSet::from(["C:/fixture/first.txt", "C:/fixture/second.txt"])
        );
        assert!(PICKED_ATTACHMENT_FILES.with_borrow(Option::is_none));
    }
    #[cfg(windows)]
    #[test]
    fn original_composer_geometry_keeps_compact_controls_inside_narrow_cards() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        for width in [900., 1152., 1536.] {
            let app = crate::render_tests::conversation_fixture();
            let mut driver = crate::test_driver::Driver::with_size(Page(app), width, 720.);
            for _ in 0..4 {
                driver.frame();
            }
            let input = driver
                .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
                .bounds()
                .unwrap();
            let send = driver
                .node(Role::Button, assets::t("composer.send"))
                .bounds()
                .unwrap();
            assert!(
                (send.width() - 32.).abs() < 1. && (send.height() - 32.).abs() < 1.,
                "{width}: {send:?}"
            );
            assert!(
                send.x0 >= input.x0 - 9. && send.x1 <= input.x1 + 9.,
                "{width}: {input:?} {send:?}"
            );
            assert!(send.y1 <= 720. && send.y0 >= input.y0);
            assert!(
                !driver
                    .nodes()
                    .iter()
                    .any(|(_, node)| node.role() == Role::ComboBox),
                "Composer options use compact menu triggers"
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn a_new_conversation_centers_its_composer_and_keeps_the_project_below() {
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.selected.clear();
        app.product.thread = None;
        app.product.new_thread_open = true;
        app.product.cwd.clear();
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 720.);
        for _ in 0..4 {
            driver.frame();
        }
        let input = driver
            .node(Role::MultilineTextInput, assets::t("native.messageLabel"))
            .bounds()
            .unwrap();
        let project = driver
            .node(Role::Button, assets::t("composer.project"))
            .bounds()
            .unwrap();
        assert!(input.y0 > 100. && input.y1 < 500., "{input:?}");
        assert!(
            project.y0 > input.y1 && project.y1 < 600.,
            "{input:?} {project:?}"
        );
        assert_eq!(
            driver
                .nodes()
                .iter()
                .filter(|(_, node)| node.role() == Role::MultilineTextInput
                    && node.label() == Some(assets::t("native.messageLabel")))
                .count(),
            1
        );
    }
    #[test]
    fn questions_merge_current_choices_and_free_text_and_require_every_answer() {
        let questions = vec![Question {
            id: "q".into(),
            header: None,
            text: "choose".into(),
            choices: Vec::new(),
            multi_select: true,
            allow_free_text: true,
        }];
        let mut selected =
            std::collections::BTreeMap::from([("q".into(), vec!["A".into(), "B".into()])]);
        let mut free = std::collections::HashMap::from([("q".into(), "  extra  ".into())]);
        assert_eq!(
            question_answers(&questions, &selected, &free).unwrap()["q"],
            ["A", "B", "extra"]
        );
        free.insert("q".into(), String::new());
        assert_eq!(
            question_answers(&questions, &selected, &free).unwrap()["q"],
            ["A", "B"]
        );
        selected.clear();
        assert!(question_answers(&questions, &selected, &free).is_none());
    }
}
