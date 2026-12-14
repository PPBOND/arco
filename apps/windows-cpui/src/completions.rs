use crate::{Conversation, assets};
use cpui::{Key, Response, Ui};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Trigger {
    command: bool,
    query: String,
    start: usize,
    end: usize,
}
fn trigger(text: &str, caret: usize) -> Option<Trigger> {
    let before = text.get(..caret)?;
    if let Some(query) = before.strip_prefix('/')
        && !query.chars().any(char::is_whitespace)
    {
        return Some(Trigger {
            command: true,
            query: query.to_lowercase(),
            start: 0,
            end: caret,
        });
    }
    let start = before.rfind('@')?;
    if start > 0 && !before[..start].chars().next_back()?.is_whitespace() {
        return None;
    }
    let query = &before[start + 1..];
    (!query.chars().any(|c| c.is_whitespace() || c == '@')).then(|| Trigger {
        command: false,
        query: query.to_lowercase(),
        start,
        end: caret,
    })
}
fn matches(path: &str, query: &str) -> bool {
    let normalized = path.to_lowercase().replace('\\', "/");
    let query = query.replace('\\', "/");
    let mut input = normalized.chars();
    query
        .chars()
        .all(|wanted| input.by_ref().any(|c| c == wanted))
}
#[derive(Clone)]
struct Choice {
    label: String,
    detail: String,
    insert: String,
    kind: Entry,
}
#[derive(Clone)]
enum Entry {
    Skill,
    Command,
    File(String),
    Model(arco_proto::conversation::Target),
    Load(String),
}
impl Entry {
    fn tab(&self) -> usize {
        match self {
            Self::Model(_) | Self::Load(_) => 1,
            Self::File(_) => 2,
            Self::Skill => 3,
            Self::Command => 4,
        }
    }
}
#[derive(Default)]
pub(crate) struct State {
    owner: Option<(u64, String, String, String, String)>,
    input: Option<Response>,
    targets_at: Option<Instant>,
    pub(crate) epoch: u64,
    request: u64,
    trigger: Option<Trigger>,
    dismissed: Option<Trigger>,
    pasted: Option<Trigger>,
    choices: Vec<Choice>,
    active: usize,
    accept: bool,
    pub(crate) targets: Vec<arco_proto::MentionTarget>,
    pub(crate) models: Option<Vec<arco_proto::conversation::Target>>,
    pub(crate) epoch_models: Option<u64>,
    tab: usize,
    pub(crate) commands: Option<Vec<arco_proto::SlashCommand>>,
    pub(crate) fetching_commands: bool,
    pub(crate) error_commands: String,
    pub(crate) targets_loaded: bool,
    targets_pending: bool,
    error: String,
    files: Vec<String>,
    file_due: Option<Instant>,
    files_pending: bool,
    pub(crate) dirty: bool,
    reveal: bool,
}
impl State {
    pub(crate) fn completing(&self) -> bool {
        self.trigger.is_some()
    }
}

