use super::*;

pub(super) async fn apply_options(
    session: &AcpSession,
    desired: &BTreeMap<String, String>,
    reset_to_initial: bool,
) -> Result<()> {
    let mut target = BTreeMap::new();
    if reset_to_initial && let Some(initial) = session.initial_options() {
        for option in initial.options {
            target.insert(option.id, option.current_value);
        }
    }
    for (id, value) in desired {
        target.insert(id.clone(), value.clone());
    }
    if target.is_empty() {
        return Ok(());
    }
    let mut applied = Vec::new();
    // Apply Model first so dependent options (e.g. thought_level) update before validation,
    // then Mode, then remaining options.
    for pass in 0..3 {
        let current = session.options().options;
        let pending: Vec<(String, String)> = target
            .iter()
            .filter(|(id, _)| !applied.contains(*id))
            .filter_map(|(id, value)| {
                let option = current.iter().find(|option| option.id == *id)?;
                let bucket = match option.category {
                    arco_proto::ConfigCategory::Model => 0,
                    arco_proto::ConfigCategory::Mode => 1,
                    _ => 2,
                };
                if bucket != pass || option.current_value == *value {
                    return None;
                }
                (option.choices.is_empty()
                    || option.choices.iter().any(|choice| choice.value == *value))
                .then(|| (id.clone(), value.clone()))
            })
            .collect();
        for (id, value) in pending {
            session.set_option(&id, &value).await?;
            applied.push(id);
        }
    }
    Ok(())
}

pub(super) fn standard_spec(program: &str) -> SpawnSpec {
    let mut spec = SpawnSpec::new(program);
    spec.args.push("acp".into());
    spec
}

pub(super) fn resolve(program: &Path) -> Option<PathBuf> {
    let search = |path: PathBuf| {
        if path.is_file() {
            return std::path::absolute(path).ok();
        }
        #[cfg(windows)]
        if path.extension().is_none() {
            let path = path.with_extension("exe");
            if path.is_file() {
                return std::path::absolute(path).ok();
            }
        }
        None
    };
    if program.components().count() > 1 || program.is_absolute() {
        search(program.to_owned())
    } else {
        env::var_os("PATH")
            .and_then(|path| env::split_paths(&path).find_map(|dir| search(dir.join(program))))
    }
}

pub(super) async fn version(mut spec: SpawnSpec) -> Option<String> {
    spec.args = vec!["--version".into()];
    let (process, mut stdout) = Process::start(spec, Arc::new(WireLog::new(0))).await.ok()?;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let mut version = None;
        while let Some(Ok(line)) = stdout.recv().await {
            if version.is_none() && !line.trim().is_empty() {
                version = Some(line.trim().to_owned());
            }
        }
        process
            .wait()
            .await
            .ok()
            .filter(|status| status.success())?;
        version
    })
    .await
    .ok()
    .flatten();
    if result.is_none() {
        let _ = process.kill().await;
    }
    result
}

pub(super) async fn devin_auth_status(spec: &SpawnSpec) -> (AuthState, Option<String>) {
    use std::process::Stdio;

    let mut command = tokio::process::Command::new(&spec.program);
    command
        .args(["auth", "status"])
        .envs(&spec.env)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    #[cfg(target_os = "linux")]
    arco_agent_api::process::remove_appimage_environment(command.as_std_mut());
    match tokio::time::timeout(Duration::from_secs(5), command.output()).await {
        Ok(Ok(output)) => parse_devin_auth_status(&String::from_utf8_lossy(&output.stdout)),
        _ => (AuthState::Unknown, None),
    }
}

pub(super) fn parse_devin_auth_status(output: &str) -> (AuthState, Option<String>) {
    let lower = output.to_ascii_lowercase();
    if [
        "not logged in",
        "not currently logged in",
        "not yet logged in",
        "not signed in",
        "not authenticated",
        "unauthenticated",
        "logged out",
        "login required",
        "sign in required",
    ]
    .iter()
    .any(|message| lower.contains(message))
    {
        return (AuthState::Required, None);
    }
    if lower.contains("logged in") {
        let tier = output.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let value = value.trim();
            (key.trim().eq_ignore_ascii_case("tier") && !value.is_empty()).then(|| value.to_owned())
        });
        return (AuthState::Ok, tier);
    }
    (AuthState::Unknown, None)
}
