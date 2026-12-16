use super::*;
fn context(source: &str) -> Context {
    let (blocks, capture) = super::super::markdown_stream(source);
    capture.finish(&blocks)
}
fn paragraph(block: &Block) -> String {
    match block.content() {
        Block::Paragraph(runs, _) => runs.iter().map(|run| run.text.as_str()).collect(),
        Block::Highlighted(runs) => runs.iter().map(|run| run.text.as_str()).collect(),
        _ => panic!("Expected projected text"),
    }
}

#[test]
fn context_stubs_preserve_empty_items_lazy_continuations_and_ordered_counter_width_changes() {
    let mut zero = self::context("0. First\n");
    let id = match zero.path[0] {
        Indent::List { id, item: 0, .. } => id,
        _ => panic!("Ordered zero is valid"),
    };
    for expected in 1..3 {
        let (blocks, _, _) = zero.project("99. Next\n").unwrap();
        assert!(
            matches!(zero.path[0], Indent::List { id: actual, item, .. } if actual == id && item == expected)
        );
        assert_eq!(
            blocks[0].markup().unwrap().markers[0].kind,
            MarkerKind::Ordered(expected)
        );
    }
    let mut context = context("9. First\n");
    for expected in 10..14 {
        let (blocks, work, replace) = context.project("99. Next\n").unwrap();
        assert!(!replace && work < 512);
        assert_eq!(blocks.len(), 1);
        assert_eq!(paragraph(&blocks[0]), "Next");
        assert_eq!(
            blocks[0].markup().unwrap().markers[0].kind,
            MarkerKind::Ordered(expected)
        );
        let (blocks, _, _) = context.project("   continuation 中文\n").unwrap();
        assert_eq!(paragraph(&blocks[0]), "continuation 中文");
        assert!(blocks[0].markup().unwrap().markers.is_empty());
    }
    let (blocks, _, _) = context.project("99.\n").unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(paragraph(&blocks[0]), "");
    assert_eq!(
        blocks[0].markup().unwrap().markers[0].kind,
        MarkerKind::Ordered(14)
    );
    assert!(
        blocks
            .iter()
            .all(|block| !paragraph(block).contains("context"))
    );
}

#[test]
fn long_fence_semantics_and_context_limits_are_preserved_without_shortening_the_fence() {
    let mut oversized = self::context(&format!("> ```{}\n", "language".repeat(1024)));
    assert!(oversized.project("> body\n").is_none());
    let fence = "`".repeat(1000);
    let mut context = context(&format!("> {fence}rust\n"));
    let (blocks, _, _) = context
        .project(&format!("> {}\n", "`".repeat(400)))
        .unwrap();
    assert!(
        blocks
            .iter()
            .all(|block| !matches!(block.content(), Block::CodeEnd))
    );
    assert!(
        blocks
            .iter()
            .any(|block| matches!(block.content(), Block::Highlighted(..)))
    );
    let (blocks, _, _) = context.project(&format!("> {fence}\n")).unwrap();
    assert_eq!(
        blocks
            .iter()
            .filter(|block| matches!(block.content(), Block::CodeEnd))
            .count(),
        1
    );
    let mut context = self::context(&format!("{}deep\n", "> ".repeat(MAX_DEPTH + 1)));
    assert!(context.project("> tail\n").is_none());
    let mut context = self::context(">     first indented\n");
    let (blocks, _, _) = context.project(">     second indented\n").unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(matches!(blocks[0].content(), Block::Highlighted(..)));
    assert_eq!(paragraph(&blocks[0]), "second indented");
    let (blocks, _, _) = context.project("> outside code\n").unwrap();
    assert!(matches!(blocks[0].content(), Block::CodeEnd));
    assert_eq!(paragraph(&blocks[1]), "outside code");
}

#[test]
fn canonical_snapshot_replaces_the_provisional_table_basis_without_reappending_old_cells() {
    let mut context = context("> paragraph\n");
    let (_, _, replace) = context.project("> | A | B |\n").unwrap();
    assert!(!replace);
    let (header, _, replace) = context.project("> | --- | --- |\n").unwrap();
    assert!(replace && header.len() == 1);
    assert!(matches!(header[0].content(), Block::Table(_, true)));
    let (body, _, _) = context.project("> | first | last |\n").unwrap();
    assert!(
        !header[0]
            .markup()
            .unwrap()
            .table
            .as_ref()
            .unwrap()
            .is_last()
    );
    assert!(body[0].markup().unwrap().table.as_ref().unwrap().is_last());
    context = self::context("> | A | B |\n> | --- | --- |\n> | first | last |\n");
    let (next, _, _) = context.project("> | second | final |\n").unwrap();
    assert_eq!(next.len(), 1);
    assert!(next[0].markup().unwrap().table.as_ref().unwrap().is_last());
    let last = next[0].markup().unwrap().table.clone().unwrap();
    let (_, _, _) = context.project(">\n").unwrap();
    let (outside, _, _) = context.project("> outside | prose\n").unwrap();
    assert!(matches!(outside[0].content(), Block::Paragraph(..)));
    assert_eq!(paragraph(&outside[0]), "outside | prose");
    assert!(last.is_last());
    let mut context =
        self::context("1. Lead\n\n   | A | B |\n   | --- | --- |\n   | first | last |\n");
    let last = context.table.clone().unwrap();
    context.project("\n").unwrap();
    let (outside, _, _) = context.project("   outside | prose\n").unwrap();
    assert!(matches!(outside[0].content(), Block::Paragraph(..)));
    assert!(last.is_last());
}
