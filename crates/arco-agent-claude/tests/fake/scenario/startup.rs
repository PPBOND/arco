use super::*;

pub(super) async fn failed_auth(temp: &tempfile::TempDir) {
    let mut unauthed = SpawnSpec::new(env::current_exe().unwrap());
    unauthed
        .env
        .insert("FAKE_CLAUDE_MODE".into(), "auth_required".into());
    let unauthed_info = ClaudeAgent::from_spec(Some(unauthed), temp.path())
        .info()
        .await;
    assert_eq!(unauthed_info.auth.state, arco_proto::AuthState::Required);
    assert!(unauthed_info.installed);
    assert_eq!(unauthed_info.error, None);

    let mut crashing = SpawnSpec::new(env::current_exe().unwrap());
    crashing
        .env
        .insert("FAKE_CLAUDE_MODE".into(), "crash_stderr".into());
    let crashing_info = ClaudeAgent::from_spec(Some(crashing), temp.path())
        .info()
        .await;
    assert!(
        crashing_info
            .error
            .as_deref()
            .is_some_and(|msg| msg.contains("unknown option --bad-flag")),
        "expected stderr in error, got {:?}",
        crashing_info.error
    );
}

pub(super) async fn retry_initialization(
    agent: &ClaudeAgent,
    options: &BTreeMap<String, String>,
    temp: &tempfile::TempDir,
    ready: &std::path::Path,
) {
    let alternate = tempfile::tempdir().unwrap();
    let other = alternate.path().to_path_buf();
    // The first initialize fails before any prompt. A real send can still start normally.
    let fail = other.join("warm-session-id");
    fs::write(&fail, "reject").unwrap();
    assert!(agent.warm_draft(Some(&other), None, options).await.is_err());
    let (sink, _events) = unbounded_channel();
    let cold = std::time::Instant::now();
    let retry = agent
        .start(
            StartRequest {
                cwd: other.clone(),
                content: vec![text(PROMPT)],
                options: options.clone(),
            },
            sink,
        )
        .await
        .unwrap();
    println!(
        "Fake Claude cold send after failed initialization {:?}",
        cold.elapsed()
    );
    assert_eq!(retry.native_id(), fs::read_to_string(&fail).unwrap());
    retry.detach().await;
    agent.warm_draft(Some(&other), None, options).await.unwrap();
    agent
        .warm_draft(Some(temp.path()), None, options)
        .await
        .unwrap();
    assert_ne!(
        fs::read_to_string(ready).unwrap(),
        fs::read_to_string(&fail).unwrap()
    );
}
