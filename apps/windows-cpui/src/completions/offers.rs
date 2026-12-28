//! What an agent that a message calls can run on. The panel behind its name shows the models and
//! efforts like the menu that switches the model, and writes what the user chooses into the message.
//! The keyboard stays with the message, so whoever wants the usual ones just writes on.
use super::suggestions::popup;
use super::*;
use crate::application::{Pending, SuggestionsRequest};
use crate::chat::{CallAction, CallPanel, Known, capitalized, rated};
use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption, harness_of, rpc::AgentOptionsResult};

/// An agent with more models than this has a field to search them.
const FEW_MODELS: usize = 6;

/// What an agent offers, by itself or with one of its models.
struct Offer {
    agent: String,
    /// The ID of the model that it was asked about.
    model: Option<String>,
    /// As the agent reported them, with what the user usually takes as the current values.
    options: Vec<ConfigOption>,
    /// The ID of the model that the efforts are for.
    efforts_of: Option<String>,
    meters: bool,
    /// It says more only in a session.
    needs_session: bool,
    /// It was asked to start one for that.
    prepared: bool,
    pending: bool,
    error: String,
    asked: Instant,
}

/// What a key asks for. The message can only change once it is drawn.
#[derive(Clone, Copy)]
enum Step {
    /// Takes the model that the keys are on, or the effort that was typed.
    Accept,
    /// To the next effort, or to the one before.
    Effort { next: bool },
    /// From the search back to the message.
    Leave,
}

#[derive(Default)]
pub(super) struct Panel {
    offers: Vec<Offer>,
    /// The models that fit what was typed.
    models: Vec<ConfigChoice>,
    search: String,
    field: Option<Response>,
    /// It was there in the last frame. Otherwise no key is meant for it.
    open: bool,
    /// The keys are on this model once the user has stepped in.
    row: usize,
    entered: bool,
    /// The keys go to the model in use as soon as the models are there.
    place: bool,
    reveal: bool,
    step: Option<Step>,
    /// A key changed the message, so the user is still here.
    by_key: bool,
    /// The model that the user chose here. Its agent may start a session to tell the efforts.
    picked: Option<String>,
}

impl Offer {
    fn option(&self, category: ConfigCategory) -> Option<&ConfigOption> {
        let mut options = self.options.iter();
        options.find(|option| option.category == category)
    }
}

/// How a choice stands in a message. The ID replaces a name that another choice has too, and one
/// that would end the brackets.
fn written<'a>(choice: &'a ConfigChoice, all: &[ConfigChoice]) -> &'a str {
    let same = |other: &&ConfigChoice| other.name.eq_ignore_ascii_case(&choice.name);
    let one = all.iter().filter(same).count() == 1;
    if one && !choice.name.is_empty() && !choice.name.contains(['(', ')', ',']) {
        &choice.name
    } else {
        &choice.value
    }
}

/// The choice that a message means.
fn meant<'a>(said: &str, all: &'a [ConfigChoice]) -> Option<&'a ConfigChoice> {
    let by = |name: fn(&ConfigChoice) -> &str| {
        let mut all = all.iter();
        all.find(|choice| name(choice).eq_ignore_ascii_case(said))
    };
    by(|choice| &choice.value).or_else(|| by(|choice| &choice.name))
}

/// Two to six models, so that the panel leaves the header of the conversation free. The rest of the
/// panel is 194 high, and the field to search in 44.
fn room_for_models(ui: &Ui<'_>, input: &Response, searchable: bool) -> f32 {
    let (message, window) = (input.rect(), ui.window_size().1);
    let above = message.y - 70.;
    let below = window - message.y - message.h - 16.;
    let rest = if searchable { 194. + 44. } else { 194. };
    (above.max(below) - rest).clamp(88., 264.)
}

