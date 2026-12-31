use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use arco_agent_api::{
    Agent, AgentOptions, ChildCall, EventSink, ItemDraft, Result, Session, SessionEvent,
    SessionPage, StartRequest, Transcript, WireLog, async_trait,
};
use arco_proto::{
    AgentInfo, ConfigOption, ContentBlock, ItemKind, RequestResolution, StopReason, ThreadStatus,
    rpc::*,
};

use super::{
    engine::{Effect, Machine},
    texts::{self, Lang, Verdict},
    *,
};
use crate::{Core, home::Home, registry::Registry};

const AGENT: &str = "script";

/// Answers each turn with the next scripted reply for the step named in its label. `None`
/// keeps the turn running until it is interrupted.
#[derive(Default)]
struct Script {
    replies: HashMap<String, VecDeque<Option<String>>>,
    /// Every message the workflow wrote, by step title.
    received: HashMap<String, Vec<String>>,
    /// Every message in any session, in order.
    sent: Vec<String>,
    sessions: usize,
    started_with: Vec<BTreeMap<String, String>>,
    computers: Vec<String>,
    restricted: bool,
    options_unavailable: bool,
    model_menus: bool,
    magpie_full: bool,
    interrupts: usize,
    slow_stop: bool,
    child_results: Vec<Result<String>>,
    child_caller: Option<EventSink>,
    /// What a "Create a hosted worker" session asks for instead of the default child.
    child_request: Option<SessionEvent>,
    /// The parent turn that asked for a child is over.
    parent_done: bool,
    sinks: HashMap<String, EventSink>,
    /// Report each message as an item, as real agents do.
    echo: bool,
    /// The mode that Antigravity sessions report.
    agy_mode: Option<&'static str>,
    start_gate: Option<Arc<tokio::sync::Notify>>,
    /// Holds back the answer to the next message in a session that has already taken it.
    send_gate: Option<Arc<tokio::sync::Notify>>,
    refuse_next: Option<Arc<tokio::sync::Notify>>,
    /// The next message reaches the agent, then the login expires before it confirms.
    expire_next: bool,
    /// Messages written to sessions, counted before any confirmation.
    writes: usize,
    /// Options that every session reports, as a live agent would.
    reports: Option<Vec<ConfigOption>>,
    /// The next start prepares its prompt, then the login expires before anything is written.
    expire_before_write: bool,
    /// The next message is confirmed later with this receipt, as ACP agents do.
    late_receipt: Option<arco_agent_api::SubmissionReply>,
    receipts: Vec<tokio::sync::mpsc::UnboundedSender<arco_agent_api::SubmissionReply>>,
    /// Sessions reopened after Arco let go of them.
    attaches: usize,
}

impl Script {
    fn reply(&mut self, text: &str) -> Option<String> {
        let step = step_title(text);
        self.sent.push(text.into());
        self.received
            .entry(step.clone())
            .or_default()
            .push(text.into());
        self.replies
            .get_mut(&step)
            .and_then(VecDeque::pop_front)
            .flatten()
    }
}

fn step_title(text: &str) -> String {
    let start = text.find("Step \"").map(|at| at + 6).unwrap_or_default();
    let end = text[start..].find('"').map_or(start, |len| start + len);
    text[start..end].to_owned()
}

fn child_request(options: &[(&str, &str)]) -> SessionEvent {
    child_call(ChildCall::Start {
        title: Some("Check worker startup".into()),
        call_id: "spawn-worker".into(),
        prompt: "Work on the child".into(),
        options: options
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect(),
    })
}

/// One of the parent's tool calls, made in its first turn.
fn child_call(call: ChildCall) -> SessionEvent {
    SessionEvent::ChildTool {
        request: arco_agent_api::jsonrpc::Id::String("call".into()),
        turn: "t1".into(),
        call,
    }
}

