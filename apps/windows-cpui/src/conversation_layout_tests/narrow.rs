use super::*;

/// An empty gutter exposes paint leaks. Check the accessible bounds too,
/// since a scroll view can hide text and controls laid out past its edge.
#[test]
fn long_content_stays_inside_narrow_panels() {
    let long = "abcdefghij".repeat(15);
    let error = format!("Cannot read C:\\projects\\{long}.rs");
    let mut failures = Vec::new();
    for (panel, dpi, scale, theme, suffix) in [
        (310., 1.25, 1., Theme::light(), ""),
        (384., 1.5, 1.5, Theme::dark(), "-large"),
        (264., 1., 1., Theme::light(), "-compact"),
    ] {
        for (kind, block) in panel_samples(&long, &error)
            .into_iter()
            .chain(text_samples(&long))
        {
            let fixture = make_panel(panel, kind, block, &long, &error);
            let driver = render_panel(fixture, dpi, theme, scale);
            check_panel(&driver, &long, suffix, dpi, &mut failures);
        }
    }
    assert!(
        failures.is_empty(),
        "content outside the panel: {failures:?}"
    );
}

struct Panel {
    app: Conversation,
    kind: &'static str,
    block: Block,
    tool: tool_log::Tool,
    error: String,
    width: f32,
}
impl App for Panel {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        assets::set_current(&self.app.product.prefs, theme.is_dark());
        ui.column().fill().bg(theme.background).children(|ui| {
            ui.column()
                .w(self.width)
                .h_fill()
                .gap(0)
                .children(|ui| match self.kind {
                    "agents" => self.app.settings_ui(ui),
                    "child" => self.app.child_ui(ui),
                    "workspace" => self.app.workspace_ui(ui),
                    "attachment" => user_message::attachment(ui, &self.error),
                    "load-error" | "terminal" => {
                        let failure = application::ToolLoad::Failed(self.error.clone());
                        work_log::body(
                            ui,
                            &mut self.tool,
                            "audit",
                            Some(&failure),
                            tool_log::Options {
                                cwd: "",
                                wrap: true,
                                connected: false,
                                running: false,
                                surface: tool_log::Surface::Inline,
                            },
                            false,
                        );
                    }
                    _ => {
                        paint_block(
                            ui,
                            &self.block,
                            &mut self.app.math,
                            &mut self.app.inline_images,
                            "",
                        );
                    }
                });
        });
    }
}

fn panel_samples(long: &str, error: &str) -> Vec<(&'static str, Block)> {
    vec![
        ("agents", Block::TurnEnd),
        (
            "list",
            document::markdown(&format!("> - {long}")).pop().unwrap(),
        ),
        (
            "deep",
            document::markdown(&format!("{}{}", "> ".repeat(26), long))
                .pop()
                .unwrap(),
        ),
        (
            "mdtable",
            document::markdown(&format!("|file|right|\n|---|---|\n|{long}|data|"))
                .pop()
                .unwrap(),
        ),
        (
            "image",
            Block::Image(Rc::new(RefCell::new(Picture::Still(
                cpui::Bitmap::from_rgba(320, 180, vec![128; 320 * 180 * 4]).unwrap(),
            )))),
        ),
        (
            "notice",
            Block::Notice(arco_proto::NoticeLevel::Warning, error.to_owned()),
        ),
        ("note", Block::Note(error.to_owned())),
        ("tool-text", Block::Tool(error.to_owned())),
        (
            "header",
            Block::CodeHeader(long.to_owned(), "fn main() {}".into()),
        ),
        ("attachment", Block::TurnEnd),
        ("workspace", Block::TurnEnd),
        ("child", Block::TurnEnd),
        ("load-error", Block::TurnEnd),
        ("terminal", Block::TurnEnd),
    ]
}
fn text_samples(long: &str) -> Vec<(&'static str, Block)> {
    let run = |text: &str| Run {
        text: text.into(),
        ..Run::default()
    };
    let math = "x+".repeat(48) + "y";
    vec![
        ("reply", Block::Paragraph(vec![run(long)].into(), 14.)),
        (
            "inline",
            Block::Paragraph(
                vec![
                    run("检查 "),
                    Run {
                        code: true,
                        ..run(long)
                    },
                ]
                .into(),
                14.,
            ),
        ),
        ("code", Block::Highlighted(vec![run(long)])),
        (
            "table",
            Block::Table(vec![vec![run(long)], vec![run("boundary")]].into(), false),
        ),
        ("live", Block::Live(long.to_owned())),
        (
            "math",
            Block::Paragraph(
                vec![
                    run("Formula "),
                    Run {
                        math: true,
                        ..run(&math)
                    },
                    run(" end"),
                ]
                .into(),
                14.,
            ),
        ),
        ("display", Block::Formula(math.clone())),
        (
            "fallback",
            Block::Formula(format!("\\badcommand{{{long}}}")),
        ),
    ]
}