impl Panel {
    /// The message has another call at the caret, or the `same` one with something else behind it.
    pub(super) fn turn(&mut self, call: Option<&Call>, same: bool) {
        let by_key = std::mem::take(&mut self.by_key) && same;
        if !same {
            self.search.clear();
            (self.open, self.field, self.step, self.picked) = (false, None, None, None);
            // What an agent said a while ago can have changed.
            let fresh =
                |offer: &Offer| offer.pending || offer.asked.elapsed() < Duration::from_secs(60);
            self.offers.retain(fresh);
        }
        self.entered = by_key || call.is_some_and(|call| call.typing.is_some());
        (self.place, self.reveal) = (true, true);
    }

    fn offer(&self, agent: &str, model: Option<&str>) -> Option<&Offer> {
        let same = |offer: &&Offer| offer.agent == agent && offer.model.as_deref() == model;
        self.offers.iter().find(same)
    }

    /// Everything that the agent of a call offers as a model.
    fn all_models(&self, call: &Call) -> &[ConfigChoice] {
        let offer = self.offer(&call.agent, None);
        let option = offer.and_then(|offer| offer.option(ConfigCategory::Model));
        option.map_or(&[], |option| &option.choices)
    }

    /// The model that the message names, and otherwise the one that the agent would take.
    fn model_in_use(&self, call: &Call) -> Option<&ConfigChoice> {
        let offer = self.offer(&call.agent, None)?;
        let option = offer.option(ConfigCategory::Model)?;
        let said = call.model.as_ref().unwrap_or(&option.current_value);
        meant(said, &option.choices)
    }

    /// What the agent said about the model in use.
    fn about_model(&self, call: &Call) -> Option<&Offer> {
        let model = &self.model_in_use(call)?.value;
        let base = self.offer(&call.agent, None)?;
        if base.efforts_of.as_ref() == Some(model) {
            return Some(base);
        }
        self.offer(&call.agent, Some(model))
    }

    /// The efforts of the model in use. The current one is what the message says or begins to say,
    /// and otherwise what the agent would take.
    fn efforts(&self, call: &Call, query: &str) -> Option<ConfigOption> {
        let model = &self.model_in_use(call)?.value;
        let offer = self.about_model(call)?;
        let offered = offer.option(ConfigCategory::ThoughtLevel)?;
        if offer.efforts_of.as_ref() != Some(model) || offered.choices.is_empty() {
            return None;
        }
        let mut option = offered.clone();
        if call.typing == Some(Part::Effort) && !query.is_empty() {
            let typed = plain(query);
            let fits = |choice: &&ConfigChoice| {
                let names = [&choice.name, &choice.value];
                names.iter().any(|name| plain(name).starts_with(&typed))
            };
            let value = option.choices.iter().find(fits);
            option.current_value = value.map(|c| c.value.clone()).unwrap_or_default();
        } else if let Some(said) = &call.effort {
            let value = meant(said, &option.choices);
            option.current_value = value.map(|c| c.value.clone()).unwrap_or_default();
        }
        Some(option)
    }

    fn filter(&mut self, call: &Call, query: &str) {
        let typed = plain(match call.typing {
            Some(Part::Model) => query,
            _ => &self.search,
        });
        let fits = |choice: &&ConfigChoice| {
            let about = [&choice.description, &choice.group].into_iter().flatten();
            let mut names = [&choice.name, &choice.value].into_iter().chain(about);
            typed.is_empty() || names.any(|name| plain(name).contains(&typed))
        };
        let models = self.all_models(call).iter().filter(fits).cloned().collect();
        self.models = models;
        if (self.place || !self.entered) && !self.models.is_empty() {
            let used = self.model_in_use(call).filter(|_| typed.is_empty());
            let at = used.and_then(|used| self.models.iter().position(|m| m.value == used.value));
            (self.row, self.place) = (at.unwrap_or_default(), false);
        }
        self.row = self.row.min(self.models.len().saturating_sub(1));
    }

