use super::{
    Conversation, Pending, PickerEntry, PickerLook, Ui, assets, json, model_rating, picker_foot,
    picker_head, picker_loading, picker_row, picker_title, picker_width,
};
use crate::application::SuggestionsRequest;

#[path = "switch_menu/list.rs"]
mod list;
#[path = "switch_menu/view.rs"]
mod view;
use arco_proto::{
    AgentInfo,
    conversation::{ModelTarget, Target},
};
use list::ModelList;

struct MenuView<'a> {
    agents: &'a [&'a AgentInfo],
    look: &'a PickerLook,
    current: &'a str,
    draft_target: Option<&'a Target>,
    native_model: Option<&'a str>,
    width: f32,
    zh: bool,
    direct: bool,
    can_cancel: bool,
}

#[derive(Default)]
struct MenuAction {
    picked: Option<Target>,
    prepare: Option<String>,
    cancel: bool,
    reload: bool,
}

#[derive(Default)]
pub(crate) struct SwitchMenu {
    // None opens the native picker, an empty ID lists agents, other IDs list models.
    pub(super) page: Option<String>,
    pub(super) search: String,
    // Set before requesting provider options. An empty reply must not restart discovery.
    pub(super) prepared_for: Option<String>,
    prepared_target: Option<Box<Target>>,
    pub(crate) owner: String,
    pub(crate) generation: u64,
    // These can name one RPC. Cancelling the switch leaves the native picker subscribed.
    pub(crate) request: u64,
    pub(crate) native_request: u64,
    pub(crate) loading: bool,
    /// Only `set_targets` changes them, because the list and model chip index into them.
    targets: Vec<ModelTarget>,
    chip_row: Option<usize>,
    /// The workspace that the targets are for.
    cwd: String,
    list: ModelList,
    pub(crate) error: String,
}

/// The effort, the speed and the like go along where the other model has the same. The rest is set
/// as its menu shows it. So the message goes out with what the user sees.
pub(crate) fn carry_settings(
    target: &mut Target,
    rows: &[ModelTarget],
    own: &[arco_proto::ConfigOption],
) {
    let row = rows.iter().find(|row| row.target.same_model(target));
    for option in row
        .and_then(|row| row.settings.as_ref())
        .into_iter()
        .flatten()
    {
        let offers = |value: &String| option.choices.iter().any(|choice| choice.value == *value);
        // What the user has chosen for this model already.
        if target.inference.get(&option.id).is_some_and(offers) {
            continue;
        }
        let effort = arco_proto::ConfigCategory::ThoughtLevel;
        let same = own
            .iter()
            .find(|own| own.id == option.id || own.category == effort && option.category == effort);
        let value = same
            .map(|own| &own.current_value)
            .filter(|value| offers(value));
        let value = value.unwrap_or(&option.current_value);
        if offers(value) {
            target.inference.insert(option.id.clone(), value.clone());
        }
    }
}

impl SwitchMenu {
    pub(crate) fn invalidate_models(&mut self) {
        self.native_request = 0;
        self.cancel_request();
        self.set_targets(Vec::new());
        if let Some(page) = &mut self.page {
            page.clear();
        }
    }

    pub(crate) fn cancel_request(&mut self) {
        self.request = 0;
        self.loading = false;
        self.prepared_for = None;
        self.prepared_target = None;
    }

    pub(crate) fn targets(&self) -> &[ModelTarget] {
        &self.targets
    }

    /// How many rows and models were looked at for the page since the rows came.
    #[cfg(all(test, windows))]
    pub(crate) fn looks(&self) -> usize {
        self.list.looks
    }

    pub(crate) fn set_targets(&mut self, targets: Vec<ModelTarget>) {
        self.targets = targets;
        self.chip_row = None;
        self.list = ModelList::default();
    }

    /// What a workspace offers does not depend on the conversation. The rows from the last time can
    /// be chosen until a reply replaces them, and the core checks what is sent. Only those of
    /// another workspace go.
    pub(crate) fn enter(&mut self, cwd: &str) {
        if self.cwd != cwd {
            self.cancel_request();
            self.cwd = cwd.into();
            self.set_targets(Vec::new());
        }
    }

