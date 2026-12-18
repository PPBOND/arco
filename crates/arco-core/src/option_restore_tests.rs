use super::*;
use crate::{home::Home, registry::Registry};
use arco_agent_api::{Agent, AgentOptions, EventSink, SessionPage, WireLog, async_trait};
use std::path::PathBuf;

#[derive(Default)]
struct OptionSession {
    access: Vec<ConfigOption>,
    reject_plan_on_standard: bool,
    reset_approval_on_fast: bool,
    uncertain_delivery: bool,
    block_option_save: Option<PathBuf>,
    reject_model_restore: bool,
    hide_prior_options: bool,
    sent: Mutex<Option<Vec<Vec<ContentBlock>>>>,
    selected: Mutex<BTreeMap<String, String>>,
    calls: Mutex<Vec<(String, String)>>,
    sink: Mutex<Option<EventSink>>,
}

impl OptionSession {
    fn options(&self) -> Vec<ConfigOption> {
        let selected = self.selected.lock().unwrap();
        let model = selected
            .get("model")
            .map_or("standard-model", String::as_str);
        let tier = if model == "fast-model" {
            "ultrafast"
        } else {
            "priority"
        };
        [
            (
                "model",
                ConfigCategory::Model,
                model,
                vec!["standard-model", "fast-model"],
            ),
            (
                "serviceTier",
                ConfigCategory::Other,
                selected
                    .get("serviceTier")
                    .map_or("default", String::as_str),
                vec!["default", tier],
            ),
        ]
        .into_iter()
        .map(|(id, category, current, choices)| ConfigOption {
            id: id.into(),
            name: id.into(),
            description: None,
            category,
            current_value: current.into(),
            choices: choices
                .into_iter()
                .map(|value| ConfigChoice {
                    value: value.into(),
                    name: value.into(),
                    description: None,
                    group: None,
                    danger: false,
                })
                .collect(),
        })
        .chain(self.access.iter().cloned().map(|mut option| {
            if let Some(value) = selected.get(&option.id) {
                option.current_value.clone_from(value);
            }
            option
        }))
        .collect()
    }
}

#[async_trait]
impl Session for OptionSession {
    fn native_id(&self) -> &str {
        "thread"
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        if self.hide_prior_options && self.calls.lock().unwrap().is_empty() {
            None
        } else {
            Some(self.options())
        }
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        self.sent
            .lock()
            .unwrap()
            .as_mut()
            .expect("unexpected prompt")
            .push(content);
        if self.uncertain_delivery {
            return Err(AgentError::new(
                ErrorCode::DeliveryUnknown,
                "Fixture lost receipt",
            ));
        }
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        unreachable!()
    }
    async fn set_option(&self, id: &str, value: &str) -> Result<Vec<ConfigOption>> {
        assert!(
            self.options().iter().any(|option| option.id == id
                && option.choices.iter().any(|choice| choice.value == value)),
            "unsupported choice reached native session"
        );
        self.calls.lock().unwrap().push((id.into(), value.into()));
        if id == "model"
            && let Some(path) = &self.block_option_save
        {
            if value == "standard-model" {
                std::fs::rename(path, path.with_extension("before.json")).unwrap();
                std::fs::create_dir(path).unwrap();
            } else if self.reject_model_restore && path.is_dir() {
                return Err(AgentError::new(
                    ErrorCode::BadRequest,
                    "Fixture refused rollback",
                ));
            }
        }
        if self.reject_plan_on_standard
            && id == "mode"
            && value == "plan"
            && self
                .selected
                .lock()
                .unwrap()
                .get("model")
                .is_some_and(|v| v == "standard-model")
        {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "Fixture refused Plan",
            ));
        }
        if id == "model" && value == "standard-model" && !self.access.is_empty() {
            self.selected
                .lock()
                .unwrap()
                .insert("mode".into(), "default".into());
        }
        if self.reset_approval_on_fast && id == "model" && value == "fast-model" {
            self.selected
                .lock()
                .unwrap()
                .insert("approvalPolicy".into(), "on-request".into());
        }
        self.selected
            .lock()
            .unwrap()
            .insert(id.into(), value.into());
        Ok(self.options())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        unreachable!()
    }
    async fn detach(&self) {
        self.sink.lock().unwrap().take();
    }
    fn wire_log(&self) -> Arc<WireLog> {
        Arc::new(WireLog::default())
    }
}

