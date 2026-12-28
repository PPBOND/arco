use super::{Call, DISCONNECTED, LOAD_FAILED, Problem, REJECTED, Shared, TIMED_OUT, page_url};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::sync::atomic::Ordering;
use tokio::{
    net::TcpStream,
    sync::mpsc,
    time::{Duration, Instant, timeout, timeout_at},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub(super) type Socket = WebSocketStream<TcpStream>;

pub(super) fn allowed(method: &str, params: &Value) -> bool {
    let Some(fields) = params.as_object() else {
        return false;
    };
    let only = |keys: &[&str]| {
        fields.len() <= keys.len() && fields.keys().all(|k| keys.contains(&k.as_str()))
    };
    match method {
        "Runtime.evaluate" => {
            only(&[
                "expression",
                "awaitPromise",
                "returnByValue",
                "timeout",
                "silent",
            ]) && params["expression"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 128 * 1024)
                && params["returnByValue"] == true
                && params.get("awaitPromise").is_none_or(Value::is_boolean)
                && params.get("silent").is_none_or(|v| v == true)
                && params
                    .get("timeout")
                    .is_none_or(|v| matches!(v.as_u64(), Some(1..=8000)))
        }
        "Emulation.setDeviceMetricsOverride" => {
            only(&[
                "width",
                "height",
                "deviceScaleFactor",
                "mobile",
                "screenWidth",
                "screenHeight",
            ]) && params["mobile"].is_boolean()
                && params["deviceScaleFactor"]
                    .as_f64()
                    .is_some_and(|v| (0.0..=4.0).contains(&v))
                && ["width", "height", "screenWidth", "screenHeight"]
                    .iter()
                    .all(|key| match fields.get(*key) {
                        Some(n) => matches!(n.as_u64(), Some(1..=8192)),
                        None => key.starts_with("screen"),
                    })
        }
        "Network.enable" | "Network.disable" | "Emulation.clearDeviceMetricsOverride" => {
            fields.is_empty()
        }
        "Emulation.setTouchEmulationEnabled" => {
            only(&["enabled", "maxTouchPoints"])
                && params["enabled"].is_boolean()
                && params
                    .get("maxTouchPoints")
                    .is_none_or(|n| matches!(n.as_u64(), Some(1..=16)))
        }
        _ => false,
    }
}

// Only lifecycle notifications leave this isolated world. The page gets no binding.
const WORLD: &str = "ArcoVisibility";
const BINDING: &str = "arcoVisibility";
const VISIBILITY: &str = r#"if (window === top) {
  const report = () => arcoVisibility(document.visibilityState);
  document.addEventListener("visibilitychange", report);
  report();
}"#;

#[derive(Default)]
struct Document {
    frame: String,
    url: Option<String>,
    context: Option<String>,
    visibility_context: Option<u64>,
    visible: bool,
    loaded: bool,
    published: bool,
}

impl Document {
    fn revoke(&mut self, state: &Shared) {
        self.published = false;
        state.revoke(None);
    }

    fn navigate(&mut self, state: &Shared, url: &str) {
        self.published = false;
        let location = page_url(url);
        let error = location.as_ref().err().copied();
        self.url = location.ok();
        state.revoke(error);
    }

    fn event(&mut self, state: &Shared, method: &str, params: &Value) -> Result<(), Problem> {
        let main =
            !self.frame.is_empty() && params["frameId"].as_str() == Some(self.frame.as_str());
        match method {
            "Page.frameStartedNavigating" | "Page.frameStartedLoading" if main => {
                self.loaded = false;
                self.revoke(state);
            }
            "Page.frameNavigated" if params["frame"].get("parentId").is_none() => {
                let frame = &params["frame"];
                *self = Self::default();
                if frame["unreachableUrl"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                {
                    // Ignore the error document, including its same-document events.
                    state.revoke(Some(LOAD_FAILED));
                    return Ok(());
                }
                self.frame = field(frame, "id")?;
                let mut url = field(frame, "url")?;
                if let Some(fragment) = frame["urlFragment"].as_str() {
                    url.push_str(fragment);
                }
                if url == "about:blank" {
                    state.revoke(None);
                } else {
                    self.navigate(state, &url);
                }
            }
            "Page.navigatedWithinDocument" if main => {
                self.navigate(state, params["url"].as_str().unwrap_or_default());
                self.loaded = true;
            }
            "Runtime.executionContextsCleared" if !self.frame.is_empty() => {
                self.revoke(state);
                self.context = None;
                self.visibility_context = None;
                self.visible = false;
            }
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                let aux = &context["auxData"];
                if aux["frameId"] != self.frame {
                    return Ok(());
                }
                if aux["isDefault"] == true {
                    if self.context.is_some() {
                        self.revoke(state);
                    }
                    self.context = Some(field(context, "uniqueId")?);
                } else if context["name"] == WORLD {
                    self.visibility_context = context["id"].as_u64();
                }
            }
            "Runtime.executionContextDestroyed" => {
                if self
                    .context
                    .as_deref()
                    .is_some_and(|id| params["executionContextUniqueId"] == id)
                {
                    self.revoke(state);
                    self.context = None;
                } else if self
                    .visibility_context
                    .is_some_and(|id| params["executionContextId"] == id)
                {
                    self.revoke(state);
                    self.visibility_context = None;
                    self.visible = false;
                }
            }
            "Runtime.bindingCalled"
                if params["name"] == BINDING
                    && self
                        .visibility_context
                        .is_some_and(|id| params["executionContextId"] == id) =>
            {
                self.visible = params["payload"] == "visible";
                if !self.visible {
                    self.revoke(state);
                }
            }
            "Page.frameStoppedLoading" if main => self.loaded = true,
            "Page.domContentEventFired" => self.loaded = true,
            "Page.frameDetached" if main => return Err(DISCONNECTED),
            "Inspector.detached" | "Inspector.targetCrashed" => return Err(DISCONNECTED),
            _ => return Ok(()),
        }
        if !self.published
            && self.visible
            && self.loaded
            && self.context.is_some()
            && let Some(url) = &self.url
        {
            self.published = true;
            state.ready(url.clone());
        }
        Ok(())
    }
}

