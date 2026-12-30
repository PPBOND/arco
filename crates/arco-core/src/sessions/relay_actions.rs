use super::{ItemKind, Result, Thread, bad_request};
use arco_proto::rpc::{RelayActions, RelayInterruptParams, RelayPendingAction};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Guards {
    incarnation: Option<String>,
    pub(super) turn: Option<String>,
    pub(super) computer: Option<crate::computer::Connection>,
    actions: HashMap<String, Action>,
}
struct Action {
    id: String,
    uncertain: bool,
}
impl Guards {
    pub(super) fn check_turn(&self, params: &RelayInterruptParams) -> Result<()> {
        if self.incarnation.as_ref() != Some(&params.incarnation)
            || self.turn.as_ref() != Some(&params.turn_id)
        {
            return Err(bad_request("Stale turn"));
        }
        Ok(())
    }
    pub(super) fn incarnation(&self) -> Option<String> {
        self.incarnation.clone()
    }
    /// A child is answered in the session of its parent.
    pub(super) fn follow(&mut self, incarnation: Option<String>) {
        self.incarnation = incarnation;
        self.actions.clear();
    }
    pub(super) fn attach(&mut self, running: bool) {
        self.incarnation = crate::home::secret(16).ok();
        self.actions.clear();
        self.end();
        if running {
            self.start();
        }
    }
    pub(super) fn end(&mut self) {
        self.turn = None;
        self.computer = None;
    }
    pub(super) fn start(&mut self) {
        self.computer = None;
        self.turn = crate::home::secret(16).ok();
    }
    pub(super) fn request(&mut self, id: &str) {
        self.actions.remove(id);
        if let Ok(action) = crate::home::secret(16) {
            self.actions.insert(
                id.to_owned(),
                Action {
                    id: action,
                    uncertain: false,
                },
            );
        }
    }
    pub(super) fn resolve(&mut self, id: &str) {
        self.actions.remove(id);
    }
    pub(super) fn matches(&self, id: &str, action: &str) -> bool {
        self.actions.get(id).is_some_and(|a| a.id == action)
    }
    pub(super) fn uncertain(&self, id: &str) -> bool {
        self.actions.get(id).is_some_and(|a| a.uncertain)
    }
    pub(super) fn mark_uncertain(&mut self, id: &str) {
        if let Some(action) = self.actions.get_mut(id) {
            action.uncertain = true;
        }
    }
    pub(super) fn retryable(&mut self, id: &str) {
        if let Some(action) = self.actions.get_mut(id) {
            action.uncertain = false;
        }
    }
    pub(super) fn reject_invalid(&mut self, id: &str, action: &str) {
        if let Some(entry) = self.actions.get_mut(id).filter(|e| e.id == action) {
            entry.uncertain = false;
        }
    }
    pub(super) fn claim(&mut self, incarnation: &str, id: &str, action: &str) -> Result<()> {
        if self.incarnation.as_deref() != Some(incarnation) {
            return Err(bad_request("Session replaced"));
        }
        let a = self
            .actions
            .get_mut(id)
            .filter(|a| a.id == action && !a.uncertain)
            .ok_or_else(|| bad_request("Stale or uncertain approval"))?;
        // Until a definitive resolution arrives, do not resend a possibly applied answer.
        a.uncertain = true;
        Ok(())
    }
}
impl Thread {
    pub(crate) fn relay_actions(&self) -> Result<RelayActions> {
        let led = self.native_child_turn();
        let state = self.state.lock().unwrap();
        let mut pending = Vec::new();
        if state.pending.len() > 128 {
            return Err(bad_request("Too many pending approvals. Review locally"));
        }
        for (id, index) in &state.pending {
            let Some(action) = state.relay.actions.get(id) else {
                continue;
            };
            let ItemKind::Request(request) = &state.items[*index].kind else {
                continue;
            };
            if request.request_id != *id || request.resolution.is_some() {
                continue;
            }
            pending.push((
                *index,
                RelayPendingAction {
                    request_id: id.clone(),
                    action_id: action.id.clone(),
                    request: request.clone(),
                    uncertain: action.uncertain,
                },
            ));
        }
        pending.sort_by_key(|(i, _)| *i);
        let (incarnation, turn_id) = led.unwrap_or_else(|| {
            let turn = state.active().then(|| state.relay.turn.clone());
            (state.relay.incarnation.clone(), turn.flatten())
        });
        Ok(RelayActions {
            incarnation,
            turn_id,
            pending_actions: pending.into_iter().map(|(_, a)| a).collect(),
        })
    }
}

#[test]
fn validation_retry_does_not_unlock_a_replaced_approval() {
    let mut guards = Guards::default();
    guards.attach(true);
    guards.request("req");
    let incarnation = guards.incarnation.clone().unwrap();
    let action = guards.actions["req"].id.clone();
    guards.claim(&incarnation, "req", &action).unwrap();
    assert!(guards.claim(&incarnation, "req", &action).is_err());
    guards.reject_invalid("req", &action);
    guards.claim(&incarnation, "req", &action).unwrap();
    guards.request("req");
    let next = guards.actions["req"].id.clone();
    guards.claim(&incarnation, "req", &next).unwrap();
    guards.reject_invalid("req", &action);
    assert!(guards.claim(&incarnation, "req", &next).is_err());
}