struct OptionAgent(Arc<OptionSession>, &'static str);

#[async_trait]
impl Agent for OptionAgent {
    fn validate_takeover(&self, content: &[ContentBlock], _: &Path, _: bool) -> Result<()> {
        assert!(matches!(content, [ContentBlock::Text { .. }]));
        Ok(())
    }

    fn id(&self) -> &str {
        self.1
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id());
        info.installed = true;
        info.version = Some("current".into());
        info.auth.state = AuthState::Ok;
        info.capabilities.resume = true;
        info
    }
    async fn authenticate(&self, _: &str) -> Result<AuthenticateResult> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        unreachable!()
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript::default())
    }
    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        arco_agent_api::preparing_prompt();
        *self.0.selected.lock().unwrap() = req.options;
        arco_agent_api::verify_reviewed_access(self.0.as_ref())?;
        arco_agent_api::claim_prompt(self.0.as_ref())?;
        arco_agent_api::writing_prompt(None);
        self.0.send(req.content).await?;
        *self.0.sink.lock().unwrap() = Some(sink);
        Ok(self.0.clone())
    }
    async fn attach(
        &self,
        native_id: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        assert_eq!(native_id, "thread");
        sink.send(SessionEvent::Options(self.0.options())).unwrap();
        *self.0.sink.lock().unwrap() = Some(sink);
        Ok(self.0.clone())
    }
    async fn shutdown(&self) {
        self.0.detach().await;
    }
}

#[tokio::test]
async fn takeover_inherits_access_and_requires_fresh_consent_on_live_drift() {
    let option = |id: &str, current: &str, choices: &[&str]| -> ConfigOption {
        serde_json::from_value(serde_json::json!({
            "id":id, "name":id, "category":"mode", "currentValue":current,
            "choices":choices.iter().map(|v| serde_json::json!({"value":v,"name":v})).collect::<Vec<_>>()
        })).unwrap()
    };
    for drift in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let mut access = vec![
            option("mode", "default", &["default", "plan"]),
            option("permissions", ":read-only", &[":read-only", ":workspace"]),
            option("approvalPolicy", "on-request", &["on-request", "never"]),
        ];
        if drift {
            access.push(option("access", "restricted", &["restricted"]));
        }
        let session = Arc::new(OptionSession {
            access,
            sent: Mutex::new(Some(vec![])),
            ..Default::default()
        });
        let agent = Arc::new(OptionAgent(session.clone(), "codex"));
        let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
        let cwd = root.path().to_string_lossy().into_owned();
        let mut summary = new_summary("antigravity", "source", "Fixture".into(), Some(cwd.clone()));
        summary.live = true;
        let mut source = Timeline::new(summary);
        source.set_options(&[option("mode", "turbo", &["default", "turbo"])]);
        core.sessions.insert(Arc::new(Thread::new(&core, source)));
        core.agents(false).await;
        let mut options = session.options();
        options.retain(|o| o.id != "access");
        core.remember_initial_options(
            "codex",
            root.path(),
            AgentOptions {
                options,
                commands: vec![],
            },
        )
        .await
        .unwrap();
        let target = core
            .targets(&cwd)
            .into_iter()
            .find(|r| r.target.model == "standard-model")
            .unwrap()
            .target;
        let mut intent: arco_proto::conversation::Intent =
            serde_json::from_value(serde_json::json!({
                "threadId":"antigravity:source","target":target,"clientMessageId":"first",
                "content":[{"type":"text","text":"  Continue.  "}],"allowAccessChange":true
            }))
            .unwrap();
        let preview = core.preview(intent.clone()).await.unwrap();
        assert!(
            preview
                .access
                .contains(&"Target inherited · approvalPolicy=never (elevated)".into())
        );
        intent.approval = Some(preview.digest);
        if drift {
            let error = core.takeover(intent.clone()).await.unwrap_err();
            assert_eq!(error.message, arco_agent_api::TARGET_ACCESS_CHANGED);
            assert!(session.sent.lock().unwrap().as_ref().unwrap().is_empty());
            intent.client_message_id = "second".into();
            let old = intent.approval.take();
            let refreshed = core.preview(intent.clone()).await.unwrap();
            assert!(
                refreshed
                    .access
                    .contains(&"Target updated · access=restricted".into())
            );
            intent.approval = old;
            assert!(core.takeover(intent.clone()).await.is_err());
            intent.approval = Some(refreshed.digest);
        }
        core.takeover(intent.clone()).await.unwrap();
        core.takeover(intent.clone()).await.unwrap();
        assert_eq!(
            session.sent.lock().unwrap().as_ref().unwrap(),
            &[intent.content]
        );
        let applied = session.selected.lock().unwrap().clone();
        assert_eq!(applied["permissions"], ":workspace");
        assert_eq!(applied["approvalPolicy"], "never");
        session.detach().await;
    }
}

