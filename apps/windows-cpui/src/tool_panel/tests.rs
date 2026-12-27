use super::*;
fn block(text: String) -> ToolContent {
    ToolContent::Diff {
        path: "C:/fixture/中文.rs".into(),
        old_text: None,
        new_text: Some(text),
        unified: None,
    }
}
#[test]
fn wrapped_copy_preserves_original_utf8_and_real_newlines() {
    let source = format!("first\n{}\r\nlast", "中".repeat(3000));
    let mut diff = Diff::new(&block(source.clone()));
    diff.prepare_wrap();
    let rows = diff.wrapped.as_ref().unwrap();
    assert_eq!(diff.counts, (3, 0));
    assert!(diff.new_file);
    assert_eq!(diff.rows.len(), 3);
    assert!(rows.iter().all(|r| r.text.len() <= 4096));
    assert!(rows[2].continuation);
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [0, 0, 0],
            byte: 1,
        },
        end: cpui::SelectionPoint {
            order: [(rows.len() - 1) as u64, 0, 0],
            byte: 3,
        },
    };
    assert_eq!(copy(&diff.text, rows, range), source[1..source.len() - 1]);
    assert_eq!(
        copy(
            &diff.text,
            rows,
            cpui::SelectionRange {
                start: cpui::SelectionPoint {
                    order: [1, 0, 0],
                    byte: 1
                },
                end: cpui::SelectionPoint {
                    order: [1, 0, 0],
                    byte: 7
                },
            }
        ),
        "中中"
    );
}
#[test]
fn unified_hunks_and_relative_windows_paths_follow_shipping_details() {
    let diff = Diff::new(&ToolContent::Diff {
        path: "a.rs".into(),
        old_text: None,
        new_text: None,
        unified: Some("--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-old\n+中文\n".into()),
    });
    assert_eq!(diff.counts, (1, 1));
    assert!(!diff.new_file);
    assert_eq!(diff.rows[0].kind, Change::Hunk);
    // The final newline ends the last row. It is no blank row of its own.
    assert_eq!(diff.text, "@@ -1 +1 @@\nold\n中文");
    assert_eq!(diff.rows.len(), 3);
    assert_eq!(
        relative_path("c:\\FIXTURE\\中文.rs", "C:/fixture/"),
        "中文.rs"
    );
    assert_eq!(
        relative_path("C:/fixture-other/a", "C:/fixture"),
        "C:/fixture-other/a"
    );
    assert_eq!(relative_path("/WORK/a", "/work"), "/WORK/a");
    assert_eq!(relative_path("a\\b", ""), "a\\b");
}
#[test]
fn turn_paths_keep_the_original_filename_and_component_boundaries() {
    assert_eq!(relative_path("C:/ß/file.rs", "C:/ẞ"), "file.rs");
    assert_eq!(relative_path("C:/ẞ/file.rs", "C:/ß"), "file.rs");
    assert_eq!(relative_path(r"\\HOST\repo\a.rs", "//host/repo"), "a.rs");
    assert_eq!(relative_path(r"/work/a\b.rs", "/work/"), r"a\b.rs");
    assert_eq!(relative_path("/work/a/b.rs", "/work"), "a/b.rs");
    assert_eq!(relative_path("/worker/a.rs", "/work"), "/worker/a.rs");
}
#[cfg(windows)]
struct Page {
    diff: Diff,
    wrap: bool,
    scroll_to: Option<f32>,
    opens: usize,
}
#[cfg(windows)]
impl cpui::App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().children(|ui| {
            if self.diff.show(
                ui,
                "fixture",
                crate::tool_log::Options {
                    cwd: "C:/fixture",
                    wrap: self.wrap,
                    connected: true,
                    running: false,
                    surface: crate::tool_log::Surface::Inline,
                },
            ) {
                self.opens += 1;
            }
            if let Some(offset) = self.scroll_to.take()
                && let Some(area) = self.diff.layouts[0].area
            {
                ui.set_scroll_offset(&area, offset);
            }
        });
    }
}
#[cfg(windows)]
#[test]
fn large_diff_measures_only_visible_rows_and_idles_without_rescanning() {
    let mut d = crate::test_driver::Driver::with_size(
        Page {
            diff: Diff::new(&block(
                (0..30000)
                    .map(|i| format!("let value_{i} = {i};\n"))
                    .collect(),
            )),
            wrap: false,
            scroll_to: None,
            opens: 0,
        },
        700.,
        600.,
    );
    for _ in 0..4 {
        d.frame();
    }
    let measured = d.app.diff.rows.iter().filter(|r| r.measured != 0).count();
    assert!(measured > 1 && measured < 200, "{measured}");
    assert!(d.nodes().len() < 500, "{}", d.nodes().len());
    for _ in 0..5 {
        d.frame();
    }
    assert_eq!(
        d.app.diff.rows.iter().filter(|r| r.measured != 0).count(),
        measured
    );
    assert!(d.app.diff.layouts[0].viewport <= 384.);
    assert!(
        d.app.diff.panel_rect.h >= d.app.diff.layouts[0].viewport + 32.,
        "{:?}",
        d.app.diff.panel_rect
    );
    d.ctx.set_system_text_scale(1.5);
    d.frame();
    d.frame();
    assert!(d.app.diff.layouts[0].viewport <= 576.);
    assert_eq!(d.app.diff.epoch, 2);
}
#[cfg(windows)]
#[test]
fn narrow_wrapping_uses_measured_height_and_unwrapped_keeps_the_whole_line() {
    let source = "中文abc".repeat(100);
    let mut d = crate::test_driver::Driver::with_size(
        Page {
            diff: Diff::new(&block(source.clone())),
            wrap: true,
            scroll_to: None,
            opens: 0,
        },
        280.,
        700.,
    );
    for _ in 0..5 {
        d.frame();
    }
    assert!(
        d.app.diff.layouts[0].viewport > 100. && d.app.diff.layouts[0].viewport <= 384.,
        "{}",
        d.app.diff.layouts[0].viewport
    );
    d.app.wrap = false;
    for _ in 0..5 {
        d.frame();
    }
    assert_eq!(d.app.diff.rows.len(), 1);
    assert!(
        d.app.diff.layouts[0].viewport < 40.,
        "{}",
        d.app.diff.layouts[0].viewport
    );
    assert!(d.app.diff.code.width > 1000.);
    assert_eq!(d.app.diff.text, source);
}
#[test]
fn soft_chunks_preserve_combining_marks_and_zwj_clusters() {
    for cluster in ["e\u{301}", "👩‍💻", "🇨🇳"] {
        let text = format!("{}{cluster}Z", "a".repeat(4095));
        let pieces = chunks(&text, 4096);
        let boundaries: Vec<_> = text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain(std::iter::once(text.len()))
            .collect();
        assert!(
            pieces
                .iter()
                .all(|r| boundaries.binary_search(&r.start).is_ok()
                    && boundaries.binary_search(&r.end).is_ok())
        );
        assert_eq!(
            pieces.iter().map(|r| &text[r.clone()]).collect::<String>(),
            text
        );
    }
}
#[cfg(windows)]
#[test]
fn megabyte_unwrapped_row_paints_only_horizontal_visible_pieces() {
    let source: String = (0..60000)
        .map(|i| format!("value_{i:06} = 中文; "))
        .collect();
    assert!(source.len() > 1024 * 1024);
    let mut d = crate::test_driver::Driver::with_size(
        Page {
            diff: Diff::new(&block(source.clone())),
            wrap: false,
            scroll_to: None,
            opens: 0,
        },
        700.,
        500.,
    );
    for _ in 0..5 {
        d.frame();
    }
    assert!(
        d.app.diff.painted_bytes < 8192,
        "{}",
        d.app.diff.painted_bytes
    );
    assert_eq!(d.app.diff.rows.len(), 1);

    let initial = visible(d.nodes());
    assert!(!initial.is_empty());
    let epoch = d.app.diff.epoch;
    d.app.scroll_to = Some(20000.);
    for _ in 0..6 {
        d.frame();
    }
    assert!(
        d.app.diff.layouts[0].horizontal >= 19999.,
        "{}",
        d.app.diff.layouts[0].horizontal
    );
    assert!(
        d.app.diff.painted_bytes < 8192,
        "{}",
        d.app.diff.painted_bytes
    );
    let moved = visible(d.nodes());
    assert!(!moved.is_empty() && moved != initial, "{moved}");
    assert_eq!(d.app.diff.epoch, epoch);
    assert_piece_copy(&d, &source);
    d.app.wrap = true;
    for _ in 0..3 {
        d.frame();
    }
    let wrapped = d.app.diff.wrapped.as_ref().unwrap();
    assert!(wrapped.iter().all(|r| r.pieces.is_empty()));
    assert!(wrapped.len() <= source.len() / 4096 + 2);
}

