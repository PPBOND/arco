use super::*;
use crate::{home::Home, registry::Registry};
use arco_agent_api::{Agent, AgentOptions, EventSink, SessionPage, WireLog, async_trait};

#[derive(Default)]
struct OptionSession {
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
        .collect()
    }
}

#[async_trait]
impl Session for OptionSession {
    fn native_id(&self) -> &str {
        "thread"
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        Some(self.options())
    }
    async fn send(&self, _: Vec<ContentBlock>) -> Result<()> {
        panic!("restoring options must not send a prompt")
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

struct OptionAgent(Arc<OptionSession>);

#[async_trait]
impl Agent for OptionAgent {
    fn id(&self) -> &str {
        "option-fixture"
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
    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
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
async fn resume_validates_each_saved_tier_after_the_model_and_keeps_unsupported_values() {
    for change_model in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        let session = Arc::new(OptionSession::default());
        let agent = Arc::new(OptionAgent(session.clone()));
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
