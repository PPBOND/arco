use arco_proto::ToolContent;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Context,
    Add,
    Delete,
    Hunk,
}
pub(crate) fn hunk_lengths(line: &str) -> Option<(u64, u64)> {
    let mut ranges = line.strip_prefix("@@ ")?.split_whitespace();
    let old = ranges.next()?.strip_prefix('-')?;
    let new = ranges.next()?.strip_prefix('+')?;
    let length = |range: &str| match range.split_once(',') {
        Some((_, length)) => length.parse().ok(),
        None => range.parse::<u64>().ok().map(|_| 1),
    };
    Some((length(old)?, length(new)?))
}
fn aligned<'a>(old: &'a str, new: &'a str, mut emit: impl FnMut(Change, &'a str)) {
    let mut a = old.split('\n').peekable();
    let mut b = new.split('\n').peekable();
    while let Some(&line) = a.peek()
        && b.next_if_eq(&line).is_some()
    {
        emit(Change::Context, line);
        a.next();
    }
    // Keep the common tail as a slice, including a possible final empty line.
    let mut a = a.rev().peekable();
    let mut b = b.rev().peekable();
    let mut suffix = old.len() + 1;
    while let Some(&line) = a.peek()
        && b.next_if_eq(&line).is_some()
    {
        suffix -= line.len() + 1;
        a.next();
    }
    let a: Vec<_> = a.rev().collect();
    let b: Vec<_> = b.rev().collect();
    let (mut i, mut j) = (0, 0);
    let mut gap = |end_a: usize, end_b: usize| {
        while i < end_a && j < end_b && a[i] == b[j] {
            emit(Change::Context, a[i]);
            i += 1;
            j += 1;
        }
        let mut common = 0;
        while end_a - common > i
            && end_b - common > j
            && a[end_a - common - 1] == b[end_b - common - 1]
        {
            common += 1;
        }
        while i < end_a - common {
            emit(Change::Delete, a[i]);
            i += 1;
        }
        while j < end_b - common {
            emit(Change::Add, b[j]);
            j += 1;
        }
        while i < end_a {
            emit(Change::Context, a[i]);
            i += 1;
        }
        j = end_b;
    };
    // Every gap includes its next unique anchor, so the closure advances both cursors.
    for (end_a, end_b) in unique_anchors(&a, &b) {
        gap(end_a + 1, end_b + 1);
    }
    gap(a.len(), b.len());
    if let Some(tail) = old.get(suffix..) {
        for line in tail.split('\n') {
            emit(Change::Context, line);
        }
    }
}

fn unique_anchors<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(usize, usize)> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let unique = |lines: &[&'a str]| {
        let mut positions = HashMap::new();
        for (at, &text) in lines.iter().enumerate() {
            positions
                .entry(text)
                .and_modify(|p| *p = None)
                .or_insert(Some(at));
        }
        positions
    };
    let left = unique(a);
    let right = unique(b);
    let mut pairs = Vec::<(usize, usize)>::new();
    let mut tails = Vec::<usize>::new();
    let mut previous = Vec::<Option<usize>>::new();
    for (at, &text) in a.iter().enumerate() {
        if left[&text] != Some(at) {
            continue;
        }
        let Some(&Some(next)) = right.get(text) else {
            continue;
        };
        let pos = tails.partition_point(|&p| pairs[p].1 < next);
        previous.push(pos.checked_sub(1).map(|i| tails[i]));
        if pos == tails.len() {
            tails.push(pairs.len())
        } else {
            tails[pos] = pairs.len()
        }
        pairs.push((at, next));
    }
    let mut anchors = Vec::new();
    let mut cursor = tails.last().copied();
    while let Some(at) = cursor {
        anchors.push(pairs[at]);
        cursor = previous[at];
    }
    anchors.reverse();
    anchors
}
pub(crate) fn visit<'a>(content: &'a ToolContent, mut emit: impl FnMut(Change, &'a str)) {
    let ToolContent::Diff {
        old_text,
        new_text,
        unified,
        ..
    } = content
    else {
        return;
    };
    if let Some(text) = unified.as_deref().filter(|s| !s.is_empty()) {
        visit_unified(text, emit);
    } else if let (Some(old), Some(new)) = (old_text, new_text) {
        aligned(old, new, emit)
    } else if let Some(old) = old_text {
        // A deleted file has no new side to align with an empty line.
        for line in old.split_terminator('\n') {
            emit(Change::Delete, line)
        }
    } else if let Some(new) = new_text {
        for line in new.split('\n') {
            emit(Change::Add, line)
        }
    }
}