#[tokio::test]
async fn dormant_direct_send_uses_the_model_shown_after_detection() {
    exercise_dormant_send(None, None).await;
}

#[tokio::test]
async fn dormant_takeover_accepts_the_displayed_model_and_an_explicit_switch() {
    for model in ["fast-model", "standard-model"] {
        exercise_dormant_send(Some(model), None).await;
    }
}

#[tokio::test]
async fn rejected_model_switch_restores_original_model_and_permission() {
    exercise_dormant_send(Some("standard-model"), Some(SwitchFailure::Plan)).await;
}

#[tokio::test]
async fn model_switch_save_failure_restores_live_options_and_rejects_receipt() {
    for failure in [SwitchFailure::Save, SwitchFailure::Restore] {
        exercise_dormant_send(Some("standard-model"), Some(failure)).await;
    }
}

#[tokio::test]
async fn ordinary_model_save_failure_rolls_back_or_reports_live_state() {
    for failure in [SwitchFailure::MenuSave, SwitchFailure::MenuRestore] {
        exercise_dormant_send(Some("standard-model"), Some(failure)).await;
    }
}

#[tokio::test]
async fn dormant_model_menu_uses_the_attached_session_for_rollback() {
    for failure in [
        SwitchFailure::MenuDormantSave,
        SwitchFailure::MenuDormantUnreported,
    ] {
        exercise_dormant_send(Some("standard-model"), Some(failure)).await;
    }
}

#[tokio::test]
async fn dormant_takeover_restores_confirmed_mode_after_model_save_failure() {
    for failure in [
        SwitchFailure::TakeoverDormantSave,
        SwitchFailure::TakeoverDormantUnreported,
    ] {
        exercise_dormant_send(Some("standard-model"), Some(failure)).await;
    }
}

#[tokio::test]
async fn rejected_switch_keeps_original_approval_on_reattach() {
    for approval in [Some("on-request"), None] {
        exercise_saved_approval(approval, false).await;
    }
}

#[tokio::test]
async fn uncertain_switch_keeps_applied_model_and_approval() {
    exercise_saved_approval(Some("on-request"), true).await;
}

