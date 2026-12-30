//! The line of a reply that is still arriving, laid out as it will look once its marks close.
//! Otherwise the stars, backticks and bars of Markdown show until the paragraph ends, and the text
//! jumps when they go.
use super::{Block, markdown};
use std::borrow::Cow;

/// The last line of a reply so far, outside code, lists and quotes. An empty [`Block::Live`]
/// shows nothing.
pub(crate) fn unfinished(line: &str) -> Block {
    let text = line.trim_end_matches(['\r', '\n']);
    // A growing sentence without Markdown delimiters is a single body run.
    if text.starts_with(char::is_alphabetic)
        && !text.ends_with(char::is_whitespace)
        && text
            .bytes()
            .all(|b| !b.is_ascii() || b.is_ascii_alphanumeric() || b" .,!?;:()-".contains(&b))
    {
        return Block::Paragraph(
            vec![super::Run {
                text: text.into(),
                ..Default::default()
            }]
            .into(),
            crate::typography::BODY,
        );
    }
    if bare_mark(text) {
        return Block::Live(String::new());
    }
    let mut blocks = markdown(&closed(text));
    match blocks.as_slice() {
        // An image or a link's address, which shows nothing by itself.
        [] => Block::Live(String::new()),
        [block]
            if matches!(
                block.content(),
                Block::Paragraph(..) | Block::Table(_, true)
            ) =>
        {
            blocks.swap_remove(0)
        }
        _ => Block::Live(text.to_owned()),
    }
}

/// The row of a table that is still arriving, below the table's first two lines.
pub(crate) fn unfinished_row(header: &str, line: &str) -> Option<Block> {
    let text = line.trim_end_matches(['\r', '\n']);
    if text.trim_matches([' ', '|']).is_empty() {
        return Some(Block::Live(String::new()));
    }
    markdown(&format!("{header}{}", close_marks(text)))
        .into_iter()
        .rfind(|block| matches!(block.content(), Block::Table(_, false)))
}

/// Whether `line` separates a table's header from its rows.
pub(crate) fn table_rule(line: &str) -> bool {
    let line = line.trim();
    line.contains('|') && line.contains('-') && line.chars().all(|c| "|-: ".contains(c))
}

/// Text that is only a mark so far. What it starts is not known yet, and it never shows.
fn bare_mark(text: &str) -> bool {
    let text = text.trim();
    let first = text.chars().next();
    text.starts_with("```")
        || text.starts_with("~~~")
        || text.starts_with('|') && text.chars().all(|c| "|-: ".contains(c))
        || first.is_some_and(|c| "#*_`~-+>=".contains(c) && text.chars().all(|other| other == c))
}

/// `text` with its open marks closed. Its last line can be the header of a table.
pub(crate) fn closed(text: &str) -> Cow<'_, str> {
    let last = text.rsplit('\n').next().unwrap_or(text);
    let row = last.trim();
    if !row.starts_with('|') || table_rule(row) {
        return close_marks(text);
    }
    let cells = row[1..].trim_end_matches('|').split('|').count();
    let mut text = close_marks(text).into_owned();
    text.push('\n');
    text.push('|');
    text.push_str(&"---|".repeat(cells));
    Cow::Owned(text)
}

/// Closes what is open at the end: emphasis, code and links. A mark with nothing after it yet goes,
/// and of a link only the label shows until its address is whole.
pub(crate) fn close_marks(text: &str) -> Cow<'_, str> {
    if !text.contains(['*', '`', '~', '[']) {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    // Each open mark: its character and how many there are.
    let mut open: Vec<(u8, usize)> = Vec::new();
    let mut stars = 0usize;
    let mut tildes = 0usize;
    let mut next_bracket = 0;
    let mut end = text.len();
    let mut at = 0;
    while at < bytes.len() {
        let mark = bytes[at];
        match mark {
            b'\\' => at += 2,
            b'`' => {
                let count = run(bytes, at);
                let from = at + count;
                match closing(bytes, from, count) {
                    Some(after) => at = after,
                    None if from == bytes.len() => {
                        end = at;
                        break;
                    }
                    None => {
                        // Inside code nothing else is a mark. Part of its end can be here.
                        let tail = bytes[from..]
                            .iter()
                            .rev()
                            .take_while(|b| **b == b'`')
                            .count();
                        end -= tail;
                        open.push((b'`', count));
                        break;
                    }
                }
            }
            b'*' | b'~' => {
                let count = run(bytes, at);
                let after = text[at + count..].chars().next();
                let before = text[..at].chars().next_back();
                let closes = before.is_some_and(|c| !c.is_whitespace());
                let (same, other) = if mark == b'*' {
                    (&mut stars, &mut tildes)
                } else {
                    (&mut tildes, &mut stars)
                };
                // A literal '~' must not scan a whole stack of open emphasis marks.
                if closes && *same > 0 {
                    while open.last().is_some_and(|(kind, _)| *kind != mark) {
                        open.pop();
                        *other -= 1;
                    }
                    let wanted = &mut open.last_mut().unwrap().1;
                    if count >= *wanted {
                        open.pop();
                        *same -= 1;
                    } else if after.is_none() {
                        // Half of the closing mark has arrived.
                        end = at;
                    } else {
                        *wanted -= count;
                    }
                } else if after.is_none() {
                    end = at;
                } else if after.is_some_and(|c| !c.is_whitespace())
                    && count <= 3
                    && (mark == b'*' || count == 2)
                {
                    open.push((mark, count));
                    *same += 1;
                }
                at += count;
            }
            b'[' => match link(text, at, &mut next_bracket) {
                Link::Open(label) => {
                    let image = at > 0 && bytes[at - 1] == b'!';
                    let mut shown = text[..at - usize::from(image)].to_owned();
                    if !image {
                        shown.push_str(label);
                    }
                    return Cow::Owned(close(shown, &open));
                }
                Link::Whole(after) => at = after,
                Link::Text => at += 1,
            },
            _ => at += 1,
        }
    }
    if end == text.len() && open.is_empty() {
        return Cow::Borrowed(text);
    }
    Cow::Owned(close(text[..end].to_owned(), &open))
}

