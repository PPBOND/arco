use super::*;
use crate::test_driver::Driver;

#[test]
fn replayed_scroll_text_matches_fresh_ink_after_clipping_and_style_changes() {
    use cpui::{Color, Font, Frame, Rect, Sizing, TextDirection};

    struct Label {
        reuse: bool,
        dy: i32,
        right: i32,
        color: Color,
        end: f32,
        smoothing: cpui::DesktopAntialias,
    }
    impl cpui::App for Label {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.set_text_antialias(cpui::TextAntialias::System);
            ui.font_system()
                .set_desktop_settings(cpui::DesktopTextSettings {
                    antialias: Some(self.smoothing),
                    hinting: None,
                });
            ui.custom_area(0, Sizing::FILL, 100);
        }
        fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) {
            frame.shifted((0, self.dy), (0, 0, self.right, 100), |frame| {
                let mut x = 4.25;
                for text in ["中文测试用例", "office 123", "مرحبا بالعالم"] {
                    let dir = TextDirection::of(text);
                    let font = Font::ui(16.);
                    x = if self.reuse {
                        frame.scrolling_text(font, (x, 40.), text, dir, self.color, rect)
                    } else {
                        frame.text_line(font, (x, 40.), text, dir, self.color, rect)
                    };
                }
                self.end = x;
            });
        }
    }

    let view = |reuse| {
        Driver::new(Label {
            reuse,
            dy: -3,
            right: 370,
            color: Color::hex(0x112233),
            end: 0.,
            smoothing: cpui::DesktopAntialias::Grayscale,
        })
    };
    let (mut cached, mut fresh) = (view(true), view(false));
    for (dy, right, rgb) in [
        (-5, 370, 0x112233),
        (-8, 370, 0x112233),
        (-4, 45, 0x112233),
        (-6, 310, 0x112233),
        (-6, 310, 0xa02b02),
        (-2, 310, 0xa02b02),
    ] {
        for d in [&mut cached, &mut fresh] {
            d.app.dy = dy;
            d.app.right = right;
            d.app.color = Color::hex(rgb);
            d.r.invalidate();
            d.frame();
        }
        assert!(cached.app.end > 100.);
        assert_eq!(cached.app.end, fresh.app.end);
        assert!(cached.r.snapshot().pixels == fresh.r.snapshot().pixels);
    }
    // Keep the same text, damage and system mode. Only the desktop setting changes.
    let before = cached.r.snapshot().pixels.clone();
    for d in [&mut cached, &mut fresh] {
        d.app.smoothing = cpui::DesktopAntialias::None;
        d.r.invalidate();
        d.frame();
    }
    assert!(before != fresh.r.snapshot().pixels);
    assert!(cached.r.snapshot().pixels == fresh.r.snapshot().pixels);
}

struct Paragraph {
    runs: Vec<Run>,
    math: Math,
    width: f32,
    fast: bool,
    fits: bool,
    clicked: Option<String>,
}

impl cpui::App for Paragraph {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w(self.width).children(|ui| {
            let font = cpui::FontKind::Ui;
            let clicked = if self.fast {
                self.fits = fits_one_line(ui, &self.runs, 14., font);
                message_paragraph(ui, &self.runs.clone().into(), 14., &mut self.math, font)
            } else {
                runs(ui, &self.runs, 14., false, &mut self.math, font)
            };
            if clicked.is_some() {
                self.clicked = clicked;
            }
        });
    }
}

fn paragraph(fast: bool) -> Driver<Paragraph> {
    Driver::with_size(
        Paragraph {
            runs: vec![
                Run {
                    text: "Conversation 中文 ".into(),
                    ..Default::default()
                },
                Run {
                    text: "message 123".into(),
                    bold: true,
                    ..Default::default()
                },
            ],
            width: 540.,
            fast,
            fits: false,
            clicked: None,
            math: Default::default(),
        },
        800.,
        420.,
    )
}