fn visit_unified<'a>(text: &'a str, mut emit: impl FnMut(Change, &'a str)) {
    let hunks = text.split('\n').any(|line| line.starts_with("@@"));
    let (mut old, mut new) = (0u64, 0u64);
    let mut file_header = false;
    // A final newline terminates the last hunk row. An actual blank
    // context line still contains the leading space.
    let text = if hunks {
        text.strip_suffix('\n').unwrap_or(text)
    } else {
        text
    };
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        if !hunks {
            emit(Change::Add, line);
            continue;
        }
        if old != 0 || new != 0 {
            if let Some(text) = line.strip_prefix('+') {
                new = new.saturating_sub(1);
                emit(Change::Add, text)
            } else if let Some(text) = line.strip_prefix('-') {
                old = old.saturating_sub(1);
                emit(Change::Delete, text)
            } else if line.starts_with('\\') {
                emit(Change::Context, line)
            } else {
                old = old.saturating_sub(1);
                new = new.saturating_sub(1);
                emit(Change::Context, line.strip_prefix(' ').unwrap_or(line))
            }
            continue;
        }
        let header = line.starts_with("diff --git")
            || line.starts_with("index ")
            || (line.starts_with("--- ")
                && lines.peek().is_some_and(|next| next.starts_with("+++ ")))
            || (file_header && line.starts_with("+++ "));
        file_header = header;
        if !header {
            if line.starts_with("@@") {
                (old, new) = hunk_lengths(line).unwrap_or((0, 0));
                emit(Change::Hunk, line)
            } else if let Some(text) = line.strip_prefix('+') {
                emit(Change::Add, text)
            } else if let Some(text) = line.strip_prefix('-') {
                emit(Change::Delete, text)
            } else {
                emit(Change::Context, line.strip_prefix(' ').unwrap_or(line))
            }
        }
    }
}
#[derive(Default)]
pub(crate) struct Summary {
    pub total: (u64, u64),
    pub parts: Vec<(usize, u64, u64)>,
}

pub(crate) fn summarize(content: &[ToolContent]) -> Summary {
    let mut result = Summary::default();
    for (index, part) in content.iter().enumerate() {
        if matches!(part, ToolContent::Diff { .. }) {
            let (add, del) = counts(std::slice::from_ref(part));
            result.total.0 += add;
            result.total.1 += del;
            result.parts.push((index, add, del));
        }
    }
    result
}