fn field(value: &Value, name: &str) -> Result<String, Problem> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(DISCONNECTED)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Command<'a> {
    id: u64,
    method: &'static str,
    params: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
}

// Keep high-volume notifications borrowed. Log parses only enabled summaries.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<'a> {
    id: Option<u64>,
    session_id: Option<&'a str>,
    method: Option<&'a str>,
    #[serde(borrow)]
    params: Option<&'a RawValue>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    #[serde(borrow)]
    error: Option<&'a RawValue>,
}

pub(super) struct Session<'a> {
    socket: Socket,
    state: &'a Shared,
    page: Document,
    session: Option<String>,
    network_owner: Option<u64>,
    id: u64,
}

impl<'a> Session<'a> {
    pub(super) async fn open(socket: Socket, state: &'a Shared) -> Result<Self, Problem> {
        let mut client = Self {
            socket,
            state,
            page: Document::default(),
            session: None,
            network_owner: None,
            id: 0,
        };
        // The job owns this temporary profile. Losing CDP must leave the window intact.
        let context = client
            .command(
                "Target.createBrowserContext",
                json!({"disposeOnDetach":false}),
            )
            .await?;
        let context = field(&context, "browserContextId")?;
        client
            .command(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny", "browserContextId":context}),
            )
            .await?;
        let target = client.command("Target.createTarget", json!({
            "browserContextId":context, "url":"about:blank", "newWindow":true, "background":false
        })).await?;
        let attached = client
            .command(
                "Target.attachToTarget",
                json!({"targetId":field(&target, "targetId")?, "flatten":true}),
            )
            .await?;
        client.session = Some(field(&attached, "sessionId")?);
        client.command("Page.enable", json!({})).await?;
        client.command("Runtime.enable", json!({})).await?;
        client
            .command(
                "Runtime.addBinding",
                json!({"name":BINDING, "executionContextName":WORLD}),
            )
            .await?;
        client
            .command(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source":VISIBILITY, "worldName":WORLD}),
            )
            .await?;
        Ok(client)
    }

    async fn receive(&mut self, waiting: bool) -> Result<Option<Value>, Problem> {
        let text = match self.socket.next().await {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => return Ok(None),
            _ => return Err(DISCONNECTED),
        };
        let event: Envelope<'_> = serde_json::from_str(&text).map_err(|_| DISCONNECTED)?;
        if event.method == Some("Target.detachedFromTarget") && event.session_id.is_none() {
            return Err(DISCONNECTED);
        }
        if event.session_id != self.session.as_deref() {
            return Ok(None);
        }
        if let Some(id) = event.id {
            // A revoked operation may finish after its cleanup command.
            if !waiting || id != self.id {
                return Ok(None);
            }
            if event.error.is_some() {
                return Err(REJECTED);
            }
            let result = event.result.ok_or(DISCONNECTED)?;
            return serde_json::from_str(result.get())
                .map(Some)
                .map_err(|_| DISCONNECTED);
        }
        let method = event.method.ok_or(DISCONNECTED)?;
        let raw = event.params.map_or("{}", RawValue::get);
        if method == "Runtime.consoleAPICalled"
            || (matches!(method, "Network.responseReceived" | "Network.loadingFailed")
                && self.network_owner == Some(self.state.ownership.load(Ordering::Acquire)))
        {
            self.state.diagnostics.lock().unwrap().observe(method, raw);
            return Ok(None);
        }
        if matches!(
            method,
            "Page.frameStartedNavigating"
                | "Page.frameStartedLoading"
                | "Page.frameNavigated"
                | "Page.navigatedWithinDocument"
                | "Page.frameDetached"
                | "Page.domContentEventFired"
                | "Page.frameStoppedLoading"
                | "Runtime.executionContextCreated"
                | "Runtime.executionContextDestroyed"
                | "Runtime.executionContextsCleared"
                | "Runtime.bindingCalled"
                | "Inspector.detached"
                | "Inspector.targetCrashed"
        ) {
            let params = serde_json::from_str(raw).map_err(|_| DISCONNECTED)?;
            self.page.event(self.state, method, &params)?;
        }
        Ok(None)
    }