    /// How far the models and the efforts of the one in use are known.
    fn known(&self, call: &Call) -> (Known, Known) {
        let known = |offer: Option<&Offer>, category| match offer {
            Some(offer) if offer.pending => Known::Loading,
            Some(offer) if offer.needs_session && offer.option(category).is_none() => Known::Waits,
            _ => Known::All,
        };
        let models = known(self.offer(&call.agent, None), ConfigCategory::Model);
        let efforts = known(self.about_model(call), ConfigCategory::ThoughtLevel);
        (models, efforts)
    }

    fn error(&self, call: &Call) -> &str {
        let base = self.offer(&call.agent, None);
        let offers = [base, self.about_model(call)].into_iter().flatten();
        let mut errors = offers.map(|offer| offer.error.as_str());
        errors.find(|error| !error.is_empty()).unwrap_or_default()
    }

    /// Takes the keys that are for the panel. Returns whether they close it.
    pub(super) fn keys(&mut self, ui: &mut Ui<'_>, call: &Call, in_message: bool) -> bool {
        let field = self.field.as_ref();
        let searching = field.is_some_and(|field| ui.is_focused(field));
        if !self.open || !(in_message || searching) {
            return false;
        }
        if ui.take_key(Key::Escape) {
            if searching {
                self.search.clear();
                (self.step, self.entered) = (Some(Step::Leave), false);
            }
            return !searching;
        }
        self.entered |= searching;
        // With a modifier the keys keep their meaning in the message.
        if ui.input().command || ui.input().shift {
            return false;
        }
        if !self.entered {
            if !self.models.is_empty() && (ui.take_key(Key::Down) || ui.take_key(Key::Tab)) {
                (self.entered, self.reveal) = (true, true);
            }
            return false;
        }
        for (key, next) in [(Key::Up, false), (Key::Down, true)] {
            if !ui.take_key(key) {
                continue;
            }
            if call.typing == Some(Part::Effort) {
                self.step = Some(Step::Effort { next });
                continue;
            }
            self.row = if next {
                (self.row + 1).min(self.models.len().saturating_sub(1))
            } else {
                self.row.saturating_sub(1)
            };
            self.reveal = true;
        }
        if !searching && call.typing.is_none() {
            for (key, next) in [(Key::Left, false), (Key::Right, true)] {
                if ui.take_key(key) {
                    self.step = Some(Step::Effort { next });
                }
            }
        }
        if ui.take_key(Key::Enter) || ui.take_key(Key::Tab) {
            self.step = Some(Step::Accept);
        }
        false
    }

    /// What a key does with the model and the efforts that the panel shows.
    fn take(&self, step: Step, call: &Call, efforts: Option<&ConfigOption>) -> Option<CallAction> {
        let used = self.model_in_use(call).map(|model| &model.value);
        let here = self.models.get(self.row).map(|model| &model.value);
        let effort = |value: &str| (!value.is_empty()).then(|| CallAction::Effort(value.into()));
        match step {
            Step::Leave => None,
            Step::Accept if call.typing == Some(Part::Effort) => effort(&efforts?.current_value),
            Step::Accept if call.typing.is_none() && call.model.is_some() && here == used => {
                Some(CallAction::Close)
            }
            Step::Effort { next } if call.typing.is_some() || here == used => {
                let all = &efforts?.choices;
                let current = &efforts?.current_value;
                let at = all.iter().position(|choice| choice.value == *current);
                let to = match at {
                    None => 0,
                    Some(at) if next => (at + 1).min(all.len() - 1),
                    Some(at) => at.saturating_sub(1),
                };
                (at != Some(to)).then(|| CallAction::Effort(all[to].value.clone()))
            }
            // A step to the efforts of another model chooses that one first.
            Step::Accept | Step::Effort { .. } => Some(CallAction::Model(here?.clone())),
        }
    }

