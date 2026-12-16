use super::*;
use crate::test_driver::Driver;

struct Paragraph {
    runs: Vec<Run>,
    math: Math,
    width: f32,
    fast: bool,
    fits: bool,
}

impl cpui::App for Paragraph {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w(self.width).children(|ui| {
            let font = cpui::FontKind::Ui;
            if self.fast {
                self.fits = fits_one_line(ui, &self.runs, 14., font);
                message_paragraph(ui, &self.runs.clone().into(), 14., &mut self.math, font);
            } else {
                runs(ui, &self.runs, 14., false, &mut self.math, font);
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
            math: Default::default(),
        },
        800.,
        420.,
    )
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
