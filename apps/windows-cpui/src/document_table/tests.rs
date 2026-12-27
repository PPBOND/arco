use super::*;
#[test]
fn columns_fit_the_content_keep_six_em_minima_and_scroll_when_they_cannot_fit() {
    assert_eq!(widths(&[120., 240.], 100., 400.), [120., 240.]);
    assert_eq!(widths(&[120., 240.], 100., 270.), [108.75, 161.25]);
    assert_eq!(widths(&[120., 240.], 100., 180.), [100., 100.]);
    assert!(widths(&[], 100., 180.).is_empty());
}

#[test]
fn streamed_rows_share_layout_and_do_not_revisit_previous_cells() {
    let mut header = crate::document::markdown("| Name | Count |\n| :--- | ---: |\n");
    let original = layout(&header[0]).unwrap();
    assert!(original.is_first() && original.is_last());
    for index in 0..256 {
        let mut next = crate::document::markdown(&format!(
            "| Name | Count |\n| :--- | ---: |\n| Row {index} | {index} |\n"
        ));
        let body = next
            .iter()
            .position(|block| matches!(block.content(), Block::Table(_, false)))
            .unwrap();
        next.drain(..body);
        append(&original, &mut next);
        let added = layout(&next[0]).unwrap();
        assert!(Arc::ptr_eq(&original.table, &added.table));
        assert_eq!(added.row, index + 1);
        assert!(!original.is_last() && added.is_last());
        header.extend(next);
    }
    let state = original.table.state.lock().unwrap();
    assert_eq!(state.rows.len(), 257);
    assert!(state.rows.iter().all(|row| row.cells.len() == 2));
    let Block::Table(cells, _) = header[1].content() else {
        unreachable!()
    };
    assert!(Arc::ptr_eq(cells, &state.rows[1].cells));
    assert_eq!(Arc::strong_count(cells), 2, "one block and one table row");
    assert_eq!(original.table.align, [Alignment::Left, Alignment::Right]);
    drop(state);
    let text = original.copy_text();
    assert_eq!(text.lines().count(), 257);
    assert!(text.starts_with("Name\tCount\nRow 0\t0\n"));
    assert!(text.ends_with("Row 255\t255"));
}

#[test]
fn partial_table_rows_share_geometry_without_enqueuing_cells_and_release_their_last_row_on_drop_or_commit()
 {
    let header = crate::document::markdown("| A | B |\n| --- | --- |\n");
    let original = layout(&header[0]).unwrap();
    let mut pending =
        crate::document::markdown("| A | B |\n| --- | --- |\n| pending | partial |\n");
    pending.remove(0);
    provisional(&original, &mut pending);
    let preview = layout(&pending[0]).unwrap();
    assert!(Arc::ptr_eq(&original.table, &preview.table));
    assert!(!original.is_last() && preview.is_last());
    assert_eq!(preview.copy_text(), "A\tB\npending\tpartial");
    {
        let state = original.table.state.lock().unwrap();
        assert_eq!(state.rows.len(), 1);
    }
    drop(preview);
    drop(pending);
    assert!(original.is_last());
    assert_eq!(original.copy_text(), "A\tB");
    let mut committed =
        crate::document::markdown("| A | B |\n| --- | --- |\n| complete | body |\n");
    committed.remove(0);
    let mut pending = committed.clone();
    provisional(&original, &mut pending);
    let previous = layout(&pending[0]).unwrap();
    provisional(&original, &mut pending);
    assert!(!previous.is_last() && layout(&pending[0]).unwrap().is_last());
    append(&original, &mut committed);
    assert!(!layout(&pending[0]).unwrap().is_last());
    assert!(!original.is_last() && layout(&committed[0]).unwrap().is_last());
    assert_eq!(original.copy_text(), "A\tB\ncomplete\tbody");
    let state = original.table.state.lock().unwrap();
    assert_eq!(state.rows.len(), 2);
    assert!(state.provisional.upgrade().is_none());
}
#[test]
fn reasoning_distributes_only_unused_width() {
    assert_eq!(fitted_widths(&[120., 240.], 100., 400., true), [140., 260.]);
    assert_eq!(
        fitted_widths(&[120., 240.], 100., 400., false),
        [120., 240.]
    );
    assert_eq!(fitted_widths(&[120., 240.], 100., 180., true), [100., 100.]);
}