pub(crate) fn counts(content: &[ToolContent]) -> (u64, u64) {
    let (mut additions, mut deletions) = (0, 0);
    for block in content {
        visit(block, |kind, _| match kind {
            Change::Add => additions += 1,
            Change::Delete => deletions += 1,
            _ => {}
        });
    }
    (additions, deletions)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn diff(old: Option<&str>, new: Option<&str>, unified: Option<&str>) -> ToolContent {
        ToolContent::Diff {
            path: "fixture".into(),
            old_text: old.map(str::to_owned),
            new_text: new.map(str::to_owned),
            unified: unified.map(str::to_owned),
        }
    }
    #[test]
    fn headers_hunks_and_trailing_empty_lines_follow_the_shipping_contract() {
        assert_eq!(counts(&[diff(None, Some("one\ntwo\n"), None)]), (3, 0));
        assert_eq!(
            counts(&[diff(
                None,
                Some("ignored"),
                Some("--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n")
            )]),
            (1, 1)
        );
        assert_eq!(
            counts(&[diff(Some("old"), None, Some("no hunk\n"))]),
            (2, 0)
        );
        assert_eq!(counts(&[diff(Some("a\n"), Some("b\n"), None)]), (1, 1));
        assert_eq!(
            counts(&[diff(Some("same"), Some("same"), Some(""))]),
            (0, 0)
        );
    }
    #[test]
    fn deleted_files_have_no_new_side_or_synthetic_context() {
        for text in ["old", "old\n", "old\n\n"] {
            let block = diff(Some(text), None, None);
            let mut rows = Vec::new();
            visit(&block, |kind, line| rows.push((kind, line)));
            let mut expected = vec![(Change::Delete, "old")];
            if text.ends_with("\n\n") {
                expected.push((Change::Delete, ""));
            }
            assert_eq!(rows, expected);
        }
        let summary = summarize(&[
            diff(Some("old"), None, None),
            diff(None, None, None),
            diff(Some(""), None, None),
        ]);
        assert_eq!(summary.parts, [(0, 0, 1), (1, 0, 0), (2, 0, 0)]);
        assert_eq!(summary.total, (0, 1));
    }
    #[test]
    fn hunk_lines_that_look_like_file_headers_stay_changes() {
        let patch = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n--- i;\n+++ j;\n keep\n\\ No newline at end of file\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-old\n+new\n";
        let block = diff(None, None, Some(patch));
        let mut rows = Vec::new();
        visit(&block, |kind, text| rows.push((kind, text.to_owned())));
        assert!(rows.contains(&(Change::Delete, "-- i;".into())));
        assert!(rows.contains(&(Change::Add, "++ j;".into())));
        assert!(!rows.iter().any(|(_, text)| text.contains("a/y")));
        assert_eq!(counts(&[block]), (2, 2));
        assert_eq!(
            counts(&[diff(None, None, Some("@@ -1  +1 @@\n--- old\n+++ new\n"))]),
            (1, 1)
        );
        assert_eq!(
            counts(&[diff(None, None, Some("@@\n--- lone\n+added\n"))]),
            (1, 1)
        );
    }
    #[test]
    fn patience_anchors_preserve_context_and_duplicate_line_gaps() {
        let block = diff(
            Some("head\nleft\nunique\nrepeat\nrepeat\ntail"),
            Some("head\nright\nunique\nrepeat\nextra\nrepeat\ntail"),
            None,
        );
        let mut rows = Vec::new();
        visit(&block, |kind, text| rows.push((kind, text.to_owned())));
        assert_eq!(
            rows,
            vec![
                (Change::Context, "head".into()),
                (Change::Delete, "left".into()),
                (Change::Add, "right".into()),
                (Change::Context, "unique".into()),
                (Change::Context, "repeat".into()),
                (Change::Add, "extra".into()),
                (Change::Context, "repeat".into()),
                (Change::Context, "tail".into())
            ]
        );
    }
    #[test]
    fn aligned_edges_preserve_both_texts_including_empty_and_unicode_lines() {
        let samples = [
            "",
            "\n",
            "中",
            "中\n",
            "中\n\n尾",
            "中\nx\n尾",
            "x\n尾",
            "\r\n尾",
        ];
        for old in samples {
            for new in samples {
                let mut before = Vec::new();
                let mut after = Vec::new();
                aligned(old, new, |kind, text| {
                    if kind != Change::Add {
                        before.push(text);
                    }
                    if kind != Change::Delete {
                        after.push(text);
                    }
                });
                assert_eq!(before, old.split('\n').collect::<Vec<_>>());
                assert_eq!(after, new.split('\n').collect::<Vec<_>>());
            }
        }
    }
    #[test]
    fn large_unique_and_repeated_files_keep_both_end_contexts() {
        let old: String = (0..30000).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 15000\n", "replacement 中文\n");
        assert_eq!(counts(&[diff(Some(&old), Some(&new), None)]), (1, 1));
        let old = format!("head\n{}tail", "repeat\n".repeat(30000));
        let new = format!("head\n{}new\ntail", "repeat\n".repeat(30000));
        assert_eq!(counts(&[diff(Some(&old), Some(&new), None)]), (1, 0));
    }
}