    async fn command(&mut self, method: &'static str, params: Value) -> Result<Value, Problem> {
        self.id += 1;
        let packet = Command {
            id: self.id,
            method,
            params,
            session_id: self.session.as_deref(),
        };
        let text = serde_json::to_string(&packet).map_err(|_| REJECTED)?;
        self.socket
            .send(Message::Text(text.into()))
            .await
            .map_err(|_| DISCONNECTED)?;
        loop {
            if let Some(value) = self.receive(true).await? {
                return Ok(value);
            }
        }
    }

    pub(super) async fn serve(self, url: &str, deadline: Instant, queue: mpsc::Receiver<Call>) {
        let state = self.state;
        if let Err(problem) = self.control(url, deadline, queue).await {
            state.revoke(Some(problem));
            // CDP and the queue are gone. Only process exit or explicit close can end the job.
            std::future::pending::<()>().await;
        }
    }

    async fn control(
        mut self,
        url: &str,
        deadline: Instant,
        mut queue: mpsc::Receiver<Call>,
    ) -> Result<(), Problem> {
        let navigation = timeout_at(deadline, self.command("Page.navigate", json!({"url":url})))
            .await
            .map_err(|_| TIMED_OUT)??;
        if navigation["isDownload"] == true {
            return Err(LOAD_FAILED);
        }
        if navigation.get("errorText").is_some() {
            // Keep listening for a new document after a manual reload.
            self.page = Document::default();
            self.state.revoke(Some(LOAD_FAILED));
        }
        let mut overrides = Overrides::default();
        let state = self.state;
        loop {
            let mut call = tokio::select! {
                biased;
                _ = state.reset.notified() => {
                    overrides.clear(&mut self).await?;
                    continue;
                }
                event = self.receive(false) => { event?; continue; }
                request = queue.recv() => match request { Some(call) => call, None => return Ok(()) },
            };
            if !self.page.published || !call.current(state) {
                continue;
            }
            if call.deadline <= Instant::now() {
                if call.method == "Network.enable" {
                    state.diagnostics.lock().unwrap().clear_network();
                }
                call.complete(Err("Request expired before dispatch".into()));
                continue;
            }
            if call.method == "Network.enable" {
                call.params = crate::browser::cdp::monitor::network_params();
            } else if call.method == "Runtime.evaluate" {
                // A numeric executionContextId may be reused after a renderer swap.
                call.params["uniqueContextId"] =
                    json!(self.page.context.as_deref().ok_or(DISCONNECTED)?);
                if call.params.get("timeout").is_none() {
                    call.params["timeout"] = json!(8000);
                }
            }
            overrides.track(&call);
            let touch = call.params["enabled"] == true;
            let result = tokio::select! {
                biased;
                _ = state.reset.notified() => {
                    overrides.clear(&mut self).await?;
                    continue;
                }
                result = timeout_at(call.deadline, self.command(call.method, call.params.take())) => result.unwrap_or(Err(TIMED_OUT)),
            };
            if let Err(problem) = result
                && (problem != REJECTED || call.method == "Network.disable")
            {
                call.complete(Err(problem.1.into()));
                return Err(problem);
            }
            if !call.current(state) {
                continue;
            }
            match call.method {
                "Network.enable" if result.is_err() => {
                    state.diagnostics.lock().unwrap().clear_network();
                    overrides.network = false;
                }
                "Network.enable" => self.network_owner = Some(call.ownership),
                "Network.disable" => {
                    self.network_owner = None;
                    overrides.network = false;
                }
                "Emulation.clearDeviceMetricsOverride" if result.is_ok() => {
                    overrides.metrics = false
                }
                "Emulation.setTouchEmulationEnabled" if result.is_ok() => overrides.touch = touch,
                _ => (),
            }
            call.complete(result.map_err(|problem| problem.1.to_string()));
        }
    }
}

