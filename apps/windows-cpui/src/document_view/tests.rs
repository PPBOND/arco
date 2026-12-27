use super::*;
use crate::{
    Conversation, Timeline, inline_images, math::Math, test_driver::Driver, timeline_view,
    typography, work_log,
};
use arco_proto::{Item, ItemKind};
use cpui::{App, Context, Offscreen, Rect, accesskit::Role};
use serde_json::json;

struct Page {
    conversation: Conversation,
    rows: Vec<((u64, usize), Rect)>,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let c = &mut self.conversation;
        assets::set_current(&c.product.prefs, ui.theme().is_dark());
        self.rows.clear();
        let background = ui.theme().background;
        ui.column().fill().gap(0).bg(background).children(|ui| {
            ui.button("Header neighbor").small();
            let mut tool_requests = Vec::new();
            let mut open_file = None;
            let mut chosen = None;
            let mut responses = Vec::new();
            let mut toggle = None;
            let projection = &c.timeline.projection;
            let summary_revision = c.timeline.tool_summary_key();
            let mut view = timeline_view::View {
                previous: None,
                projection,
                rows: &c.timeline.rows,
                thoughts: &mut c.timeline.thoughts,
                thought_rows: &c.timeline.thought_rows,
                folds: &mut c.timeline.user_folds,
                tools: work_log::Tools {
                    summary_revision,
                    tools: &mut c.timeline.tools,
                    rows: &c.timeline.tool_rows,
                    disclosures: &mut c.product.tools.disclosures,
                    loads: &mut c.product.tools.loads,
                    requests: &mut tool_requests,
                    selected: "markup-frame",
                    connected: false,
                    cwd: "",
                    wrap: c.product.prefs["codeWrap"].as_bool().unwrap_or(true),
                    open_file: &mut open_file,
                    catalog: &c.catalog,
                    catalog_ids: &c.product.catalogue.ids,
                    chosen: &mut chosen,
                    active_child: None,
                    agents: &c.product.agents,
                    unobserved_before: None,
                },
                math: &mut c.math,
                images: &mut c.inline_images,
                cwd: "",
                group: "markup-frame",
                document: timeline_view::main_document("markup-frame"),
                requests: &c.timeline.requests,
                forms: &mut c.product.composer.question_drafts,
                responses: &mut responses,
                responding: None,
            };
            for index in 0..projection.len() {
                let visible = projection.at(index).unwrap();
                let (_, body, _) = ui.key(visible.key(), |ui| {
                    view.row_with_response(ui, index, visible, 0., &mut toggle)
                });
                self.rows.push((visible.anchor(), body.rect()));
            }
            ui.button("Footer neighbor").small();
        });
        c.timeline
            .sync_document_selection(ui, timeline_view::main_document("markup-frame"));
    }
}
fn agent(ordinal: u64, text: &str) -> Item {
    Item {
        id: ordinal.to_string(),
        ordinal,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        },
    }
}
fn fixture(text: &str, size: f32, dark: bool) -> Page {
    let mut conversation = crate::render_tests::conversation_fixture();
    conversation.timeline = Timeline::default();
    conversation.product.prefs =
        json!({"language":"en","theme":"light","themeId":"default","chatFontSize":size});
    conversation.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    conversation.math = Math::default();
    conversation.inline_images = inline_images::Images::default();
    conversation.timeline.set(agent(1, text));
    Page {
        conversation,
        rows: Vec::new(),
    }
}
fn bounds(d: &Driver<Page>, text: &str) -> cpui::accesskit::Rect {
    d.nodes()
        .into_iter()
        .find(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
        .unwrap_or_else(|| panic!("Missing structured text {text}"))
        .1
        .bounds()
        .unwrap()
}
fn render(app: Page, width: f32, dpi: f32, zoom: f32) -> Driver<Page> {
    let dark = app.conversation.product.prefs["theme"] == "dark";
    let mut d = Driver {
        r: Offscreen::with_fonts(
            width,
            1000.,
            dpi,
            &assets::fonts(&app.conversation.product.prefs),
        )
        .unwrap(),
        ctx: Context::new(assets::theme(&app.conversation.product.prefs, dark)),
        app,
    };
    assert_eq!(d.ctx.theme().is_dark(), dark);
    d.ctx.set_zoom(zoom);
    for _ in 0..5 {
        d.frame();
    }
    d
}

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 0.65,
        "Expected {expected}, got {actual}"
    );
}

#[path = "tests/blocks.rs"]
mod blocks;
#[path = "tests/selection.rs"]
mod selection;
