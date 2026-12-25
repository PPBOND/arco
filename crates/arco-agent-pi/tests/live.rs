//! The real Pi with the user's own sign-in. Opt in with `-- --ignored --nocapture`. It sends two
//! tiny prompts to a small model and keeps its session files out of the user's folder.
//! `ARCO_PI` names the program and `ARCO_PI_MODEL` a model as `provider/id`.

use std::{collections::BTreeMap, env, path::PathBuf, sync::Arc, time::Duration};

use arco_agent_api::{Agent, Session, SessionEvent, StartRequest, process::SpawnSpec};
use arco_agent_pi::{PiAgent, Services};
use arco_proto::{
    ACCESS_OPTION, ConfigCategory, ContentBlock, ItemKind, RequestResolution, StopReason,
    ThreadStatus, ToolStatus,
};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

fn program() -> PathBuf {
    let name = if cfg!(windows) { "pi.cmd" } else { "pi" };
    env::var_os("ARCO_PI")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let path = env::var_os("PATH").unwrap();
            let found = env::split_paths(&path).map(|folder| folder.join(name));
            found.into_iter().find(|path| path.is_file()).expect("pi")
        })
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text { text: text.into() }]
}

async fn turn(events: &mut UnboundedReceiver<SessionEvent>) -> Vec<SessionEvent> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(120), events.recv());
        let event = event.await.expect("Pi answers").expect("Pi runs");
        let done = matches!(
            event,
            SessionEvent::Status(ThreadStatus::Idle | ThreadStatus::Error)
        );
        seen.push(event);
        if done {
            return seen;
        }
    }
}

fn ended(events: &[SessionEvent]) -> Option<StopReason> {
    events.iter().rev().find_map(|event| match event {
        SessionEvent::Item(item) => match item.kind {
            ItemKind::TurnEnd { stop_reason, .. } => Some(stop_reason),
            _ => None,
        },
        _ => None,
    })
}

#[tokio::test]
#[ignore = "uses the installed Pi and its sign-in"]
async fn a_conversation_reads_back_as_it_was_shown() {
    let root = std::path::absolute("../../.orchestra/pi-live").unwrap();
    let work = root.join("work");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&work).unwrap();
    let sessions = root.join("sessions");
    let mut spec = SpawnSpec::new(program());
    spec.args
        .extend(["--session-dir".into(), sessions.clone().into()]);
    let agent = PiAgent::new(spec, sessions);
    println!("version {:?}", agent.info().await.version);
    let started = std::time::Instant::now();
    let options = agent.options(Some(&work), &BTreeMap::new()).await.unwrap();
    println!("options in {:?}", started.elapsed());
    let models = options
        .options
        .iter()
        .find(|option| option.category == ConfigCategory::Model)
        .expect("Pi has a model");
    let wanted = env::var("ARCO_PI_MODEL").unwrap_or_else(|_| {
        let small = |value: &str| {
            ["haiku", "mini", "flash", "luna"]
                .iter()
                .any(|s| value.contains(s))
        };
        let mut values = models.choices.iter().map(|choice| choice.value.clone());
        values
            .find(|value| small(value))
            .unwrap_or(models.current_value.clone())
    });
    println!("{} models, using {wanted}", models.choices.len());

    let (sink, mut events) = unbounded_channel();
    let request = StartRequest {
        cwd: work.clone(),
        content: text("Run `echo arco-live` in the shell, then answer with the single word done."),
        options: BTreeMap::from([("model".to_owned(), wanted)]),
    };
    let session: Arc<dyn Session> = agent.start(request, sink).await.unwrap();
    let id = session.native_id().to_owned();
    let seen = turn(&mut events).await;
    assert_eq!(ended(&seen), Some(StopReason::EndTurn), "{seen:#?}");
    session
        .send(text("Reply with the single word again."))
        .await
        .unwrap();
    assert_eq!(ended(&turn(&mut events).await), Some(StopReason::EndTurn));
    session.detach().await;

    let stored = agent.read(&id, None).await.unwrap();
    for item in &stored.items {
        println!("{} {:?}", item.id, item.turn_id);
    }
    let shell = stored.items.iter().find_map(|item| match &item.kind {
        ItemKind::ToolCall(tool) => Some((item.id.clone(), tool.status)),
        _ => None,
    });
    let (shell, status) = shell.expect("Pi ran the command");
    assert_eq!(status, ToolStatus::Completed);
    // What was streamed and what is read later are the same items.
    assert!(
        seen.iter()
            .any(|event| matches!(event, SessionEvent::Item(item) if item.id == shell))
    );
    let ends = stored
        .items
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::TurnEnd { .. }));
    assert_eq!(ends.count(), 2);

    let (sink, mut events) = unbounded_channel();
    let session = agent.attach(&id, Some(&work), sink).await.unwrap();
    assert_eq!(session.native_id(), id);
    session
        .send(text("Count to three hundred, one number per line."))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    session.interrupt().await.unwrap();
    assert_eq!(ended(&turn(&mut events).await), Some(StopReason::Cancelled));
    agent.shutdown().await;
}

