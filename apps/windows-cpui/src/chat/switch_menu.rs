use super::{
    Conversation, Pending, PickerEntry, PickerLook, Ui, assets, json, model_rating, picker_foot,
    picker_head, picker_row, picker_width,
};
use crate::application::SuggestionsRequest;

#[path = "switch_menu/view.rs"]
mod view;
use arco_proto::conversation::{ModelTarget, Target};

type SwitchAgent = (String, String, Option<String>, arco_proto::AuthState);
struct MenuView<'a> {
    agents: &'a [SwitchAgent],
    look: &'a PickerLook,
    current: &'a str,
    draft_target: Option<&'a Target>,
    native_model: Option<&'a str>,
    width: f32,
    zh: bool,
    direct: bool,
    can_restore: bool,
}

#[derive(Default)]
struct MenuAction {
    picked: Option<Target>,
    prepare: Option<String>,
    restore: bool,
    reload: bool,
}

#[derive(Default)]
pub(crate) struct SwitchMenu {
    // None opens the native picker, an empty ID lists agents, other IDs list models.
    pub(super) page: Option<String>,
    pub(super) search: String,
    // Set before requesting provider options. An empty reply must not restart discovery.
    pub(super) prepared_for: Option<String>,
    pub(crate) owner: String,
    pub(crate) generation: u64,
    pub(crate) request: u64,
    pub(crate) loading: bool,
    pub(crate) targets: Vec<ModelTarget>,
    pub(crate) error: String,
}

impl SwitchMenu {
    pub(super) fn effort(&self, target: &Target) -> Option<String> {
        let option = self
            .targets
            .iter()
            .find(|row| row.target.same_model(target))?
            .settings
            .as_ref()?
            .iter()
            .find(|o| o.category == arco_proto::ConfigCategory::ThoughtLevel)?;
        let value = target
            .inference
            .get(&option.id)
            .unwrap_or(&option.current_value);
        let choice = option.choices.iter().find(|c| &c.value == value)?;
        Some(super::capitalized(&choice.name))
    }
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
        let state = &mut self.product.continuity.switch_menu;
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
            let target = self
                .product
                .continuity
                .routes
                .get(&self.selected)
                .map(|route| &route.target)
                .filter(|target| target.agent_id == id);
            let selected = target.map(|target| json!({(target.option_id.clone()): target.model}));
            self.rpc(
                "agents.options",
                json!({"agentId":id,"cwd":cwd,"prepare":true,"selected":selected}),
                Pending::Suggestions(SuggestionsRequest::PrepareSwitch(request)),
            );
        } else {
            self.rpc(
                "conversations.targets",
                json!({"cwd":cwd}),
                Pending::Suggestions(SuggestionsRequest::SwitchTargets(request)),
            );
        }
    }

    pub(super) fn open_switch_menu(&mut self) {
        let state = &mut self.product.continuity.switch_menu;
        state.page = Some(String::new());
        state.prepared_for = None;
        state.search.clear();
        if state.owner != self.selected || state.generation != self.generation {
            state.targets.clear();
        }
        self.request_switch_targets(None);
    }

    pub(super) fn switch_menu_ui(
        &mut self,
        ui: &mut Ui<'_>,
        direct: bool,
        look: &PickerLook,
        source_options: &[arco_proto::ConfigOption],
    ) {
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
                .any(|p| matches!(p,Pending::RoutePreview(id,..) if id==&self.selected));
        let route = self.product.continuity.routes.get(&self.selected);
        let draft_target = route.map(|r| &r.target);
        let native_model = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.model.as_deref());
        let width = picker_width(ui).min(360.);
        let state = &mut self.product.continuity.switch_menu;
        if state.owner != self.selected || state.generation != self.generation {
            return;
        }

        let can_restore = route.is_some_and(|s| !s.query.1.is_empty());
        let view = MenuView {
            agents: &agents,
            look,
            current,
            draft_target,
            native_model,
            width,
            zh,
            direct,
            can_restore,
        };
        let action = view.show(ui, state, busy);
        self.apply_switch_action(action, source_options);
    }

    fn apply_switch_action(
        &mut self,
        action: MenuAction,
        source_options: &[arco_proto::ConfigOption],
    ) {
        let MenuAction {
            picked,
            prepare,
            restore,
            reload,
        } = action;
        if restore && let Some(route) = self.product.continuity.routes.get_mut(&self.selected) {
            route.undo = true;
            self.product.composer.request_focus = true;
            return;
        }
        if let Some(target) = picked {
            let mut selection = crate::completions::Selection::new(target, 0, String::new());
            selection.update_access_mode(
                &self.product.continuity.switch_menu.targets,
                self.product.thread.as_ref(),
                source_options,
            );
            self.product
                .continuity
                .routes
                .insert(self.selected.clone(), selection);
            self.mark_draft(&self.selected.clone());
            self.product.composer.request_focus = true;
        }
        if reload || prepare.is_some() {
            self.request_switch_targets(prepare);
        }
    }
}
