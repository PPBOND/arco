use super::*;

pub(super) fn engine_spec(binary: &Path, runtime: &Runtime) -> SpawnSpec {
    let mut spec = SpawnSpec::new(binary);
    spec.cwd = binary.parent().map(Path::to_path_buf);
    inject_library_env(&mut spec, &runtime.lib_dirs);
    spec
}

pub(super) async fn run_engine(spec: SpawnSpec) -> Result<Arc<WireLog>> {
    let log = Arc::new(WireLog::new(256 * 1024));
    let (process, mut stdout) = Process::start(spec, Arc::clone(&log))
        .await
        .map_err(|error| {
            AgentError::new(
                ErrorCode::AgentUnavailable,
                format!("Could not start voice engine: {error}"),
            )
        })?;
    let drain = tokio::spawn(async move { while stdout.recv().await.is_some() {} });
    let waited = tokio::time::timeout(TRANSCRIBE_TIMEOUT, process.wait()).await;
    let status = match waited {
        Ok(result) => result.map_err(internal)?,
        Err(_) => {
            let _ = process.kill().await;
            let _ = drain.await;
            return Err(AgentError::new(
                ErrorCode::AgentUnavailable,
                "Voice transcription timed out",
            ));
        }
    };
    let _ = drain.await;
    let detail = process.exit_detail().await;
    if !status.success() {
        return Err(AgentError::new(
            ErrorCode::Internal,
            format!("Voice engine exited{detail}"),
        ));
    }
    Ok(log)
}

pub(super) fn arg_kv(prefix: &str, path: &Path) -> OsString {
    let mut value = OsString::from(prefix);
    value.push(path.as_os_str());
    value
}

pub(super) fn inject_library_env(spec: &mut SpawnSpec, dirs: &[PathBuf]) {
    if dirs.is_empty() {
        return;
    }
    #[cfg(target_os = "windows")]
    let key = "PATH";
    #[cfg(target_os = "macos")]
    let key = "DYLD_LIBRARY_PATH";
    #[cfg(all(unix, not(target_os = "macos")))]
    let key = "LD_LIBRARY_PATH";

    let mut entries = dirs.to_vec();
    if let Some(existing) = std::env::var_os(key) {
        entries.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(entries) {
        spec.env.insert(OsString::from(key), joined);
    }
}

pub(super) fn parse_sherpa_output(log: &WireLog) -> String {
    let entries = log.snapshot();
    let lines = entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.direction,
                RawDirection::Received | RawDirection::Stderr
            )
        })
        .map(|entry| entry.text.as_str());
    parse_sherpa_lines(lines)
}

pub(super) fn parse_sherpa_lines<'a>(lines: impl DoubleEndedIterator<Item = &'a str>) -> String {
    for line in lines.rev() {
        let line = line.trim();
        if let Some(start) = line.find('{')
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(&line[start..])
            && let Some(text) = value["text"].as_str()
        {
            return text.to_owned();
        }
    }
    String::new()
}

pub(super) fn strip_sensevoice_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<|") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 2..].find("|>") {
            rest = &rest[start + 2 + end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.trim().to_owned()
}

pub(crate) fn apply_replacements(text: &str, replacements: &BTreeMap<String, String>) -> String {
    if text.is_empty() || replacements.is_empty() {
        return text.to_owned();
    }
    let mut rules: Vec<(&str, &str)> = replacements
        .iter()
        .map(|(from, to)| (from.trim(), to.as_str()))
        .filter(|(from, _)| !from.is_empty())
        .collect();
    rules.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

    let mut current = text.to_owned();
    for (from, to) in rules {
        if from.is_ascii() {
            current = replace_ascii_ci_bounded(&current, from, to);
        } else {
            current = current.replace(from, to);
        }
    }
    current
}

pub(super) fn replace_ascii_ci_bounded(input: &str, needle: &str, replacement: &str) -> String {
    let lower_haystack = input.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let nlen = lower_needle.len();
    if nlen == 0 || input.len() < nlen {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower_haystack[cursor..].find(&lower_needle) {
        let start = cursor + rel;
        let end = start + nlen;
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            out.push_str(&input[cursor..start]);
            out.push_str(replacement);
            cursor = end;
        } else {
            let next = input[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&input[cursor..start + next]);
            cursor = start + next;
        }
    }
    out.push_str(&input[cursor..]);
    out
}