#[test]
fn file_name_and_line_range_share_the_link_menu_but_plain_text_keeps_its_own() {
    use crate::test_driver::center;
    use cpui::accesskit::Role;

    let blocks =
        document::markdown("See [src/lib.rs](src/lib.rs#L24-L27) and [docs](https://example.org).");
    let Block::Paragraph(text, _) = blocks[0].content() else {
        panic!("expected a paragraph");
    };
    let mut d = paragraph(true);
    d.app.runs = text.to_vec();
    d.frame();
    assert_eq!(
        d.first(Role::Label).value(),
        Some("See lib.rs:24-27 and docs.")
    );
    let mut texts = Vec::new();
    for part in ["lib.rs", ":24-27"] {
        d.ctx.input.pointer = Some(center(&d.node(Role::Link, part)));
        d.ctx.input.secondary = true;
        with_texts(&mut texts, || d.frame());
        assert_eq!(d.app.clicked.take().as_deref(), Some("src/lib.rs#L24-L27"));
        assert!(!texts.iter().any(|text| text.secondary_clicked()));
    }
    let rect = d.first(Role::Label).bounds().unwrap();
    d.ctx.input.pointer = Some((rect.x0 as f32 + 5., ((rect.y0 + rect.y1) / 2.) as f32));
    d.ctx.input.secondary = true;
    with_texts(&mut texts, || d.frame());
    assert!(d.app.clicked.is_none());
    assert!(texts.iter().any(|text| text.secondary_clicked()));
}

#[test]
fn extensionless_file_label_shows_its_line_range_once() {
    use cpui::accesskit::Role;

    let mut d = paragraph(true);
    d.app.runs = vec![Run {
        text: "Dockerfile:24-27".into(),
        link: Some("Dockerfile#L24-L27".into()),
        ..Default::default()
    }];
    d.frame();
    d.node(Role::Link, "Dockerfile");
    d.click(Role::Link, ":24-27");
    assert_eq!(d.app.clicked.as_deref(), Some("Dockerfile#L24-L27"));
}

#[test]
fn long_press_targets_the_file_link_without_hover() {
    use crate::test_driver::center;
    use cpui::accesskit::Role;

    let mut d = paragraph(true);
    d.app.runs[0].link = Some("first.md".into());
    d.app.runs[1].link = Some("second.md#L12".into());
    d.frame();
    let at = center(&d.node(Role::Link, ":12"));
    let input = &mut d.ctx.input;
    (input.touch, input.pointer, input.pressed, input.down) = (true, Some(at), true, true);
    d.frame();
    assert!(d.app.clicked.is_none());
    (d.ctx.input.secondary, d.ctx.input.cancel) = (true, true);
    let mut texts = Vec::new();
    with_texts(&mut texts, || d.frame());
    assert_eq!(d.app.clicked.as_deref(), Some("second.md#L12"));
    assert!(!texts.iter().any(|text| text.secondary_clicked()));
}

#[test]
fn inline_math_with_breaks_draws_once_and_keeps_document_offsets() {
    // A plus followed by a tab at the start of a line opens a Markdown list.
    let blocks = document::markdown("See $x\t+\ny$ here.");
    let Block::Paragraph(text, _) = blocks[0].content() else {
        panic!("expected a paragraph");
    };
    let mut d = paragraph(true);
    d.app.runs = text.to_vec();
    d.frame();
    let label = d.first(cpui::accesskit::Role::Label);
    assert_eq!(label.value(), Some("See x + y here."));
    let pixels = d.r.snapshot().pixels.clone();
    let formula = d.app.runs.iter_mut().find(|run| run.math).unwrap();
    assert_eq!(formula.text, "x\t+\ny");
    formula.text = "x+y".into();
    d.frame();
    assert!(d.r.snapshot().pixels == pixels);
}

#[test]
fn sparse_file_links_reuse_icon_storage_across_long_paragraphs() {
    let mut d = paragraph(false);
    d.app.runs = vec![
        Run {
            text: "a ".into(),
            ..Default::default()
        };
        300
    ];
    d.app.runs[280] = Run {
        text: "src/lib.rs".into(),
        link: Some("src/lib.rs".into()),
        ..Default::default()
    };
    d.frame();
    d.node(cpui::accesskit::Role::Link, "lib.rs");
    ICONS.with_borrow(|slots| {
        assert!(slots.is_empty());
        assert!((1..=256).contains(&slots.capacity()));
    });
}