    /// The call with this model, and with this effort of it.
    fn text(&self, call: &Call, model: &str, effort: Option<(&str, &ConfigOption)>) -> String {
        let named = |value: &str, all: &[ConfigChoice]| {
            let choice = all.iter().find(|choice| choice.value == value);
            choice
                .map_or(value, |choice| written(choice, all))
                .to_owned()
        };
        let mut text = ["@", &call.name, " (", &named(model, self.all_models(call))].concat();
        if let Some((effort, option)) = effort {
            text.push_str(", ");
            text.push_str(&capitalized(&named(effort, &option.choices)));
        }
        text.push_str(") ");
        text
    }
}

impl Conversation {
    /// Shows the panel behind the name of an agent, and does what the user asks for there.
    pub(super) fn call_ui(
        &mut self,
        ui: &mut Ui<'_>,
        state: &mut State,
        owner: &Owner,
        trigger: Trigger,
        input: &Response,
    ) {
        let step = state.panel.step.take();
        let was_open = std::mem::take(&mut state.panel.open);
        let Some(call) = trigger.call.as_ref() else {
            return;
        };
        if state.calls != Calls::Allowed {
            return;
        }
        self.fetch_offers(state, owner, call);
        let left = matches!(step, Some(Step::Leave));
        state.panel.place |= left;
        if std::mem::take(&mut state.dirty) || left {
            state.panel.filter(call, &trigger.query);
        }
        let (models_known, efforts_known) = state.panel.known(call);
        let error = state.panel.error(call).to_owned();
        let count = state.panel.all_models(call).len();
        if count == 0 && models_known == Known::All && error.is_empty() {
            return;
        }
        let used = state.panel.model_in_use(call);
        let used = used.map(|model| model.value.clone());
        let efforts = state.panel.efforts(call, &trigger.query);
        if state.panel.picked.is_some()
            && call.model.is_some()
            && !state.panel.entered
            && efforts_known == Known::All
            && efforts.is_none()
            && error.is_empty()
        {
            state.dismissed = Some(trigger);
            ui.focus(input);
            return;
        }
        let base = state.panel.offer(&call.agent, None);
        let meters = base.is_some_and(|offer| offer.meters);
        let mut agents = self.product.agents.iter();
        let account = agents.find(|agent| agent.id == call.agent);
        let account = account.and_then(|agent| agent.auth.account.as_deref());
        let width = popup::width(ui, input);
        let height = room_for_models(ui, input, count > FEW_MODELS);

        let Panel {
            models,
            search,
            row,
            entered,
            reveal,
            ..
        } = &mut state.panel;
        let panel = CallPanel {
            agent: &call.agent,
            name: &call.name,
            account,
            width,
            height,
            count,
            searchable: count > FEW_MODELS,
            meters,
            models,
            chosen: used.as_deref(),
            row: entered.then_some(*row),
            reveal: (std::mem::take(reveal) && !models.is_empty()).then_some(*row),
            efforts: efforts.as_ref(),
            models_known,
            efforts_known,
            error: &error,
        };
        let before = search.clone();
        let mut shown = (None, None);
        // The corners are as round as those of the menu that switches the model.
        let inner = ui.theme();
        let mut outer = inner;
        outer.radius = 10.;
        let open = ui.with_theme(outer, |ui| {
            popup::popup(ui, input, width, &call.name, |ui| {
                ui.with_theme(inner, |ui| shown = panel.show(ui, search));
            })
        });
        let (pointed, field) = shown;
        if *search != before {
            (state.panel.place, state.panel.reveal, state.dirty) = (true, true, true);
        }
        let searching = field.as_ref().is_some_and(|field| ui.is_focused(field));
        (state.panel.open, state.panel.field) = (open, field);
        if !open {
            state.dismissed = Some(trigger);
            return;
        }
        let by_key = pointed.is_none();
        let asked = |step| state.panel.take(step, call, efforts.as_ref());
        let action = pointed.or_else(|| step.and_then(asked));
        // The panel is a part of the message. A click in it leaves the keys where they were.
        let clicked = was_open && ui.input().released && !searching;
        if action.is_some() || clicked || left {
            ui.focus(input);
        }
        let confirm = matches!(action, Some(CallAction::Effort(_)))
            && !matches!(step, Some(Step::Effort { .. }));
        let text = match action {
            None => return,
            Some(CallAction::Back) => "@".to_owned(),
            Some(CallAction::Close) => {
                state.dismissed = Some(trigger);
                return;
            }
            Some(CallAction::Load) => {
                let model = match state.panel.offer(&call.agent, None) {
                    Some(base) if base.option(ConfigCategory::Model).is_some() => used,
                    _ => None,
                };
                self.ask_offer(state, owner, &call.agent, model, true);
                return;
            }
            Some(CallAction::Model(model)) => {
                if call.model.is_some() && used.as_ref() == Some(&model) && call.typing.is_none() {
                    state.dismissed = Some(trigger);
                    return;
                }
                let text = state.panel.text(call, &model, None);
                state.panel.search.clear();
                state.panel.picked = Some(model);
                state.dirty = true;
                text
            }
            Some(CallAction::Effort(effort)) => {
                let (Some(model), Some(option)) = (used, &efforts) else {
                    return;
                };
                state.panel.text(call, &model, Some((&effort, option)))
            }
        };
        state.panel.by_key = by_key;
        if confirm {
            // replace_text rebuilds the input with a new trigger in the same frame.
            let name = (call.agent.as_str(), call.name.as_str());
            state.dismissed =
                agents::call(&text, text.len(), std::iter::once(name)).map(|mut next| {
                    next.start += trigger.start;
                    next.end += trigger.start;
                    next
                });
        }
        ui.replace_text(input, trigger.start..trigger.end, &text);
        self.mark_draft(&owner.thread);
    }