fn close(mut text: String, open: &[(u8, usize)]) -> String {
    // A closing mark after a space would not close.
    if open.iter().any(|(kind, _)| *kind != b'`') {
        text.truncate(text.trim_end().len());
    }
    for (kind, count) in open.iter().rev() {
        text.extend(std::iter::repeat_n(char::from(*kind), *count));
    }
    text
}

fn run(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|b| **b == bytes[at]).count()
}

/// Where the code that `count` backticks opened ends.
fn closing(bytes: &[u8], mut at: usize, count: usize) -> Option<usize> {
    while at < bytes.len() {
        if bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let found = run(bytes, at);
        at += found;
        if found == count {
            return Some(at);
        }
    }
    None
}

enum Link<'a> {
    /// Only its label, or a part of it, is there.
    Open(&'a str),
    /// Where it ends.
    Whole(usize),
    Text,
}

/// What the bracket at `at` starts. One at the end of the text most often becomes a link.
fn link<'a>(text: &'a str, at: usize, next_bracket: &mut usize) -> Link<'a> {
    let rest = &text[at + 1..];
    // Nested or unmatched '[' characters share the same search for the next ']'.
    if *next_bracket <= at {
        *next_bracket = rest.find(']').map_or(text.len(), |end| at + 1 + end);
    }
    if *next_bracket == text.len() {
        return if rest.contains(['[', '\n']) {
            Link::Text
        } else {
            Link::Open(rest)
        };
    }
    let label = *next_bracket - at - 1;
    let after = &rest[label + 1..];
    match (after.strip_prefix('('), after.is_empty()) {
        (Some(address), _) => match address.find(')') {
            Some(end) => Link::Whole(at + 1 + label + 2 + end + 1),
            None => Link::Open(&rest[..label]),
        },
        (None, true) if label > 1 => Link::Open(&rest[..label]),
        _ => Link::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(line: &str) -> String {
        match unfinished(line).content() {
            Block::Paragraph(runs, _) => runs
                .iter()
                .map(|run| {
                    let mark = match (run.bold, run.italic, run.code, run.strike, run.heading) {
                        (_, _, _, _, true) => "h",
                        (true, ..) => "b",
                        (_, true, ..) => "i",
                        (_, _, true, ..) => "c",
                        (_, _, _, true, _) => "s",
                        _ => "",
                    };
                    if mark.is_empty() {
                        run.text.clone()
                    } else {
                        format!("<{mark}:{}>", run.text)
                    }
                })
                .collect(),
            Block::Table(cells, true) => cells
                .iter()
                .map(|cell| cell.iter().map(|run| run.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("|"),
            Block::Live(text) => format!("raw:{text}"),
            _ => panic!("{line}"),
        }
    }

    #[test]
    fn every_prefix_of_a_reply_shows_no_marks() {
        for line in [
            "这次改了 **三个地方**，入口在 `src/run.rs`，见 [说明](https://example.com/a) 和 ~~旧方案~~。",
            "**Bold *and italic* text** then `code` and ***both***.",
            "## 结论与 `下一步`",
            "| 情况 | **现在** | `改后` |",
        ] {
            for (end, _) in line.char_indices().chain([(line.len(), ' ')]) {
                let text = shown(&line[..end]);
                let text = text.strip_prefix("raw:").unwrap_or(&text);
                assert!(
                    !text.contains(['*', '`', '~', '(', '#']) && !text.contains("]"),
                    "{:?} shows {text:?}",
                    &line[..end]
                );
            }
        }
    }

    #[test]
    fn an_open_mark_shows_as_if_closed() {
        assert_eq!(shown("a **bold"), "a <b:bold>");
        assert_eq!(shown("a **bold "), "a <b:bold>");
        assert_eq!(shown("a **bold*"), "a <b:bold>");
        assert_eq!(shown("a **bold** and"), "a <b:bold> and");
        assert_eq!(shown("a **"), "a");
        assert_eq!(shown("run `cargo te"), "run <c:cargo te>");
        assert_eq!(shown("run ``a ` b`"), "run <c:a ` b>");
        assert_eq!(shown("**see `x"), "<b:see >".to_owned() + "<b:x>");
        assert_eq!(shown("## Titl"), "<h:Titl>");
        assert_eq!(shown("see [the gui"), "see the gui");
        assert_eq!(shown("see [the guide]"), "see the guide");
        assert_eq!(shown("see [the guide](https://exa"), "see the guide");
        assert_eq!(shown("**see [the guide](https://exa"), "<b:see the guide>");
        assert_eq!(shown("![chart](docs/ch"), "raw:");
        assert_eq!(shown("| a | b"), "a|b");
    }

    #[test]
    fn literal_tildes_leave_emphasis_open_and_nested_closers_discard_inner_marks() {
        let text = format!("{}{}", "*a ".repeat(1024), "b~ ".repeat(1024));
        assert_eq!(
            close_marks(&text),
            format!("{}{}", text.trim_end(), "*".repeat(1024))
        );
        assert_eq!(close_marks("**a ~~b** ~~c"), "**a ~~b** ~~c~~");
        assert_eq!(close_marks("~~a **b~~ **c"), "~~a **b~~ **c**");
    }

    #[test]
    fn unmatched_brackets_keep_the_last_partial_label_after_complete_links() {
        let prefix = format!("[one](a) {}[two](b) ", "[x] ".repeat(128));
        let nested = "[".repeat(2048);
        assert_eq!(
            close_marks(&format!("{prefix}{nested}[文档")),
            format!("{prefix}{nested}文档")
        );
    }

    #[test]
    fn growing_sentences_match_the_markdown_parser_up_to_the_first_markup() {
        for line in [
            "Hello, world!",
            "中文进度 123",
            "URL: https://example.com",
            "a **bold**",
            "one &amp; two",
            "外层\n# heading",
        ] {
            for (end, _) in line
                .char_indices()
                .skip(1)
                .chain(std::iter::once((line.len(), ' ')))
            {
                let slice = &line[..end];
                let expected = markdown(&closed(slice));
                if let [Block::Paragraph(reference, size)] = expected.as_slice() {
                    let Block::Paragraph(actual, actual_size) = unfinished(slice) else {
                        panic!("{slice}")
                    };
                    assert_eq!(actual_size, *size);
                    assert_eq!(actual.len(), reference.len(), "{slice}");
                    for (a, b) in actual.iter().zip(reference.iter()) {
                        assert_eq!(
                            (&a.text, &a.link, a.bold, a.italic),
                            (&b.text, &b.link, b.bold, b.italic),
                            "{slice}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn plain_text_keeps_its_stars_bars_and_dashes() {
        assert_eq!(shown("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(shown("snake_case_name"), "snake_case_name");
        assert_eq!(shown("a - b | c"), "a - b | c");
        assert_eq!(shown("~/work and [1]"), "~/work and [1]");
        assert_eq!(shown("[WARN] slow"), "[WARN] slow");
        assert_eq!(shown(r"\*literal"), "*literal");
    }

    #[test]
    fn a_mark_alone_and_a_table_rule_show_nothing() {
        for text in [
            "| :",
            "#",
            "##",
            "**",
            "`",
            "```",
            "```rust",
            "-",
            "|",
            "| --- | :-",
            "---",
        ] {
            assert_eq!(shown(text), "raw:", "{text}");
        }
        assert!(table_rule("|---|:-:|") && !table_rule("a - b") && !table_rule("---"));
    }

    #[test]
    fn a_row_that_arrives_has_the_columns_of_its_table() {
        let header = "| a | b |\n| --- | --- |\n";
        let Some(Block::Table(cells, false)) =
            unfinished_row(header, "| **one").map(|block| block.content().clone())
        else {
            panic!("no row");
        };
        assert_eq!(cells.len(), 2);
        assert!(cells[0][0].bold && cells[0][0].text == "one");
        assert!(matches!(
            unfinished_row(header, "| "),
            Some(Block::Live(text)) if text.is_empty()
        ));
    }
}