/// Needs `ARCO_PI_MODEL`. The model has to run the command it is asked to run.
#[tokio::test]
#[ignore = "uses the installed Pi and its sign-in"]
async fn a_command_waits_for_the_user() {
    let Ok(model) = env::var("ARCO_PI_MODEL") else {
        return;
    };
    let root = std::path::absolute("../../.orchestra/pi-live-access").unwrap();
    let work = root.join("work");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&work).unwrap();
    let sessions = root.join("sessions");
    let mut spec = SpawnSpec::new(program());
    spec.args
        .extend(["--session-dir".into(), sessions.clone().into()]);
    let services = Services::new(Vec::new(), root.join("arco"), Arc::new(|_| None));
    let agent = PiAgent::new(spec, sessions).with_services(services);
    let (sink, mut events) = unbounded_channel();
    let request = StartRequest {
        cwd: work.clone(),
        content: text("Run `echo arco-live` in the shell, then answer with the single word done."),
        options: BTreeMap::from([
            ("model".to_owned(), model),
            (ACCESS_OPTION.to_owned(), "ask".to_owned()),
        ]),
    };
    let session: Arc<dyn Session> = agent.start(request, sink).await.unwrap();
    for (answer, ran) in [("deny", false), ("allow", true)] {
        let mut seen = Vec::new();
        let asked = loop {
            let event = tokio::time::timeout(Duration::from_secs(120), events.recv());
            let event = event.await.expect("Pi answers").expect("Pi runs");
            let request = match &event {
                SessionEvent::Item(item) => match &item.kind {
                    ItemKind::Request(request) => Some(request.clone()),
                    _ => None,
                },
                _ => None,
            };
            seen.push(event);
            if let Some(request) = request {
                break request;
            }
        };
        println!("{answer}: {:?}", asked.detail);
        assert_eq!(asked.detail.as_deref(), Some("echo arco-live"));
        let option_id = answer.into();
        let choice = RequestResolution::Selected { option_id };
        session.respond(&asked.request_id, choice).await.unwrap();
        seen.extend(turn(&mut events).await);
        let status = seen.iter().rev().find_map(|event| match event {
            SessionEvent::Item(item) => match &item.kind {
                ItemKind::ToolCall(call) => Some(call.status),
                _ => None,
            },
            _ => None,
        });
        assert_eq!(status == Some(ToolStatus::Completed), ran, "{answer}");
        if !ran {
            let again = "Run `echo arco-live` in the shell once more.";
            session.send(text(again)).await.unwrap();
        }
    }
    // Without questions the next command just runs.
    session.set_option(ACCESS_OPTION, "never").await.unwrap();
    session
        .send(text("Run `echo arco-live` a third time."))
        .await
        .unwrap();
    let seen = turn(&mut events).await;
    let asks = |event: &SessionEvent| matches!(event, SessionEvent::Item(item) if matches!(item.kind, ItemKind::Request(_)));
    assert!(!seen.iter().any(asks));
    assert_eq!(ended(&seen), Some(StopReason::EndTurn));
    agent.shutdown().await;
}