    /// Asks the agent of a call what it offers, as far as that is not known.
    fn fetch_offers(&mut self, state: &mut State, owner: &Owner, call: &Call) {
        let Some(base) = state.panel.offer(&call.agent, None) else {
            return self.ask_offer(state, owner, &call.agent, None, false);
        };
        let Some(model) = state.panel.model_in_use(call) else {
            return;
        };
        let model = model.value.clone();
        if base.pending || base.efforts_of.as_ref() == Some(&model) {
            return;
        }
        match state.panel.offer(&call.agent, Some(&model)) {
            None => self.ask_offer(state, owner, &call.agent, Some(model), false),
            // As in the menu that switches the model, the agent may start for what the user chose.
            Some(offer)
                if offer.needs_session
                    && !offer.pending
                    && !offer.prepared
                    && state.panel.picked.as_ref() == Some(&model) =>
            {
                self.ask_offer(state, owner, &call.agent, Some(model), true);
            }
            Some(_) => {}
        }
    }

    fn ask_offer(
        &mut self,
        state: &mut State,
        owner: &Owner,
        agent: &str,
        model: Option<String>,
        prepare: bool,
    ) {
        let mut params = json!({"agentId":agent,"cwd":owner.cwd});
        if prepare {
            params["prepare"] = json!(true);
        }
        let base = state.panel.offer(agent, None);
        if let Some(value) = &model
            && let Some(option) = base.and_then(|base| base.option(ConfigCategory::Model))
        {
            params["selected"] = json!({(option.id.clone()): value});
        }
        let offers = &mut state.panel.offers;
        offers.retain(|offer| !(offer.agent == agent && offer.model == model));
        offers.push(Offer {
            agent: agent.to_owned(),
            model: model.clone(),
            options: Vec::new(),
            efforts_of: None,
            meters: false,
            needs_session: false,
            prepared: prepare,
            pending: true,
            error: String::new(),
            asked: Instant::now(),
        });
        let request = SuggestionsRequest::Offer {
            epoch: state.epoch,
            agent: agent.to_owned(),
            model,
        };
        self.rpc("agents.options", params, Pending::Suggestions(request));
    }