fn visible(nodes: Vec<(cpui::accesskit::NodeId, cpui::accesskit::Node)>) -> String {
    nodes
        .into_iter()
        .filter_map(|(_, n)| {
            let text = n.label().or_else(|| n.value()).unwrap_or("");
            n.bounds()
                .filter(|b| b.x1 > 0. && b.x0 < 700.)
                .and_then(|_| text.contains("value_").then(|| text.to_owned()))
        })
        .collect()
}

#[cfg(windows)]
fn assert_piece_copy(d: &crate::test_driver::Driver<Page>, source: &str) {
    let row = &d.app.diff.rows[0];
    let piece = &row.pieces[100];
    let range = cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: [0, piece.text.start as u64, 0],
            byte: 0,
        },
        end: cpui::SelectionPoint {
            order: [0, piece.text.end as u64, 0],
            byte: 0,
        },
    };
    assert_eq!(
        copy(&d.app.diff.text, &d.app.diff.rows, range),
        source[piece.text.clone()]
    );
}
#[test]
fn joining_and_rtl_scripts_retain_whole_line_shaping() {
    assert!(!independent_pieces(&format!("x{}", "لا".repeat(2000))));
    assert!(!independent_pieces("let value = אבג;"));
    assert!(independent_pieces("let 中文 = 12;"));
    let source = format!("\u{202e}{}אבג\u{202c}", "a".repeat(6000));
    let mut diff = Diff::new(&block(source.clone()));
    diff.prepare_wrap();
    let wrapped = diff.wrapped.as_ref().unwrap();
    assert_eq!(wrapped.len(), 1);
    assert_eq!(wrapped[0].text, 0..source.len());
}
#[cfg(windows)]
#[test]
fn auto_height_panel_keeps_its_editor_button_visible_and_clickable() {
    let mut d = crate::test_driver::Driver::with_size(
        Page {
            diff: Diff::new(&block("old\nnew".into())),
            wrap: true,
            scroll_to: None,
            opens: 0,
        },
        700.,
        500.,
    );
    for _ in 0..4 {
        d.frame();
    }
    assert!(d.app.diff.panel_rect.h > 60., "{:?}", d.app.diff.panel_rect);
    d.click(cpui::accesskit::Role::Button, assets::t("open.editor"));
    assert_eq!(d.app.opens, 1);
}
#[cfg(windows)]
#[test]
fn shared_diff_at_inline_and_raw_widths_reaches_idle() {
    struct Both(Diff);
    impl cpui::App for Both {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.row().fill().gap(12).children(|ui| {
                for (surface, width) in [
                    (crate::tool_log::Surface::Inline, 280.),
                    (crate::tool_log::Surface::Raw, 600.),
                ] {
                    ui.key(surface as usize, |ui| {
                        ui.column().w(width).h_fill().children(|ui| {
                            self.0.show(
                                ui,
                                surface as usize,
                                crate::tool_log::Options {
                                    cwd: "C:/fixture",
                                    wrap: true,
                                    connected: true,
                                    running: false,
                                    surface,
                                },
                            );
                        })
                    });
                }
            });
        }
    }
    let mut d = crate::test_driver::Driver::with_size(
        Both(Diff::new(&block("long word ".repeat(180)))),
        1000.,
        800.,
    );
    for _ in 0..8 {
        d.frame();
    }
    assert_ne!(d.app.0.layouts[0].geometry, d.app.0.layouts[1].geometry);
    for _ in 0..3 {
        assert!(!d.frame().repaint);
    }
}