fn make_panel(panel: f32, kind: &'static str, block: Block, long: &str, error: &str) -> Panel {
    let mut app = crate::render_tests::conversation_fixture();
    app.workspace.tab = "files".into();
    app.workspace.error = error.to_owned();
    app.child.id = "test:failure".into();
    app.child_history_failed(history_load::Kind::Open, error.to_owned());
    let mut call: arco_proto::ToolCall = serde_json::from_value(json!({
        "callId":"abc", "kind":"execute", "title":"Command", "status":"completed",
        "content":[], "locations":[], "childThreadIds":[]
    }))
    .unwrap();
    call.content.push(arco_proto::ToolContent::Terminal {
        command: Some(long.to_owned()),
        cwd: None,
        output: long.to_owned(),
        output_deferred: Some(kind == "load-error"),
        exit_code: Some(0),
    });
    let width = match kind {
        "agents" => panel + 360.,
        "image" => panel * 0.55,
        _ => panel,
    };
    if kind == "agents" {
        app.product.settings_page = Some("agents/fixture".into());
        app.product.prefs["sidebarCollapsed"] = json!(true);
        app.product.agents = serde_json::from_value(json!([{
            "id":"fixture","name":long,"version":long,"kind":"codex","installed":true,
            "auth":{"state":"ok","methods":[],"account":long},
            "capabilities":{"imageInput":true,"midTurnInput":true,"resume":true,"listSessions":true}
        }]))
        .unwrap();
    }
    Panel {
        app,
        kind,
        block,
        tool: tool_log::Tool::new(call),
        error: error.into(),
        width,
    }
}

fn render_panel(fixture: Panel, dpi: f32, theme: Theme, scale: f32) -> Driver<Panel> {
    let mut d = Driver {
        r: Offscreen::with_fonts(
            fixture.width + 150.,
            500.,
            dpi,
            &assets::fonts(&fixture.app.product.prefs),
        )
        .unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..theme
        }),
        app: fixture,
    };
    d.ctx.set_system_text_scale(scale);
    for _ in 0..6 {
        d.frame();
    }
    d
}

fn check_panel(d: &Driver<Panel>, long: &str, suffix: &str, dpi: f32, failures: &mut Vec<String>) {
    let kind = d.app.kind;
    let width = d.app.width;
    let img = d.r.snapshot();
    let edge = (width * dpi).ceil() as usize;
    let background = img.pixels[img.width as usize - 1];
    let leaked = img
        .pixels
        .chunks_exact(img.width as usize)
        .any(|row| row[edge + 1..].iter().any(|&pixel| pixel != background));
    // Display math has a deliberately wider, horizontally scrollable bitmap.
    let nodes = d.nodes();
    let clipped = kind != "display"
        && nodes
            .iter()
            .filter_map(|(_, node)| node.bounds())
            .any(|bounds| bounds.x1 > f64::from(width) + 1.);
    if leaked || clipped {
        failures.push(format!("{kind}{suffix} leaked={leaked} clipped={clipped}"));
    }
    if kind == "agents" {
        assert!(nodes.iter().any(|(_, n)| n.role() == Role::Switch));
    }
    if kind == "terminal" {
        assert_eq!(
            nodes
                .iter()
                .filter(|(_, n)| n.value() == Some(long)
                    && n.bounds().is_some_and(|b| b.height() > 35.))
                .count(),
            2
        );
    }
    crate::render_tests::save(&d.r, &format!("bounds-{kind}{suffix}"));
}