#[test]
fn short_emphasis_matches_wrapped_layout_across_resize_and_zoom() {
    let mut candidate = paragraph(true);
    let mut reference = paragraph(false);
    for zoom in [1., 1.25] {
        candidate.ctx.set_zoom(zoom);
        reference.ctx.set_zoom(zoom);
        for width in [540., 112., 540.] {
            for driver in [&mut candidate, &mut reference] {
                driver.app.width = width;
                driver.frame();
                driver.frame();
            }
            assert_eq!(candidate.app.fits, width == 540.);
            let a = candidate.r.snapshot();
            let b = reference.r.snapshot();
            assert!(
                a.pixels == b.pixels,
                "text changed at {width}px and zoom {zoom}"
            );
            assert!(
                candidate
                    .nodes()
                    .iter()
                    .any(|(_, node)| node.value() == Some("Conversation 中文 message 123"))
            );
        }
    }
}

#[test]
fn explicit_breaks_and_semantic_spans_keep_rich_layout() {
    let mut driver = paragraph(true);
    for run in [
        Run {
            text: "a\nb".into(),
            ..Default::default()
        },
        Run {
            text: "a\tb".into(),
            ..Default::default()
        },
        Run {
            text: "docs".into(),
            link: Some("https://example.org".into()),
            ..Default::default()
        },
        Run {
            text: "code".into(),
            code: true,
            ..Default::default()
        },
        Run {
            text: "x".into(),
            math: true,
            ..Default::default()
        },
    ] {
        driver.app.runs[1] = run;
        driver.frame();
        assert!(!driver.app.fits);
    }
}

#[test]
fn syntax_width_is_reused_only_for_the_same_text_and_metrics() {
    struct Code {
        tokens: Vec<Run>,
        width: f32,
        fits: bool,
    }
    impl cpui::App for Code {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().w(self.width).children(|ui| {
                self.fits = short_line_fits(ui, &self.tokens, 14., cpui::FontKind::Mono, true);
            });
        }
    }
    let tokens = ["let ", "x"].map(|s| Run {
        text: s.into(),
        role: Some(2),
        ..Default::default()
    });
    let mut d = Driver::with_size(
        Code {
            tokens: tokens.into(),
            width: 160.,
            fits: false,
        },
        800.,
        420.,
    );
    for (text, width, fits) in [
        ("x", 160., true),
        ("x", 18., false),
        ("x", 160., true),
        ("a_very_long_identifier_for_the_next_frame", 160., false),
        ("x\ty", 160., false),
        ("x\ny", 160., false),
    ] {
        d.app.tokens[1].text = text.into();
        d.app.width = width;
        d.frame();
        d.frame();
        assert_eq!(d.app.fits, fits, "{text} at {width}");
    }
}

#[test]
fn link_mark_is_not_selectable_text_and_the_label_reflows() {
    use cpui::accesskit::Role;
    let label = "Google Comprehensive Rust 中文教程";
    let mut d = paragraph(true);
    d.app.runs = vec![Run {
        text: label.into(),
        link: Some("https://example.org/guide".into()),
        ..Default::default()
    }];
    let mut heights = Vec::new();
    for width in [540., 130., 540.] {
        d.app.width = width;
        d.frame();
        d.frame();
        let nodes = d.nodes();
        let (_, text) = nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Label && node.value() == Some(label))
            .expect("only original text in the paragraph");
        let bounds = text.bounds().unwrap();
        heights.push(bounds.y1 - bounds.y0);
        assert_eq!(
            nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Link && node.label() == Some(label))
                .count(),
            1
        );
    }
    assert!(heights[1] > heights[0], "{heights:?}");
    assert_eq!(heights[0], heights[2]);
}