impl Conversation {
    fn completion_owner(&self) -> (u64, String, String, String, String) {
        let route = self.product.routes.get(&self.selected);
        let id = route
            .map(|selection| selection.target.agent_id.as_str())
            .or_else(|| {
                self.product
                    .thread
                    .as_ref()
                    .map(|thread| thread.agent_id.as_str())
            })
            .unwrap_or(&self.product.agent);
        let version = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| {
                format!(
                    "{:?}|{}|{}",
                    agent.version, agent.installed, agent.capabilities.mention_targets
                )
            })
            .unwrap_or_default();
        (
            self.generation,
            self.selected.clone(),
            id.to_owned(),
            self.product
                .thread
                .as_ref()
                .and_then(|t| t.cwd.clone())
                .unwrap_or_else(|| self.product.cwd.clone()),
            format!(
                "{}|{}",
                version,
                route.map(|s| s.target.model.as_str()).unwrap_or_default()
            ),
        )
    }
    pub(crate) fn unresolved_model(&self) -> bool {
        let state = &self.product.completions;
        state.owner.as_ref() == Some(&self.completion_owner())
            && state.trigger.as_ref().is_some_and(|trigger| {
                !trigger.command
                    && !trigger.query.is_empty()
                    && Some(trigger) != state.dismissed.as_ref()
                    && Some(trigger) != state.pasted.as_ref()
                    && (state
                        .choices
                        .iter()
                        .any(|c| matches!(c.kind, Entry::Model(_)))
                        || (state.epoch_models.is_some() && state.models.is_none()))
            })
    }

    pub(crate) fn composer_owns_keys(&self, ui: &Ui<'_>) -> bool {
        let state = &self.product.completions;
        state.owner.as_ref() == Some(&self.completion_owner())
            && state
                .input
                .as_ref()
                .is_some_and(|input| ui.is_focused(input))
    }
    pub(crate) fn completion_keys(&mut self, ui: &mut Ui<'_>) {
        if !self.composer_owns_keys(ui) {
            return;
        }
        let state = &mut self.product.completions;
        if state.trigger.is_none()
            || state.trigger == state.dismissed
            || !ui.input().preedit.is_empty()
        {
            return;
        }
        if ui.take_key(Key::Escape) {
            state.dismissed = state.trigger.clone();
            return;
        }
        if state.choices.is_empty() {
            return;
        }
        // With a modifier the keys keep their meaning in the message: Shift+Enter a new line,
        // Shift+Tab the previous control, Shift+Up a longer selection.
        if ui.input().command || ui.input().shift {
            return;
        }
        if ui.take_key(Key::Up) {
            state.active = state.active.saturating_sub(1);
            state.reveal = true;
        }
        if ui.take_key(Key::Down) {
            state.active = (state.active + 1).min(state.choices.len() - 1);
            state.reveal = true;
        }
        if ui.take_key(Key::Enter) || ui.take_key(Key::Tab) {
            state.accept = true;
        }
    }
    pub(crate) fn completion_ui(&mut self, ui: &mut Ui<'_>, input: &Response, text: &str) {
        let owner = self.completion_owner();
        let editable = self
            .product
            .thread
            .as_ref()
            .is_none_or(|thread| thread.resumable);
        let next = if editable
            && ui.input().preedit.is_empty()
            && (input.focused() || self.product.completions.trigger.is_some())
        {
            ui.text_selection(input)
                .filter(|s| s.caret == s.anchor)
                .and_then(|selection| trigger(text, selection.caret))
        } else {
            None
        };
        let mut state = std::mem::take(&mut self.product.completions);
        if state.owner.as_ref() != Some(&owner) {
            let epoch = state.epoch + 1;
            state = State {
                epoch,
                owner: Some(owner.clone()),
                ..Default::default()
            };
        }
        if state.trigger.is_none()
            && next.is_some()
            && state
                .targets_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(30))
        {
            state.targets_loaded = false;
        }
        if state.trigger != next {
            if state.trigger.as_ref().map(|t| t.command) != next.as_ref().map(|t| t.command) {
                state.tab = 0;
                if state.commands.is_some()
                    && state
                        .targets_at
                        .is_none_or(|at| at.elapsed() > Duration::from_secs(30))
                {
                    state.commands = None;
                }
            }
            state.trigger = next;
            state.dismissed = None;
            state.active = 0;
            state.dirty = true;
            state.reveal = true;
            state.accept = false;
            state.files_pending = false;
            state.request += 1;
            state.file_due = state
                .trigger
                .as_ref()
                .filter(|t| !t.command && !owner.3.is_empty())
                .map(|_| Instant::now() + Duration::from_millis(45));
        }

        state.input = Some(*input);
        let Some(trigger) = state
            .trigger
            .clone()
            .filter(|trigger| state.dismissed.as_ref() != Some(trigger))
        else {
            self.product.completions = state;
            return;
        };
        if input.pasted() {
            state.pasted = Some(trigger.clone());
            state.dirty = true;
        }
        let model_query = !trigger.command
            && state.pasted.as_ref() != Some(&trigger)
            && !owner.3.is_empty()
            && text[..trigger.start].matches('`').count().is_multiple_of(2);
        if model_query && state.epoch_models != Some(state.epoch) {
            state.epoch_models = Some(state.epoch);
            self.rpc(
                "conversations.targets",
                json!({"cwd":owner.3}),
                crate::application::Pending::Models(state.epoch),
            );
        }
        let can_target = self
            .product
            .agents
            .iter()
            .any(|agent| agent.id == owner.2 && agent.capabilities.mention_targets)
            && !owner.3.is_empty();
        let changing = self.product.routes.get(&self.selected);
        let use_native = changing.is_none() && !self.product.commands.is_empty();
        if (trigger.command || can_target)
            && !state.fetching_commands
            && !state.targets_pending
            && state.commands.is_none()
            && !owner.2.is_empty()
        {
            state.fetching_commands = true;
            let mut params = json!({"agentId":owner.2,"cwd":owner.3});
            if let Some(route) = changing {
                params["selected"] = json!({(route.target.option_id.clone()):route.target.model});
            }
            self.rpc(
                "conversations.cachedCommands",
                params,
                crate::application::Pending::SlashCatalog(state.epoch),
            );
        }
        let mut load_commands = false;
        if state.file_due.is_some_and(|due| Instant::now() >= due) && !state.files_pending {
            state.file_due = None;
            state.files_pending = true;
            self.rpc(
                "fs.find",
                json!({"cwd":owner.3,"query":trigger.query,"limit":30}),
                crate::application::Pending::Completion {
                    epoch: state.epoch,
                    request: state.request,
                    files: true,
                },
            );
        }
        if let Some(due) = state.file_due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let agent_name = self
            .product
            .agents
            .iter()
            .find(|a| a.id == owner.2)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| owner.2.clone());
        if state.dirty {
            state.choices.clear();
            if trigger.command {
                let commands = if use_native {
                    &self.product.commands[..]
                } else {
                    state.commands.as_deref().unwrap_or_default()
                };
                for cmd in commands {
                    let name = cmd.name.trim_start_matches('/');
                    if !name.is_empty() && name.to_lowercase().contains(&trigger.query) {
                        state.choices.push(Choice {
                            label: format!("/{name}"),
                            detail: cmd
                                .description
                                .clone()
                                .or_else(|| cmd.input_hint.clone())
                                .unwrap_or_else(|| agent_name.clone()),
                            insert: format!("/{name} "),
                            kind: Entry::Command,
                        });
                    }
                }
                if !self.product.routes.contains_key(&self.selected)
                    && self.builtin_side_question()
                    && "btw".contains(&trigger.query)
                    && !state.choices.iter().any(|c| c.label == "/btw")
                {
                    state.choices.push(Choice {
                        label: "/btw".into(),
                        detail: assets::t("side.command").into(),
                        insert: "/btw ".into(),
                        kind: Entry::Command,
                    });
                }
            }
            for target in &state.targets {
                if target.name.to_lowercase().contains(&trigger.query) {
                    let prefix = if trigger.command { "/" } else { "@" };
                    state.choices.push(Choice {
                        label: format!("{prefix}{}", target.name),
                        detail: target
                            .description
                            .clone()
                            .unwrap_or_else(|| format!("{} · {}", agent_name, target.insert)),
                        insert: format!("{} ", target.insert),
                        kind: Entry::Skill,
                    });
                }
            }
            if !trigger.command {
                for path in &state.files {
                    if matches(path, &trigger.query) {
                        let (detail, name) =
                            path.rsplit_once(['/', '\\']).unwrap_or(("", path.as_str()));
                        state.choices.push(Choice {
                            label: name.into(),
                            detail: detail.into(),
                            insert: format!("@{path} "),
                            kind: Entry::File(path.clone()),
                        });
                    }
                }
                if model_query && let Some(models) = &state.models {
                    let mut counts = std::collections::HashMap::new();
                    for target in models {
                        *counts
                            .entry((&target.agent_id, &target.account, &target.label))
                            .or_insert(0usize) += 1;
                    }
                    for target in models {
                        let name = self
                            .product
                            .agents
                            .iter()
                            .find(|a| a.id == target.agent_id)
                            .map(|a| a.name.as_str())
                            .unwrap_or(&target.agent_id);
                        let detail = match &target.account {
                            Some(account) => format!("{name} · {account}"),
                            None => name.to_owned(),
                        };
                        let detail =
                            if counts[&(&target.agent_id, &target.account, &target.label)] > 1 {
                                format!("{} · {} · {detail}", target.model, target.option_id)
                            } else {
                                detail
                            };
                        if format!(
                            "{} {} {} {}",
                            target.label, detail, target.model, target.agent_id
                        )
                        .to_lowercase()
                        .contains(&trigger.query)
                        {
                            state.choices.push(Choice {
                                label: target.label.clone(),
                                detail,
                                insert: String::new(),
                                kind: Entry::Model(target.clone()),
                            });
                        }
                    }
                    for a in self.product.usable_agents().filter(|a| {
                        a.auth.state != arco_proto::AuthState::Required
                            && !models.iter().any(|m| m.agent_id == a.id)
                    }) {
                        if state.tab == 1
                            || !trigger.query.is_empty()
                                && format!("{} {}", a.name, a.id)
                                    .to_lowercase()
                                    .contains(&trigger.query)
                        {
                            state.choices.push(Choice {
                                label: a.name.clone(),
                                detail: tr("查看该智能体的模型", "Browse models for this agent")
                                    .into(),
                                insert: String::new(),
                                kind: Entry::Load(a.id.clone()),
                            });
                        }
                    }
                }
            }
            let tab = state.tab;
            state.choices.retain(|c| tab == 0 || c.kind.tab() == tab);
            state.choices.sort_by_key(|c| {
                let exact = c
                    .label
                    .trim_start_matches(['@', '/'])
                    .eq_ignore_ascii_case(&trigger.query);
                let group = match c.kind {
                    Entry::Model(_) => 1,
                    Entry::File(_) => 2,
                    Entry::Skill => 0,
                    Entry::Command => 1,
                    Entry::Load(_) => 3,
                };
                (!exact, group)
            });
            state.active = state.active.min(state.choices.len().saturating_sub(1));
            state.dirty = false;
        }
        let mut picked = state.accept.then_some(state.active);
        state.accept = false;
        let mut open = true;
        let width = input
            .rect()
            .w
            .min(ui.window_size().0 - 32.)
            .clamp(190., 420.);
        let max_height = (ui.window_size().1 - 190.).clamp(92., 276.);
        let ink = ui.theme().foreground;
        let muted = ui.theme().muted_foreground;
        let accent = assets::color(&assets::current_palette()["primary"]);
        let tabs = if trigger.command {
            vec![
                (0, tr("全部", "All")),
                (3, tr("技能", "Skills")),
                (4, tr("命令", "Commands")),
            ]
        } else {
            vec![
                (0, tr("全部", "All")),
                (1, tr("模型", "Models")),
                (2, tr("文件", "Files")),
                (3, tr("技能", "Skills")),
            ]
        };
        let loading = state.targets_pending
            || state.fetching_commands
            || (!trigger.command
                && (state.files_pending
                    || state.file_due.is_some()
                    || model_query && state.models.is_none()));
        ui.global_key("composer-completion-popup", |ui| {
            ui.popover(input)
                .open(&mut open)
                .side(cpui::Side::Top)
                .align(cpui::Align::Start)
                .w(width)
                .compact()
                .dialog(assets::t("composer.commands"))
                .children(|ui| {
                    ui.column().w_fill().p(6).gap(5).children(|ui| {
                        ui.row().w_fill().gap(2).items_center().children(|ui| {
                            for (tab, label) in tabs {
                                let button = ui.button(label).small();
                                let clicked = if state.tab == tab {
                                    button.clicked()
                                } else {
                                    button.ghost().clicked()
                                };
                                if clicked {
                                    state.tab = tab;
                                    state.active = 0;
                                    state.dirty = true;
                                    state.reveal = true;
                                    ui.focus(input);
                                }
                            }
                            ui.spacer();
                            if loading {
                                ui.spinner().size(12);
                            }
                            let icon = assets::icon_color_at(ui, "x", false, muted, 13.);
                            let close = tr("关闭候选", "Close suggestions");
                            if ui
                                .button(close)
                                .small()
                                .ghost()
                                .icon(&icon)
                                .icon_only()
                                .tooltip(close)
                                .clicked()
                            {
                                ui.close_popover();
                            }
                        });
                        ui.separator();
                        if !state.choices.is_empty() {
                            let list = ui
                                .list(state.choices.len())
                                .row_height(46)
                                .h((state.choices.len() as f32 * 46.).min(max_height))
                                .show(|ui, i| {
                                    let choice = &state.choices[i];
                                    let (icon, brand, category) = match &choice.kind {
                                        Entry::Model(t) => {
                                            (t.agent_id.as_str(), true, tr("模型", "Model"))
                                        }
                                        Entry::Load(id) => {
                                            (id.as_str(), true, tr("智能体", "Agent"))
                                        }
                                        Entry::Skill => ("sparkles", false, tr("技能", "Skill")),
                                        Entry::Command => {
                                            ("square-terminal", false, tr("命令", "Command"))
                                        }
                                        Entry::File(_) => (
                                            if choice.label.contains('.') {
                                                "file-text"
                                            } else {
                                                "folder"
                                            },
                                            false,
                                            tr("文件", "File"),
                                        ),
                                    };
                                    let active = i == state.active;
                                    let mark = assets::icon_color_at(
                                        ui,
                                        icon,
                                        brand,
                                        if active { accent } else { muted },
                                        16.,
                                    );
                                    let response = ui.action_row(
                                        &choice.label,
                                        Some(active),
                                        |ui, response| {
                                            let bg = if active {
                                                ink.alpha(0.085)
                                            } else if response.hovered() {
                                                ink.alpha(0.045)
                                            } else {
                                                ink.alpha(0.)
                                            };
                                            ui.row()
                                                .w_fill()
                                                .h(44)
                                                .px(10)
                                                .gap(10)
                                                .items_center()
                                                .rounded(7)
                                                .bg(bg)
                                                .children(|ui| {
                                                    ui.image(&mark).size(16, 16);
                                                    ui.column().w_fill().gap(1).children(|ui| {
                                                        ui.text(&choice.label)
                                                            .text_color(ink)
                                                            .font_medium()
                                                            .text_size(13.)
                                                            .truncate()
                                                            .w_fill();
                                                        if !choice.detail.is_empty() {
                                                            ui.text(&choice.detail)
                                                                .text_size(11.)
                                                                .muted()
                                                                .truncate()
                                                                .w_fill();
                                                        }
                                                    });
                                                    ui.text(category).text_size(11.).muted();
                                                });
                                        },
                                    );
                                    if !choice.detail.is_empty() {
                                        ui.tooltip(&response, &choice.detail);
                                    }
                                    if response.clicked() {
                                        picked = Some(i);
                                    }
                                });
                            if state.reveal {
                                ui.set_top_row(&list, state.active.saturating_sub(2), 0.);
                                state.reveal = false;
                            }
                        } else if !loading {
                            ui.column().w_fill().p(10).gap(4).children(|ui| {
                                let msg = if trigger.query.is_empty()
                                    && (trigger.command || state.tab == 3)
                                {
                                    if zh {
                                        format!("{agent_name} 暂未提供可用技能或命令")
                                    } else {
                                        format!("No skills or commands reported by {agent_name}")
                                    }
                                } else {
                                    assets::t("find.noResults").to_owned()
                                };
                                ui.text(msg).text_sm().muted().w_fill();
                            });
                        }
                        if !loading
                            && (trigger.command || state.tab == 3)
                            && !owner.2.is_empty()
                            && (state.choices.is_empty() || can_target && state.targets.is_empty())
                        {
                            let label = tr("加载命令", "Load commands");
                            ui.row()
                                .w_fill()
                                .px(6)
                                .gap(6)
                                .items_center()
                                .children(|ui| {
                                    load_commands = ui.button(label).small().clicked();
                                    ui.text(tr("可能启动智能体", "May start the agent"))
                                        .muted()
                                        .text_size(11.)
                                        .w_fill()
                                        .truncate();
                                });
                        }
                        if !state.error.is_empty() || !state.error_commands.is_empty() {
                            let error = if !state.error_commands.is_empty() {
                                &state.error_commands
                            } else {
                                &state.error
                            };
                            ui.text(error).text_size(11.).muted().truncate().w_fill();
                        }
                        ui.separator();
                        ui.row()
                            .w_fill()
                            .px(6)
                            .h(21)
                            .items_center()
                            .gap(6)
                            .children(|ui| {
                                if trigger.command || state.tab == 3 {
                                    ui.text(&agent_name).text_size(11.).muted().truncate();
                                } else if model_query
                                    && !trigger.query.is_empty()
                                    && ui
                                        .button(tr("保留原文", "Keep literal"))
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    state.dismissed = Some(trigger.clone());
                                    ui.focus(input);
                                }
                                ui.spacer();
                                ui.text(tr(
                                    "↑ ↓ 选择   ↵ 确认   Esc 关闭",
                                    "↑ ↓ Select   ↵ Choose   Esc Close",
                                ))
                                .text_size(11.)
                                .muted();
                            });
                    });
                });
        });
        if load_commands {
            state.error.clear();
            state.error_commands.clear();
            if can_target {
                state.targets_pending = true;
                self.rpc(
                    "agents.mentions",
                    json!({"agentId":owner.2,"cwd":owner.3}),
                    crate::application::Pending::Completion {
                        epoch: state.epoch,
                        request: 0,
                        files: false,
                    },
                );
            }
            if !can_target || state.tab == 4 {
                state.fetching_commands = true;
                let mut params = json!({"agentId":owner.2,"cwd":owner.3,"prepare":true});
                if let Some(route) = self.product.routes.get(&self.selected) {
                    params["selected"] =
                        json!({(route.target.option_id.clone()):route.target.model});
                }
                self.rpc(
                    "agents.options",
                    params,
                    crate::application::Pending::SlashCatalog(state.epoch),
                );
            }
            ui.focus(input);
        }
        if !open {
            state.dismissed = Some(trigger.clone());
        }
        if let Some(choice) = picked.and_then(|i| state.choices.get(i)) {
            if let Entry::Load(id) = &choice.kind {
                self.rpc(
                    "agents.options",
                    json!({"agentId":id,"cwd":owner.3,"prepare":true}),
                    crate::application::Pending::LoadTargets(state.epoch),
                );
                ui.focus(input);
            } else {
                if let Entry::Model(target) = &choice.kind {
                    if self.selected.is_empty() && self.product.agent != target.agent_id {
                        self.select_new_agent(target.agent_id.clone());
                    }
                    self.product.routes.insert(
                        self.selected.clone(),
                        Selection::new(
                            target.clone(),
                            trigger.start,
                            text[trigger.start..trigger.end].to_owned(),
                        ),
                    );
                }
                ui.replace_text(input, trigger.start..trigger.end, &choice.insert);
                ui.focus(input);
                if let Entry::File(path) = &choice.kind {
                    self.product
                        .mentioned
                        .entry(self.selected.clone())
                        .or_default()
                        .insert(path.clone());
                }
                self.mark_draft(&self.selected.clone());
                state.dismissed = Some(trigger);
                state.trigger = None;
            }
        }
        self.product.completions = state;
    }
    pub(crate) fn completion_reply(
        &mut self,
        epoch: u64,
        request: u64,
        files: bool,
        result: Result<Value, String>,
    ) {
        let owner = self.completion_owner();
        let state = &mut self.product.completions;
        if state.epoch != epoch
            || state.owner.as_ref() != Some(&owner)
            || (files && state.request != request)
        {
            return;
        }
        if files {
            state.files_pending = false;
            match result {
                Ok(value) => {
                    state.files = value["paths"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(30)
                        .map(str::to_owned)
                        .collect();
                }
                Err(error) => {
                    state.files.clear();
                    state.error = error;
                }
            }
        } else {
            state.targets_pending = false;
            state.targets_loaded = true;
            state.targets_at = Some(Instant::now());
            match result {
                Ok(value) => match serde_json::from_value::<Vec<arco_proto::MentionTarget>>(
                    value["targets"].clone(),
                ) {
                    Ok(targets) => state.targets = targets,
                    Err(error) => state.error = error.to_string(),
                },
                Err(error) => state.error = error,
            }
        }
        state.dirty = true;
    }
    pub(crate) fn invalidate_completions(&mut self) {
        self.product.completions.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn cross_tool_preview_requires_both_consents_and_preserves_the_body() {
        use crate::application::Pending;
        use cpui::{App, accesskit::Role};
        struct Page(Conversation);
        impl App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.render(ui);
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.product.prefs["language"] = json!("en");
        let (backend, _commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let id = app.selected.clone();
        let target = arco_proto::conversation::Target {
            agent_id: "claude".into(),
            account: Some("Fixture".into()),
            option_id: "model".into(),
            model: "example".into(),
            label: "Example".into(),
            version: "fixture".into(),
        };
        let body = "  Continue here.  ";
        app.drafts.insert(id.clone(), body.into());
        app.product
            .routes
            .insert(id.clone(), Selection::new(target, 0, "@example".into()));
        app.send_draft();
        let preview = app.product.next;
        assert!(matches!(
            app.product.pending.get(&preview),
            Some(Pending::RoutePreview(..))
        ));
        let handoff = format!(
            "{}{}\n\n",
            arco_proto::conversation::HANDOFF_HEADER,
            json!(["Codex", "User", "Reviewed context"])
        );
        assert_eq!(
            arco_proto::conversation::split_handoff(&handoff).unwrap().1,
            ""
        );
        app.receive_reply(
            preview,
            json!({
                "source":"Codex", "destination":"Claude", "digest":"fixture",
                "text":handoff, "tokens":24, "available":6000, "spent":128,
                "warning":true, "warningAt":12, "windowRemaining":114000, "workReserve":50000, "truncated":false, "resume":true,
                "requiresAccess":true, "enrolls":true, "access":["Target permissions unknown","Earlier source · ACP · Work"],
                "omissions":[], "sections":[{"source":"Codex","kind":"User","text":"Reviewed context","ordinal":1,"evidence":"fixture"}]
            }),
        );
        let mut driver = crate::test_driver::Driver::with_size(Page(app), 1152., 840.);
        for _ in 0..4 {
            driver.frame();
        }
        crate::render_tests::save(&driver.r, "takeover-preview");
        for expected in [
            "Managed mode stays on",
            "24 handoff tokens",
            "114,000 free",
            "50,000 reserved",
            "warning threshold",
        ] {
            assert!(
                driver.nodes().iter().any(|(_, n)| n
                    .label()
                    .or(n.value())
                    .is_some_and(|v| v.contains(expected))),
                "missing {expected}"
            );
        }
        assert!(!driver.nodes().iter().any(|(_, node)| matches!(
            node.label(),
            Some("Handoff settings" | "Warn at tokens" | "Pause at tokens")
        )));
        driver.frame();
        assert!(driver.node(Role::Button, "Approve and send").is_disabled());
        driver.click(Role::CheckBox, "Approve target permissions");
        assert!(driver.node(Role::Button, "Approve and send").is_disabled());
        driver.click(Role::CheckBox, "Allow context transfer");
        driver.frame();
        assert!(driver.node(Role::Button, "Approve and send").is_disabled());
        driver.click(Role::CheckBox, "Include · ACP · Work");
        driver.click(Role::CheckBox, "Allow context transfer");
        driver.frame();
        assert!(!driver.node(Role::Button, "Approve and send").is_disabled());
        driver.click(Role::Button, "Approve and send");
        let app = &driver.app.0;
        let sent = app
            .product
            .pending
            .values()
            .find_map(|p| match p {
                Pending::Sent {
                    method: "conversations.submit",
                    params,
                    ..
                } => Some(params),
                _ => None,
            })
            .expect("one reviewed submission");
        assert_eq!(sent["content"], json!([{"type":"text","text":body}]));
        assert_eq!(sent["handoff"], handoff);
        for key in ["allowance", "budget", "warning", "modelBudget"] {
            assert!(sent.get(key).is_none());
        }
        assert_eq!(sent["allowAccessChange"], true);
        assert_eq!(sent["allowTransfer"], true);
        assert_eq!(
            sent["approvedSources"],
            json!(["Earlier source · ACP · Work"])
        );
    }
    #[test]
    fn triggers_use_utf8_byte_carets_and_match_the_original_command_boundaries() {
        let input = "中文 @src/文件.rs rest";
        let caret = input.find(" rest").unwrap();
        let found = trigger(input, caret).unwrap();
        assert!(!found.command);
        assert_eq!(&input[found.start..found.end], "@src/文件.rs");
        assert!(trigger("mail@host", 9).is_none());
        assert!(trigger("x /help", 7).is_none());
        assert!(trigger("/help args", 10).is_none());
        assert!(trigger("@@", 2).is_none());
        let command = trigger("/rev", 4).unwrap();
        assert!(command.command);
        assert_eq!(command.query, "rev");
        assert!(trigger("中文", 1).is_none());
    }
    #[test]
    fn model_query_removes_only_explicit_utf8_span() {
        let mut text = "  目标 @同名\r\n正文  ".to_owned();
        let caret = text.find('\r').unwrap();
        let t = trigger(&text, caret).unwrap();
        text.replace_range(t.start..t.end, "");
        assert_eq!(text, "  目标 \r\n正文  ");
        for input in ["address@example", "@@same", r"\@same"] {
            assert!(trigger(input, input.len()).is_none());
        }
    }

    #[test]
    fn failed_model_catalogue_releases_literal_mentions() {
        let mut app = Conversation::default();
        app.product.completions.epoch = 4;
        app.product.completions.epoch_models = Some(4);
        app.product
            .pending
            .insert(12, crate::application::Pending::Models(4));
        app.reject_reply(12, "internal".into(), "offline".into());
        assert_eq!(app.product.completions.models, Some(Vec::new()));
    }
    #[test]
    fn stale_model_catalogue_cannot_change_new_owner() {
        let mut app = Conversation::default();
        app.product.completions.epoch = 12;
        app.product
            .pending
            .insert(7, crate::application::Pending::Models(11));
        app.receive_reply(7, json!([]));
        assert!(app.product.completions.models.is_none());
    }

    #[test]
    fn old_file_queries_and_new_conversation_targets_reject_late_receipts() {
        let mut app = Conversation::default();
        app.generation = 7;
        app.product.agent = "a".into();
        app.product.cwd = "C:/work".into();
        app.product.completions.owner = Some(app.completion_owner());
        app.product.completions.epoch = 2;
        app.product.completions.request = 4;
        app.completion_reply(2, 3, true, Ok(json!({"paths":["old.rs"]})));
        assert!(app.product.completions.files.is_empty());
        app.completion_reply(2, 4, true, Ok(json!({"paths":["current.rs"]})));
        assert_eq!(app.product.completions.files, ["current.rs"]);
        app.product.cwd = "C:/other".into();
        app.completion_reply(2, 4, true, Ok(json!({"paths":["wrong.rs"]})));
        assert_eq!(app.product.completions.files, ["current.rs"]);
        assert!(matches("src/文件.rs", "s文件"));
        assert!(!matches("src/old.rs", "new"));
    }
}

pub(crate) struct Selection {
    pub target: arco_proto::conversation::Target,
    pub preview: Option<(Value, arco_proto::conversation::Preview)>,
    pub approved: bool,
    pub allow_access: bool,
    pub allow_transfer: bool,
    pub approved_sources: Vec<String>,
    pub review_opened: bool,
    pub history_pages: u8,
    pub undo: bool,
    excerpt_page: usize,
    pub query: (usize, String),
    pub phase: String,
    poll: Option<Instant>,
}

impl Selection {
    pub(crate) fn new(
        target: arco_proto::conversation::Target,
        start: usize,
        query: String,
    ) -> Self {
        Self {
            target,
            preview: None,
            approved: false,
            allow_access: false,
            allow_transfer: false,
            approved_sources: Vec::new(),
            review_opened: false,
            history_pages: 0,
            undo: false,
            excerpt_page: 0,
            query: (start, query),
            phase: String::new(),
            poll: None,
        }
    }
}

impl Selection {
    fn dismiss_review(&mut self) {
        self.preview = None;
        self.review_opened = false;
        self.allow_access = false;
        self.allow_transfer = false;
        self.approved_sources.clear();
        self.excerpt_page = 0;
        self.approved = false;
    }
}

impl Conversation {
    pub(crate) fn route_panel(&mut self, ui: &mut Ui<'_>, draft: &mut String, changed: &mut bool) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        if let Some(prior) = self.product.recovered_context.get(&self.selected) {
            ui.text(if zh {
                "已恢复交接记录，仅供参考。选择目标后重新确认。"
            } else {
                "Recovered handoff · reference only. Select a target for a new review."
            })
            .text_sm()
            .w_fill();
            ui.scroll().max_h(96).w_fill().children(|ui| {
                ui.text(prior).text_sm().w_fill().selectable();
            });
        }
        if let Some((owner, active)) = &self.product.inactive_route
            && owner == &self.selected
            && self.product.usage_view.owner.is_none()
        {
            let mut go = false;
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.text(if zh {
                    "仅查看历史"
                } else {
                    "Inactive member"
                })
                .muted()
                .text_sm()
                .w_fill()
                .truncate();
                go = ui
                    .button(if zh {
                        "前往当前会话"
                    } else {
                        "Go to active member"
                    })
                    .ghost()
                    .small()
                    .clicked();
            });
            if go {
                self.open(active.clone());
                return;
            }
        }
        let Some(selection) = self.product.routes.get_mut(&self.selected) else {
            return;
        };
        let target = &selection.target;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let pending=self.product.pending_sends.contains(&self.selected)||self.product.pending.values().any(|p|matches!(p,crate::application::Pending::RoutePreview(id,_) if id==&self.selected));
        if pending {
            ui.close_dialog("model-switch-review");
            selection.review_opened = false;
            ui.request_repaint_after(Duration::from_secs(2));
            if selection.poll.is_none_or(|at|at.elapsed()>=Duration::from_secs(2)) &&
                !self.product.pending.values().any(|p|matches!(p,crate::application::Pending::ReservationStatus(id,_) if id==&self.selected)){
                selection.poll=Some(Instant::now());
                let id=self.selected.clone();
                self.rpc("conversations.status",json!({"threadId":id}),crate::application::Pending::ReservationStatus(id,self.generation));
                return;
            }
            let paused = selection.phase == "held";
            let label = match selection.phase.as_str() {
                "queued" => tr("等待上一轮结束", "Waiting for previous turn"),
                "held" => tr("切换已暂停", "Switch paused"),
                "dispatching" => tr("正在切换模型", "Switching model"),
                "possible" => tr("已开始发送，消息可能已送达", "Sending · delivery possible"),
                "cancelled" => tr("正在取消切换", "Cancelling switch"),
                _ => tr("正在准备切换", "Preparing switch"),
            };
            let mut action = None;
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(label).muted().text_sm().w_fill().truncate();
                if paused && ui.button(tr("继续", "Resume")).small().clicked() {
                    action = Some("conversations.resumeTakeover");
                }
                if ui
                    .button(if selection.phase == "possible" {
                        tr("中断", "Interrupt")
                    } else {
                        tr("取消切换", "Cancel switch")
                    })
                    .ghost()
                    .small()
                    .clicked()
                {
                    action = Some("conversations.cancel");
                }
            });
            if let Some(method) = action {
                self.action(method, json!({"threadId":self.selected}));
            }
            return;
        }
        if selection.undo {
            let (at, text) = &selection.query;
            let mut at = (*at).min(draft.len());
            while !draft.is_char_boundary(at) {
                at -= 1;
            }
            draft.insert_str(at, text);
            *changed = true;
            self.product.routes.remove(&self.selected);
            return;
        }
        if self.selected.is_empty() {
            if self.product.agent != target.agent_id {
                ui.text(tr(
                    "请重新选择智能体或取消切换",
                    "Choose the selected agent again or remove the model.",
                ))
                .text_sm();
            } else if !self.product.new_options.loading() {
                let target = target.clone();
                if self.product.options.iter().any(|option| {
                    option.id == target.option_id
                        && option.current_value != target.model
                        && option
                            .choices
                            .iter()
                            .any(|c| c.value == target.model && !c.danger)
                }) {
                    self.change_option(&target.option_id, &target.model);
                }
            }
            return;
        }
        if selection.preview.is_none() {
            return;
        }
        const REVIEW: &str = "model-switch-review";
        if !selection.review_opened {
            ui.open_dialog(REVIEW);
            selection.review_opened = true;
        } else if !ui.is_dialog_open(REVIEW) {
            selection.dismiss_review();
            return;
        }
        let mut dismiss = false;
        let mut more = false;
        let mut submit = false;
        let width = (ui.window_size().0 - 32.).clamp(264., 500.);
        let height = (ui.window_size().1 - 284.).clamp(96., 405.);
        let (_, preview) = selection.preview.as_mut().unwrap();
        ui.dialog(REVIEW).title(tr("确认切换模型","Review model switch")).w(width).children(|ui|{
            let ink=ui.theme().foreground;
            let mark=assets::icon_color_at(ui,&target.agent_id,true,ink,18.);
            ui.row().w_fill().gap(8).items_center().children(|ui|{
                ui.image(&mark).size(18,18);
                ui.text(&target.label).font_medium().text_size(15.).truncate().w_fill();
                ui.text(format!("{} · {}",target.model,target.option_id)).text_size(11.).muted().truncate();
            });
            ui.text(format!("{}  →  {}",preview.source,preview.destination)).text_size(12.).muted().w_fill();
            if preview.requires_access{
                let size=count(preview.tokens);
                let left=count(preview.available.saturating_sub(preview.tokens));
                let info=if zh{format!("交接约 {size} tokens · 还可添加 {left}")}else{format!("≈ {size} handoff tokens · {left} spare")};
                ui.text(info).text_size(12.).muted().w_fill();
                if let Some(remaining)=preview.window_remaining{
                    let (room,reserve)=(count(remaining),count(preview.work_reserve));
                    ui.text(if zh{format!("目标剩余 {room} · 已预留 {reserve} 给回复和工具")}else{format!("{room} free in target · {reserve} reserved for work")}).text_size(12.).muted().w_fill();
                }
            }
            if preview.warning{
                let color=assets::color(&assets::current_palette()["warningForeground"]);
                ui.text(tr("预计达到会话或模型的用量提醒值","This send may reach a conversation or model warning threshold")).text_size(12.).text_color(color).w_fill();
            }
            ui.separator();
            ui.scroll().w_fill().max_h(height).gap(10).children(|ui|{
                if preview.enrolls {
                    ui.text(tr("首次切换将启用会话管理","This switch enables managed mode")).font_medium().text_sm();
                    ui.text(enrollment_note(zh)).text_size(12.).muted().w_fill();
                }
                if preview.requires_access{
                    ui.text(tr("目标权限","Permissions")).font_medium().text_sm();
                    for access in &preview.access{
                        if access.starts_with("Earlier source · "){continue;}
                        let value=if zh{
                            access.replace("Target permissions unknown","目标权限未知")
                                .replace("Target does not report permission controls","目标未提供权限信息")
                                .replace("Target default · ","目标默认权限 · ")
                                .replace("Source · ","当前 · ").replace("Target · ","目标 · ")
                        }else{access.clone()};
                        ui.text(value).text_sm().muted().w_fill();
                    }
                    ui.checkbox(&mut selection.allow_access,tr("确认目标权限","Approve target permissions")).changed();
                }
                if !preview.sections.is_empty(){
                    ui.separator();
                    ui.text(tr("随消息转交的上下文","Context to share")).font_medium().text_sm();
                    let mut edited=false;
                    let offset=page_controls(ui,tr("交接片段","Excerpts"),&mut selection.excerpt_page,preview.sections.len(),4,zh);
                    for (i,part) in preview.sections.iter_mut().enumerate().skip(offset).take(4) {
                        edited|=review_section(ui,i,part,zh);
                    }
                    if edited{
                        let rows=preview.sections.iter().filter(|s|!s.text.is_empty()).map(|s|json!([s.source,s.kind,s.text]).to_string()).collect::<Vec<_>>();
                        preview.text=if rows.is_empty(){String::new()}else{format!("{}{}\n\n",arco_proto::conversation::HANDOFF_HEADER,rows.join("\n"))};
                        preview.tokens=arco_proto::conversation::estimate(&preview.text);
                        if let Some(at)=preview.warning_at{preview.warning=preview.tokens>=at;}
                        selection.allow_transfer=false;
                        selection.approved_sources.clear();
                    }
                }
                if selection.history_pages<3 && preview.omissions.iter().any(|reason|reason=="Older history outside loaded window"){
                    more=ui.button(tr("补读更早记录并重新预览","Load earlier history and review again")).small().ghost().clicked();
                }
                if !preview.omissions.is_empty(){
                    ui.text(preview.omissions.iter().map(|reason|handoff_note(reason,zh)).collect::<Vec<_>>().join(" · ")).text_size(12.).muted().w_fill();
                }
                if !preview.text.is_empty(){
                    if preview.sections.is_empty(){ui.text(&preview.text).selectable().w_fill().text_sm();}
                    ui.text(tr("目标账户可能保留这些内容，已配对设备和原始日志也可能显示它们。","The destination may retain this text. Paired devices and raw logs may also show it.")).muted().text_size(12.).w_fill();
                    for access in &preview.access{
                        if let Some(account)=access.strip_prefix("Earlier source · "){
                            let mut include=selection.approved_sources.contains(access);
                            if ui.checkbox(&mut include,format!("{} · {}",tr("允许转交","Include"),account)).changed(){
                                if include{selection.approved_sources.push(access.clone());}else{selection.approved_sources.retain(|v|v!=access);}
                                selection.allow_transfer=false;
                            }
                        }
                    }
                    ui.checkbox(&mut selection.allow_transfer,tr("允许转交上述内容","Allow context transfer")).changed();
                }
            });
            if preview.tokens>preview.available{
                ui.text(tr("交接超出目标余量，请缩短历史摘录。","Reduce the excerpts to fit the target.")).text_sm().w_fill();
            }
            let ready=preview.tokens<=preview.available&&(!preview.requires_access||selection.allow_access)&&(preview.text.is_empty()||selection.allow_transfer&&preview.access.iter().filter(|v|v.starts_with("Earlier source · ")).all(|v|selection.approved_sources.contains(v)));
            ui.separator();
            ui.row().w_fill().items_center().gap(8).children(|ui|{
                ui.spacer();
                dismiss=ui.button(tr("返回编辑","Back to draft")).ghost().small().clicked();
                submit=ui.button(tr("切换并发送","Approve and send")).primary().small().disabled(!ready).clicked();
            });
        });
        if more {
            ui.close_dialog(REVIEW);
            selection.history_pages += 1;
            let (mut params, _) = selection.preview.take().unwrap();
            params["historyPages"] = json!(selection.history_pages);
            selection.dismiss_review();
            self.rpc(
                "conversations.preview",
                params.clone(),
                crate::application::Pending::RoutePreview(self.selected.clone(), params),
            );
            return;
        }
        if dismiss || submit {
            ui.close_dialog(REVIEW);
            if submit {
                selection.approved = true;
            } else {
                selection.dismiss_review();
                self.product.focus_composer = true;
            }
        }
    }
}

