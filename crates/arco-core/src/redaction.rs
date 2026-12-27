//! Remove sensitive material before generating previews or handoff excerpts.
pub(crate) fn redact(text: &str) -> std::borrow::Cow<'_, str> {
    use std::sync::LazyLock;
    static PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r#"(?i)-----BEGIN [^-\r\n]*PRIVATE KEY-----[\s\S]*?"#,
            r#"(?:-----END [^-\r\n]*PRIVATE KEY-----|$)"#,
            r#"|[a-z][a-z0-9+.-]*://[^\s/@]+:[^\s/@]+@"#,
            r#"|(?-u:\b)(?:sk[-_]|gh[pousr]_|github_pat_|"#,
            r#"akia|asia|xox[baprs]-|aiza|npm_|hf_)[a-z0-9_.-]{10,}"#,
            r#"|(?-u:\b)eyJ[\w-]+\.[\w-]+\.[\w.-]+"#,
            r#"|(?-u:\b)bearer[ \t]+[a-z0-9._~+/=-]{8,}"#,
            r#"|["']?(?-u:\b)(?:password|passwd|token|secret|(?:client|api|access|refresh)"#,
            r#"[-_]?(?:secret|key|token))["']?[ \t]*[:=][ \t]*"#,
            r#"(?:"[^"\r\n]*"|'[^'\r\n]*'|[^\s,;}\]]+)"#,
            r#"|(?-u:\b)authorization[ \t]*:[ \t]*(?:basic|bearer)[ \t]+[^\s,;]+"#
        ))
        .expect("static redaction expression")
    });
    PATTERN.replace_all(text, "<redacted>")
}

/// Filter the complete bounded log, including any PEM opening line, before
/// either projection or rendering cuts a suffix. Never scan an unlimited log.
pub(crate) fn safe_log_tail(text: &str, limit: usize) -> String {
    if text.len() > 256 * 1024 {
        return "[large log omitted]".into();
    }
    let clean = redact(text);
    static END: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)-----END [^-\r\n]*KEY-----").expect("key boundary")
    });
    if END.is_match(&clean) {
        return "[redacted key block]".into();
    }
    if clean.len() <= limit {
        return clean.into_owned();
    }
    // Include the preceding newline when the first complete line fits exactly.
    let start = clean.floor_char_boundary(clean.len() - limit - 1);
    clean[start..]
        .split_once('\n')
        .map_or_else(|| "[long output omitted]".into(), |(_, s)| s.into())
}

#[test]
fn log_tail_keeps_lines_that_fit_exactly() {
    let last = "错".repeat(1536 / 3);
    let tail = format!("{}\r\n{last}", "x".repeat(4096 - 2 - last.len()));
    let projected = safe_log_tail(&format!("header\n{tail}"), 4096);
    assert_eq!(projected, tail);
    assert_eq!(safe_log_tail(&projected, 1536), last);
    assert_eq!(safe_log_tail(&projected, 1535), "[long output omitted]");
}
