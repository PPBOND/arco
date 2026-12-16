//! Case-insensitive message matching and conservative JSON prefiltering.
use arco_proto::rpc::ThreadFindMatch;

pub(crate) struct MessageSearch {
    finder: memchr::memmem::Finder<'static>,
    ascii: bool,
    /// The needle has no character a JSON writer escapes, so it appears verbatim in the raw JSON
    /// of any message whose text contains it.
    #[cfg(any(test, feature = "codex"))]
    verbatim_in_json: bool,
    folded: Vec<u8>,
}

/// Lowercases `text` into `folded` when only ASCII letters change, which covers CJK and most
/// prose. Returns false when a non-ASCII character has another lowercase form.
fn fold_ascii(text: &str, folded: &mut Vec<u8>) -> bool {
    if !text.is_ascii() {
        let invariant = text.chars().filter(|c| !c.is_ascii()).all(|c| {
            let mut lower = c.to_lowercase();
            lower.next() == Some(c) && lower.next().is_none()
        });
        if !invariant {
            return false;
        }
    }
    folded.clear();
    folded.extend_from_slice(text.as_bytes());
    folded.make_ascii_lowercase();
    true
}

impl MessageSearch {
    pub(crate) fn new(query: &str) -> Option<Self> {
        if query.trim().is_empty() {
            return None;
        }
        let needle = query.to_lowercase();
        Some(Self {
            finder: memchr::memmem::Finder::new(needle.as_bytes()).into_owned(),
            ascii: needle.is_ascii(),
            #[cfg(any(test, feature = "codex"))]
            verbatim_in_json: !needle
                .chars()
                .any(|c| c == '"' || c == '\\' || c == '/' || c.is_control()),
            folded: Vec::new(),
        })
    }

    /// Whether a stored JSON item can hold a match, checked on its raw text so that rows which
    /// cannot match are never parsed. False only when no field of `raw` can contain the needle.
    #[cfg(any(test, feature = "codex"))]
    pub(crate) fn may_match_json(&mut self, raw: &str) -> bool {
        if !self.verbatim_in_json || memchr::memmem::find(raw.as_bytes(), b"\\u").is_some() {
            return true;
        }
        // Reject the common ASCII miss without lowercasing or copying the
        // entire JSON string. Kelvin sign and dotted I need Unicode folding.
        if self.ascii && self.finder.needle().len() <= 32 {
            let needle = self.finder.needle();
            let bytes = raw.as_bytes();
            if (needle.contains(&b'k') && raw.contains('\u{212a}'))
                || (needle.contains(&b'i') && raw.contains('\u{130}'))
            {
                return true;
            }
            let first = needle[0];
            return memchr::memchr2_iter(first, first.to_ascii_uppercase(), bytes).any(|start| {
                bytes
                    .get(start..start + needle.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(needle))
            });
        }
        if !self.fold(raw) {
            return true;
        }
        self.finder.find(&self.folded).is_some()
    }

    /// Lowercases `text` into `folded` as `to_lowercase` would for this needle. An ASCII needle
    /// only matches ASCII, which only ASCII letters and the Kelvin sign and dotted capital I
    /// lowercase to, so other characters need no check; that check cost most of a search
    /// through Chinese text.
    fn fold(&mut self, text: &str) -> bool {
        if !self.ascii {
            return fold_ascii(text, &mut self.folded);
        }
        if text.contains(['\u{212A}', '\u{130}']) {
            return false;
        }
        self.folded.clear();
        self.folded.extend_from_slice(text.as_bytes());
        self.folded.make_ascii_lowercase();
        true
    }

    #[cfg(feature = "codex")]
    pub(crate) fn find_folded(
        &self,
        id: &str,
        ordinal: u64,
        text: &str,
    ) -> Option<ThreadFindMatch> {
        let count = self.finder.find_iter(text.as_bytes()).count();
        Self::result(id, ordinal, count)
    }
    pub(crate) fn find(&mut self, id: &str, ordinal: u64, text: &str) -> Option<ThreadFindMatch> {
        let count = if text.is_ascii() {
            if !self.ascii {
                return None;
            }
            let bytes = text.as_bytes();
            let haystack = if bytes.iter().any(u8::is_ascii_uppercase) {
                self.folded.clear();
                self.folded.extend_from_slice(bytes);
                self.folded.make_ascii_lowercase();
                &self.folded
            } else {
                bytes
            };
            self.finder.find_iter(haystack).count()
        } else if self.fold(text) {
            self.finder.find_iter(&self.folded).count()
        } else {
            self.finder
                .find_iter(text.to_lowercase().as_bytes())
                .count()
        };
        Self::result(id, ordinal, count)
    }

    fn result(id: &str, ordinal: u64, count: usize) -> Option<ThreadFindMatch> {
        (count > 0).then(|| ThreadFindMatch {
            item_id: id.to_owned(),
            ordinal,
            count: u32::try_from(count).unwrap_or(u32::MAX),
        })
    }
}