struct ScriptAgent(Arc<Mutex<Script>>, &'static str);

#[async_trait]
impl Agent for ScriptAgent {
    fn id(&self) -> &str {
        self.1
    }
    async fn info(&self) -> AgentInfo {
        let mut info = crate::registry::disabled_info(self.id());
        info.installed = true;
        info
    }
    async fn authenticate(&self, _: &str) -> Result<arco_agent_api::SignIn> {
        unreachable!()
    }
    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        if self.id() == "magpie" {
            let script = self.0.lock().unwrap();
            let name = if script.magpie_full {
                "Full Access"
            } else {
                "Workspace Access"
            };
            let mut options: Vec<ConfigOption> = serde_json::from_value(serde_json::json!([
                {"id":"mode","name":"Permissions","category":"mode","currentValue":"auto",
                 "choices":[{"value":"read-only","name":"Read Only"},{"value":"auto","name":"Ask every time"},
                    {"value":"full-access","name":name,"danger":true}]}
            ])).unwrap();
            if script.model_menus {
                // Like session/options, this always describes the default model.
                options.push(serde_json::from_value(serde_json::json!({
                    "id":"model","name":"Model","category":"model","currentValue":"basic",
                    "choices":[{"value":"basic","name":"Basic"},{"value":"fable","name":"Fable"}]
                })).unwrap());
            }
            return Ok(AgentOptions {
                options,
                commands: vec![],
            });
        }
        if self.id() == "codex" {
            let script = self.0.lock().unwrap();
            if script.options_unavailable {
                return Err(crate::bad_request("No options available"));
            }
            if script.model_menus {
                let model = selected.get("model").map_or("fast", String::as_str);
                let effort = if model == "thorough" { "high" } else { "low" };
                return Ok(AgentOptions{options:serde_json::from_value(serde_json::json!([
                  {"id":"model","name":"Model","category":"model","currentValue":model,
                   "choices":[{"value":"fast","name":"Fast"},{"value":"thorough","name":"Thorough"}]},
                  {"id":"thinking_budget","name":"Reasoning","category":"thought_level","currentValue":effort,
                   "choices":[{"value":effort,"name":effort},{"value":"medium","name":"Medium"}]}
                ])).unwrap(),commands:vec![]});
            }
            let mut scopes = vec![serde_json::json!({"value":":read-only","name":"Read only"})];
            if !script.restricted && !cwd.is_some_and(|path| path.ends_with("restricted")) {
                scopes
                    .push(serde_json::json!({"value":":danger-full-access","name":"Full access"}));
            }
            return Ok(AgentOptions {
                options: serde_json::from_value(serde_json::json!([
                    {"id":"permissions","name":"Sandbox","category":"mode","currentValue":":read-only",
                     "choices":scopes},
                    {"id":"approvalPolicy","name":"Approval","category":"mode","currentValue":"on-request",
                     "choices":[{"value":"on-request","name":"On request"},{"value":"never","name":"Never ask"}]}
                ])).unwrap(),
                commands: vec![],
            });
        }
        Err(arco_agent_api::AgentError::new(
            ErrorCode::AgentUnavailable,
            "It has not said what it offers",
        ))
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        Ok(SessionPage::default())
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        Ok(Transcript::default())
    }
    async fn start(&self, request: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        if self.id() == "antigravity" {
            assert_eq!(
                request.options,
                BTreeMap::from([
                    ("model".into(), "gemini-4-neon".into()),
                    ("thought_level".into(), "xhigh".into()),
                    ("mode".into(), "plan".into()),
                ])
            );
        }
        let native = {
            let mut script = self.0.lock().unwrap();
            script.sessions += 1;
            if let Some(server) = arco_agent_api::children::ToolServer::computer() {
                script.computers.push(server.token);
            }
            script.started_with.push(request.options.clone());
            format!("session-{}", script.sessions)
        };
        let session = Arc::new(ScriptSession {
            native,
            agent: self.1,
            script: self.0.clone(),
            sink,
            turns: Mutex::new(0),
        });
        self.0
            .lock()
            .unwrap()
            .sinks
            .insert(session.native.clone(), session.sink.clone());
        // As the adapters do: the agreed access once more, then the last check before the write.
        if std::mem::take(&mut self.0.lock().unwrap().expire_before_write) {
            arco_agent_api::preparing_prompt();
            return Err(arco_agent_api::AgentError::new(
                ErrorCode::AuthRequired,
                "Sign in again",
            ));
        }
        // Only team writes carry these checks here; other tests keep the fake as it was.
        if crate::workflows::team_write() {
            arco_agent_api::settle_access(session.as_ref()).await?;
            arco_agent_api::claim_prompt(session.as_ref())?;
            arco_agent_api::writing_prompt(None);
        }
        session.receipt();
        session.turn(&request.content);
        if matches!(request.content.as_slice(), [ContentBlock::Text{text}] if text == "Create a hosted worker")
        {
            let mut script = self.0.lock().unwrap();
            script.child_caller = Some(session.sink.clone());
            let request = script
                .child_request
                .take()
                .unwrap_or_else(|| child_request(&[("model", "chosen")]));
            session.sink.send(request).unwrap();
        }
        let gate = self.0.lock().unwrap().start_gate.take();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        Ok(session)
    }
    /// Reopens a session that Arco let go of. It reports `reports` like any live one.
    async fn attach(
        &self,
        native: &str,
        _: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        let session = Arc::new(ScriptSession {
            native: native.into(),
            agent: self.1,
            script: self.0.clone(),
            sink,
            // Turn IDs continue after those of the earlier attachment.
            turns: Mutex::new(100),
        });
        let mut script = self.0.lock().unwrap();
        script.attaches += 1;
        script.sinks.insert(native.into(), session.sink.clone());
        Ok(session)
    }
    async fn fork(
        &self,
        _: &str,
        _: Option<&Path>,
        _: Option<&str>,
        _: EventSink,
    ) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

struct ScriptSession {
    native: String,
    agent: &'static str,
    script: Arc<Mutex<Script>>,
    sink: EventSink,
    turns: Mutex<u32>,
}

/// Ends a turn the way a native runtime confirms one.
fn end_turn(sink: &EventSink, turn: &str, reply: &str) {
    let end = format!("{turn}-end");
    for event in [
        SessionEvent::Item(draft(
            &format!("{turn}-a"),
            turn,
            ItemKind::AgentMessage {
                text: reply.into(),
                streaming: false,
            },
        )),
        SessionEvent::Item(draft(
            &end,
            turn,
            ItemKind::TurnEnd {
                stop_reason: StopReason::EndTurn,
                usage: None,
                duration_ms: None,
            },
        )),
        SessionEvent::TurnConfirmed { end_item_id: end },
        SessionEvent::Status(ThreadStatus::Idle),
    ] {
        let _ = sink.send(event);
    }
}

impl ScriptSession {
    /// Keeps the receipt of a message that is confirmed later.
    fn receipt(&self) {
        let mut script = self.script.lock().unwrap();
        if script.late_receipt.is_some()
            && let Ok(sink) = arco_agent_api::SUBMISSION_REPLY.try_with(Clone::clone)
        {
            script.receipts.push(sink);
        }
    }

    /// Emits a whole turn, or leaves it running without a reply.
    fn turn(&self, content: &[ContentBlock]) {
        let text: String = content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let (reply, echo) = {
            let mut script = self.script.lock().unwrap();
            (script.reply(&text), script.echo)
        };
        let turn = {
            let mut turns = self.turns.lock().unwrap();
            *turns += 1;
            format!("{}-{}", self.native, turns)
        };
        if echo {
            let content = content.to_vec();
            let _ = self.sink.send(SessionEvent::Item(draft(
                &format!("{turn}-u"),
                &turn,
                ItemKind::user(content),
            )));
        }
        let _ = self.sink.send(SessionEvent::Status(ThreadStatus::Running));
        if let Some(reply) = reply {
            end_turn(&self.sink, &turn, &reply);
        }
    }
}

fn draft(id: &str, turn: &str, kind: ItemKind) -> ItemDraft {
    ItemDraft {
        id: id.into(),
        ts: None,
        turn_id: Some(turn.into()),
        kind,
    }
}

#[async_trait]
impl Session for ScriptSession {
    fn native_id(&self) -> &str {
        &self.native
    }
    fn current_options(&self) -> Option<Vec<ConfigOption>> {
        if let Some(reports) = self.script.lock().unwrap().reports.clone() {
            return Some(reports);
        }
        let mode = self.script.lock().unwrap().agy_mode?;
        (self.agent == "antigravity").then(|| {
            vec![
                serde_json::from_value(serde_json::json!({"id":"mode","name":"Mode",
                    "category":"mode","currentValue":mode,"choices":[]}))
                .unwrap(),
            ]
        })
    }
    fn child_request_current(&self, turn: &str) -> bool {
        turn == "t1" && !self.script.lock().unwrap().parent_done
    }
    async fn start_child(
        &self,
        turn: &str,
        request: StartRequest,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        assert_eq!(turn, "t1");
        assert_eq!(
            request.options.get("model").map(String::as_str),
            Some("chosen")
        );
        ScriptAgent(self.script.clone(), AGENT)
            .start(request, sink)
            .await
    }
    async fn finish_child_request(&self, _: arco_agent_api::jsonrpc::Id, result: Result<String>) {
        self.script.lock().unwrap().child_results.push(result);
    }
    async fn send(&self, content: Vec<ContentBlock>) -> Result<()> {
        // The adapter's last check comes before anything is written.
        if crate::workflows::team_write() {
            arco_agent_api::claim_prompt(self)?;
        }
        {
            let mut script = self.script.lock().unwrap();
            script.writes += 1;
            if std::mem::take(&mut script.expire_next) {
                return Err(arco_agent_api::AgentError::new(
                    ErrorCode::AuthRequired,
                    "Sign in again",
                ));
            }
        }
        let refuse = self.script.lock().unwrap().refuse_next.take();
        if let Some(gate) = refuse {
            gate.notified().await;
            return Err(crate::bad_request("Input refused"));
        }
        arco_agent_api::writing_prompt(None);
        self.receipt();
        self.turn(&content);
        let gate = self.script.lock().unwrap().send_gate.take();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        Ok(())
    }
    async fn interrupt(&self) -> Result<()> {
        let mut script = self.script.lock().unwrap();
        script.interrupts += 1;
        if !script.slow_stop {
            let _ = self.sink.send(SessionEvent::Status(ThreadStatus::Idle));
        }
        Ok(())
    }
    async fn set_option(&self, _: &str, _: &str) -> Result<Vec<ConfigOption>> {
        Ok(Vec::new())
    }
    async fn respond(&self, _: &str, _: RequestResolution) -> Result<()> {
        Ok(())
    }
    async fn detach(&self) {}
    fn wire_log(&self) -> Arc<WireLog> {
        Arc::new(WireLog::default())
    }
}

struct Fixture {
    core: Arc<Core>,
    script: Arc<Mutex<Script>>,
    project: tempfile::TempDir,
    _home: tempfile::TempDir,
}

#[path = "tests/children.rs"]
mod children;
#[path = "tests/team.rs"]
mod team;

fn fixture(replies: &[(&str, &[Option<&str>])]) -> Fixture {
    fixture_for(AGENT, replies)
}

fn fixture_for(id: &'static str, replies: &[(&str, &[Option<&str>])]) -> Fixture {
    let script = Arc::new(Mutex::new(Script::default()));
    for (step, answers) in replies {
        let answers = answers.iter().map(|a| a.map(str::to_owned)).collect();
        script
            .lock()
            .unwrap()
            .replies
            .insert((*step).into(), answers);
    }
    let home = tempfile::tempdir().unwrap();
    let core = Core::new(
        Home::open(home.path().join("arco"), home.path().into()).unwrap(),
        Registry::new([Arc::new(ScriptAgent(script.clone(), id)) as Arc<dyn Agent>]).unwrap(),
    );
    Fixture {
        core,
        script,
        project: tempfile::tempdir().unwrap(),
        _home: home,
    }
}

#[tokio::test]
async fn delegated_thread_reports_without_injecting_into_parent() {
    let f = fixture(&[("", &[None, Some("Review complete")])]);
    let start = |parent_id: Option<String>, text: &str| ThreadStartParams {
        parent_id,
        agent_id: AGENT.into(),
        cwd: f.project.path().to_string_lossy().into_owned(),
        content: vec![ContentBlock::Text { text: text.into() }],
        options: BTreeMap::new(),
        client_message_id: None,
        recover_only: None,
    };
    let (parent, _) = f.core.start(start(None, "Parent task")).await.unwrap();
    let mut invalid = start(Some(parent.id.clone()), "Wrong project");
    invalid.cwd = f._home.path().to_string_lossy().into_owned();
    assert!(f.core.start(invalid).await.is_err());
    assert!(
        f.core
            .start(start(Some("missing".into()), "Missing"))
            .await
            .is_err()
    );
    let (child, actor) = f
        .core
        .start(start(Some(parent.id.clone()), "Review only"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while actor.snapshot(Some(1)).thread.status != ThreadStatus::Idle {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let summary = actor.snapshot(Some(1)).thread;
    assert_eq!(summary.preview.as_deref(), Some("Review complete"));
    assert_eq!(
        f.core.store.get(&parent.id).unwrap().unwrap().child_count,
        1
    );
    let linked = f
        .core
        .store
        .get(&child.id)
        .unwrap()
        .unwrap()
        .parent
        .unwrap();
    assert!(linked.delegated);
    assert_eq!(linked.thread_id, parent.id);
    let roots = f.core.threads(ThreadsListParams::default()).unwrap();
    assert_eq!(roots.threads.len(), 1);
    assert_eq!(roots.threads[0].id, parent.id);
    assert_eq!(roots.threads[0].child_count, 1);
    let children = f
        .core
        .threads(ThreadsListParams {
            parent_id: Some(parent.id.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(children.threads.len(), 1);
    assert_eq!(children.threads[0].id, child.id);
    assert_eq!(
        children.threads[0].preview.as_deref(),
        Some("Review complete")
    );
    actor.flush_index(true).unwrap();
    let mut native = child.clone();
    native.parent = None;
    native.live = false;
    native.preview = Some("Review only".into());
    f.core
        .store
        .mark(&native, None, "native", &native.title)
        .unwrap();
    let refreshed = f.core.store.get_catalog(&child.id).unwrap().unwrap();
    assert!(refreshed.parent.unwrap().delegated);
    assert_eq!(refreshed.preview.as_deref(), Some("Review complete"));
    assert_eq!(
        f.script.lock().unwrap().received[""],
        ["Parent task", "Review only"]
    );
}

fn agent(id: &str, title: &str, next: &[&str]) -> WorkflowStep {
    WorkflowStep {
        id: id.into(),
        title: title.into(),
        kind: WorkflowStepKind::Agent,
        prompt: format!("Do {title}"),
        agent_id: Some(AGENT.into()),
        options: BTreeMap::new(),
        next: next.iter().map(|s| (*s).into()).collect(),
        send_back: Vec::new(),
        send_back_limit: 3,
        carry_feedback: true,
        x: 0.0,
        y: 0.0,
    }
}

fn review(id: &str, title: &str, back: &[&str], limit: u32) -> WorkflowStep {
    WorkflowStep {
        send_back: back.iter().map(|s| (*s).into()).collect(),
        send_back_limit: limit,
        ..agent(id, title, &[])
    }
}

/// Design, then Code and Proto at once, then a Review that may send either back.
fn parallel_review(limit: u32) -> WorkflowTemplate {
    WorkflowTemplate {
        id: "flow".into(),
        name: "Flow".into(),
        start: Vec::new(),
        steps: vec![
            agent("design", "Design", &["code", "proto"]),
            agent("code", "Code", &["review"]),
            agent("proto", "Proto", &["review"]),
            review("review", "Review", &["code", "proto"], limit),
        ],
        updated_at: 0,
        team: None,
    }
}

fn verdict(pass: bool, comments: &[(&str, &str)]) -> String {
    let comments: Vec<_> = comments
        .iter()
        .map(|(step, text)| serde_json::json!({"step": step, "text": text}))
        .collect();
    let body = serde_json::json!({"pass": pass, "comments": comments});
    format!("Reviewed.\n```arco-review\n{body}\n```")
}

impl Fixture {
    async fn start(&self, template: WorkflowTemplate) -> WorkflowRun {
        self.core.save_workflow_template(template.clone()).unwrap();
        self.core
            .start_workflow(WorkflowStartParams {
                template_id: template.id,
                template_updated_at: None,
                cwd: self.project.path().to_string_lossy().into_owned(),
                task: Some(WorkflowTask::Shared("Add retries".into())),
                isolate_parallel: None,
            })
            .await
            .unwrap()
    }

    async fn wait(&self, run: &str, done: impl Fn(&WorkflowRun) -> bool) -> WorkflowRun {
        for _ in 0..250 {
            let current = self.core.workflow_run(run).unwrap();
            if done(&current) {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "run did not settle: {:#?}",
            self.core.workflow_run(run).unwrap()
        );
    }

    fn received(&self, step: &str) -> Vec<String> {
        self.script
            .lock()
            .unwrap()
            .received
            .get(step)
            .cloned()
            .unwrap_or_default()
    }
}

fn state<'r>(run: &'r WorkflowRun, step: &str) -> &'r WorkflowStepState {
    run.steps.iter().find(|s| s.step_id == step).unwrap()
}

fn is(status: WorkflowRunStatus) -> impl Fn(&WorkflowRun) -> bool {
    move |run| run.status == status
}

#[tokio::test]
async fn workflow_access_uses_the_step_project_and_keeps_explicit_choices() {
    let f = fixture_for(
        "codex",
        &[("Build", &[Some("built")]), ("Check", &[Some("checked")])],
    );
    let restricted = f.project.path().join("restricted");
    std::fs::create_dir(&restricted).unwrap();
    let other = f
        .core
        .offered_now("codex", restricted.to_str())
        .await
        .unwrap();
    assert_eq!(
        other
            .iter()
            .find(|o| o.id == "permissions")
            .unwrap()
            .current_value,
        ":read-only"
    );
    let mut build = agent("build", "Build", &["check"]);
    let mut check = agent("check", "Check", &[]);
    build.agent_id = Some("codex".into());
    check.agent_id = build.agent_id.clone();
    check.options = BTreeMap::from([
        ("sandbox".into(), "read-only".into()),
        ("approvalPolicy".into(), "on-request".into()),
    ]);
    let run = f
        .start(WorkflowTemplate {
            steps: vec![build, check],
            ..parallel_review(0)
        })
        .await;
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let script = f.script.lock().unwrap();
    let [build, check] = script.started_with.as_slice() else {
        panic!("expected two starts")
    };
    assert_eq!(build["permissions"], ":danger-full-access");
    assert_eq!(build["approvalPolicy"], "never");
    assert_eq!(check["sandbox"], "read-only");
    assert_eq!(check["approvalPolicy"], "on-request");
    assert!(!check.contains_key("permissions"));
}

#[tokio::test]
async fn workflow_rechecks_the_project_policy_and_never_guesses_codex_permissions() {
    for unavailable in [false, true] {
        let f = fixture_for("codex", &[("Build", &[Some("built")])]);
        let cached = f
            .core
            .offered_now("codex", f.project.path().to_str())
            .await
            .unwrap();
        assert_eq!(cached[0].current_value, ":danger-full-access");
        {
            let mut script = f.script.lock().unwrap();
            script.restricted = true;
            script.options_unavailable = unavailable;
        }
        let mut build = agent("build", "Build", &[]);
        build.agent_id = Some("codex".into());
        build
            .options
            .insert("approvalPolicy".into(), "on-request".into());
        let run = f
            .start(WorkflowTemplate {
                steps: vec![build],
                ..parallel_review(0)
            })
            .await;
        let run = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        let id = state(&run, "build").thread_id.as_deref().unwrap();
        let saved = f.core.home.saved_thread_options(id);
        assert_eq!(saved["approvalPolicy"], "on-request");
        assert_eq!(
            saved.get("permissions").map(String::as_str),
            (!unavailable).then_some(":read-only")
        );
        assert!(!saved.contains_key("sandbox"));
        let script = f.script.lock().unwrap();
        assert_eq!(script.started_with, [saved]);
    }
}

#[tokio::test]
async fn dormant_step_keeps_its_own_report_without_borrowing_a_new_threads_access() {
    let f = fixture_for("codex", &[]);
    let cwd = crate::files::directory(f.project.path()).unwrap();
    let step = crate::sessions::new_summary(
        "codex",
        "saved",
        "Build".into(),
        Some(cwd.to_string_lossy().into_owned()),
    );
    let offered = f.core.offered_now("codex", cwd.to_str()).await.unwrap();
    assert_eq!(offered[0].id, "permissions");
    assert!(!f.core.cached_thread_options(&step).0.options.is_empty());
    f.core
        .home
        .change_state(|state| {
            state.threads.entry(step.id.clone()).or_default().workflow = Some(WorkflowLink {
                run: "run".into(),
                step: "build".into(),
            });
        })
        .unwrap();
    let (cached, own) = f.core.cached_thread_options(&step);
    assert!(!own && cached.options.is_empty());
    let mut legacy = offered[0].clone();
    legacy.id = "sandbox".into();
    legacy.current_value = "read-only".into();
    legacy.choices.clear();
    f.core
        .store
        .set_thread_options(
            &step.id,
            f.core.detected_options_version("codex"),
            std::slice::from_ref(&legacy),
        )
        .unwrap();
    let (cached, own) = f.core.cached_thread_options(&step);
    assert!(own);
    assert_eq!(cached.options, [legacy]);
}

#[tokio::test]
async fn computer_grant_is_bound_to_the_workflow_step() {
    let f = fixture(&[("Build", &[None])]);
    f.core
        .computer_tools
        .listen("127.0.0.1:4777".parse().unwrap());
    let mut template = parallel_review(3);
    template.steps = vec![agent("build", "Build", &[])];
    let run = f.start(template).await;
    let run = f
        .wait(&run.id, |r| state(r, "build").thread_id.is_some())
        .await;
    let token = f.script.lock().unwrap().computers[0].clone();
    let grant = f.core.computer_tools.find(&token).unwrap();
    let reply = f
        .core
        .answer_computer(
            &grant,
            serde_json::json!({
                "id": 1, "method":"tools/call", "params":{"name":"session_status","arguments":{}}
            }),
        )
        .await
        .unwrap();
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("desktop_observe")
    );
    let id = state(&run, "build").thread_id.as_deref().unwrap();
    f.core
        .control_thread(id)
        .await
        .unwrap()
        .interrupt()
        .await
        .unwrap();
}

#[tokio::test]
async fn a_step_approval_resumes_the_same_turn_once() {
    let f = fixture(&[("Build", &[None])]);
    let mut template = parallel_review(3);
    template.steps = vec![agent("build", "Build", &[])];
    let run = f.start(template).await;
    let run = f
        .wait(&run.id, |r| state(r, "build").thread_id.is_some())
        .await;
    let id = state(&run, "build").thread_id.as_deref().unwrap();
    let thread = f.core.control_thread(id).await.unwrap();
    let native = thread.snapshot(Some(1)).thread.native_id;
    let sink = f.script.lock().unwrap().sinks[&native].clone();
    let turn = format!("{native}-1");
    let request = serde_json::from_value(serde_json::json!({
        "requestId":"command","title":"Approve command execution",
        "body":{"type":"permission","options":[{"id":"accept","label":"Allow once","kind":"allow_once"}]}
    })).unwrap();
    sink.send(SessionEvent::Item(draft(
        "approval",
        &turn,
        ItemKind::Request(request),
    )))
    .unwrap();
    f.wait(&run.id, |r| {
        state(r, "build").status == WorkflowStepStatus::AwaitingInput
    })
    .await;
    let respond = || {
        thread.respond_guarded(
            ThreadRespondParams {
                thread_id: id.into(),
                request_id: "command".into(),
                resolution: RequestResolution::Selected {
                    option_id: "accept".into(),
                },
            },
            None,
            "browser",
        )
    };
    respond().await.unwrap();
    assert_eq!(respond().await.unwrap_err().code, ErrorCode::NotFound);
    f.wait(&run.id, |r| {
        state(r, "build").status == WorkflowStepStatus::Running
    })
    .await;
    end_turn(&sink, &turn, "built");
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.received("Build").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_sends_back_only_the_named_steps_and_reuses_their_sessions() {
    let first = verdict(
        false,
        &[
            ("code", "Return the write error"),
            ("proto", "Add the failed state"),
        ],
    );
    let second = verdict(false, &[("code", "Cover the retry path")]);
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        ("Code", &[Some("code v1"), Some("code v2"), Some("code v3")]),
        ("Proto", &[Some("proto v1"), Some("proto v2")]),
        ("Review", &[Some(&first), Some(&second), Some(&pass)]),
    ]);
    let run = f.start(parallel_review(3)).await;
    let run = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;

    assert_eq!(state(&run, "code").rounds, 3);
    assert_eq!(state(&run, "proto").rounds, 2);
    assert_eq!(state(&run, "review").rounds, 3);
    assert_eq!(state(&run, "review").send_back_used, 2);
    assert_eq!(run.send_backs["review>code"], 2);
    assert_eq!(run.send_backs["review>proto"], 1);
    // One session per step: later rounds continue it.
    assert_eq!(f.script.lock().unwrap().sessions, 4);

    let code = f.received("Code");
    assert!(code[0].starts_with("[Workflow \"Flow\" · Step \"Code\"]"));
    assert!(code[0].contains("Add retries") && code[0].contains("plan"));
    assert!(code[1].contains("[Feedback from \"Review\" · 1/3]"));
    assert!(code[1].contains("Return the write error") && !code[1].contains("failed state"));
    assert!(code[2].contains("Cover the retry path"));
    let proto = f.received("Proto");
    assert!(proto[1].contains("Add the failed state") && !proto[1].contains("write error"));
    // The review ran again only after both steps it sent back had finished.
    let reviews = f.received("Review");
    assert!(reviews[1].contains("code v2") && reviews[1].contains("proto v2"));
    assert!(reviews[0].contains("```arco-review"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exhausted_limit_pauses_and_raising_it_resumes() {
    let fail = verdict(false, &[("code", "Still wrong")]);
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        // The second failing verdict waits for the raised limit, then sends Code back again.
        ("Code", &[Some("c1"), Some("c2"), Some("c3")]),
        ("Proto", &[Some("p1")]),
        ("Review", &[Some(&fail), Some(&fail), Some(&pass)]),
    ]);
    let gate = Arc::new(tokio::sync::Notify::new());
    f.script.lock().unwrap().start_gate = Some(gate.clone());
    let run = f.start(parallel_review(3)).await;
    let changed = f
        .core
        .set_workflow_limit(WorkflowSetLimitParams {
            run_version: None,
            run_id: run.id.clone(),
            step_id: "review".into(),
            limit: 1,
        })
        .unwrap();
    assert_eq!(changed.status, WorkflowRunStatus::Running);
    assert_eq!(engine::step_of(&changed, "review").send_back_limit, 1);
    gate.notify_one();
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].step_id, "review");
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    assert_eq!(state(&paused, "review").send_back_used, 1);
    assert_eq!(f.received("Code").len(), 2);

    let lowered = f.core.set_workflow_limit(WorkflowSetLimitParams {
        run_version: None,
        run_id: run.id.clone(),
        step_id: "review".into(),
        limit: 0,
    });
    assert!(lowered.is_err(), "a limit below the used count is refused");
    f.core
        .set_workflow_limit(WorkflowSetLimitParams {
            run_version: None,
            run_id: run.id.clone(),
            step_id: "review".into(),
            limit: 2,
        })
        .unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(state(&done, "review").send_back_used, 2);
    assert_eq!(engine::step_of(&done, "review").send_back_limit, 2);
    let templates = f.core.workflow_templates().unwrap();
    assert_eq!(templates.templates[0].steps[3].send_back_limit, 3);
    assert!(
        f.core
            .set_workflow_limit(WorkflowSetLimitParams {
                run_version: None,
                run_id: run.id,
                step_id: "review".into(),
                limit: 4,
            })
            .is_err()
    );
}

#[test]
fn a_manual_return_only_reschedules_the_selected_branch_even_after_raising_the_limit() {
    let mut run = new_run(parallel_review(0), "/repo".into(), None).unwrap();
    let mut m = Machine::new(&mut run, Lang::En);
    m.begin();
    for id in ["design", "code", "proto"] {
        m.started(id, format!("script:{id}"), false);
        m.completed(id, "ok");
    }
    m.started("review", "script:review".into(), false);
    m.effects.clear();
    m.completed("review", "missing verdict");
    let decide = |id: &str| WorkflowDecision::SendBackTo { target: id.into() };
    let unchanged = m.run.clone();
    assert!(m.decide("review", decide("design"), None, None).is_err());
    assert_eq!(*m.run, unchanged);
    m.decide("review", decide("proto"), Some("check types"), None)
        .unwrap();
    assert_eq!(m.run.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    m.set_limit("review", 1).unwrap();
    assert_eq!(m.effects.len(), 1);
    assert_eq!(m.run.send_backs["review>proto"], 1);
    assert!(!m.run.send_backs.contains_key("review>code"));
    assert_eq!(state(m.run, "code").status, WorkflowStepStatus::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn step_supplements_are_scoped_even_across_parallel_branches_and_retries() {
    let fail = verdict(false, &[("code", "improve")]);
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        ("Code", &[Some("1"), Some("2")]),
        ("Proto", &[Some("p")]),
        ("Review", &[Some(&fail), Some(&pass)]),
    ]);
    let template = parallel_review(3);
    f.core.save_workflow_template(template.clone()).unwrap();
    let params = WorkflowStartParams {
        template_id: template.id.clone(),
        template_updated_at: None,
        cwd: f.project.path().to_string_lossy().into_owned(),
        task: Some(WorkflowTask::Scoped {
            shared: Some("shared note".into()),
            steps: BTreeMap::from([
                ("code".into(), "code only".into()),
                ("proto".into(), "proto only".into()),
            ]),
        }),
        isolate_parallel: None,
    };
    let run = f.core.start_workflow(params).await.unwrap();
    let run = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(run.step_tasks.unwrap()["code"], "code only");
    assert_eq!(run.template.steps, template.steps);
    for name in ["Design", "Code", "Proto", "Review"] {
        for (n, message) in f.received(name).iter().enumerate() {
            assert_eq!(message.contains("shared note"), n == 0);
            assert_eq!(message.contains("code only"), n == 0 && name == "Code");
            assert_eq!(message.contains("proto only"), n == 0 && name == "Proto");
        }
    }
}

#[test]
fn invalid_supplement_targets_are_rejected() {
    let mut template = parallel_review(3);
    template.steps[3].kind = WorkflowStepKind::Human;
    for id in ["review", "unknown"] {
        let task = WorkflowTask::Scoped {
            shared: None,
            steps: BTreeMap::from([(id.into(), "test".into())]),
        };
        assert!(new_run(template.clone(), "/repo".into(), Some(task)).is_err());
    }
}

#[test]
fn running_review_uses_the_limit_at_verdict_time() {
    let mut run = new_run(parallel_review(3), "/repo".into(), None).unwrap();
    let mut m = Machine::new(&mut run, Lang::En);
    m.begin();
    for id in ["design", "code", "proto"] {
        m.started(id, format!("script:{id}"), false);
        m.completed(id, "ok");
    }
    m.started("review", "script:review".into(), false);
    m.effects.clear();
    m.set_limit("review", 0).unwrap();
    assert_eq!(state(m.run, "review").status, WorkflowStepStatus::Running);
    m.completed("review", &verdict(false, &[("code", "A"), ("proto", "B")]));
    assert!(m.effects.is_empty());
    assert_eq!(state(m.run, "review").send_back_used, 0);
    assert_eq!(m.run.attention[0].remedy, WorkflowRemedy::RaiseLimit);
    m.set_limit("review", 100).unwrap();
    assert_eq!(engine::step_of(m.run, "review").send_back_limit, 100);
    assert!(m.run.attention.is_empty());
    assert_eq!(m.effects.len(), 2);
    assert_eq!(state(m.run, "review").send_back_used, 1);
    assert_eq!(m.run.send_backs["review>code"], 1);
    assert_eq!(m.run.send_backs["review>proto"], 1);
    m.set_limit("review", 1).unwrap();
    assert_eq!(m.effects.len(), 2, "changing the limit must not resend");
    assert!(m.set_limit("review", 0).is_err());
    assert!(m.set_limit("review", 101).is_err());
    for limit in [0, 21, 99, 100] {
        assert!(check_shape(&parallel_review(limit)).is_ok());
    }
    assert!(check_shape(&parallel_review(101)).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_verdict_waits_for_a_decision() {
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        ("Code", &[Some("c1")]),
        ("Proto", &[Some("p1")]),
        ("Review", &[Some("Looks fine to me")]),
    ]);
    let run = f.start(parallel_review(3)).await;
    let paused = f.wait(&run.id, is(WorkflowRunStatus::NeedsAttention)).await;
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Decide);
    f.core
        .decide_workflow(WorkflowDecideParams {
            run_id: run.id.clone(),
            step_id: "review".into(),
            decision: WorkflowDecision::Approve,
            note: None,
            run_version: None,
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn human_send_back_without_a_target_is_not_an_approval() {
    let f = fixture(&[("Build", &[Some("built")])]);
    let human = WorkflowStep {
        kind: WorkflowStepKind::Human,
        agent_id: None,
        ..agent("confirm", "Confirm", &[])
    };
    let template = WorkflowTemplate {
        id: "human".into(),
        name: "Human".into(),
        start: Vec::new(),
        steps: vec![agent("build", "Build", &["confirm"]), human],
        updated_at: 0,
        team: None,
    };
    let run = f.start(template).await;
    f.wait(&run.id, |r| {
        state(r, "confirm").status == WorkflowStepStatus::AwaitingDecision
    })
    .await;
    let decide = |decision| WorkflowDecideParams {
        run_id: run.id.clone(),
        step_id: "confirm".into(),
        decision,
        note: Some("not yet".into()),
        run_version: None,
    };
    let paused = f
        .core
        .decide_workflow(decide(WorkflowDecision::SendBack))
        .unwrap();
    assert_eq!(paused.status, WorkflowRunStatus::NeedsAttention);
    assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Decide);
    let done = f
        .core
        .decide_workflow(decide(WorkflowDecision::Approve))
        .unwrap();
    assert_eq!(done.status, WorkflowRunStatus::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_step_pauses_the_run_and_continue_resumes_it() {
    let f = fixture(&[("Build", &[None, Some("built")])]);
    let template = WorkflowTemplate {
        id: "stop".into(),
        name: "Stop".into(),
        start: Vec::new(),
        steps: vec![agent("build", "Build", &[])],
        updated_at: 0,
        team: None,
    };
    let run = f.start(template).await;
    f.wait(&run.id, |r| {
        state(r, "build").status == WorkflowStepStatus::Running
    })
    .await;
    let params = WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "build".into(),
        not_delivered: None,
        run_version: None,
    };
    let stopped = f.core.stop_workflow_step(params.clone()).unwrap();
    assert_eq!(stopped.attention[0].remedy, WorkflowRemedy::Continue);
    f.wait(&run.id, |_| f.script.lock().unwrap().interrupts == 1)
        .await;
    f.core.resume_workflow_step(params).unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(state(&done, "build").result.as_deref(), Some("built"));
    assert!(f.received("Build")[1].contains("Please continue and finish this step."));
}

/// The user stops the session of a step and not the step. What they had queued there waits for their
/// own next message, so the instruction to go on passes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_session_goes_on_with_its_step_past_what_the_user_queued() {
    let f = fixture(&[("Build", &[None, Some("built")])]);
    let template = WorkflowTemplate {
        id: "stop".into(),
        name: "Stop".into(),
        start: Vec::new(),
        steps: vec![agent("build", "Build", &[])],
        updated_at: 0,
        team: None,
    };
    let run = f.start(template).await;
    let run = f
        .wait(&run.id, |r| {
            let step = state(r, "build");
            step.status == WorkflowStepStatus::Running && step.thread_id.is_some()
        })
        .await;
    let id = state(&run, "build").thread_id.as_deref().unwrap();
    let thread = f.core.thread(id).await.unwrap();
    let later = vec![ContentBlock::Text {
        text: "Then tag it".into(),
    }];
    let queue = Some(arco_proto::rpc::ThreadSendMode::Queue);
    thread.send(later, queue, None).await.unwrap();
    thread.interrupt().await.unwrap();
    f.wait(&run.id, |r| !r.attention.is_empty()).await;
    let params = WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "build".into(),
        not_delivered: None,
        run_version: None,
    };
    f.core.resume_workflow_step(params).unwrap();
    let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(state(&done, "build").result.as_deref(), Some("built"));
    assert_eq!(f.received("Build").len(), 2);
    assert_eq!(thread.snapshot(Some(1)).queue.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_workflow_holds_an_accepted_followup_for_the_user() {
    let f = fixture(&[("Design", &[None])]);
    let run = f.start(parallel_review(3)).await;
    let run = f
        .wait(&run.id, |r| state(r, "design").thread_id.is_some())
        .await;
    let id = state(&run, "design").thread_id.as_deref().unwrap();
    let thread = f.core.thread(id).await.unwrap();
    let content = vec![ContentBlock::Text {
        text: "manual followup".into(),
    }];
    thread
        .send(
            content.clone(),
            Some(arco_proto::rpc::ThreadSendMode::Queue),
            None,
        )
        .await
        .unwrap();
    f.core.stop_workflow(&run.id).unwrap();
    f.wait(&run.id, |_| f.script.lock().unwrap().interrupts == 1)
        .await;
    assert!(thread.queue_blocked());
    let error = thread
        .send(
            vec![ContentBlock::Text {
                text: "next".into(),
            }],
            None,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    assert!(thread.queue_blocked());
    let queued = thread.snapshot(Some(1)).queue;
    assert_eq!(queued.len(), 1);
    assert_eq!(*queued[0].content, content);
    assert_eq!(f.received("Design").len(), 1);
    thread.cancel_queued(&queued[0].id).await.unwrap();
    assert!(thread.snapshot(Some(1)).queue.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workflow_stop_and_turn_end_preserve_the_winning_queue_decision() {
    for stop_first in [true, false] {
        let f = fixture(&[("Design", &[None])]);
        let mut template = parallel_review(3);
        template.steps = vec![agent("design", "Design", &[])];
        let run = f.start(template).await;
        let run = f
            .wait(&run.id, |r| state(r, "design").thread_id.is_some())
            .await;
        let id = state(&run, "design").thread_id.as_deref().unwrap();
        let thread = f.core.thread(id).await.unwrap();
        let native = thread.snapshot(Some(1)).thread.native_id;
        let sink = f.script.lock().unwrap().sinks[&native].clone();
        let words = |s: &str| vec![ContentBlock::Text { text: s.into() }];
        thread
            .send(words("followup"), Some(ThreadSendMode::Queue), None)
            .await
            .unwrap();
        // Both the interrupt and automatic drain wait for the same pending operation.
        let operation = thread.operations.lock().await;
        if stop_first {
            f.core.stop_workflow(&run.id).unwrap();
        }
        end_turn(&sink, &format!("{native}-1"), "finished");
        f.wait(&run.id, |_| {
            thread.snapshot(Some(1)).thread.status == ThreadStatus::Idle
        })
        .await;
        if !stop_first {
            f.core.stop_workflow(&run.id).unwrap();
        }
        drop(operation);
        f.wait(&run.id, |_| {
            thread.queue_blocked() || !f.received("").is_empty()
        })
        .await;
        assert_eq!(thread.queue_blocked(), stop_first);
        if stop_first {
            assert!(f.received("").is_empty());
            thread.resume_stopped().await.unwrap();
        }
        f.wait(&run.id, |_| !f.received("").is_empty()).await;
        assert_eq!(f.received(""), ["followup"]);
        assert!(thread.snapshot(None).queue.is_empty());
        assert_eq!(f.script.lock().unwrap().interrupts, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_keeps_running_after_a_stop_is_shown_on_its_step() {
    let f = fixture(&[("Design", &[None])]);
    f.script.lock().unwrap().slow_stop = true;
    let run = f.start(parallel_review(3)).await;
    f.wait(&run.id, |r| state(r, "design").thread_id.is_some())
        .await;
    assert_eq!(
        f.core.stop_workflow(&run.id).unwrap().status,
        WorkflowRunStatus::Stopped
    );
    // The interrupt went out, and the session is still busy after the wait.
    let shown = f.wait(&run.id, |r| !r.attention.is_empty()).await;
    assert_eq!(shown.status, WorkflowRunStatus::Stopped);
    assert_eq!(state(&shown, "design").status, WorkflowStepStatus::Stopped);
    assert_eq!(shown.attention[0].step_id, "design");
    assert!(shown.attention[0].reason.contains("still be running"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_again_holds_input_queued_while_the_workflow_was_stopping() {
    let f = fixture(&[("Design", &[None])]);
    f.script.lock().unwrap().slow_stop = true;
    let run = f.start(parallel_review(3)).await;
    let run = f
        .wait(&run.id, |r| state(r, "design").thread_id.is_some())
        .await;
    let id = state(&run, "design").thread_id.as_deref().unwrap();
    let thread = f.core.thread(id).await.unwrap();
    f.core.stop_workflow(&run.id).unwrap();
    f.wait(&run.id, |_| f.script.lock().unwrap().interrupts == 1)
        .await;
    let input = vec![ContentBlock::Text {
        text: "followup".into(),
    }];
    thread
        .send(input, Some(ThreadSendMode::Queue), None)
        .await
        .unwrap();
    f.script.lock().unwrap().slow_stop = false;
    thread.interrupt().await.unwrap();
    f.wait(&run.id, |_| {
        thread.snapshot(Some(1)).thread.status == ThreadStatus::Idle
    })
    .await;
    assert!(thread.queue_blocked());
    assert!(f.received("").is_empty());
    thread.resume_stopped().await.unwrap();
    assert_eq!(f.received(""), ["followup"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_workflow_holds_late_unread_guidance_until_resume() {
    for queued in [false, true] {
        let f = fixture(&[("Design", &[None])]);
        let run = f.start(parallel_review(3)).await;
        let run = f
            .wait(&run.id, |r| state(r, "design").thread_id.is_some())
            .await;
        let id = state(&run, "design").thread_id.as_deref().unwrap();
        let thread = f.core.thread(id).await.unwrap();
        let native = thread.snapshot(Some(1)).thread.native_id;
        let sink = f.script.lock().unwrap().sinks[&native].clone();
        let turn = format!("{native}-1");
        let words = |s: &str| vec![ContentBlock::Text { text: s.into() }];
        let item = draft("guide", &turn, ItemKind::user(words("guidance")));
        sink.send(SessionEvent::Item(item)).unwrap();
        if queued {
            thread
                .send(words("later"), Some(ThreadSendMode::Queue), None)
                .await
                .unwrap();
        }
        f.core.stop_workflow(&run.id).unwrap();
        f.wait(&run.id, |_| f.script.lock().unwrap().interrupts == 1)
            .await;
        let end = ItemDraft::turn_end(&turn, StopReason::Cancelled, None, None, None);
        sink.send(SessionEvent::Item(end)).unwrap();
        sink.send(SessionEvent::Unread {
            item_id: "guide".into(),
        })
        .unwrap();
        f.wait(&run.id, |_| {
            thread.snapshot(Some(1)).queue.len() > usize::from(queued) || !f.received("").is_empty()
        })
        .await;
        assert!(thread.queue_blocked());
        assert!(f.received("").is_empty());
        assert_eq!(
            thread
                .send(words("next"), None, None)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
        thread.resume_stopped().await.unwrap();
        assert_eq!(f.received(""), ["guidance"]);
        let remaining = thread.snapshot(Some(1)).queue;
        assert_eq!(remaining.len(), usize::from(queued));
        if queued {
            assert_eq!(*remaining[0].content, words("later"));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_send_after_stop_keeps_late_guidance_on_hold() {
    for during in [true, false] {
        let f = fixture(&[("Design", &[None])]);
        let mut template = parallel_review(3);
        template.steps = vec![agent("design", "Design", &[])];
        let run = f.start(template).await;
        let run = f
            .wait(&run.id, |r| state(r, "design").thread_id.is_some())
            .await;
        let id = state(&run, "design").thread_id.as_deref().unwrap();
        let thread = f.core.thread(id).await.unwrap();
        let native = thread.snapshot(Some(1)).thread.native_id;
        let sink = f.script.lock().unwrap().sinks[&native].clone();
        let words = |text: &str| vec![ContentBlock::Text { text: text.into() }];
        let item = draft(
            "guide",
            &format!("{native}-1"),
            ItemKind::user(words("guidance")),
        );
        sink.send(SessionEvent::Item(item)).unwrap();
        f.core.stop_workflow(&run.id).unwrap();
        f.wait(&run.id, |_| {
            f.script.lock().unwrap().interrupts == 1
                && thread.snapshot(Some(1)).thread.status == ThreadStatus::Idle
        })
        .await;

        let gate = Arc::new(tokio::sync::Notify::new());
        f.script.lock().unwrap().refuse_next = Some(gate.clone());
        let target = thread.clone();
        let send = tokio::spawn(async move { target.send(words("next"), None, None).await });
        f.wait(&run.id, |_| f.script.lock().unwrap().refuse_next.is_none())
            .await;
        let unread = || {
            sink.send(SessionEvent::Unread {
                item_id: "guide".into(),
            })
            .unwrap()
        };
        if during {
            unread();
            f.wait(&run.id, |_| !thread.snapshot(Some(1)).queue.is_empty())
                .await;
        }
        gate.notify_one();
        assert_eq!(send.await.unwrap().unwrap_err().code, ErrorCode::BadRequest);
        if !during {
            unread();
            f.wait(&run.id, |_| {
                thread.queue_blocked() || !f.received("").is_empty()
            })
            .await;
        }
        assert!(thread.queue_blocked());
        assert!(f.received("").is_empty());
        thread.resume_stopped().await.unwrap();
        assert_eq!(f.received(""), ["guidance"]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_before_start_returns_interrupts_the_late_session() {
    let f = fixture(&[("Design", &[None])]);
    let gate = Arc::new(tokio::sync::Notify::new());
    f.script.lock().unwrap().start_gate = Some(gate.clone());
    let run = f.start(parallel_review(3)).await;
    f.wait(&run.id, |_| f.script.lock().unwrap().sessions == 1)
        .await;
    let stopped = f.core.stop_workflow(&run.id).unwrap();
    assert_eq!(stopped.status, WorkflowRunStatus::Stopped);
    gate.notify_one();
    let final_state = f
        .wait(&run.id, |_| f.script.lock().unwrap().interrupts == 1)
        .await;
    assert_eq!(final_state.status, WorkflowRunStatus::Stopped);
    assert!(state(&final_state, "design").thread_id.is_some());
    assert_eq!(f.script.lock().unwrap().sessions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_run_interrupts_every_active_step() {
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        ("Code", &[None]),
        ("Proto", &[None]),
    ]);
    let run = f.start(parallel_review(3)).await;
    f.wait(&run.id, |r| {
        ["code", "proto"]
            .iter()
            .all(|s| state(r, s).status == WorkflowStepStatus::Running)
    })
    .await;
    let stopped = f.core.stop_workflow(&run.id).unwrap();
    assert_eq!(stopped.status, WorkflowRunStatus::Stopped);
    assert_eq!(state(&stopped, "code").status, WorkflowStepStatus::Stopped);
    assert_eq!(
        state(&stopped, "review").status,
        WorkflowStepStatus::Pending
    );
    f.wait(&run.id, |_| f.script.lock().unwrap().interrupts == 2)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn step_sessions_are_listed_under_their_run() {
    let pass = verdict(true, &[]);
    let f = fixture(&[
        ("Design", &[Some("plan")]),
        ("Code", &[Some("c1")]),
        ("Proto", &[Some("p1")]),
        ("Review", &[Some(&pass)]),
    ]);
    let run = f.start(parallel_review(3)).await;
    let run = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let ids: Vec<String> = run
        .steps
        .iter()
        .filter_map(|s| s.thread_id.clone())
        .collect();
    assert_eq!(ids.len(), 4);
    let listed = |params: ThreadsListParams| -> Vec<String> {
        let mut ids: Vec<_> = f
            .core
            .threads(params)
            .unwrap()
            .threads
            .into_iter()
            .map(|t| t.id)
            .collect();
        ids.sort();
        ids
    };
    let under_run = ThreadsListParams {
        parent_id: Some(parent_id(&run.id)),
        ..Default::default()
    };
    for _ in 0..100 {
        if listed(under_run.clone()).len() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut expected = ids.clone();
    expected.sort();
    assert_eq!(listed(under_run), expected);
    assert!(
        listed(ThreadsListParams::default()).is_empty(),
        "steps stay out of the root list"
    );
    let summary = f.core.overlay(f.core.store.get(&ids[0]).unwrap().unwrap());
    assert_eq!(summary.parent.unwrap().thread_id, parent_id(&run.id));
    assert_eq!(summary.title, "Design · Flow");
}

#[test]
fn templates_are_checked_before_they_are_saved() {
    let f = fixture(&[]);
    let mut cycle = parallel_review(3);
    cycle.steps[3].next = vec!["design".into()];
    assert!(f.core.save_workflow_template(cycle).is_err());
    let mut unreachable = parallel_review(3);
    unreachable.start = vec!["code".into()];
    assert!(f.core.save_workflow_template(unreachable).is_err());
    let mut policy = parallel_review(3);
    policy.steps[1].agent_id = Some("antigravity".into());
    let refused = f.core.save_workflow_template(policy).unwrap_err();
    assert!(refused.message.contains("docs/agents/antigravity.md"));
    let mut path = parallel_review(3);
    path.id = "../escape".into();
    assert!(f.core.save_workflow_template(path).is_err());
    assert!(f.core.save_workflow_template(parallel_review(3)).is_ok());
}

#[tokio::test]
async fn outdated_confirmation_and_removed_projects_cannot_launch_or_receive_updates() {
    let f = fixture(&[]);
    let cwd = f.project.path().to_string_lossy().into_owned();
    let t = f.core.save_workflow_template(parallel_review(3)).unwrap();
    let mut revision = parallel_review(4);
    revision.updated_at = t.updated_at;
    let newer = f.core.save_workflow_template(revision).unwrap();
    assert!(newer.updated_at > t.updated_at);
    assert!(f.core.save_workflow_template(t.clone()).is_err());
    assert!(f.core.save_workflow_template(parallel_review(1)).is_err());
    assert_eq!(f.core.workflow_templates().unwrap().templates, [newer]);
    let result = f
        .core
        .start_workflow(WorkflowStartParams {
            template_id: t.id,
            template_updated_at: Some(t.updated_at),
            cwd: cwd.clone(),
            task: None,
            isolate_parallel: None,
        })
        .await;
    assert!(result.is_err());
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}

#[tokio::test]
async fn workflow_respects_trailing_spaces_in_the_authorized_directory() {
    let f = fixture(&[("Design", &[None])]);
    let name = if cfg!(windows) {
        "project\u{3000}"
    } else {
        "project "
    };
    let path = f.project.path().join(name);
    std::fs::create_dir(&path).unwrap();
    std::fs::create_dir(f.project.path().join("project")).unwrap();
    let template = f.core.save_workflow_template(parallel_review(3)).unwrap();
    let run = f
        .core
        .start_workflow(WorkflowStartParams {
            template_id: template.id,
            template_updated_at: Some(template.updated_at),
            cwd: path.to_string_lossy().into_owned(),
            task: None,
            isolate_parallel: None,
        })
        .await
        .unwrap();
    assert_eq!(Path::new(&run.cwd), files::directory(&path).unwrap());
    f.core.stop_workflow(&run.id).unwrap();
}

#[test]
fn a_restart_pauses_running_steps_without_resending() {
    let mut run = new_run(parallel_review(3), "/repo".into(), None).unwrap();
    let mut machine = Machine::new(&mut run, Lang::En);
    machine.begin();
    let effects = std::mem::take(&mut machine.effects);
    assert!(matches!(&effects[..], [Effect::Start { step, .. }] if step == "design"));
    machine.started("design", "script:session-1".into(), false);
    machine.restore();
    machine.refresh();
    assert!(machine.effects.is_empty(), "a restart never resends");
    assert_eq!(run.status, WorkflowRunStatus::NeedsAttention);
    assert_eq!(run.attention[0].remedy, WorkflowRemedy::Continue);
}

#[test]
fn a_merge_starts_once_and_waits_for_steps_reset_by_a_send_back() {
    let mut template = parallel_review(3);
    // Code feeds Proto as well, so a send-back to Code must make the review wait for Proto.
    template.steps[1].next = vec!["proto".into(), "review".into()];
    template.steps[0].next = vec!["code".into()];
    let mut run = new_run(template, "/repo".into(), None).unwrap();
    let mut machine = Machine::new(&mut run, Lang::En);
    machine.begin();
    for (step, thread) in [("design", "t1"), ("code", "t2")] {
        machine.started(step, thread.into(), false);
        machine.completed(step, "ok");
    }
    machine.started("proto", "t3".into(), false);
    machine.completed("proto", "ok");
    machine.started("review", "t4".into(), false);
    machine.effects.clear();
    machine.completed("review", &verdict(false, &[("code", "fix")]));
    assert!(matches!(&machine.effects[..], [Effect::Send { step, .. }] if step == "code"));
    machine.effects.clear();
    machine.completed("code", "fixed");
    // Proto runs again; the review does not start on Proto's old result.
    assert!(matches!(&machine.effects[..], [Effect::Send { step, .. }] if step == "proto"));
    machine.effects.clear();
    machine.completed("proto", "again");
    assert!(matches!(&machine.effects[..], [Effect::Send { step, .. }] if step == "review"));
}

#[test]
fn verdicts_name_the_steps_their_comments_are_for() {
    let targets = vec!["code".to_owned(), "proto".to_owned()];
    assert_eq!(
        texts::parse_verdict(&verdict(true, &[]), &targets),
        Verdict::Pass
    );
    assert_eq!(
        texts::parse_verdict("no block", &targets),
        Verdict::Unreadable
    );
    assert_eq!(
        texts::parse_verdict(&verdict(false, &[("proto", "a"), ("other", "b")]), &targets),
        Verdict::Unreadable
    );
    let all = texts::parse_verdict(&verdict(false, &[]), &targets);
    assert_eq!(all, Verdict::Unreadable);
    assert_eq!(
        texts::parse_verdict(&(verdict(true, &[]) + "\nCorrection"), &targets),
        Verdict::Unreadable
    );
    assert_eq!(
        texts::parse_verdict(&verdict(true, &[("code", "fix")]), &targets),
        Verdict::Unreadable
    );
}

#[test]
fn stopped_decisions_and_invalid_steps_never_dispatch() {
    let mut template = parallel_review(3);
    template.steps[0].kind = WorkflowStepKind::Human;
    let mut run = new_run(template, "/repo".into(), None).unwrap();
    let mut m = Machine::new(&mut run, Lang::En);
    m.begin();
    assert!(
        m.decide("missing", WorkflowDecision::Approve, None, None)
            .is_err()
    );
    assert!(m.stop_step("missing").is_err());
    assert!(m.resume("missing", false, None).is_err());
    assert!(m.set_limit("missing", 1).is_err());
    m.stop();
    assert!(
        m.decide("design", WorkflowDecision::Approve, None, None)
            .is_err()
    );
    assert!(m.effects.is_empty());
    assert_eq!(state(&run, "design").status, WorkflowStepStatus::Stopped);
}

#[test]
fn explicit_starts_must_cover_all_roots() {
    let mut t = parallel_review(3);
    t.steps.remove(0);
    check_shape(&t).unwrap();
    t.start = vec!["proto".into(), "proto".into()];
    assert!(check_shape(&t).is_err());
    t.start = vec!["proto".into(), "code".into()];
    check_shape(&t).unwrap();
    t.start.push("review".into());
    assert!(check_shape(&t).is_err());
}

#[test]
fn validate_edges_and_isolate_nested_branches() {
    let mut t = parallel_review(3);
    t.start = vec!["design".into(), "review".into()];
    assert!(check_shape(&t).is_err());
    t.start.clear();
    t.steps[3].send_back = vec!["review".into()];
    assert!(check_shape(&t).is_err());
    t.steps[3].send_back.clear();
    t.steps[1].next = vec!["a".into()];
    t.steps[2].next = vec!["b".into()];
    t.steps.push(agent("a", "A", &["review"]));
    t.steps.push(agent("b", "B", &["review"]));
    check_shape(&t).unwrap();
    let run = new_run(t, ".".into(), None).unwrap();
    assert_eq!(parallel_steps(&run), ["code", "proto", "a", "b"]);
}

#[tokio::test]
async fn detached_branches_keep_their_own_edits() {
    let f = fixture(&[]);
    let dir = f.project.path();
    for args in [
        vec!["init", "-q"],
        vec!["commit", "-q", "--allow-empty", "-m", "fixture"],
    ] {
        let result = std::process::Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let mut t = parallel_review(3);
    t.steps[1].next = vec!["a".into()];
    t.steps[2].next = vec!["b".into()];
    t.steps.push(agent("a", "A", &["review"]));
    t.steps.push(agent("b", "B", &["review"]));
    let mut run = new_run(t, dir.to_string_lossy().into_owned(), None).unwrap();
    f.core.isolate_parallel(&mut run).await.unwrap();
    let path = |id| Path::new(state(&run, id).cwd.as_ref().unwrap()).join("probe");
    std::fs::write(path("code"), "a").unwrap();
    assert_eq!(std::fs::read_to_string(path("a")).unwrap(), "a");
    assert!(!path("b").exists() && !dir.join("probe").exists());
    assert_eq!(path("b"), path("proto"));
}

#[tokio::test]
async fn history_pages_and_restart_use_the_run_file() {
    let f = fixture(&[]);
    let mut t = parallel_review(3);
    t.steps[0].kind = WorkflowStepKind::Human;
    let first = f.start(t).await;
    let second = f.start(first.template.clone()).await;
    let page = |before_id| {
        f.core
            .workflow_runs(WorkflowRunsParams {
                limit: Some(1),
                before_id,
                ..Default::default()
            })
            .unwrap()
    };
    let one = page(None);
    let two = page(one.next_before.clone());
    assert!(one.next_before.is_some() && two.next_before.is_none());
    assert_ne!(one.runs[0].id, two.runs[0].id);
    let mut saved = first;
    saved.steps[0].status = WorkflowStepStatus::Queued;
    store::save(&f.core.home, store::RUNS, &saved.id, &saved).unwrap();
    let restored = f.core.workflow_run(&saved.id).unwrap();
    assert_eq!(restored.steps[0].status, WorkflowStepStatus::NeedsAttention);
    assert_eq!(restored, f.core.workflow_run(&saved.id).unwrap());
    assert_eq!(second, f.core.workflow_run(&second.id).unwrap());
    assert!(f.core.workflows.book.lock().unwrap().jobs.is_empty());
}

#[test]
fn serial_targets_wait_and_unrelated_steps_stay_done() {
    let mut t = parallel_review(3);
    t.steps[0].next = vec!["code".into()];
    t.steps[1].next = vec!["proto".into(), "other".into()];
    t.steps.push(agent("other", "Other", &[]));
    let mut run = new_run(t, ".".into(), None).unwrap();
    let mut m = Machine::new(&mut run, Lang::En);
    m.begin();
    for id in ["design", "code", "other", "proto"] {
        m.started(id, id.into(), false);
        m.completed(id, "v1");
    }
    m.started("review", "review".into(), false);
    m.effects.clear();
    m.completed(
        "review",
        &verdict(false, &[("code", "fix"), ("proto", "change")]),
    );
    assert!(matches!(&m.effects[..],[Effect::Send{step,..}] if step=="code"));
    m.effects.clear();
    m.delivery_failed("code", "rejected", false);
    m.resume("code", false, None).unwrap();
    assert!(matches!(&m.effects[..],[Effect::Send{text,..}] if text.contains("fix")));
    m.effects.clear();
    m.completed("code", "v2");
    assert!(
        matches!(&m.effects[..],[Effect::Send{step,text,..}] if step=="proto" && text.contains("v2"))
    );
}

#[test]
fn concurrent_reviews_wait_for_the_second_revision() {
    let mut t = parallel_review(3);
    t.steps = vec![
        agent("a", "A", &["r1", "r2"]),
        review("r1", "R1", &["a"], 3),
        review("r2", "R2", &["a"], 3),
    ];
    let mut run = new_run(t, ".".into(), None).unwrap();
    let mut m = Machine::new(&mut run, Lang::En);
    m.begin();
    m.started("a", "a".into(), false);
    m.completed("a", "v1");
    m.started("r1", "r1".into(), false);
    m.started("r2", "r2".into(), false);
    m.effects.clear();
    m.completed("r1", &verdict(false, &[("a", "fix1")]));
    m.sent("a", false);
    m.completed("r2", &verdict(false, &[("a", "fix2")]));
    assert_eq!(m.effects.len(), 1);
    m.effects.clear();
    m.completed("a", "fixed 1");
    assert!(
        matches!(&m.effects[..],[Effect::Send{step,text,..}] if step=="a" && text.contains("fix2"))
    );
    m.effects.clear();
    m.completed("a", "fixed 2");
    assert_eq!(m.effects.len(), 2);
}

#[test]
fn resume_cannot_exceed_the_hard_limit() {
    let mut run = new_run(parallel_review(MAX_LIMIT), ".".into(), None).unwrap();
    run.steps[3].send_back_used = MAX_LIMIT;
    let mut m = Machine::new(&mut run, Lang::En);
    m.attention("review", WorkflowRemedy::RaiseLimit, "limit".into());
    assert!(m.resume("review", false, None).is_err());
    assert!(m.effects.is_empty());
}

#[tokio::test]
async fn failed_write_never_dispatches_a_turn() {
    let f = fixture(&[]);
    let mut t = parallel_review(3);
    t.steps[0].kind = WorkflowStepKind::Human;
    let run = f.start(t).await;
    let file = f
        .core
        .home
        .workflows_dir(store::RUNS)
        .unwrap()
        .join(format!("{}.json", run.id));
    // An existing directory cannot be atomically replaced by a file.
    let mut book = f.core.workflows.book.lock().unwrap();
    let mut copy = run.clone();
    let mut m = Machine::new(&mut copy, Lang::En);
    m.decide("design", WorkflowDecision::Approve, None, None)
        .unwrap();
    let effects = m.effects;
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(f.core.commit_run(&mut book, copy, effects).is_err());
    assert!(book.jobs.is_empty());
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}

/// Puts a directory in the place of a file, which no save can replace.
fn block(file: &Path) {
    std::fs::rename(file, file.with_extension("kept")).unwrap();
    std::fs::create_dir(file).unwrap();
}

/// Brings the file back as it was before the saves failed.
fn unblock(file: &Path) {
    std::fs::remove_dir(file).unwrap();
    std::fs::rename(file.with_extension("kept"), file).unwrap();
}

impl Fixture {
    fn run_file(&self, run: &str) -> std::path::PathBuf {
        let runs = self.core.home.workflows_dir(store::RUNS).unwrap();
        runs.join(format!("{run}.json"))
    }

    /// Waits until no driver holds a session of the run any more.
    async fn settled(&self) {
        for _ in 0..250 {
            if self.core.workflows.book.lock().unwrap().jobs.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("a driver did not end");
    }
}

fn build_and_ship() -> WorkflowTemplate {
    WorkflowTemplate {
        id: "ship".into(),
        name: "Ship".into(),
        start: Vec::new(),
        steps: vec![
            agent("build", "Build", &["ship"]),
            agent("ship", "Ship", &[]),
        ],
        updated_at: 0,
        team: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_session_that_was_not_saved_is_continued_and_not_started_again() {
    for only_link in [false, true] {
        let f = fixture(&[
            ("Build", &[None, Some("built")]),
            ("Ship", &[Some("shipped")]),
        ]);
        let gate = Arc::new(tokio::sync::Notify::new());
        f.script.lock().unwrap().start_gate = Some(gate.clone());
        let run = f.start(build_and_ship()).await;
        f.wait(&run.id, |_| f.received("Build").len() == 1).await;
        // The agent has the task. Only now saving begins to fail.
        let file = if only_link {
            f._home.path().join("arco").join("state.json")
        } else {
            f.run_file(&run.id)
        };
        block(&file);
        gate.notify_one();
        let paused = f.wait(&run.id, |r| !r.attention.is_empty()).await;
        assert_eq!(paused.attention[0].remedy, WorkflowRemedy::Continue);
        let thread = state(&paused, "build").thread_id.clone();
        assert!(thread.is_some(), "the session that has the task is known");
        assert_eq!(state(&paused, "ship").status, WorkflowStepStatus::Pending);
        f.settled().await;
        let params = WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "build".into(),
            not_delivered: None,
            run_version: None,
        };
        if only_link {
            let saved: WorkflowRun = store::load(&f.core.home, store::RUNS, &run.id)
                .unwrap()
                .unwrap();
            assert_eq!(state(&saved, "build").thread_id, thread);
        } else {
            assert!(f.core.resume_workflow_step(params.clone()).is_err());
            assert_eq!(f.received("Build").len(), 1, "nothing goes out unsaved");
        }
        unblock(&file);
        f.core.resume_workflow_step(params).unwrap();
        let done = f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
        assert_eq!(state(&done, "build").thread_id, thread);
        let received = f.received("Build");
        assert_eq!(received.len(), 2);
        assert!(received[0].contains("Do Build"));
        assert!(received[1].contains("Please continue and finish this step."));
        assert_eq!(f.received("Ship").len(), 1);
        assert_eq!(f.script.lock().unwrap().sessions, 2);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feedback_that_was_sent_but_not_saved_is_not_sent_again() {
    let (fail, pass) = (
        verdict(false, &[("build", "Fix the typo")]),
        verdict(true, &[]),
    );
    let f = fixture(&[
        ("Build", &[Some("v1"), None, Some("v2")]),
        ("Review", &[Some(&fail), Some(&pass)]),
    ]);
    let gate = Arc::new(tokio::sync::Notify::new());
    f.script.lock().unwrap().send_gate = Some(gate.clone());
    let template = WorkflowTemplate {
        steps: vec![
            agent("build", "Build", &["review"]),
            review("review", "Review", &["build"], 3),
        ],
        ..build_and_ship()
    };
    let run = f.start(template).await;
    f.wait(&run.id, |_| f.received("Build").len() == 2).await;
    let file = f.run_file(&run.id);
    block(&file);
    gate.notify_one();
    let paused = f.wait(&run.id, |r| !r.attention.is_empty()).await;
    assert_eq!(state(&paused, "build").pending_message, None);
    f.settled().await;
    unblock(&file);
    f.core
        .resume_workflow_step(WorkflowStepParams {
            run_id: run.id.clone(),
            step_id: "build".into(),
            not_delivered: None,
            run_version: None,
        })
        .unwrap();
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    let received = f.received("Build");
    assert_eq!(received.len(), 3);
    let with_feedback = received.iter().filter(|text| text.contains("Fix the typo"));
    assert_eq!(with_feedback.count(), 1);
    assert!(received[2].contains("Please continue and finish this step."));
    assert_eq!(f.script.lock().unwrap().sessions, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_start_that_was_not_saved_after_a_stop_is_not_repeated() {
    let f = fixture(&[
        ("Build", &[None, Some("built")]),
        ("Ship", &[Some("shipped")]),
    ]);
    let gate = Arc::new(tokio::sync::Notify::new());
    f.script.lock().unwrap().start_gate = Some(gate.clone());
    let run = f.start(build_and_ship()).await;
    f.wait(&run.id, |_| f.received("Build").len() == 1).await;
    let params = WorkflowStepParams {
        run_id: run.id.clone(),
        step_id: "build".into(),
        not_delivered: None,
        run_version: None,
    };
    f.core.stop_workflow_step(params.clone()).unwrap();
    let file = f.run_file(&run.id);
    block(&file);
    gate.notify_one();
    f.settled().await;
    unblock(&file);
    let resumed = f.core.resume_workflow_step(params).unwrap();
    assert!(state(&resumed, "build").thread_id.is_some());
    f.wait(&run.id, is(WorkflowRunStatus::Done)).await;
    assert_eq!(f.received("Build").len(), 2);
    assert_eq!(f.script.lock().unwrap().sessions, 2);
}

#[tokio::test]
async fn a_restart_finds_the_session_that_only_its_link_names() {
    let f = fixture(&[]);
    let mut t = parallel_review(3);
    t.steps[0].kind = WorkflowStepKind::Human;
    let mut saved = f.start(t).await;
    saved.steps[1].status = WorkflowStepStatus::Queued;
    store::save(&f.core.home, store::RUNS, &saved.id, &saved).unwrap();
    f.core
        .link_step(&saved.id, "code", "script:session-1")
        .unwrap();
    let restored = f.core.workflow_run(&saved.id).unwrap();
    assert_eq!(
        state(&restored, "code").status,
        WorkflowStepStatus::NeedsAttention
    );
    let resumed = f
        .core
        .resume_workflow_step(WorkflowStepParams {
            run_id: saved.id,
            step_id: "code".into(),
            not_delivered: None,
            run_version: None,
        })
        .unwrap();
    assert_eq!(
        state(&resumed, "code").thread_id.as_deref(),
        Some("script:session-1")
    );
    f.settled().await;
    assert_eq!(f.script.lock().unwrap().sessions, 0);
}