async fn exercise_saved_approval(approval: Option<&str>, uncertain_delivery: bool) {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let session = Arc::new(OptionSession {
        reject_plan_on_standard: !uncertain_delivery,
        reset_approval_on_fast: true,
        uncertain_delivery,
        access: serde_json::from_value(serde_json::json!([
            {"id":"mode","name":"Mode","category":"mode","currentValue":"default","choices":[
                {"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]},
            {"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"on-request","choices":[
                {"value":"on-request","name":"On request"},{"value":"never","name":"Never"}]}
        ])).unwrap(),
        sent: Mutex::new(Some(vec![])),
        ..Default::default()
    });
    let agent = Arc::new(OptionAgent(session.clone(), "option-fixture"));
    let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
    let cwd = root.path().to_string_lossy().into_owned();
    let summary = new_summary(
        "option-fixture",
        "thread",
        "Fixture".into(),
        Some(cwd.clone()),
    );
    let id = summary.id.clone();
    let thread = core
        .sessions
        .insert(Arc::new(Thread::new(&core, Timeline::new(summary))));
    core.agents(false).await;
    core.remember_initial_options(
        "option-fixture",
        root.path(),
        AgentOptions {
            options: session.options(),
            commands: vec![],
        },
    )
    .await
    .unwrap();
    let mut saved = BTreeMap::from([
        ("model".into(), "fast-model".into()),
        ("unavailable-option".into(), "retained".into()),
    ]);
    if let Some(approval) = approval {
        saved.insert("approvalPolicy".into(), approval.into());
    }
    core.home
        .change_state(|state| {
            state
                .threads
                .entry(id.clone())
                .or_default()
                .options
                .clone_from(&saved);
        })
        .unwrap();
    thread.attach(None).await.unwrap();
    session.calls.lock().unwrap().clear();
    let target = core
        .targets(&cwd)
        .into_iter()
        .find(|r| r.target.model == "standard-model")
        .unwrap()
        .target;
    let intent = serde_json::from_value(serde_json::json!({
        "threadId":id,"target":target,"clientMessageId":"approval-on-reattach",
        "content":[{"type":"text","text":"Continue."}]
    }))
    .unwrap();
    let inherited = BTreeMap::from([
        ("approvalPolicy".into(), "never".into()),
        ("mode".into(), "plan".into()),
    ]);
    let error = {
        let _gate = thread.route_gate.write().await;
        core.resume_target(&id, &intent, &inherited)
            .await
            .unwrap_err()
    };
    let (model, approval) = if uncertain_delivery {
        assert_eq!(error.code, ErrorCode::DeliveryUnknown);
        saved.extend(inherited);
        saved.insert("model".into(), "standard-model".into());
        ("standard-model", "never")
    } else {
        assert_eq!(error.message, "Fixture refused Plan");
        ("fast-model", "on-request")
    };
    let live = session.options();
    assert_eq!(live[0].current_value, model);
    assert_eq!(live[3].current_value, approval);
    assert_eq!(
        session.sent.lock().unwrap().as_ref().unwrap().len(),
        usize::from(uncertain_delivery)
    );
    assert_eq!(
        core.home
            .read_state(|state| state.threads[&id].options.clone()),
        saved
    );
    thread.detach(false).await.unwrap();
    thread.attach(None).await.unwrap();
    let reopened = session.options();
    assert_eq!(reopened[0].current_value, model);
    assert_eq!(reopened[3].current_value, approval);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwitchFailure {
    Plan,
    Save,
    Restore,
    MenuSave,
    MenuRestore,
    MenuDormantSave,
    MenuDormantUnreported,
    TakeoverDormantSave,
    TakeoverDormantUnreported,
}

async fn exercise_dormant_send(selection: Option<&str>, failure: Option<SwitchFailure>) {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let dormant_menu = matches!(
        failure,
        Some(SwitchFailure::MenuDormantSave | SwitchFailure::MenuDormantUnreported)
    );
    let dormant = dormant_menu
        || matches!(
            failure,
            Some(SwitchFailure::TakeoverDormantSave | SwitchFailure::TakeoverDormantUnreported)
        );
    let ordinary = dormant_menu
        || matches!(
            failure,
            Some(SwitchFailure::MenuSave | SwitchFailure::MenuRestore)
        );
    let session = Arc::new(OptionSession {
        reject_plan_on_standard: failure == Some(SwitchFailure::Plan),
        block_option_save: failure
            .is_some_and(|f| f != SwitchFailure::Plan)
            .then(|| home.root().join("state.json")),
        reject_model_restore: matches!(
            failure,
            Some(SwitchFailure::Restore | SwitchFailure::MenuRestore)
        ),
        hide_prior_options: matches!(
            failure,
            Some(SwitchFailure::MenuDormantUnreported | SwitchFailure::TakeoverDormantUnreported)
        ),
        access: vec![
            serde_json::from_value(serde_json::json!({
                "id":"mode","name":"Mode","category":"mode","currentValue":"plan",
                "choices":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]
            }))
            .unwrap(),
        ],
        ..Default::default()
    });
    *session.sent.lock().unwrap() = Some(Vec::new());
    let agent = Arc::new(OptionAgent(session.clone(), "option-fixture"));
    let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
    let agent_id = "option-fixture";
    let cwd = root.path().to_string_lossy().into_owned();
    let summary = new_summary(agent_id, "thread", "Fixture".into(), Some(cwd.clone()));
    let id = summary.id.clone();
    // The startup history reader can create this thread before detection finishes.
    let thread = core
        .sessions
        .insert(Arc::new(Thread::new(&core, Timeline::new(summary))));
    core.agents(false).await;
    let mut catalogue = session.options();
    if dormant {
        session
            .selected
            .lock()
            .unwrap()
            .insert("model".into(), "fast-model".into());
        catalogue[0].current_value = "fast-model".into();
        catalogue[2].current_value = "default".into();
    }
    core.remember_initial_options(
        agent_id,
        root.path(),
        AgentOptions {
            options: catalogue,
            commands: vec![],
        },
    )
    .await
    .unwrap();
    let mut saved = session.options();
    saved[0].current_value = "fast-model".into();
    if !dormant {
        core.store
            .set_thread_options(&id, core.detected_options_version(agent_id), &saved)
            .unwrap();
    }
    core.home
        .change_state(|state| {
            let options = &mut state.threads.entry(id.clone()).or_default().options;
            options.insert("model".into(), "fast-model".into());
            if ordinary && !dormant_menu {
                options.insert("mode".into(), "plan".into());
            }
        })
        .unwrap();
    core.set_policy(arco_proto::conversation::Policy {
        thread_id: id.clone(),
        limit: Some(1000000),
        warning: None,
        reset: false,
    })
    .await
    .unwrap();
    core.remember_explicit_settings(id.clone(), agent_id.into(), &saved)
        .await
        .unwrap();
    let displayed = core.open_thread(&id, Some(1)).await.unwrap();
    assert_eq!(displayed.options[0].current_value, "fast-model");
    assert!(!thread.is_live());
    if dormant {
        assert!(core.store.thread_options(&id).unwrap().is_none());
        assert_eq!(displayed.options[2].current_value, "default");
        assert_eq!(session.options()[2].current_value, "plan");
    } else if failure.is_some() {
        thread.attach(None).await.unwrap();
        session.calls.lock().unwrap().clear();
    }
    if ordinary {
        let saved = core.home.saved_thread_options(&id);
        let error = thread
            .set_option(ThreadSetOptionParams {
                thread_id: id.clone(),
                option_id: "model".into(),
                value: selection.unwrap().into(),
            })
            .await
            .unwrap_err();
        let expected = if session.reject_model_restore || session.hide_prior_options {
            assert_eq!(error.message, arco_agent_api::MODEL_RESTORE_FAILED);
            ("standard-model", "default")
        } else {
            assert_eq!(error.code, ErrorCode::Internal);
            ("fast-model", "plan")
        };
        for options in [
            session.options(),
            core.open_thread(&id, Some(1)).await.unwrap().options,
        ] {
            assert_eq!(
                (
                    options[0].current_value.as_str(),
                    options[2].current_value.as_str()
                ),
                expected
            );
        }
        assert_eq!(core.home.saved_thread_options(&id), saved);
        assert!(session.sent.lock().unwrap().as_ref().unwrap().is_empty());
        if session.hide_prior_options {
            assert_eq!(
                *session.calls.lock().unwrap(),
                [("model".into(), "standard-model".into())]
            );
            session.detach().await;
            return;
        }
        if dormant_menu {
            assert_eq!(
                *session.calls.lock().unwrap(),
                [
                    ("model".into(), "standard-model".into()),
                    ("model".into(), "fast-model".into()),
                    ("mode".into(), "plan".into()),
                ]
            );
        }
        let path = session.block_option_save.as_ref().unwrap();
        std::fs::remove_dir(path).unwrap();
        std::fs::rename(path.with_extension("before.json"), path).unwrap();
        thread.detach(false).await.unwrap();
        if !dormant_menu {
            session.selected.lock().unwrap().clear();
        }
        thread.attach(None).await.unwrap();
        assert_eq!(session.options()[0].current_value, "fast-model");
        assert_eq!(session.options()[2].current_value, "plan");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let reopened = thread.snapshot(Some(1));
                if reopened.options[0].current_value == "fast-model"
                    && reopened.options[2].current_value == "plan"
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("attached settings must reach the thread snapshot");
        session.detach().await;
        return;
    }
    let body = vec![ContentBlock::Text {
        text: "  Continue exactly.  ".into(),
    }];
    if let Some(model) = selection {
        let row = core
            .targets(&cwd)
            .into_iter()
            .find(|row| row.target.model == model)
            .unwrap();
        let mut intent: arco_proto::conversation::Intent =
            serde_json::from_value(serde_json::json!({
                "threadId":id,"target":row.target,"clientMessageId":"preview","content":body
            }))
            .unwrap();
        let preview = core.preview(intent.clone()).await.unwrap();
        if dormant {
            assert!(
                !thread.is_live(),
                "The takeover must still be dormant after preview"
            );
        }
        intent.client_message_id = "send".into();
        intent.approval = Some(preview.digest);
        intent.handoff = Some(preview.text);
        if let Some(failure) = failure {
            let saved = core.home.saved_thread_options(&id);
            let client_message_id = intent.client_message_id.clone();
            let error = core.takeover(intent).await.unwrap_err();
            let receipt = core
                .receipt(client_message_id, thread.snapshot(Some(1)).thread)
                .await;
            assert_eq!(receipt.op.phase, arco_proto::conversation::Phase::Rejected);
            assert!(session.sent.lock().unwrap().as_ref().unwrap().is_empty());
            assert_eq!(core.home.saved_thread_options(&id), saved);
            if failure == SwitchFailure::TakeoverDormantUnreported {
                assert_eq!(error.code, ErrorCode::Busy);
                assert!(error.message.contains("restoration failed"));
                assert_eq!(session.options()[0].current_value, "standard-model");
                assert_eq!(session.options()[2].current_value, "default");
                assert_eq!(
                    *session.calls.lock().unwrap(),
                    [("model".into(), "standard-model".into())]
                );
                session.detach().await;
                return;
            }
            if failure == SwitchFailure::Restore {
                assert!(error.message.contains("restoration failed"));
                assert_eq!(session.options()[0].current_value, "standard-model");
                session.detach().await;
                return;
            }
            if matches!(
                failure,
                SwitchFailure::Save | SwitchFailure::TakeoverDormantSave
            ) {
                assert_eq!(error.code, ErrorCode::AgentUnavailable);
                assert!(error.message.contains("Destination settings failed"));
            } else {
                assert_eq!(error.message, "Fixture refused Plan");
            }
            let restored = core.open_thread(&id, Some(1)).await.unwrap();
            assert_eq!(restored.options[0].current_value, "fast-model");
            assert_eq!(restored.options[2].current_value, "plan");
            assert_eq!(session.options()[0].current_value, "fast-model");
            assert_eq!(session.options()[2].current_value, "plan");
            let mut expected = vec![("model".into(), "standard-model".into())];
            if failure == SwitchFailure::Plan {
                expected.push(("mode".into(), "plan".into()));
            }
            expected.extend([
                ("model".into(), "fast-model".into()),
                ("mode".into(), "plan".into()),
            ]);
            assert_eq!(*session.calls.lock().unwrap(), expected);
            if dormant {
                let path = session.block_option_save.as_ref().unwrap();
                std::fs::remove_dir(path).unwrap();
                std::fs::rename(path.with_extension("before.json"), path).unwrap();
                thread.detach(false).await.unwrap();
                thread.attach(None).await.unwrap();
                let reopened = session.options();
                assert_eq!(reopened[0].current_value, "fast-model");
                assert_eq!(reopened[2].current_value, "plan");
                assert_eq!(core.home.saved_thread_options(&id), saved);
            }
            session.detach().await;
            return;
        }
        core.takeover(intent.clone()).await.unwrap();
        core.takeover(intent).await.unwrap();
    } else {
        let key = Some(("local".into(), "receipt".into()));
        assert!(
            thread
                .send_inner(body.clone(), None, key.clone(), false)
                .await
                .unwrap()
        );
        assert!(
            !thread
                .send_inner(body.clone(), None, key, false)
                .await
                .unwrap()
        );
    }
    assert_eq!(
        session.options()[0].current_value,
        selection.unwrap_or("fast-model")
    );
    assert_eq!(session.sent.lock().unwrap().as_ref().unwrap(), &[body]);
    assert_eq!(session.options()[2].current_value, "plan");
    session.detach().await;
}

#[tokio::test]
async fn resume_validates_each_saved_tier_after_the_model_and_keeps_unsupported_values() {
    for change_model in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let session = Arc::new(OptionSession::default());
        let agent = Arc::new(OptionAgent(session.clone(), "option-fixture"));
        let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
        core.agents(false).await;
        let summary = new_summary("option-fixture", "thread", "Fixture".into(), None);
        let thread = Arc::new(Thread::new(&core, Timeline::new(summary)));
        let mut saved = BTreeMap::from([
            ("serviceTier".into(), "ultrafast".into()),
            ("internal-mode".into(), "not-a-native-choice".into()),
        ]);
        if change_model {
            saved.insert("model".into(), "fast-model".into());
        }
        core.home
            .change_state(|state| {
                state
                    .threads
                    .entry("option-fixture:thread".into())
                    .or_default()
                    .options = saved.clone()
            })
            .unwrap();
        let attached = thread.attach(None).await.unwrap();
        let calls = session.calls.lock().unwrap().clone();
        if change_model {
            assert_eq!(
                calls,
                [
                    ("model".into(), "fast-model".into()),
                    ("serviceTier".into(), "ultrafast".into())
                ]
            );
            assert_eq!(
                attached.current_options().unwrap()[1].current_value,
                "ultrafast"
            );
        } else {
            assert!(calls.is_empty());
            assert_eq!(
                attached.current_options().unwrap()[1].current_value,
                "default"
            );
        }
        assert_eq!(
            core.home
                .read_state(|state| state.threads["option-fixture:thread"].options.clone()),
            saved
        );
        assert!(
            thread.state.lock().unwrap().items.is_empty(),
            "option restoration must not add chat notices"
        );
        attached.detach().await;
    }
}