fn enrollment_note(zh: bool) -> &'static str {
    if zh {
        "启用后持续受管，清空预算也不会退出。插话改为排队，停止时保留队列。配对端发送需消息 ID，通常只能编辑自己的消息。异常送达需在桌面核对。"
    } else {
        "Managed mode stays on even after clearing the budget. Follow-ups queue and Stop keeps them. Paired devices need message IDs and can edit only their own entries. Resolve uncertain sends on desktop."
    }
}

fn handoff_note(note: &str, zh: bool) -> &str {
    if !zh {
        return note;
    }
    match note {
        "Older history outside loaded window" => "已省略部分较早记录",
        "Destination capacity unknown · conservative limit" => "目标余量未知，已使用保守上限",
        "Extraction window" | "Token allowance" => "已省略部分历史",
        "Sensitive values redacted" => "已隐藏敏感信息",
        "Attachments" => "未转交历史附件",
        "Failure output truncated" => "失败日志仅包含可读取的尾部",
        "History excerpt" => "较长的历史消息仅保留摘录",
        "Saved member history" if zh => "包含上次切换时保留的历史片段",
        "Earlier source unavailable" => "部分历史来源不可用",
        "Different workspace" => "已排除其他工作区",
        "Native slash command · no handoff" => "原生命令不附带上下文",
        "Deleted destination · a new session will start" => "原会话已删除，将新建会话",
        "Context size unavailable · estimate excludes unknown overhead" => "目标未报告上下文占用",
        _ => note,
    }
}