    pub(super) fn effort(&mut self, cwd: &str, target: &Target) -> Option<String> {
        if self.cwd != cwd {
            return None;
        }
        // The composer draws even with the menu closed. Read the effort from the current draft.
        if self
            .chip_row
            .is_none_or(|at| !self.targets[at].target.same_model(target))
        {
            self.chip_row = self
                .targets
                .iter()
                .position(|row| row.target.same_model(target));
        }
        let option = self.targets[self.chip_row?]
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
    pub(super) fn switch_busy(&self, owner: &str) -> bool {
        self.product.pending_sends.contains(owner)
            || self.product.recovery.contains_key(owner)
            || self
                .product
                .pending
                .values()
                .any(|p| matches!(p, Pending::RoutePreview(id, ..) if id == owner))
    }

    pub(crate) fn request_switch_targets(&mut self, prepare: Option<String>) {
        let busy = self.switch_busy(&self.selected);
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.as_deref())
            .unwrap_or_default();
        let target = self
            .product
            .continuity
            .routes
            .get(&self.selected)
            .map(|route| &route.target)
            .filter(|target| Some(&target.agent_id) == prepare.as_ref());
        let state = &mut self.product.continuity.switch_menu;
        state.enter(cwd);
        if !busy
            && state.loading
            && state.owner == self.selected
            && state.generation == self.generation
            && match &prepare {
                Some(_) => {
                    state.prepared_for == prepare && state.prepared_target.as_deref() == target
                }
                None => matches!(
                    self.product.pending.get(&state.request),
                    Some(Pending::Suggestions(SuggestionsRequest::SwitchTargets))
                ),
            }
        {
            return;
        }
        state.owner.clone_from(&self.selected);
        state.generation = self.generation;
        state.request = self.product.next + 1;
        if let Some(id) = &prepare {
            state.prepared_for = Some(id.clone());
            state.prepared_target = target.cloned().map(Box::new);
        }
        state.error.clear();
        state.loading = false;
        if busy {
            return;
        }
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
            self.request_menu_models(id, cwd.to_owned(), true);
        } else {
            self.rpc(
                "conversations.targets",
                json!({"cwd":cwd}),
                Pending::Suggestions(SuggestionsRequest::SwitchTargets),
            );
        }
    }

    pub(super) fn open_switch_menu(&mut self) {
        let state = &mut self.product.continuity.switch_menu;
        // Opening the menu explicitly asks for a fresh catalogue, even during another read.
        state.cancel_request();
        state.page = Some(String::new());
        state.search.clear();
        self.request_switch_targets(None);
    }

    pub(crate) fn accept_switch_request(&mut self, request: u64) -> bool {
        let menu = &mut self.product.continuity.switch_menu;
        if !menu.loading || menu.request != request {
            return false;
        }
        menu.loading = false;
        menu.owner == self.selected
            && menu.generation == self.generation
            && self.product.thread.as_ref().and_then(|t| t.cwd.as_ref()) == Some(&menu.cwd)
            && menu.prepared_target.as_ref().is_none_or(|prepared| {
                self.product
                    .continuity
                    .routes
                    .get(&self.selected)
                    .is_some_and(|route| route.target.same_model(prepared))
            })
            && !self.switch_busy(&self.selected)
    }

    pub(super) fn switch_menu_ui(&mut self, ui: &mut Ui<'_>, direct: bool, look: &PickerLook) {
        let state = &mut self.product.continuity.switch_menu;
        if state.owner != self.selected || state.generation != self.generation {
            return;
        }
        // Taken out while it is drawn, so that the view can borrow the rest.
        let mut state = std::mem::take(state);
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let agents: Vec<_> = self.product.usable_agents().collect();
        let current = self
            .product
            .thread
            .as_ref()
            .map(|t| t.agent_id.as_str())
            .unwrap_or_default();
        let busy = self.switch_busy(&self.selected);
        let route = self.product.continuity.routes.get(&self.selected);
        let draft_target = route.map(|r| &r.target);
        let native_model = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.model.as_deref());
        let width = picker_width(ui).min(360.);
        let can_cancel = route.is_some();
        let view = MenuView {
            agents: &agents,
            look,
            current,
            draft_target,
            native_model,
            width,
            zh,
            direct,
            can_cancel,
        };
        let action = view.show(ui, &mut state, busy);
        self.product.continuity.switch_menu = state;
        self.apply_switch_action(action);
    }

    fn apply_switch_action(&mut self, action: MenuAction) {
        let MenuAction {
            picked,
            prepare,
            cancel,
            reload,
        } = action;
        if cancel {
            self.cancel_switch(&self.selected.clone());
            return;
        }
        if let Some(mut target) = picked {
            let rows = &self.product.continuity.switch_menu.targets;
            carry_settings(&mut target, rows, &self.product.options);
            let selection = crate::completions::Selection::new(target);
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