    pub(crate) fn offer_reply(
        &mut self,
        epoch: u64,
        agent: &str,
        model: Option<&str>,
        result: Result<Value, String>,
    ) {
        if self.product.completions.epoch != epoch {
            return;
        }
        let read = |value| {
            let read = serde_json::from_value::<AgentOptionsResult>(value);
            read.map_err(|error| error.to_string())
        };
        let result = result.and_then(read).map(|mut result| {
            let options = &mut result.options;
            let current = options.iter().find(|o| o.category == ConfigCategory::Model);
            let current = current.map(|option| option.current_value.clone());
            for (id, value) in self.usual(agent, model, options) {
                let option = options.iter_mut().find(|option| option.id == id);
                if let Some(option) = option {
                    option.current_value = value;
                }
            }
            (result, current)
        });
        let state = &mut self.product.completions;
        let same = |offer: &&mut Offer| offer.agent == agent && offer.model.as_deref() == model;
        let Some(offer) = state.panel.offers.iter_mut().find(same) else {
            return;
        };
        offer.pending = false;
        match result {
            Ok((result, current)) => {
                offer.options = result.options;
                // A model-specific reply repeats the whole catalogue. Only its efforts are used.
                offer.options.retain(|option| {
                    option.category == ConfigCategory::ThoughtLevel
                        || model.is_none() && option.category == ConfigCategory::Model
                });
                for option in &mut offer.options {
                    option.choices.retain(|choice| !choice.value.is_empty());
                }
                let models = offer.option(ConfigCategory::Model);
                offer.meters = models.is_some_and(|option| rated(&option.choices));
                (offer.efforts_of, offer.needs_session) = (current, result.needs_session);
            }
            Err(error) => offer.error = error,
        }
        state.dirty = true;
    }

    /// What an agent takes when a task names nothing, by the ID of the option.
    fn usual(
        &self,
        agent: &str,
        model: Option<&str>,
        options: &[ConfigOption],
    ) -> Vec<(String, String)> {
        let owner = self.completion_owner();
        let own = &self.product.options;
        // Codex gives another session of its own kind what this conversation runs on.
        if owner.agent == agent && harness_of(agent) == "codex" && !own.is_empty() {
            let offered = |option: &&ConfigOption| {
                let same = options.iter().find(|other| other.id == option.id);
                let mut choices = same.iter().flat_map(|same| &same.choices);
                choices.any(|choice| choice.value == option.current_value)
            };
            let values = own.iter().filter(offered);
            let values = values.map(|option| (option.id.clone(), option.current_value.clone()));
            return values.collect();
        }
        let (prefs, cwd) = (&self.product.prefs, &owner.cwd);
        let saved = crate::options::saved_for_model(prefs, agent, cwd, options, model);
        saved.into_iter().collect()
    }
}

#[test]
fn pending_model_offer_survives_expiry_and_keeps_only_its_efforts() {
    let mut app = Conversation::default();
    let owner = app.completion_owner();
    let mut state = State::default();
    app.ask_offer(&mut state, &owner, "codex", Some("m".into()), false);
    state.panel.offers[0].asked -= Duration::from_secs(61);
    state.panel.turn(None, false);
    app.product.completions = state;
    let reply = json!({"commands":[],"options":[
        {"id":"model","name":"Model","category":"model","currentValue":"m",
         "choices":[{"value":"m","name":"Model"}]},
        {"id":"effort","name":"Effort","category":"thought_level","currentValue":"high",
         "choices":[{"value":"high","name":"High"}]}
    ]});
    app.receive_reply(app.product.next, reply);
    let panel = &app.product.completions.panel;
    let offer = panel.offer("codex", Some("m")).unwrap();
    assert_eq!(offer.efforts_of.as_deref(), Some("m"));
    assert!(offer.option(ConfigCategory::Model).is_none());
    assert!(offer.option(ConfigCategory::ThoughtLevel).is_some());
}
