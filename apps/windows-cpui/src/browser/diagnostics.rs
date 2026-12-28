//! External CDP events arrive on the browser worker. Never retain raw page data.
use super::{
    cdp::{Counter, Domain},
    external::External,
};
use serde_json::json;
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct Log {
    network: Option<Counter>,
    console: Option<Counter>,
}

impl Log {
    pub(super) fn clear(&mut self) {
        self.clear_network();
        self.console = None;
    }

    pub(super) fn clear_network(&mut self) {
        self.network = None;
    }

    pub(super) fn observe(&mut self, method: &str, raw: &str) {
        let counter = match method {
            "Runtime.consoleAPICalled" => &mut self.console,
            "Network.responseReceived" | "Network.loadingFailed" => &mut self.network,
            _ => return,
        };
        if let Some(counter) = counter {
            counter.observe_raw(method, raw);
        }
    }
}

impl External {
    pub(super) fn monitor(
        &self,
        domain: Domain,
        enabled: Option<bool>,
        reply: oneshot::Sender<String>,
    ) -> bool {
        let mut log = self.diagnostics().lock().unwrap();
        let slot = match domain {
            Domain::Network => &mut log.network,
            Domain::Console => &mut log.console,
        };
        let was_enabled = slot.is_some();
        let enable = enabled != Some(false);
        let body = if enable {
            slot.get_or_insert_with(Counter::default)
                .snapshot()
                .to_string()
        } else {
            *slot = None;
            r#"{"enabled":false}"#.to_owned()
        };
        drop(log);
        // The external worker already needs Runtime events to track its document.
        if was_enabled == enable || matches!(domain, Domain::Console) {
            let _ = reply.send(body);
            return true;
        }
        let method = if enable {
            "Network.enable"
        } else {
            "Network.disable"
        };
        let queued = self.call(method, json!({}), move |result| {
            let _ = reply.send(if result.is_ok() {
                body
            } else {
                r#"{"error":"Network monitoring unavailable"}"#.into()
            });
        });
        if !queued && enable {
            self.diagnostics().lock().unwrap().clear_network();
        }
        queued
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_diagnostics_keep_only_recent_metadata_until_takeover() {
        let mut log = Log::default();
        let event =
            r#"{"type":"Fetch","response":{"url":"https://fixture.invalid/path","status":403}}"#;
        log.observe("Network.responseReceived", event);
        assert!(log.network.is_none());
        log.network = Some(Counter::default());
        for _ in 0..40 {
            log.observe("Network.responseReceived", event);
        }
        let data = log.network.as_ref().unwrap().snapshot();
        assert_eq!(data["total"], 40);
        assert_eq!(data["recent"].as_array().unwrap().len(), 32);
        assert!(!data.to_string().contains("fixture"));
        log.clear();
        assert!(log.network.is_none() && log.console.is_none());
    }
}
