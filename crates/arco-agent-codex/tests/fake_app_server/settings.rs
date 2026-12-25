//! What Arco shows as the model and the reasoning effort is what Codex runs with.
use super::*;
use arco_proto::ConfigOption;

fn spec(scenario: &str) -> SpawnSpec {
    let mut spec = SpawnSpec::new(env::current_exe().unwrap());
    spec.args.push(scenario.into());
    spec
}

fn shown(options: &[ConfigOption]) -> [&str; 2] {
    ["model", "effort"].map(|id| {
        let option = options.iter().find(|option| option.id == id).unwrap();
        option.current_value.as_str()
    })
}

pub(super) async fn exercise() {
    let agent = CodexAgent::from_spec(Some(spec("settings")));
    let choose = |choices: &[(&str, &str)]| -> BTreeMap<String, String> {
        let pairs = choices.iter();
        pairs.map(|(id, v)| ((*id).into(), (*v).into())).collect()
    };
    // Codex's configuration comes before the default of a model, whichever that is.
    for (choices, expected) in [
        (vec![], ["sol", "high"]),
        (vec![("model", "astra")], ["astra", "high"]),
        (vec![("effort", "ultra")], ["sol", "ultra"]),
        (vec![("model", "plain")], ["plain", "low"]),
    ] {
        let options = agent.options(None, &choose(&choices)).await.unwrap();
        assert_eq!(shown(&options.options), expected, "{choices:?}");
    }

    // To load a thread with other tools, Codex ends it first. That is not the end of the session
    // that asks for it, which knows the settings of the conversation and not only the defaults.
    let (sink, mut events) = mpsc::unbounded_channel();
    let session = agent.attach("kept", None, sink).await.unwrap();
    let current = || session.current_options().unwrap();
    assert_eq!(shown(&current()), ["astra", "ultra"]);

    // Codex reports an earlier change ahead of its answer to the next one.
    let options = session.set_option("effort", "high").await.unwrap();
    assert_eq!(shown(&options), ["astra", "high"]);
    let options = session.set_option("model", "sol").await.unwrap();
    assert_eq!(shown(&options), ["sol", "high"]);
    // What it reports after the answer is what it made of the choice.
    session.set_option("effort", "medium").await.unwrap();
    let replaced = |event| matches!(event, SessionEvent::Options(options) if shown(&options) == ["sol", "low"]);
    while !replaced(recv(&mut events).await) {}
    assert_eq!(shown(&current()), ["sol", "low"]);

    // An end that follows the answer is the end of this session.
    agent.mentions(&PathBuf::from("scratch")).await.unwrap();
    while !matches!(recv(&mut events).await, SessionEvent::Closed { .. }) {}
    assert!(session.set_option("effort", "high").await.is_err());
    agent.shutdown().await;
    println!("Codex settings fixture passed");
}

pub(super) fn fake() {
    let emit = |message: Value| {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{message}").unwrap();
        stdout.flush().unwrap();
    };
    let model = |id: &str, default: bool, efforts: &[&str]| {
        let mut model = fake_model(id, default, efforts[0]);
        let efforts = efforts.iter().map(|e| json!({"reasoningEffort": e}));
        model["supportedReasoningEfforts"] = efforts.collect();
        model
    };
    let report = |model: &str, effort: &str| {
        let settings = json!({"model": model, "effort": effort});
        let params = json!({"threadId": "kept", "threadSettings": settings});
        event("thread/settings/updated", params)
    };
    let unloaded = json!({"threadId": "kept", "status": {"type": "notLoaded"}});
    for line in io::stdin().lock().lines() {
        let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let params = &row["params"];
        let mut after = Vec::new();
        let result = match row["method"].as_str().unwrap() {
            "initialized" => continue,
            "initialize" => json!({"userAgent": "arco/0.179.0"}),
            "model/list" => {
                let all = ["medium", "low", "high", "ultra"];
                json!({"data": [model("astra", true, &all), model("sol", false, &all),
                    model("plain", false, &["low"])]})
            }
            "config/read" => {
                json!({"config": {"model": "sol", "model_reasoning_effort": "high"}})
            }
            "collaborationMode/list" | "permissionProfile/list" => json!({"data": []}),
            "configRequirements/read" => json!({"requirements": null}),
            "account/rateLimits/read" => json!({}),
            "thread/resume" => {
                emit(event("thread/status/changed", unloaded.clone()));
                emit(event("thread/closed", json!({"threadId": "kept"})));
                json!({"thread": {"id": "kept", "status": {"type": "idle"}}, "model": "astra",
                    "reasoningEffort": "ultra"})
            }
            "thread/settings/update" => {
                match (params["model"].as_str(), params["effort"].as_str()) {
                    (None, Some("high")) => emit(report("astra", "ultra")),
                    (Some("sol"), None) => emit(report("astra", "high")),
                    (None, Some("medium")) => after.push(report("sol", "low")),
                    other => panic!("unexpected change {other:?}"),
                }
                json!({})
            }
            "skills/list" => {
                after.push(event("thread/status/changed", unloaded.clone()));
                json!({"data": []})
            }
            other => panic!("unexpected request {other}"),
        };
        emit(json!({"id": row["id"], "result": result}));
        after.into_iter().for_each(emit);
    }
}
