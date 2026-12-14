//! Reconcile a missing end notification without polling streaming turns or replaying input.
use super::{Live, State, status};
use arco_agent_api::Result;
use arco_proto::NoticeLevel;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const SILENCE: Duration = Duration::from_secs(90);
const RETRY: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Recovery {
    activity: Option<Instant>,
    last_probe: Option<Instant>,
    suspect: bool,
    checking: bool,
    warned: bool,
}

impl Recovery {
    pub(super) fn progress(&mut self, now: Instant) {
        self.activity = Some(now);
        self.suspect = false;
        self.warned = false;
    }

    pub(super) fn suspect(&mut self) {
        self.suspect = true;
    }

    pub(super) fn uncertain(&self) -> bool {
        self.suspect || self.warned
    }

    fn due(&self, now: Instant) -> bool {
        !self.checking
            && (self.suspect
                || self
                    .activity
                    .is_some_and(|t| now.saturating_duration_since(t) >= SILENCE))
            && self.last_probe.is_none_or(|t| {
                now.saturating_duration_since(t)
                    >= if self.warned {
                        RETRY
                    } else if self.suspect {
                        Duration::from_secs(5)
                    } else {
                        SILENCE
                    }
            })
    }
}

impl Live {
    pub(crate) fn check_silent_turn(self: &Arc<Self>) {
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        let now = Instant::now();
        let Some(active) = state.active.as_ref() else {
            return;
        };
        if state.closed
            || !state.recovery.due(now)
            || (!state.pending.is_empty() && !state.recovery.suspect)
        {
            return;
        }
        let id = active.clone();
        let activity = state.recovery.activity;
        state.recovery.checking = true;
        state.recovery.last_probe = Some(now);
        let live = Arc::clone(self);
        tokio::spawn(async move {
            let result = tokio::time::timeout(DEADLINE, live.inspect_turn(&id)).await;
            let mut state = live.state.lock().unwrap();
            state.recovery.checking = false;
            if state.closed
                || state.active.as_deref() != Some(&id)
                || state.recovery.activity != activity
            {
                return;
            }
            match result {
                Ok(Ok((turn, answer))) => live.reconcile_turn(&mut state, &turn, answer.as_ref()),
                _ if !state.recovery.warned => {
                    state.recovery.warned = true;
                    live.turn_notice(&mut state, Some(&id), NoticeLevel::Warning,
                        "Codex turn status is unconfirmed. Arco will check again without resending your message.");
                }
                _ => {}
            }
        });
    }

    async fn inspect_turn(&self, id: &str) -> Result<(Value, Option<Value>)> {
        let mut page = self
            .app
            .call(
                "thread/turns/list",
                json!({
                    "threadId": self.id, "itemsView":"notLoaded", "sortDirection":"desc", "limit":1
                }),
            )
            .await?;
        let turn = page
            .pointer_mut("/data/0")
            .map(Value::take)
            .ok_or_else(|| crate::unavailable("Codex has no current turn"))?;
        if turn["id"].as_str() != Some(id)
            || !matches!(
                turn["status"].as_str(),
                Some("inProgress" | "completed" | "failed" | "interrupted")
            )
        {
            return Err(crate::unavailable(
                "Unconfirmed Codex turn identity or status",
            ));
        }
        // Recover at most the final assistant item. A stalled item lookup must not
        // invalidate a terminal status already confirmed by the first response.
        let answer = if turn["status"] == "completed" {
            tokio::time::timeout(
                Duration::from_secs(3),
                self.app.call(
                    "thread/items/list",
                    json!({
                        "threadId": self.id,"turnId": id, "sortDirection":"desc", "limit":1
                    }),
                ),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|mut page| {
                let item = page.pointer_mut("/data/0/item")?.take();
                (item["type"] == "agentMessage" && item["id"].is_string()).then_some(item)
            })
        } else {
            None
        };
        Ok((turn, answer))
    }

    fn reconcile_turn(&self, state: &mut State, turn: &Value, answer: Option<&Value>) {
        let Some(id) = turn["id"].as_str() else {
            return;
        };
        if state.closed || state.active.as_deref() != Some(id) {
            return;
        }
        if turn["status"] == "inProgress" {
            state.recovery.progress(Instant::now());
            self.emit(arco_agent_api::SessionEvent::Status(status(
                state,
                &Value::Null,
            )));
            return;
        }
        if state.closed_turns.contains(id) {
            return;
        }
        if let Some(item) = answer {
            self.item_update(state, item, Some(id), false);
        }
        // A delayed check is not a valid timing endpoint.
        state.closed_turns.insert(id.into());
        state.output_timing = None;
        state.usage.output_speed = None;
        self.finish_turn(state, turn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_quiet_or_suspect_turns_are_checked_and_checks_are_bounded() {
        let now = Instant::now();
        let mut state = Recovery::default();
        state.progress(now);
        assert!(!state.due(now + SILENCE - Duration::from_millis(1)));
        assert!(state.due(now + SILENCE));
        state.progress(now + SILENCE);
        assert!(!state.due(now + SILENCE));
        state.suspect();
        assert!(state.due(now + SILENCE));
        state.checking = true;
        assert!(!state.due(now + SILENCE * 2));
        state.checking = false;
        state.last_probe = Some(now + SILENCE);
        state.warned = true;
        assert!(!state.due(now + SILENCE + Duration::from_secs(10)));
        assert!(state.due(now + SILENCE + RETRY));
    }
}
