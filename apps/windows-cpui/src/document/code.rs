use super::*;

/// `block` with the container layout of `beside`, a line of the same code block, without its
/// list markers or leading margin.
pub(super) fn beside<I>(source: &Block<I>, block: Block<I>) -> Block<I> {
    match source.markup() {
        Some(layout) => Block::Markup {
            layout: Markup {
                markers: Vec::new(),
                before: None,
                ..layout.clone()
            },
            block: Box::new(block),
        },
        None => block,
    }
}

/// Fold in a single forward pass. The ordinal counts every fence, including short ones,
/// so expanding one fence never changes the identity of a later one.
pub(crate) fn fold_code<I>(blocks: &mut Vec<Block<I>>, open: impl Fn(usize) -> bool) {
    if blocks.len() <= CODE_FOLD + 1 {
        return;
    }
    let mut ordinal = 0;
    let mut at = 0;
    while at < blocks.len() {
        if !matches!(blocks[at].content(), Block::CodeHeader(..)) {
            at += 1;
            continue;
        }
        let lines = code_lines(&blocks[at + 1..]);
        if lines > CODE_FOLD {
            break;
        }
        at += lines + 1;
        ordinal += 1;
    }
    if at == blocks.len() {
        return;
    }

    // Leave short answers untouched and move the remaining suffix at most once.
    let mut tail = blocks.split_off(at).into_iter();
    while let Some(block) = tail.next() {
        let header = matches!(block.content(), Block::CodeHeader(..));
        blocks.push(block);
        if !header {
            continue;
        }
        let lines = code_lines(tail.as_slice());
        let index = ordinal;
        ordinal += 1;
        if lines <= CODE_FOLD {
            blocks.extend(tail.by_ref().take(lines));
            continue;
        }
        let shown = if open(index) { lines } else { CODE_SHOWN };
        let hidden = lines - shown;
        let anchor = if hidden == 0 { shown - 1 } else { shown };
        let control = beside(&tail.as_slice()[anchor], Block::CodeFold(hidden));
        blocks.extend(tail.by_ref().take(shown));
        if hidden != 0 {
            tail.nth(hidden - 1);
        }
        blocks.push(control);
    }
}

pub(super) fn code_lines<I>(blocks: &[Block<I>]) -> usize {
    blocks
        .iter()
        .take_while(|block| matches!(block.content(), Block::Highlighted(_)))
        .count()
}

/// Opens or folds the code block whose control is `blocks[fold]` again, highlighting its lines
/// anew from the header's text when opening. Returns the header's index.
pub(crate) fn toggle_code<I>(blocks: &mut Vec<Block<I>>, fold: usize) -> Option<usize> {
    toggle_code_with_lines(blocks, fold, None)
}

pub(crate) fn toggle_code_with_lines<I>(
    blocks: &mut Vec<Block<I>>,
    fold: usize,
    prepared: Option<Vec<Block<I>>>,
) -> Option<usize> {
    let Block::CodeFold(hidden) = blocks.get(fold)?.content() else {
        return None;
    };
    let hidden = *hidden;
    let header = blocks[..fold]
        .iter()
        .rposition(|block| matches!(block.content(), Block::CodeHeader(..)))?;
    if hidden == 0 {
        let lines = fold - header - 1;
        let first_hidden = header + 1 + CODE_SHOWN;
        let control = beside(
            &blocks[first_hidden],
            Block::CodeFold(lines.saturating_sub(CODE_SHOWN)),
        );
        blocks.splice(first_hidden..=fold, [control]);
    } else {
        let Block::CodeHeader(language, text) = blocks[header].content() else {
            return None;
        };
        let mut lines =
            prepared.unwrap_or_else(|| crate::syntax::Code::new(language).lines_as(text));
        for line in &mut lines {
            *line = beside(&blocks[fold], std::mem::replace(line, Block::CodeEnd));
        }
        lines.push(beside(&blocks[fold], Block::CodeFold(0)));
        blocks.splice(header + 1..=fold, lines);
    }
    Some(header)
}
