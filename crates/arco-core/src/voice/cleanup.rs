use super::*;

pub(super) fn cleanup_prompt(settings: &VoiceSettings, terms: &Terms) -> String {
    let mut prompt = CLEANUP_PROMPT.to_owned();
    if settings.remove_fillers {
        prompt.push_str("\nRemove hesitation sounds such as um, uh, 嗯 and 呃.");
    }
    let defaults = if settings.developer_terms {
        DEVELOPER_HOTWORDS
    } else {
        &[]
    };
    let spellings = unique_words(terms.words.iter().copied().chain(defaults.iter().copied()));
    if !spellings.is_empty() {
        prompt.push_str("\nSpell these terms exactly like this: ");
        prompt.push_str(&spellings.join(", "));
    }
    if let Some(extra) = settings
        .cleanup_instructions
        .as_deref()
        .map(str::trim)
        .filter(|extra| !extra.is_empty())
    {
        prompt.push_str("\n\n");
        prompt.push_str(extra);
    }
    prompt
}

pub(super) async fn request_cleanup(
    url: &str,
    settings: &VoiceSettings,
    prompt: &str,
    text: &str,
) -> Result<String> {
    let mut body = serde_json::json!({
        "messages": [
            { "role": "system", "content": prompt },
            { "role": "user", "content": text },
        ],
        "temperature": 0,
        "stream": false,
    });
    if let Some(model) = non_empty(&settings.cleanup_model) {
        body["model"] = model.into();
    }
    let failed = |detail: String| {
        AgentError::new(
            ErrorCode::AgentUnavailable,
            format!("Cleanup model {detail}"),
        )
    };
    let response = reqwest::Client::builder()
        .timeout(CLEANUP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(internal)?
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|error| failed(format!("request failed: {error}")))?;
    let status = response.status();
    let body = response.text().await.map_err(internal)?;
    if !status.is_success() {
        return Err(failed(format!("returned HTTP {status}: {}", body.trim())));
    }
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| {
            value["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_owned)
        })
        .ok_or_else(|| failed("returned no message".into()))
}

/// Strips reasoning blocks and rejects replies that answer or summarize instead of correcting.
pub(super) fn plausible_cleanup<'a>(original: &str, reply: &'a str) -> Option<&'a str> {
    let reply = match reply.rfind("</think>") {
        Some(end) => &reply[end + "</think>".len()..],
        None => reply,
    }
    .trim();
    let before = original.trim().chars().count();
    let after = reply.chars().count();
    (after > 0 && after <= before * 3 / 2 + 12 && after * 3 >= before).then_some(reply)
}

/// Joins capitals the model spelled out one by one, such as "P N P M" or "H T T P S".
pub(super) fn join_spelled_letters(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let single = |at: usize| {
        chars[at].is_ascii_uppercase()
            && (at == 0 || !chars[at - 1].is_ascii_alphanumeric())
            && chars
                .get(at + 1)
                .is_none_or(|next| !next.is_ascii_alphanumeric())
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        if single(at) {
            let mut end = at;
            while end + 2 < chars.len() && chars[end + 1] == ' ' && single(end + 2) {
                end += 2;
            }
            if end > at {
                out.extend((at..=end).step_by(2).map(|index| chars[index]));
                at = end + 1;
                continue;
            }
        }
        out.push(chars[at]);
        at += 1;
    }
    out
}

pub(super) async fn punctuate(_root: &Path, runtime: &Runtime, dir: &Path, text: String) -> String {
    if text.is_empty() || text.contains(['。', '！', '？', '.', '!', '?', ',', '，']) {
        return text;
    }
    let Some(model) = find_punctuation_model(dir) else {
        return text;
    };
    let binary = runtime
        .binary
        .with_file_name(executable("sherpa-onnx-offline-punctuation"));
    if !binary.is_file() {
        return text;
    }
    #[cfg(windows)]
    let utf8_copy = if !text.is_ascii() || !model.as_os_str().is_ascii() {
        match windows::utf8_punctuation(_root, &binary) {
            Ok(copy) => Some(copy),
            Err(_) => return text,
        }
    } else {
        None
    };
    #[cfg(windows)]
    let binary = utf8_copy.as_ref().map_or(&binary, |(_, path)| path);
    #[cfg(not(windows))]
    let binary = &binary;
    let mut spec = engine_spec(binary, runtime);
    spec.args = vec![
        "--print-args=false".into(),
        arg_kv("--ct-transformer=", &model),
        "--".into(),
        text.as_str().into(),
    ];
    if let Ok(log) = run_engine(spec).await
        && let Some(punctuated) = parse_punctuation_output(&log.snapshot())
    {
        return punctuated;
    }
    text
}

pub(super) fn parse_punctuation_output(entries: &[RawEntry]) -> Option<String> {
    let mut lines = entries
        .iter()
        .filter(|entry| entry.direction == RawDirection::Received)
        .map(|entry| entry.text.trim())
        .filter(|line| !line.is_empty());
    let text = lines.next()?;
    (lines.next().is_none() && !text.contains('\u{fffd}')).then(|| text.to_owned())
}
