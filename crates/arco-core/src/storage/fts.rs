//! Keep indexing, query tokenization and highlight separators in one place.
/// Every term must match, each from the start of a word, so results follow typing. Quoted text
/// is one exact phrase. CJK text is indexed per character and needs no prefix.
pub(super) fn match_expression(query: &str) -> Option<String> {
    let mut terms: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for character in query.chars() {
        if character == '"' || (character.is_whitespace() && !quoted) {
            if !current.is_empty() {
                terms.push((std::mem::take(&mut current), quoted));
            }
            if character == '"' {
                quoted = !quoted;
            }
        } else {
            current.push(character);
        }
    }
    let open_phrase = quoted && !current.is_empty();
    if !current.is_empty() {
        terms.push((current, quoted));
    }
    terms.retain(|(text, _)| text.chars().any(char::is_alphanumeric));
    let last = terms.len().checked_sub(1)?;
    let parts: Vec<String> = terms
        .iter()
        .enumerate()
        .map(|(index, (text, quoted))| {
            let phrase = format!("\"{}\"", tokenize(text).replace('"', "\"\""));
            let typing = !quoted || (index == last && open_phrase);
            let word_end = text
                .chars()
                .last()
                .is_some_and(|character| character.is_alphanumeric() && !is_cjk(character));
            if typing && word_end {
                format!("{phrase}*")
            } else {
                phrase
            }
        })
        .collect();
    Some(parts.join(" AND "))
}

fn is_cjk(character: char) -> bool {
    matches!(character as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

pub(super) fn tokenize(text: &str) -> String {
    let mut result = String::new();
    tokenize_into(text, &mut result);
    result
}

pub(super) fn tokenize_into(text: &str, result: &mut String) {
    result.clear();
    result.reserve(text.len());
    for (index, character) in text.chars().enumerate() {
        if index % 1024 == 0 && arco_agent_api::blocking::cancelled() {
            result.clear();
            return;
        }
        let cjk = is_cjk(character);
        if cjk {
            result.push('\u{1}');
        }
        result.push(if matches!(character, '\u{1}'..='\u{3}') {
            ' '
        } else {
            character
        });
        if cjk {
            result.push('\u{1}');
        }
    }
}

/// FTS marks each matched token on its own, so a phrase typed as several words comes back as
/// separate marks with only spaces or CJK joiners between them. Joins those runs into one mark.
pub(super) fn merge_adjacent_marks(snippet: &str) -> String {
    let mut merged = String::with_capacity(snippet.len());
    let mut rest = snippet;
    while let Some(end) = rest.find('\u{3}') {
        merged.push_str(&rest[..end]);
        let after = &rest[end + '\u{3}'.len_utf8()..];
        let gap = after.len() - after.trim_start_matches([' ', '\u{1}']).len();
        if after[gap..].starts_with('\u{2}') {
            merged.push_str(&after[..gap]);
            rest = &after[gap + '\u{2}'.len_utf8()..];
        } else {
            merged.push('\u{3}');
            rest = after;
        }
    }
    merged.push_str(rest);
    merged
}
