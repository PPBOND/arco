use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use arco_agent_api::{SignIn, *};
use arco_proto::{rpc::ErrorCode, *};

pub(crate) struct Fake {
    pub starts: AtomicUsize,
    pub cwd: PathBuf,
    pub prompts: Arc<Mutex<Vec<Vec<ContentBlock>>>>,
    pub attaches: AtomicUsize,
    pub detaches: Arc<AtomicUsize>,
    pub shutdowns: AtomicUsize,
    pub background: Arc<AtomicBool>,
    pub authenticated: Arc<AtomicBool>,
    pub history_path: PathBuf,
    pub reads: AtomicUsize,
    pub option_reads: AtomicUsize,
    pub items: Arc<Mutex<Vec<ItemDraft>>>,
    pub rolled_back: AtomicBool,
    pub steering: Arc<tokio::sync::Notify>,
    pub finish_steer: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl Agent for Fake {
    fn id(&self) -> &str {
        "fake"
    }

    async fn info(&self) -> AgentInfo {
        AgentInfo {
            id: self.id().into(),
            name: "Fake agent".into(),
            kind: AgentKind::Acp,
            installed: true,
            path: None,
            folder: None,
            version: Some("test".into()),
            auth: AgentAuth {
                state: if self.authenticated.load(Ordering::Relaxed) {
                    AuthState::Ok
                } else {
                    AuthState::Required
                },
                methods: vec![
                    AuthMethod {
                        id: "fake-login".into(),
                        name: "Fake login".into(),
                        ..AuthMethod::default()
                    },
                    AuthMethod {
                        id: "fake-device-code".into(),
                        name: "Fake device code".into(),
                        ..AuthMethod::default()
                    },
                ],
                ..AgentAuth::default()
            },
            capabilities: AgentCapabilities {
                resume: true,
                list_sessions: true,
                image_input: true,
                mid_turn_input: true,
                history_edit: self.history_edit_capabilities(),
                side_question: true,
                mention_targets: true,
                ..Default::default()
            },
            error: None,
            rate_limits: vec![
                RateLimit {
                    label: "five_hour".into(),
                    used_percent: 20.0,
                    resets_at: None,
                    detail: None,
                },
                RateLimit {
                    label: "weekly".into(),
                    used_percent: 45.0,
                    resets_at: None,
                    detail: None,
                },
            ],
            rate_limits_updated_at: None,
            rate_limits_source: None,
            rate_limits_external: false,
        }
    }

    async fn authenticate(&self, method_id: &str) -> Result<SignIn> {
        if method_id == "fake-device-code" {
            let prompt = SignInPrompt {
                url: Some("https://example.test/device".into()),
                code: Some("TEST-CODE".into()),
                ..SignInPrompt::default()
            };
            // The browser says when the user is done there.
            let authenticated = self.authenticated.clone();
            let end = async move {
                while !authenticated.load(Ordering::Relaxed) {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                Ok(())
            };
            return Ok(SignIn::waiting(prompt, end));
        }
        assert_eq!(method_id, "fake-login");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        self.authenticated.store(true, Ordering::Relaxed);
        Ok(SignIn::finished())
    }

    fn process_auth(&self) -> Option<AuthState> {
        self.authenticated
            .load(Ordering::Relaxed)
            .then_some(AuthState::Ok)
    }

    fn options_need_session(&self) -> bool {
        true
    }

    async fn options_without_session(&self, _: Option<&Path>) -> Result<AgentOptions> {
        Ok(AgentOptions {
            options: vec![ConfigOption {
                id: "permissionPreset".into(),
                name: "Permissions".into(),
                description: None,
                category: ConfigCategory::Mode,
                current_value: "review".into(),
                choices: vec![ConfigChoice {
                    value: "review".into(),
                    name: "Review".into(),
                    description: None,
                    group: None,
                    danger: false,
                }],
            }],
            commands: Vec::new(),
        })
    }

    async fn options(
        &self,
        _: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        self.option_reads.fetch_add(1, Ordering::Relaxed);
        Ok(AgentOptions {
            options: vec![model(
                selected.get("model").map_or("native", String::as_str),
            )],
            commands: vec![SlashCommand {
                name: "help".into(),
                description: None,
                input_hint: None,
            }],
        })
    }

    async fn mentions(&self, cwd: &Path) -> Result<Vec<MentionTarget>> {
        Ok(vec![MentionTarget {
            kind: MentionKind::Skill,
            name: "review".into(),
            description: Some(cwd.file_name().unwrap().to_string_lossy().into_owned()),
            insert: "$review".into(),
        }])
    }
    async fn list(&self, cursor: Option<String>) -> Result<SessionPage> {
        let (native_id, updated_at, next_cursor, resumable) = match cursor.as_deref() {
            None => (
                "history",
                std::fs::metadata(&self.history_path).unwrap().len() as i64,
                Some("second".into()),
                true,
            ),
            Some("second") => ("readonly", 1, None, false),
            other => panic!("Unexpected native cursor: {other:?}"),
        };
        let mut sessions = vec![SessionRecord {
            native_id: native_id.into(),
            title: format!("Fake {native_id}"),
            preview: None,
            cwd: Some(self.cwd.clone()),
            created_at: Some(1),
            updated_at,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable,
            parent_native_id: None,
            internal: false,
        }];
        if cursor.is_none()
            && let Ok(metadata) = std::fs::metadata(self.history_path.with_file_name("fake-child"))
        {
            // The fixture creates this file once, after the live parent starts its tool.
            let started = metadata
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            sessions.push(SessionRecord {
                native_id: "external-child".into(),
                title: "External child".into(),
                created_at: Some(started),
                updated_at: started,
                source: ThreadSource::Exec,
                ..sessions[0].clone()
            });
        }
        Ok(SessionPage {
            sessions,
            next_cursor,
            incomplete: false,
        })
    }

    async fn read(&self, native_id: &str, cwd: Option<&Path>) -> Result<Transcript> {
        if native_id.starts_with("live") && self.rolled_back.load(Ordering::Relaxed) {
            return Ok(Transcript {
                items: self.items.lock().unwrap().clone(),
                ..Transcript::default()
            });
        }
        // Temp paths can differ in spelling (8.3 short names on Windows, symlinks on macOS).
        assert_eq!(
            cwd.map(|path| path.canonicalize().unwrap()),
            Some(self.cwd.canonicalize().unwrap())
        );
        if !matches!(native_id, "history" | "readonly" | "external-child") {
            return Err(AgentError::new(ErrorCode::NotFound, "Unknown fake session"));
        }
        self.reads.fetch_add(1, Ordering::Relaxed);
        let mut items: Vec<_> = (1..=5)
            .map(|number| {
                draft(
                    &format!("history-{number}"),
                    ItemKind::AgentMessage {
                        text: format!("History item {number}"),
                        streaming: false,
                    },
                )
            })
            .collect();
        if matches!(native_id, "history" | "external-child") {
            let path = if native_id == "history" {
                self.history_path.clone()
            } else {
                self.history_path.with_file_name("fake-child")
            };
            items.extend(
                std::fs::read_to_string(path)
                    .unwrap()
                    .lines()
                    .filter(|line| !line.is_empty())
                    .enumerate()
                    .map(|(index, line)| {
                        draft(
                            &format!("external-{index}"),
                            ItemKind::AgentMessage {
                                text: line.into(),
                                streaming: false,
                            },
                        )
                    }),
            );
        }
        Ok(Transcript {
            items,
            ..Transcript::default()
        })
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        require_auth(&self.authenticated)?;
        let count = self.starts.fetch_add(1, Ordering::Relaxed) + 1;
        let selected = req.options.get("model").map_or("native", String::as_str);
        let id = if count == 1 {
            "live".into()
        } else {
            format!("live-{count}")
        };
        let session = self.session(&id, sink);
        session.event(SessionEvent::Status(ThreadStatus::Idle));
        session.input(req.content);
        session.item(
            "message",
            ItemKind::AgentMessage {
                text: String::new(),
                streaming: true,
            },
        );
        session.event(SessionEvent::TextDelta {
            item_id: "message".into(),
            delta: "Fake ".into(),
        });
        session.event(SessionEvent::TextDelta {
            item_id: "message".into(),
            delta: "stream".into(),
        });
        session.event(SessionEvent::Title("Agent title".into()));
        session.event(SessionEvent::Options(vec![model(selected)]));
        session.item(
            "child-tool",
            ItemKind::ToolCall(ToolCall {
                call_id: "spawn".into(),
                kind: ToolKind::Agent,
                name: Some("Task".into()),
                title: "Running external child".into(),
                status: ToolStatus::InProgress,
                input: None,
                output: Some(serde_json::json!({ "session_id": "external-child" })),
                content: Vec::new(),
                locations: Vec::new(),
                child_thread_ids: Vec::new(),
            }),
        );
        session.request_permission();
        Ok(Arc::new(session))
    }

    async fn attach(
        &self,
        id: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.attaches.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(self.session(id, sink)))
    }

    fn history_edit_capabilities(&self) -> HistoryEditCapabilities {
        HistoryEditCapabilities {
            rollback_conversation: true,
            ..Default::default()
        }
    }

    async fn rollback_conversation(
        &self,
        native_id: &str,
        _: Option<&Path>,
        before_turn_id: &str,
        _: &str,
    ) -> Result<()> {
        assert!(native_id.starts_with("live"));
        let mut items = self.items.lock().unwrap();
        let cut = items
            .iter()
            .position(|item| item.turn_id.as_deref() == Some(before_turn_id))
            .ok_or_else(|| AgentError::new(ErrorCode::NotFound, "Unknown fake turn"))?;
        items.truncate(cut);
        self.rolled_back.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn shutdown(&self) {
        self.shutdowns.fetch_add(1, Ordering::Relaxed);
    }
}

impl Fake {
    fn session(&self, id: &str, sink: EventSink) -> FakeSession {
        FakeSession {
            id: id.into(),
            sink,
            prompts: self.prompts.clone(),
            steering: self.steering.clone(),
            finish_steer: self.finish_steer.clone(),
            items: self.items.clone(),
            detaches: self.detaches.clone(),
            log: Arc::new(WireLog::default()),
            authenticated: self.authenticated.clone(),
            background: self.background.clone(),
            options: Mutex::new(vec![model("native")]),
        }
    }
}

struct FakeSession {
    steering: Arc<tokio::sync::Notify>,
    finish_steer: Arc<tokio::sync::Notify>,
    id: String,
    sink: EventSink,
    prompts: Arc<Mutex<Vec<Vec<ContentBlock>>>>,
    items: Arc<Mutex<Vec<ItemDraft>>>,
    detaches: Arc<AtomicUsize>,
    log: Arc<WireLog>,
    authenticated: Arc<AtomicBool>,
    background: Arc<AtomicBool>,
    options: Mutex<Vec<ConfigOption>>,
}

fn model(value: &str) -> ConfigOption {
    ConfigOption {
        id: "model".into(),
        name: "Model".into(),
        description: None,
        category: ConfigCategory::Model,
        current_value: value.into(),
        choices: ["native", "chosen", "updated"]
            .into_iter()
            .map(|value| ConfigChoice {
                value: value.into(),
                name: value.into(),
                description: None,
                group: None,
                danger: false,
            })
            .collect(),
    }
}

fn require_auth(authenticated: &AtomicBool) -> Result<()> {
    if authenticated.load(Ordering::Relaxed) {
        Ok(())
    } else {
        Err(AgentError::new(
            ErrorCode::AuthRequired,
            "Fixture requires login",
        ))
    }
}

mod session;
use session::*;
