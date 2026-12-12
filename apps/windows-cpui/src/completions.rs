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
    path: Option<String>,
}
#[derive(Default)]
pub(crate) struct State {
    owner: Option<(u64, String, String, String, String)>,
    input: Option<Response>,
    targets_at: Option<Instant>,
    epoch: u64,
    request: u64,
    trigger: Option<Trigger>,
    dismissed: Option<Trigger>,
    choices: Vec<Choice>,
    active: usize,
    accept: bool,
    targets: Vec<arco_proto::MentionTarget>,
    targets_loaded: bool,
    targets_pending: bool,
    error: String,
    files: Vec<String>,
    file_due: Option<Instant>,
    files_pending: bool,
    dirty: bool,
    reveal: bool,
}
impl Conversation {
    fn completion_owner(&self) -> (u64, String, String, String, String) {
        let id = self
            .product
            .thread
            .as_ref()
            .map(|thread| thread.agent_id.as_str())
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
            self.product
                .thread
                .as_ref()
                .map(|t| t.agent_id.clone())
                .unwrap_or_else(|| self.product.agent.clone()),
            self.product
                .thread
                .as_ref()
                .and_then(|t| t.cwd.clone())
                .unwrap_or_else(|| self.product.cwd.clone()),
            version,
        )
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
            || state.choices.is_empty()
            || !ui.input().preedit.is_empty()
        {
            return;
        }
        if ui.take_key(Key::Escape) {
            state.dismissed = state.trigger.clone();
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
                .map(|_| Instant::now() + Duration::from_millis(80));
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
        let can_target = self
            .product
            .agents
            .iter()
            .any(|agent| agent.id == owner.2 && agent.capabilities.mention_targets)
            && !owner.3.is_empty()
            && !trigger.command;
        if can_target && !state.targets_loaded && !state.targets_pending {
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
        if state.dirty {
            state.choices.clear();
            if trigger.command {
                for command in &self.product.commands {
                    if command.name.to_lowercase().contains(&trigger.query) {
                        state.choices.push(Choice {
                            label: format!("/{}", command.name),
                            detail: command
                                .description
                                .clone()
                                .or_else(|| command.input_hint.clone())
                                .unwrap_or_default(),
                            insert: format!("/{} ", command.name),
                            path: None,
                        });
                    }
                }
                if self.builtin_side_question() && "btw".contains(&trigger.query) {
                    state.choices.push(Choice {
                        label: "/btw".into(),
                        detail: assets::t("side.command").into(),
                        insert: "/btw ".into(),
                        path: None,
                    });
                }
            } else {
                for target in &state.targets {
                    if target.name.to_lowercase().contains(&trigger.query) {
                        state.choices.push(Choice {
                            label: target.name.clone(),
                            detail: target.description.clone().unwrap_or_default(),
                            insert: format!("{} ", target.insert),
                            path: None,
                        });
                    }
                }
                for path in &state.files {
                    if matches(path, &trigger.query) {
                        state.choices.push(Choice {
                            label: path.rsplit(['/', '\\']).next().unwrap_or(path).into(),
                            detail: path.clone(),
                            insert: format!("@{path} "),
                            path: Some(path.clone()),
                        });
                    }
                }
            }
            state.active = state.active.min(state.choices.len().saturating_sub(1));
            state.dirty = false;
        }
        let mut picked = state.accept.then_some(state.active);
        state.accept = false;
        let mut open = true;
        let caret = ui
            .text_selection(input)
            .map(|selection| selection.caret_rect)
            .unwrap_or(input.rect());
        ui.global_key("composer-completion-popup", |ui| {
            ui.popover(input)
                .open(&mut open)
                .at(caret.x, caret.y + caret.h + 4.)
                .w(input.rect().w.clamp(120., 480.))
                .compact()
                .dialog(assets::t("composer.commands"))
                .children(|ui| {
                    ui.column().w_fill().p(4).gap(2).children(|ui| {
                        // Mentions and files load for `@` only; a slash lists commands at once.
                        let loading = !trigger.command
                            && (state.targets_pending
                                || state.files_pending
                                || state.file_due.is_some());
                        if loading {
                            ui.spinner().size(12);
                        }
                        if !trigger.command && !state.error.is_empty() {
                            ui.text(&state.error).text_sm().w_fill();
                            if ui.button(assets::t("common.retry")).small().clicked() {
                                state.targets_loaded = false;
                                state.error.clear();
                                if !trigger.command {
                                    state.file_due = Some(Instant::now());
                                }
                                ui.request_repaint_after(Duration::ZERO);
                            }
                        }
                        let list = ui
                            .list(state.choices.len())
                            .row_height(44)
                            .h((state.choices.len() as f32 * 44.).min(264.))
                            .show(|ui, i| {
                                let choice = &state.choices[i];
                                let response = ui.action_row(
                                    &choice.label,
                                    Some(i == state.active),
                                    |ui, response| {
                                        let background = if i == state.active || response.hovered()
                                        {
                                            ui.theme().accent
                                        } else {
                                            ui.theme().surface
                                        };
                                        ui.column()
                                            .w_fill()
                                            .h(44)
                                            .px(8)
                                            .gap(2)
                                            .bg(background)
                                            .children(|ui| {
                                                ui.text(&choice.label)
                                                    .text_sm()
                                                    .truncate()
                                                    .w_fill();
                                                ui.text(&choice.detail)
                                                    .text_size(11.)
                                                    .muted()
                                                    .truncate()
                                                    .w_fill();
                                            });
                                    },
                                );
                                ui.tooltip(&response, &choice.detail);
                                if response.clicked() {
                                    picked = Some(i);
                                }
                            });
                        if state.reveal {
                            ui.set_top_row(&list, state.active.saturating_sub(2), 0.);
                            state.reveal = false;
                        }
                        if state.choices.is_empty() && !loading {
                            ui.text(assets::t("find.noResults")).text_sm().muted();
                        }
                    });
                });
        });
        if !open {
            state.dismissed = Some(trigger.clone());
        }
        if let Some(choice) = picked.and_then(|i| state.choices.get(i)) {
            ui.replace_text(input, trigger.start..trigger.end, &choice.insert);
            ui.focus(input);
            if let Some(path) = &choice.path {
                self.product
                    .mentioned
                    .entry(self.selected.clone())
                    .or_default()
                    .insert(path.clone());
            }
            let thread = self.selected.clone();
            self.mark_draft(&thread);
            state.dismissed = Some(trigger);
            state.trigger = None;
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