#[derive(Default)]
struct Overrides {
    network: bool,
    metrics: bool,
    touch: bool,
}

impl Overrides {
    fn track(&mut self, call: &Call) {
        match call.method {
            "Network.enable" => self.network = true,
            "Emulation.setDeviceMetricsOverride" => self.metrics = true,
            "Emulation.setTouchEmulationEnabled" => self.touch |= call.params["enabled"] == true,
            _ => (),
        }
    }

    async fn clear(&mut self, session: &mut Session<'_>) -> Result<(), Problem> {
        let reset = std::mem::take(self);
        timeout(Duration::from_secs(2), async {
            if reset.network {
                session.command("Network.disable", json!({})).await?;
            }
            if reset.metrics {
                session
                    .command("Emulation.clearDeviceMetricsOverride", json!({}))
                    .await?;
            }
            if reset.touch {
                session
                    .command(
                        "Emulation.setTouchEmulationEnabled",
                        json!({"enabled":false}),
                    )
                    .await?;
            }
            Ok(())
        })
        .await
        .map_err(|_| TIMED_OUT)?
    }
}

#[test]
fn external_page_revokes_on_hide_or_reload_but_not_subframe_navigation() {
    let state = Shared::new(cpui::Waker::new(|| {}));
    let mut page = Document::default();
    let url = "https://fixture.invalid/";
    for (method, params) in [
        (
            "Page.frameNavigated",
            json!({"frame":{"id":"root", "url":url}}),
        ),
        (
            "Runtime.executionContextCreated",
            json!({"context":{
                "uniqueId":"primary", "auxData":{"frameId":"root","isDefault":true}
            }}),
        ),
        (
            "Runtime.executionContextCreated",
            json!({"context":{
                "name":WORLD, "id":7, "auxData":{"frameId":"root","isDefault":false}
            }}),
        ),
        ("Page.domContentEventFired", json!({})),
    ] {
        page.event(&state, method, &params).unwrap();
    }
    assert!(!page.published);
    let visibility = |value: &str| json!({"name":BINDING,"executionContextId":7,"payload":value});
    page.event(&state, "Runtime.bindingCalled", &visibility("visible"))
        .unwrap();
    let generation = state.epoch.load(Ordering::Acquire);
    page.event(
        &state,
        "Page.frameStartedLoading",
        &json!({"frameId":"child"}),
    )
    .unwrap();
    assert_eq!(state.epoch.load(Ordering::Acquire), generation);
    assert_eq!(state.status.lock().unwrap().url.as_deref(), Some(url));
    page.event(&state, "Runtime.bindingCalled", &visibility("hidden"))
        .unwrap();
    assert!(state.status.lock().unwrap().url.is_none());
    assert!(state.epoch.load(Ordering::Acquire) > generation);
    page.event(&state, "Runtime.bindingCalled", &visibility("visible"))
        .unwrap();
    let generation = state.epoch.load(Ordering::Acquire);
    page.event(
        &state,
        "Page.frameStartedNavigating",
        &json!({"frameId":"root","url":url}),
    )
    .unwrap();
    assert!(state.epoch.load(Ordering::Acquire) > generation);
    assert!(state.status.lock().unwrap().url.is_none());
}

#[test]
fn external_failed_document_stays_unpairable_until_a_new_commit() {
    let state = Shared::new(cpui::Waker::new(|| {}));
    let url = "https://fixture.invalid/";
    let mut page = Document::default();
    state.ready(url.into());
    let failed = json!({"frame":{"id":"root","url":url,"unreachableUrl":url}});
    page.event(&state, "Page.frameNavigated", &failed).unwrap();
    assert_eq!(state.status.lock().unwrap().error, Some(LOAD_FAILED));
    let within = json!({"frameId":"root","url":url});
    for event in [
        "Runtime.executionContextsCleared",
        "Page.navigatedWithinDocument",
        "Page.frameStoppedLoading",
    ] {
        page.event(&state, event, &within).unwrap();
    }
    assert!(page.url.is_none() && state.status.lock().unwrap().url.is_none());
    assert_eq!(state.status.lock().unwrap().error, Some(LOAD_FAILED));
    let loaded = json!({"frame":{"id":"root","url":url}});
    page.event(&state, "Page.frameNavigated", &loaded).unwrap();
    assert_eq!(page.url.as_deref(), Some(url));
    assert!(!page.published);
}

#[cfg(test)]
pub(super) fn test_page(socket: Socket, state: &Shared) -> Session<'_> {
    Session {
        socket,
        state,
        page: Document {
            published: true,
            context: Some("fixture".into()),
            ..Document::default()
        },
        session: None,
        network_owner: None,
        id: 0,
    }
}