fn review_section(
    ui: &mut Ui<'_>,
    i: usize,
    part: &mut arco_proto::conversation::Section,
    zh: bool,
) -> bool {
    ui.key(("handoff", i), |ui| {
        let kind = if zh {
            match part.kind.as_str() {
                "User" => "用户",
                "Historical attachments" => "历史附件",
                "Assistant · unverified" => "模型推断",
                "Command" => "命令",
                "Change" => "变更",
                "Failure evidence" => "失败记录",
                "Proposed next steps" => "后续建议",
                "Turn stopped" => "已停止",
                "Error notice" => "错误",
                "Past permission outcome" => "权限记录",
                v => v,
            }
        } else {
            &part.kind
        };
        ui.column().w_fill().gap(4).children(|ui| {
            ui.text(format!("{kind} · {}", part.source))
                .text_size(12.)
                .muted()
                .w_fill();
            ui.text_input(&mut part.text)
                .multiline(2)
                .max_rows(5)
                .w_fill()
                .response()
                .changed()
        })
    })
}

#[derive(Default)]
pub(crate) struct UsageView {
    owner: Option<(String, u64)>,
    opened_after: u64,
    edit: bool,
    details: bool,
    confirm_reset: bool,
    confirm_repeat: bool,
    confirm_close: Option<i64>,
    history_page: usize,
    model_page: usize,
    totals_page: usize,
    segment_page: usize,
    turn_page: usize,
    models: bool,
    model: Option<(String, String)>,
    pub error: String,
}

