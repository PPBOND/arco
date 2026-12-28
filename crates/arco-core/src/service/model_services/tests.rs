use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn model(id: &str) -> ServiceModel {
    ServiceModel {
        id: id.into(),
        ..ServiceModel::default()
    }
}

#[test]
fn an_address_keeps_only_what_every_request_starts_with() {
    for (typed, kept) in [
        ("gate.example", "https://gate.example"),
        (" https://Gate.example:443/ ", "https://gate.example"),
        (
            "https://gate.example:9443/v1/",
            "https://gate.example:9443/v1",
        ),
        (
            "https://a.test/api/v1/chat/completions",
            "https://a.test/api/v1",
        ),
        ("https://a.test/v1/messages", "https://a.test/v1"),
        ("http://127.0.0.1:4000", "http://127.0.0.1:4000"),
        (
            "http://192.168.1.9:4000/v1/models",
            "http://192.168.1.9:4000/v1",
        ),
        ("http://[::1]:8080", "http://[::1]:8080"),
        ("http://nas:8080", "http://nas:8080"),
        ("http://100.101.1.2:80", "http://100.101.1.2"),
    ] {
        assert_eq!(checked_address(typed).unwrap(), kept, "{typed}");
        assert_eq!(checked_address(kept).unwrap(), kept, "{kept}");
    }
    for bad in [
        "",
        "ftp://a.test",
        "https://me:secret@a.test",
        "https://a.test/v1?key=1",
        "http://gate.example",
        "http://8.8.8.8",
        "http://100.200.1.2",
    ] {
        assert!(checked_address(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_new_service_takes_the_id_that_conversations_know() {
    let missing = ["kettu_magpie".to_owned(), "other".to_owned()];
    assert_eq!(new_id("Magpie", &missing, &[]), "kettu_magpie");
    let taken = [ModelService {
        id: "kettu_magpie".into(),
        ..ModelService::default()
    }];
    assert_eq!(new_id("Magpie", &missing, &taken), "magpie");
    assert_eq!(new_id("My Gate!", &[], &[]), "my-gate");
    assert_eq!(new_id("网关", &[], &[]), "service");
    // Pi's own provider of this name stays what it is.
    assert_eq!(new_id("OpenAI", &[], &[]), "openai-2");
}

#[test]
fn a_listing_keeps_the_models_for_conversations() {
    let answer = json!({"data": [
        {"id": "claude/claude-opus-5-6", "max_input_tokens": 1_000_000},
        {"id": "text-embedding-3-large"},
        {"id": "own/tiny", "context_length": 32768},
        {"id": "OWN/tiny"},
        {"id": " "},
    ]});
    let models = read_models(&answer);
    let shown: Vec<_> = models
        .iter()
        .map(|model| (model.id.as_str(), model.context_window))
        .collect();
    assert_eq!(
        shown,
        [
            ("claude/claude-opus-5-6", Some(1_000_000)),
            ("own/tiny", Some(32768))
        ]
    );
    assert_eq!(
        read_models(&json!({"models": [{"name": "m"}]})),
        [model("m")]
    );
    assert!(read_models(&json!({"error": "x"})).is_empty());
}

#[test]
fn settings_take_services_only_as_arco_saves_them() {
    let service = ModelService {
        id: "gate".into(),
        name: "Gate".into(),
        base_url: "https://gate.example".into(),
        models: vec![model("m")],
        ..ModelService::default()
    };
    validate("claude", &[]).unwrap();
    validate("pi", std::slice::from_ref(&service)).unwrap();
    assert!(validate("claude", std::slice::from_ref(&service)).is_err());
    assert!(validate("pi", &[service.clone(), service.clone()]).is_err());
    for change in [
        |s: &mut ModelService| s.id = "a/b".into(),
        |s: &mut ModelService| s.id = "anthropic".into(),
        |s: &mut ModelService| s.name = " ".into(),
        |s: &mut ModelService| s.base_url = "https://gate.example/".into(),
        |s: &mut ModelService| s.models.clear(),
    ] {
        let mut bad = service.clone();
        change(&mut bad);
        assert!(validate("pi", &[bad.clone()]).is_err(), "{bad:?}");
    }
}

/// A service that wants its key in this header and answers each request with the next body.
async fn serve(header: &'static str, bodies: Vec<(u16, String)>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut bodies = bodies.into_iter();
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = vec![0; 4096];
            let size = stream.read(&mut asked).await.unwrap();
            let asked = String::from_utf8_lossy(&asked[..size]).to_lowercase();
            assert!(asked.starts_with("get /v1/models?"), "{asked}");
            let (status, body) = if asked.contains(header) {
                bodies.next().unwrap()
            } else {
                (401, "{}".into())
            };
            let answer = format!(
                "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    address
}

#[tokio::test]
async fn a_service_says_how_it_takes_the_key() {
    let listing = json!({"data": [{"id": "m"}]}).to_string();
    let ok = vec![(200, listing.clone())];
    let address = serve("x-api-key: k1\r\n", ok.clone()).await;
    let found = list_models(&address, Some("k1")).await.unwrap();
    assert_eq!((found.models, found.bearer), (vec![model("m")], false));
    let address = serve("authorization: bearer k1\r\n", ok).await;
    assert!(list_models(&address, Some("k1")).await.unwrap().bearer);

    let code = async |address: &str, key| list_models(address, key).await.unwrap_err().code;
    assert_eq!(code(&address, Some("k2")).await, ErrorCode::AuthRequired);
    assert_eq!(code(&address, None).await, ErrorCode::AuthRequired);
    let bodies = vec![(404, "{}".into()), (200, "<html>".into()), (502, listing)];
    let address = serve("x-api-key", bodies).await;
    assert_eq!(code(&address, Some("k1")).await, ErrorCode::NotFound);
    assert_eq!(code(&address, Some("k1")).await, ErrorCode::NotFound);
    assert_eq!(
        code(&address, Some("k1")).await,
        ErrorCode::AgentUnavailable
    );
}

#[tokio::test]
async fn magpie_saves_a_gateway_without_exposing_or_redirecting_its_key() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::open(temp.path().join(".arco"), temp.path().to_owned()).unwrap();
    let missing = temp.path().join("missing.exe");
    home.update_settings(
        json!({"agents":{"magpie":{"enabled":true,"binaryPath":missing}}}),
        |_, _| Ok(()),
    )
    .unwrap();
    let registry = Registry::from_settings(&home.settings(), home.root()).unwrap();
    let known = registry
        .all()
        .filter_map(|agent| agent.snapshot())
        .collect();
    let core = Core::new(home, registry);
    core.detection.write().unwrap().agents = Some(known);
    let params = |url: &str, key: Option<&str>| ConnectServiceParams {
        agent_id: "magpie".into(),
        id: None,
        name: "Magpie".into(),
        base_url: url.into(),
        api: None,
        key: key.map(Into::into),
        models: None,
    };
    let url = "https://example.org:9443/v1/responses";
    assert!(core.connect_service(params(url, None)).await.is_err());
    core.connect_service(params(url, Some("fake-gateway-key")))
        .await
        .unwrap();
    let current = || core.home.settings().agents["magpie"].services[0].clone();
    let service = current();
    assert_eq!(service.base_url, "https://example.org:9443");
    assert_eq!(service.api, Some(ModelApi::OpenaiResponses));
    let keys = ServiceKeys::in_folder(core.home.root());
    assert_eq!(
        keys.get("magpie", &magpie_key(&service)).as_deref(),
        Some("fake-gateway-key")
    );
    assert!(
        !serde_json::to_string(&core.home.settings())
            .unwrap()
            .contains("fake-gateway-key")
    );
    assert!(
        core.connect_service(params("https://another.example", None))
            .await
            .is_err()
    );
    assert_eq!(service, current());
    core.connect_service(params("https://example.org:9443/v1/chat/completions", None))
        .await
        .unwrap();
    assert_eq!(current().api, Some(ModelApi::OpenaiCompletions));
    assert_eq!(keys.get("magpie", &magpie_key(&service)), None);
    assert_eq!(
        keys.get("magpie", &magpie_key(&current())).as_deref(),
        Some("fake-gateway-key")
    );
    for bad in [
        "http://10.0.0.1",
        "https://example.org/?key=x",
        "https://name@example.org",
        "https://example.org/unsupported",
    ] {
        assert!(magpie_endpoint(bad).is_err());
    }
}

#[tokio::test]
async fn a_connected_service_is_saved_without_its_key() {
    let temp = tempfile::tempdir().unwrap();
    let home = Home::open(temp.path().join(".arco"), temp.path().to_owned()).unwrap();
    // Nothing is started: this Pi is not there.
    let missing = temp.path().join("missing.exe");
    let config = json!({"agents": {"pi": {"enabled": true, "binaryPath": missing}}});
    home.update_settings(config, |_, _| Ok(())).unwrap();
    let registry = Registry::from_settings(&home.settings(), home.root()).unwrap();
    let known = registry.all().filter_map(|agent| agent.snapshot());
    let known: Vec<_> = known.collect();
    let core = Core::new(home, registry);
    core.detection.write().unwrap().agents = Some(known);
    let listing = |ids: &[&str]| {
        let data: Vec<_> = ids.iter().map(|id| json!({"id": id})).collect();
        (200, json!({"data": data}).to_string())
    };
    let address = serve(
        "x-api-key: secret-1",
        vec![listing(&["m"]), listing(&["m", "n"])],
    )
    .await;
    let params = |id: Option<&str>, address: &str, key: Option<&str>| ConnectServiceParams {
        agent_id: "pi".into(),
        id: id.map(Into::into),
        name: "Gate".into(),
        base_url: address.into(),
        api: None,
        key: key.map(Into::into),
        models: None,
    };
    let connect = async |params| core.connect_service(params).await;
    let refused = connect(params(None, &address, Some("wrong"))).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::AuthRequired);
    assert!(core.model_services().is_empty());

    let done = connect(params(None, &address, Some(" secret-1 ")))
        .await
        .unwrap();
    assert_eq!((done.id.as_str(), done.models), ("gate", 1));
    let keys = ServiceKeys::in_folder(core.home.root());
    assert_eq!(keys.get("pi", "gate").as_deref(), Some("secret-1"));
    let saved = std::fs::read_to_string(core.home.root().join("config.json")).unwrap();
    assert!(saved.contains("gate") && !saved.contains("secret-1"));

    // Reading it again takes the key that is there, and never to another address.
    let again = connect(params(Some("gate"), &address, None)).await.unwrap();
    assert_eq!(again.models, 2);
    let other = "https://other.example";
    let refused = connect(params(Some("gate"), other, None)).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::BadRequest);

    // One that does not list its models takes their names.
    let mut named = params(Some("gate"), other, Some("secret-2"));
    named.models = Some(vec!["one".into(), " two ".into()]);
    assert_eq!(connect(named).await.unwrap().models, 2);
    let services = core.model_services();
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].models, [model("one"), model("two")]);

    let mut wrong = params(None, &address, None);
    wrong.agent_id = "claude".into();
    assert!(connect(wrong).await.is_err());
    let gone = |agent: &str| DisconnectServiceParams {
        agent_id: agent.into(),
        id: "gate".into(),
    };
    assert!(core.disconnect_service(gone("claude")).await.is_err());
    core.disconnect_service(gone("pi")).await.unwrap();
    assert!(core.model_services().is_empty());
    assert_eq!(keys.get("pi", "gate"), None);
    assert!(core.disconnect_service(gone("pi")).await.is_err());
}
