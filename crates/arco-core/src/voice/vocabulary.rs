use super::*;

fn term_pairs(lines: &[String]) -> impl Iterator<Item = (&str, &str)> {
    lines.iter().map(|line| {
        let (spoken, written) = line.split_once('=').unwrap_or(("", line));
        (spoken.trim(), written.trim())
    })
}

impl<'a> Terms<'a> {
    pub(super) fn parse(lines: &'a [String]) -> Self {
        let mut terms = Terms {
            words: Vec::new(),
            replacements: BTreeMap::new(),
        };
        for (spoken, written) in term_pairs(lines) {
            if !spoken.is_empty() {
                terms.replacements.insert(spoken.into(), written.into());
            }
            if !written.is_empty() {
                terms.words.push(written);
            }
        }
        terms
    }
}

pub(super) fn model_hotwords(files: &ModelFiles, settings: &VoiceSettings) -> String {
    let defaults = match files {
        ModelFiles::Qwen3Asr { .. } if settings.developer_terms => DEVELOPER_HOTWORDS,
        _ => &[],
    };
    let user = term_pairs(&settings.terms)
        .map(|(_, written)| written)
        .filter(|word| {
            !word.is_empty() && word.len() <= 96 && !word.contains([',', '\r', '\n', '\0'])
        })
        .take(48);
    unique_words(user.chain(defaults.iter().copied())).join(",")
}

pub(super) fn unique_words<'a>(words: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut unique: Vec<&str> = Vec::new();
    for word in words {
        if !unique.iter().any(|seen| seen.eq_ignore_ascii_case(word)) {
            unique.push(word);
        }
    }
    unique
}

/// Drops standalone hesitation sounds. After one that opens a clause, the punctuation that follows
/// it goes too, so "嗯，我想想" becomes "我想想" rather than "，我想想".
pub(super) fn remove_fillers(text: &str) -> String {
    const ENGLISH: &[&str] = &["um", "umm", "uh", "uhh", "uhm", "erm", "hmm", "hm", "mm"];
    let chars: Vec<char> = text.chars().collect();
    let pause =
        |c: char| c.is_whitespace() || c.is_ascii_punctuation() || "，。、；：！？…～".contains(c);
    let filler_len = |at: usize| -> usize {
        if matches!(chars[at], '嗯' | '呃') {
            return chars[at..]
                .iter()
                .take_while(|c| matches!(c, '嗯' | '呃'))
                .count();
        }
        if at > 0 && chars[at - 1].is_ascii_alphanumeric() {
            return 0;
        }
        let len = chars[at..]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        let word: String = chars[at..at + len]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        let joined = chars
            .get(at + len)
            .is_some_and(|next| next.is_ascii_alphanumeric() || matches!(next, '-' | '\''));
        if len > 0 && !joined && ENGLISH.contains(&word.as_str()) {
            len
        } else {
            0
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        let len = filler_len(at);
        if len == 0 {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        at += len;
        if out.trim_end().chars().last().is_none_or(pause) {
            while at < chars.len() && pause(chars[at]) {
                at += 1;
            }
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    for c in out.trim().chars() {
        if !(c == ' ' && collapsed.ends_with(' ')) {
            collapsed.push(c);
        }
    }
    collapsed
}