impl UsageView {
    pub(crate) fn accepts(&self, request: u64) -> bool {
        self.owner.is_some() && request > self.opened_after
    }
}

fn page_controls(
    ui: &mut Ui<'_>,
    label: &str,
    page: &mut usize,
    total: usize,
    size: usize,
    zh: bool,
) -> usize {
    let pages = total.div_ceil(size);
    *page = (*page).min(pages.saturating_sub(1));
    if pages > 1 {
        ui.row().w_fill().gap(4).items_center().children(|ui| {
            ui.text(format!(
                "{label}  {}–{} / {total}",
                *page * size + 1,
                ((*page + 1) * size).min(total)
            ))
            .text_size(12.)
            .muted()
            .w_fill()
            .truncate();
            for (go_back, icon, action) in [
                (true, "arrow-left", if zh { "上一页" } else { "Previous" }),
                (false, "arrow-right", if zh { "下一页" } else { "Next" }),
            ] {
                let mark = assets::icon_color_at(ui, icon, false, ui.theme().muted_foreground, 13.);
                let disabled = if go_back {
                    *page == 0
                } else {
                    *page + 1 == pages
                };
                if ui
                    .button(format!("{label} · {action}"))
                    .small()
                    .ghost()
                    .icon(&mark)
                    .icon_size(13.)
                    .icon_only()
                    .disabled(disabled)
                    .tooltip(action)
                    .clicked()
                {
                    if go_back {
                        *page = page.saturating_sub(1);
                    } else {
                        *page = (*page + 1).min(pages - 1);
                    }
                }
            }
        });
    }
    *page * size
}

fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, digit) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

impl Conversation {
    pub(crate) fn usage_button(&mut self, ui: &mut Ui<'_>, compact: bool) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let label = if zh { "用量" } else { "Usage" };
        let title = if zh {
            "会话用量"
        } else {
            "Conversation usage"
        };
        let chart = assets::usage_icon(ui);
        let button = ui.button(label).icon(&chart).icon_size(16.).ghost().small();
        let trigger = if compact { button.icon_only() } else { button }
            .tooltip(if zh {
                "查看 Token 用量和预算"
            } else {
                "View token usage and budget"
            })
            .response();
        let mut open = self
            .product
            .usage_view
            .owner
            .as_ref()
            .is_some_and(|(id, g)| id == &self.selected && *g == self.generation);
        if !open && !trigger.clicked() {
            if self.product.usage_view.owner.take().is_some() {
                self.product.conversation_usage = None;
            }
            return;
        }
        if trigger.clicked() {
            open = !open;
            if open {
                self.product.usage_view = UsageView {
                    owner: Some((self.selected.clone(), self.generation)),
                    opened_after: self.product.next,
                    ..Default::default()
                };
                self.product.conversation_usage = None;
                self.request_conversation_usage();
            }
        }
        let width = (ui.window_size().0 - 28.).clamp(216., 364.);
        let max_height = (ui.window_size().1 - 124.).clamp(112., 480.);
        ui.popover(&trigger)
            .open(&mut open)
            .dialog(title)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(width)
            .compact()
            .children(|ui| {
                ui.column().w_fill().p(14).gap(10).children(|ui| {
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        ui.image(&chart).size(16, 16);
                        ui.text(title).font_medium().text_size(15.);
                        ui.spacer();
                        let close = if zh { "关闭用量" } else { "Close usage" };
                        let icon =
                            assets::icon_color_at(ui, "x", false, ui.theme().muted_foreground, 14.);
                        if ui
                            .button(close)
                            .icon(&icon)
                            .icon_only()
                            .icon_size(14.)
                            .small()
                            .ghost()
                            .tooltip(close)
                            .clicked()
                        {
                            ui.close_popover();
                        }
                    });
                    ui.scroll()
                        .max_h(max_height)
                        .w_fill()
                        .gap(10)
                        .children(|ui| {
                            if !self.product.usage_view.error.is_empty() {
                                ui.text(&self.product.usage_view.error).text_sm().w_fill();
                                if ui.button(assets::t("common.retry")).small().clicked() {
                                    self.product.usage_view.error.clear();
                                    self.request_conversation_usage();
                                }
                            } else if self
                                .product
                                .conversation_usage
                                .as_ref()
                                .is_some_and(|(thread, _)| thread == &self.selected)
                            {
                                self.usage_panel(ui);
                                if self.product.conversation_usage.is_none() {
                                    ui.close_popover();
                                }
                            } else {
                                ui.text(assets::t("common.loading")).muted().text_sm();
                            }
                        });
                });
            });
        if !open {
            self.product.usage_view = UsageView::default();
            self.product.conversation_usage = None;
        }
    }

    pub(crate) fn show_route_resolution(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        self.product.usage_view = UsageView {
            owner: Some((self.selected.clone(), self.generation)),
            opened_after: self.product.next,
            ..Default::default()
        };
        self.product.conversation_usage = None;
        self.request_conversation_usage();
    }
    pub(crate) fn request_conversation_usage(&mut self) {
        self.rpc(
            "conversations.capabilities",
            json!({}),
            crate::application::Pending::ConversationHealth(self.selected.clone(), self.generation),
        );
    }

    pub(crate) fn usage_panel(&mut self, ui: &mut Ui<'_>) {
        let Some((thread, data)) = &self.product.conversation_usage else {
            return;
        };
        if thread != &self.selected {
            return;
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let tr = |zh_text: &'static str, en: &'static str| if zh { zh_text } else { en };
        if data["status"] == "recovery" {
            ui.text(if zh{format!("用量记录不可用。归档并重置会清除 {} 个绑定及相关预算和回执，保留原生会话历史。",data["affected"])}else{format!("Ledger unavailable. Reset archives the old ledger and removes {} bindings, budgets and receipts. Native history stays in place.",data["affected"])}).text_sm().w_fill();
            if ui
                .button(tr(
                    "归档并重置用量记录",
                    "Archive and reset conversation ledger",
                ))
                .small()
                .clicked()
            {
                let params =
                    json!({"decision":"reset","confirmed":true,"challenge":data["challenge"]});
                self.rpc(
                    "conversations.recover",
                    params,
                    crate::application::Pending::ConversationHealth(
                        self.selected.clone(),
                        self.generation,
                    ),
                );
                self.product.conversation_usage = None;
            } else if ui.button(tr("关闭", "Close")).small().clicked() {
                self.product.conversation_usage = None;
            }
            return;
        }
        if data["reservationActive"] == true {
            if ui
                .button(tr("取消预约", "Cancel reservation"))
                .small()
                .clicked()
            {
                self.action("conversations.cancel", json!({"threadId":self.selected}));
                self.product.conversation_usage = None;
                return;
            }
            if data["stopped"] == true
                && ui
                    .button(tr(
                        "继续切换，暂存旧消息",
                        "Resume takeover · keep old prompts held",
                    ))
                    .small()
                    .clicked()
            {
                self.action(
                    "conversations.resumeTakeover",
                    json!({"threadId":self.selected}),
                );
                self.product.conversation_usage = None;
                return;
            }
        } else if data["stopped"] == true
            && ui
                .button(tr(
                    "用当前模型重试暂存消息",
                    "Retry held messages on this model",
                ))
                .small()
                .clicked()
        {
            self.action("conversations.resume", json!({"threadId":self.selected}));
            self.product.conversation_usage = None;
            return;
        }
        if let Some(active) = data["active"].as_str()
            && active != self.selected
        {
            ui.text(tr("此成员已停用", "Inactive member"))
                .font_medium()
                .text_sm();
            if ui
                .button(tr("前往当前会话", "Go to active member"))
                .small()
                .clicked()
            {
                let id = active.to_owned();
                self.product.conversation_usage = None;
                self.open(id);
                return;
            }
        }
        if let Some(active) = data["active"].as_str()
            && active != self.selected
            && ui
                .button(tr(
                    "原会话不可用时改用此会话",
                    "Use this member if the active session is gone",
                ))
                .small()
                .clicked()
        {
            let params = json!({"threadId":self.selected,"expectedActive":active});
            self.action("conversations.chooseRoute", params);
            self.product.conversation_usage = None;
            return;
        }
        if let Some(seq) = data["recovery"]
            .as_array()
            .and_then(|rows| rows.first())
            .and_then(Value::as_i64)
        {
            ui.text(tr(
                "消息已暂存。丢弃前可先复制到空白草稿。",
                "Held after stop or restart. Copy to an empty draft before discarding.",
            ))
            .text_sm()
            .w_fill();
            if ui
                .button(tr("复制到草稿", "Copy held message to draft"))
                .small()
                .clicked()
            {
                self.rpc(
                    "conversations.recoverEntry",
                    json!({"threadId":self.selected,"seq":seq}),
                    crate::application::Pending::RecoveredBody(self.selected.clone()),
                );
                return;
            }
            if ui
                .button(tr("丢弃暂存副本", "Discard held copy"))
                .small()
                .clicked()
            {
                self.action(
                    "conversations.recoverEntry",
                    json!({"threadId":self.selected,"seq":seq,"discard":true}),
                );
                self.product.conversation_usage = None;
                return;
            }
        }
        if let Some(seq) = data["unknown"].as_i64() {
            ui.text(tr("送达状态未知或已被拒绝。先检查原生记录，再选择后续消息的去向。此操作不会重发。","Delivery uncertain or rejected. Inspect native history and choose where future sends go. This does not resend.")).text_sm().w_fill();
            if let Some(thread) = self
                .product
                .thread
                .as_ref()
                .filter(|t| t.id == self.selected)
                && let Some(model) = self
                    .product
                    .options
                    .iter()
                    .find(|o| o.category == arco_proto::ConfigCategory::Model)
                    .map(|o| o.current_value.as_str())
                    .or(thread.model.as_deref())
            {
                let label = if thread.live {
                    tr("当前模型", "Current model")
                } else {
                    tr(
                        "上次保存的模型，发送前将重新核对",
                        "Saved model · checked again before sending",
                    )
                };
                ui.text(format!("{label} · {model}")).text_sm().w_fill();
            }
            let mut choice = None;
            if ui
                .button(tr("已核对，保留当前会话", "I checked · keep this member"))
                .small()
                .clicked()
            {
                choice = Some(self.selected.clone());
            }
            if let Some(target) = data["unknownTarget"].as_str()
                && target != self.selected
                && ui
                    .button(format!(
                        "{} · {}",
                        tr("已核对，切换至", "I checked · use"),
                        target.split(':').next().unwrap_or(target)
                    ))
                    .small()
                    .clicked()
            {
                choice = Some(target.to_owned());
            }
            if !self.product.usage_view.confirm_repeat {
                if ui
                    .button(tr("重新发送…", "Send again…"))
                    .small()
                    .ghost()
                    .clicked()
                {
                    self.product.usage_view.confirm_repeat = true;
                }
            } else {
                ui.text(tr("原消息可能已经送达。再次发送可能造成重复操作。确认后只恢复到当前会话草稿，核对目标后再按发送。","The original may have arrived. Sending again can duplicate work. Restore a draft in this member, then check its target and send separately.")).text_sm().w_fill();
                if ui
                    .button(tr(
                        "已核对，恢复重发草稿",
                        "I checked · prepare retry draft",
                    ))
                    .small()
                    .clicked()
                {
                    self.rpc("conversations.prepareResend",json!({"threadId":self.selected,"chosenThreadId":self.selected,"seq":seq,"checkedHistory":true,"duplicateRiskAccepted":true}),crate::application::Pending::RecoveredBody(self.selected.clone()));
                    self.product.conversation_usage = None;
                    return;
                }
            }
            if let Some(chosen) = choice {
                self.action("conversations.acknowledgeUnknown",json!({"threadId":self.selected,"checkedHistory":true,"seq":seq,"chosenThreadId":chosen}));
                self.product.conversation_usage = None;
                return;
            }
        }
        if data["managed"] == false {
            ui.text(tr(
                "当前会话未受管。设置非零会话预算或首次切换后开始统计。",
                "Set a nonzero warning or limit, or switch models to enroll this thread.",
            ))
            .text_sm()
            .muted()
            .w_fill();
        }
        let amount = data["exposure"].as_u64().unwrap_or(0);
        let limit = data["limit"].as_u64().filter(|v| *v > 0);
        let estimate = data["estimated"].as_u64().unwrap_or_default();
        let reserved = data["reserved"].as_u64().unwrap_or_default();
        let native = self.product.usage.total.as_ref();
        let measured = &data["measured"];
        let native_only = limit.is_none()
            && data["warning"].is_null()
            && data["conversationId"]
                .as_str()
                .is_none_or(|id| id == thread)
            && amount == 0
            && measured["input"].is_null()
            && measured["output"].is_null()
            && native.is_some();
        let input = if native_only {
            native.and_then(|u| u.input)
        } else {
            measured["input"].as_u64()
        };
        let output = if native_only {
            native.and_then(|u| u.output)
        } else {
            measured["output"].as_u64()
        };
        let display = if native_only {
            input.unwrap_or(0).saturating_add(output.unwrap_or(0))
        } else {
            amount
        };

        let number = |n: Option<u64>| n.map(count).unwrap_or_else(|| "—".into());
        let tint = ui.theme().foreground.alpha(0.045);
        ui.column()
            .w_fill()
            .rounded(12)
            .bg(tint)
            .p(12)
            .gap(7)
            .children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(if native_only {
                        tr("智能体累计", "Agent total")
                    } else {
                        tr("本期用量", "This period")
                    })
                    .text_sm()
                    .muted();
                    ui.spacer();
                    let cap = match limit {
                        Some(n) => format!("{} {}", tr("暂停值", "Pause at"), count(n)),
                        None => tr("未设上限", "No limit").to_owned(),
                    };
                    ui.text(cap).text_sm().muted();
                });
                ui.row().w_fill().items_center().gap(5).children(|ui| {
                    ui.text(count(display)).font_medium().text_size(25.);
                    ui.text("Tokens").text_sm().muted();
                    if let Some(max) = limit {
                        ui.spacer();
                        ui.text(format!("{:.0}%", amount as f64 * 100. / max as f64))
                            .font_medium()
                            .text_sm();
                    }
                });
                if let Some(max) = limit {
                    ui.progress((amount as f64 / max as f64).min(1.)).w_fill();
                }
            });
        if input.is_some() || output.is_some() {
            ui.row().w_fill().gap(8).children(|ui| {
                for (label, n, color) in [
                    (
                        tr("累计输入", "Total input"),
                        input,
                        cpui::Color::hex(0x4788df),
                    ),
                    (
                        tr("累计输出", "Total output"),
                        output,
                        cpui::Color::hex(0x18a58c),
                    ),
                ] {
                    ui.column().gap(4).w_fill().p(4).children(|ui| {
                        ui.row().items_center().gap(6).children(|ui| {
                            ui.column().w(7).h(7).rounded(4).bg(color).children(|_| {});
                            ui.text(label).text_sm().muted();
                        });
                        ui.text(number(n)).text_size(16.).font_medium();
                    });
                }
            });
        }
        if native_only {
            ui.text(if zh {
                "当前智能体报告的累计值，不计入新设预算。"
            } else {
                "Current agent totals are outside a newly set budget."
            })
            .muted()
            .text_sm()
            .w_fill();
        } else if estimate.saturating_add(reserved) > 0 {
            let text = if zh {
                format!(
                    "历次估算 {} · 当前预留 {}",
                    count(estimate),
                    count(reserved)
                )
            } else {
                format!(
                    "Lifetime estimates {} · Active reserves {}",
                    count(estimate),
                    count(reserved)
                )
            };
            ui.text(text).text_sm().muted().w_fill();
        } else if amount == 0 {
            ui.text(if zh {
                "暂无用量记录。设置预算后可跟踪本会话的消耗。"
            } else {
                "No usage recorded yet. Set a budget to track this conversation."
            })
            .text_sm()
            .muted()
            .w_fill();
        }
        ui.separator();
        if data["contextUnknown"] == true {
            ui.text(tr(
                "上下文大小未知，预留可能偏低。",
                "Unknown context size. Reservations may be low.",
            ))
            .text_sm()
            .muted()
            .w_fill();
        }
        let has_models = data["policies"].as_array().is_some_and(|v| !v.is_empty());
        let has_details = data["closable"].is_array()
            || ["gaps", "partial", "sideEstimated", "carried"]
                .iter()
                .any(|k| data[*k].as_u64().unwrap_or(0) > 0)
            || ["models", "turns", "segments"].iter().any(|key| {
                data[*key].as_array().is_some_and(|v| !v.is_empty())
                    || data[*key].as_object().is_some_and(|v| !v.is_empty())
            });
        let mut save = false;
        let mut reset = false;
        if self.product.usage_view.edit {
            if let Some((agent, model)) = &self.product.usage_view.model {
                ui.text(format!(
                    "{} · {agent} / {model}",
                    tr("仅受管会话", "Managed conversations only")
                ))
                .font_medium()
                .text_sm()
                .w_fill();
            } else {
                if data["managed"] == false {
                    ui.text(enrollment_note(zh)).text_size(12.).muted().w_fill();
                }
                ui.text(tr("会话预算", "Conversation budget"))
                    .font_medium()
                    .text_sm();
            }
            ui.text(tr("达到提醒值时通知你，预计超出预算时暂停发送。暂停值不是硬上限，运行中的任务仍会消耗。留空表示不限。","Warn at the threshold and pause new sends over budget. This is not a hard cap. Running work can still consume tokens. Leave blank for no limit.")).text_sm().muted().w_fill();
            let [warn, limit] = &mut self.product.policy_fields;
            ui.row().gap(8).w_fill().children(|ui| {
                for (field, label) in [
                    (warn, if zh { "提醒值" } else { "Warn at" }),
                    (limit, if zh { "暂停上限" } else { "Pause at" }),
                ] {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(label).text_size(12.).muted();
                        ui.text_input(field)
                            .aria_label(label)
                            .placeholder("Tokens")
                            .w_fill()
                            .response();
                    });
                }
            });
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                if (self.product.usage_view.model.is_some()
                    || data["limit"].is_number()
                    || data["warning"].is_number())
                    && ui
                        .button(if zh { "重置周期" } else { "Reset period" })
                        .small()
                        .ghost()
                        .clicked()
                {
                    self.product.usage_view.confirm_reset = true;
                }
                ui.spacer();
                if ui
                    .button(if zh { "取消" } else { "Cancel" })
                    .ghost()
                    .small()
                    .clicked()
                {
                    self.product.usage_view.edit = false;
                    self.product.usage_view.confirm_reset = false;
                }
                save = ui
                    .button(if zh { "保存预算" } else { "Save budget" })
                    .primary()
                    .small()
                    .clicked();
            });
            if self.product.usage_view.confirm_reset {
                ui.text(if zh {
                    "开始新周期？未结算预留暂时保留，结算归入原周期。"
                } else {
                    "Restart this period? Reservations stay until billed to their original period."
                })
                .text_sm()
                .w_fill();
                reset = ui
                    .button(if zh { "确认重置" } else { "Confirm reset" })
                    .small()
                    .clicked();
            }
        } else {
            ui.row().w_fill().items_center().children(|ui| {
                if has_details
                    && ui
                        .button(match (zh, self.product.usage_view.details) {
                            (true, false) => "查看明细",
                            (true, true) => "收起明细",
                            (false, false) => "Details",
                            _ => "Hide details",
                        })
                        .small()
                        .ghost()
                        .clicked()
                {
                    self.product.usage_view.details = !self.product.usage_view.details;
                    self.product.usage_view.models = false;
                }
                if has_models
                    && ui
                        .button(tr("模型预算", "Model budgets"))
                        .ghost()
                        .small()
                        .clicked()
                {
                    self.product.usage_view.models = !self.product.usage_view.models;
                    self.product.usage_view.details = false;
                }
                ui.spacer();
                if ui
                    .button(if zh { "设置预算" } else { "Set budget" })
                    .small()
                    .clicked()
                {
                    self.product.usage_view.model = None;
                    self.product.usage_view.models = false;
                    self.product.usage_view.edit = true;
                    self.product.usage_view.details = false;
                    self.product.policy_fields = ["warning", "limit"].map(|key| {
                        data[key]
                            .as_u64()
                            .map(|n| n.to_string())
                            .unwrap_or_default()
                    });
                }
            });
        }
        if self.product.usage_view.models && !self.product.usage_view.edit {
            ui.text(tr(
                "仅受管会话 · 未登记会话不计入预算",
                "Managed conversations only · unregistered use is excluded",
            ))
            .font_medium()
            .text_sm()
            .w_fill();
            if let (Some(n), Some(total)) =
                (data["managedRoots"].as_u64(), data["visibleRoots"].as_u64())
            {
                ui.text(if zh {
                    format!("受管 / 可见主会话  {n} / {total}")
                } else {
                    format!("Managed / visible root threads  {n} / {total}")
                })
                .text_sm()
                .muted()
                .w_fill();
            }
            let policies = data["policies"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let start = page_controls(
                ui,
                tr("模型预算", "Model budgets"),
                &mut self.product.usage_view.model_page,
                policies.len(),
                8,
                zh,
            );
            for p in policies.iter().skip(start).take(8) {
                let (Some(agent), Some(model)) = (p["agent"].as_str(), p["model"].as_str()) else {
                    continue;
                };
                let spent = p["spent"].as_u64().unwrap_or(0);
                let summary = format!(
                    "{} {}   ·   {} {}   ·   {} {}",
                    tr("本期", "Used"),
                    count(spent),
                    tr("提醒", "Warn"),
                    number(p["warning"].as_u64()),
                    tr("暂停", "Pause"),
                    number(p["limit"].as_u64())
                );
                if crate::chat::switch_row_link(
                    ui,
                    &format!("{agent} / {model}"),
                    &summary,
                    agent,
                    true,
                ) {
                    self.product.usage_view.model = Some((agent.to_owned(), model.to_owned()));
                    self.product.usage_view.edit = true;
                    self.product.policy_fields = ["warning", "limit"]
                        .map(|k| p[k].as_u64().map(|n| n.to_string()).unwrap_or_default());
                }

                if p["warning"].as_u64().is_some_and(|n| n > 0 && spent >= n) {
                    ui.text(tr("已达到提醒值", "Warning threshold reached"))
                        .text_size(11.)
                        .text_color(assets::color(
                            &assets::current_palette()["warningForeground"],
                        ));
                }
            }
        }
        if save || reset {
            let parse = |s: &str| {
                if s.trim().is_empty() {
                    Ok(None)
                } else {
                    s.trim().parse::<u64>().map(Some)
                }
            };
            let [warn, limit] = &self.product.policy_fields;
            if let (Ok(warning), Ok(limit)) = (parse(warn), parse(limit)) {
                self.product.usage_view.edit = false;
                self.product.usage_view.confirm_reset = false;
                let mut params =
                    json!({"threadId":self.selected,"limit":limit,"warning":warning,"reset":reset});
                let method = if let Some((agent, model)) = self.product.usage_view.model.take() {
                    params["agent"] = json!(agent);
                    params["model"] = json!(model);
                    "conversations.setModelBudget"
                } else {
                    "conversations.setBudget"
                };
                self.rpc(
                    method,
                    params,
                    crate::application::Pending::ConversationUsage(
                        self.selected.clone(),
                        self.generation,
                    ),
                );
            } else {
                self.product.usage_view.error = if zh {
                    "请输入非负整数"
                } else {
                    "Enter whole token amounts"
                }
                .into();
            }
            return;
        }
        if !self.product.usage_view.details || !has_details || self.product.usage_view.edit {
            return;
        }
        if let (Some(seq), Some(cost)) =
            (data["closable"][0].as_i64(), data["closable"][1].as_u64())
        {
            if self.product.usage_view.confirm_close == Some(seq) {
                ui.text(tr("仅释放本地未计量估算。服务商仍可能计费，迟到的实际用量仍会入账。","This releases only the local estimate. The provider may still bill you and late usage still counts.")).text_sm().w_fill();
                if ui
                    .button(tr("确认释放估算", "Release estimate"))
                    .small()
                    .clicked()
                {
                    self.product.usage_view.confirm_close = None;
                    self.rpc("conversations.closeEstimate",json!({"threadId":self.selected,"seq":seq,"expected":cost,"confirmed":true}),crate::application::Pending::ConversationUsage(self.selected.clone(),self.generation));
                    return;
                }
            } else if ui
                .button(format!(
                    "{} #{seq} · {}",
                    tr("复核未计量估算", "Review unmeasured charge"),
                    count(cost)
                ))
                .small()
                .ghost()
                .clicked()
            {
                self.product.usage_view.confirm_close = Some(seq);
            }
        }
        let mut open = None;
        let mut page = None;
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(tr("累计明细", "Lifetime details"))
                .text_sm()
                .font_medium();
            for (key, label) in [
                ("partial", tr("计量不完整的轮次", "Partial turns")),
                ("sideEstimated", tr("侧问估算", "Side estimates")),
                ("carried", tr("上期未结算", "Pending from prior period")),
            ] {
                if let Some(n) = data[key].as_u64().filter(|n| *n > 0) {
                    ui.text(format!("{label}  {}", count(n))).text_sm().w_fill();
                }
            }
            if let Some(n) = data["gaps"].as_u64().filter(|n| *n > 0) {
                ui.text(format!(
                    "{} {} · {} / {}",
                    tr(
                        "未归属轮次（输入 / 输出）",
                        "Unallocated turns (input / output)"
                    ),
                    n,
                    number(data["unallocated"]["input"].as_u64()),
                    number(data["unallocated"]["output"].as_u64())
                ))
                .text_sm()
                .w_fill();
            }
            if let Some(models) = data["models"].as_object() {
                let start = page_controls(
                    ui,
                    tr("累计用量", "Model totals"),
                    &mut self.product.usage_view.totals_page,
                    models.len(),
                    8,
                    zh,
                );
                for (model, totals) in models.iter().skip(start).take(8) {
                    ui.text(format!(
                        "{} · {} {} · {} {}",
                        model,
                        tr("输入", "Input"),
                        number(totals["input"].as_u64()),
                        tr("输出", "Output"),
                        number(totals["output"].as_u64())
                    ))
                    .text_sm()
                    .truncate()
                    .w_fill();
                }
            }
            let segments = data["segments"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let start = page_controls(
                ui,
                tr("历史会话", "History"),
                &mut self.product.usage_view.segment_page,
                segments.len(),
                6,
                zh,
            );
            for segment in segments.iter().skip(start).take(6) {
                let Some(id) = segment["threadId"].as_str() else {
                    continue;
                };
                let label = format!(
                    "#{} · {} · {}",
                    segment["seq"],
                    id.split(':').next().unwrap_or(id),
                    segment["model"].as_str().unwrap_or("?")
                );
                if ui.button(&label).small().ghost().clicked() {
                    page = Some((segment["seq"].clone(), Value::Null));
                }
            }
            let history = &data["page"];
            if let Some(id) = history["threadId"].as_str() {
                if ui
                    .button(tr("打开原生会话", "Open native thread"))
                    .small()
                    .clicked()
                {
                    open = Some(id.to_owned());
                }
                if history["before"].is_number()
                    && ui
                        .button(tr("更早的消息", "Earlier messages"))
                        .small()
                        .clicked()
                {
                    page = Some((history["segment"].clone(), history["before"].clone()));
                }
                let rows = history["rows"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let start = page_controls(
                    ui,
                    tr("历史原文", "Messages"),
                    &mut self.product.usage_view.history_page,
                    rows.len(),
                    4,
                    zh,
                );
                for row in rows.iter().skip(start).take(4) {
                    ui.text(row["role"].as_str().unwrap_or(""))
                        .text_sm()
                        .muted();
                    ui.text(row["text"].as_str().unwrap_or(""))
                        .text_sm()
                        .w_fill()
                        .selectable();
                }
            }
            if data["turns"]
                .as_array()
                .is_some_and(|turns| !turns.is_empty())
            {
                ui.text(if zh {
                    "输入 / 缓存 / 输出 / 推理"
                } else {
                    "Input / cached / output / reasoning"
                })
                .text_sm()
                .muted();
            }
            let turns = data["turns"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let start = page_controls(
                ui,
                tr("轮次", "Turns"),
                &mut self.product.usage_view.turn_page,
                turns.len(),
                8,
                zh,
            );
            for turn in turns.iter().skip(start).take(8) {
                let amounts = ["input", "cached", "output", "reasoning"].map(|k| {
                    turn[k]
                        .as_u64()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "—".into())
                });
                let source = match turn["source"].as_str().unwrap_or("") {
                    "nativeCumulativeDelta" => tr("累计差值", "Cumulative delta"),
                    "providerModelDelta" => tr("分模型差值", "Model delta"),
                    "partialMainLoop" => tr("仅主会话", "Main loop only"),
                    "nativeTurn" => tr("原生单轮", "Native turn"),
                    _ => tr("不完整", "Partial"),
                };
                ui.text(format!(
                    "{} · {} · {}",
                    turn["model"].as_str().unwrap_or("?"),
                    source,
                    amounts.join(" / ")
                ))
                .text_sm()
                .w_fill();
            }
        });
        if let Some((segment, before)) = page {
            self.rpc(
                "conversations.page",
                json!({"threadId":self.selected,"segment":segment,"before":before}),
                crate::application::Pending::ConversationPage(
                    self.selected.clone(),
                    self.generation,
                ),
            );
        }
        if open.is_some() {
            self.product.conversation_usage = None;
        }
        if let Some(id) = open {
            self.open(id)
        }
    }
}
