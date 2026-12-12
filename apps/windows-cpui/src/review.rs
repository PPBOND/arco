//! Review drafts use the same textual wire representation as the web composer.
use crate::assets;
use arco_proto::rpc::{ReviewNote, ReviewSide};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Draft {
    #[serde(flatten)]
    pub note: ReviewNote,
    pub agent_path: String,
    pub commit: Option<String>,
}
impl Draft {
    pub fn label(&self, agent: bool) -> String {
        let range = describe(&self.note);
        let path = if agent {
            &self.agent_path
        } else {
            &self.note.path
        };
        let commit = self
            .commit
            .as_ref()
            .map(|id| format!(" @ {}", id.chars().take(7).collect::<String>()))
            .unwrap_or_default();
        format!("{path}:{range}{commit}")
    }
    pub fn message(&self) -> String {
        format!("{}\n{}", self.label(true), self.note.text)
    }
}
pub(crate) fn describe(note: &ReviewNote) -> String {
    let end = if note.start_line == note.end_line {
        String::new()
    } else {
        format!("–{}", note.end_line)
    };
    let side = match note.side {
        ReviewSide::Source => String::new(),
        ReviewSide::Old => format!(" · {}", assets::t("review.old")),
        ReviewSide::New => format!(" · {}", assets::t("review.new")),
    };
    format!("{}{end}{side}", note.start_line)
}
pub(crate) fn path(root: &str, path: &str) -> String {
    if root.is_empty() || path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':') {
        return path.into();
    }
    let windows = root.as_bytes().get(1) == Some(&b':') || root.starts_with("\\\\");
    format!(
        "{}{}{}",
        root.trim_end_matches(['/', '\\']),
        if windows { "\\" } else { "/" },
        if windows {
            path.replace('/', "\\")
        } else {
            path.into()
        }
    )
}

/// Disjoint union intervals: O(n log n) once per reply, O(log n) per visible row.
#[derive(Default)]
pub(crate) struct Marks(BTreeMap<String, Vec<(u32, u32)>>);
impl Marks {
    pub fn rebuild(&mut self, review: &Value) {
        self.0.clear();
        for note in review["notes"].as_array().into_iter().flatten() {
            if note["snapshot"] != review["snapshot"] {
                continue;
            }
            if let (Some(side), Some(start), Some(end)) = (
                note["side"].as_str(),
                note["startLine"].as_u64(),
                note["endLine"].as_u64(),
            ) {
                self.0
                    .entry(side.into())
                    .or_default()
                    .push((start as u32, end as u32));
            }
        }
        for intervals in self.0.values_mut() {
            intervals.sort_unstable();
            let mut count = 0;
            for i in 0..intervals.len() {
                let next = intervals[i];
                if count > 0 && next.0 <= intervals[count - 1].1.saturating_add(1) {
                    intervals[count - 1].1 = intervals[count - 1].1.max(next.1);
                } else {
                    intervals[count] = next;
                    count += 1;
                }
            }
            intervals.truncate(count);
        }
    }
    pub fn contains(&self, side: &str, line: u32) -> bool {
        self.overlaps(side, line, line)
    }
    pub fn overlaps(&self, side: &str, start: u32, end: u32) -> bool {
        let Some(ranges) = self.0.get(side) else {
            return false;
        };
        let i = ranges.partition_point(|range| range.0 <= end);
        i > 0 && start <= ranges[i - 1].1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn note_marks_merge_overlaps_and_exclude_other_snapshots_and_sides() {
        let mut marks = Marks::default();
        marks.rebuild(&json!({"snapshot":"now","notes":[
            {"snapshot":"now","side":"old","startLine":2,"endLine":5},
            {"snapshot":"now","side":"old","startLine":4,"endLine":8},
            {"snapshot":"now","side":"new","startLine":20,"endLine":22},
            {"snapshot":"before","side":"old","startLine":30,"endLine":35}]}));
        assert_eq!(marks.0["old"], [(2, 8)]);
        assert!(marks.contains("old", 8));
        assert!(!marks.contains("old", 9));
        assert!(!marks.contains("new", 8));
        assert!(!marks.contains("old", 30));
        assert!(marks.overlaps("old", 1, 2));
        assert!(marks.overlaps("old", 3, 4));
        assert!(marks.overlaps("old", 8, 12));
        assert!(marks.overlaps("old", 1, 12));
        assert!(!marks.overlaps("old", 9, 12));
        assert!(!marks.overlaps("old", 1, 1));
        assert!(!marks.overlaps("new", 2, 8));
    }
    #[test]
    fn review_paths_keep_absolute_unc_and_old_rename_targets() {
        assert_eq!(path("C:\\repo", "old/name.rs"), "C:\\repo\\old\\name.rs");
        assert_eq!(path("C:\\repo", "D:\\elsewhere.rs"), "D:\\elsewhere.rs");
        assert_eq!(
            path("\\\\server\\repo", "src/file"),
            "\\\\server\\repo\\src\\file"
        );
        assert_eq!(path("/repo/", "src/file"), "/repo/src/file");
    }
    #[test]
    fn review_only_send_preserves_newly_staged_notes_and_uses_original_owner() {
        let mut app = crate::Conversation::default();
        app.product.connected = true;
        app.selected = "chat".into();
        let note = |id: &str| json!({"id":id,"snapshot":"fixed","side":"old","path":"old.rs","startLine":4,"endLine":6,"text":"check 中文"});
        app.stage_review(
            ("chat".into(), "C:/repo".into(), Some("abcdef012345".into())),
            &note("first"),
        );
        app.stage_review(
            ("chat".into(), "C:/repo".into(), Some("abcdef012345".into())),
            &note("first"),
        );
        assert_eq!(app.product.reviews["chat"].len(), 1);
        app.send_draft();
        let id = app.product.next;
        match &app.product.pending[&id] {
            crate::application::Pending::Sent { params, .. } => {
                let text = params["content"][0]["text"].as_str().unwrap();
                assert!(text.contains("C:/repo\\old.rs:4–6"));
                assert!(text.ends_with("@ abcdef0\ncheck 中文"));
            }
            _ => panic!("review-only send must be possible"),
        }
        app.stage_review(("chat".into(), "C:/repo".into(), None), &note("later"));
        app.selected = "other".into();
        app.drafts.insert("other".into(), "new draft".into());
        app.receive_reply(id, json!({}));
        assert_eq!(app.product.reviews["chat"][0].note.id, "later");
        assert_eq!(app.drafts["other"], "new draft");
    }
}
