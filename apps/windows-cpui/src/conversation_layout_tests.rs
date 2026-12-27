use super::*;
use crate::test_driver::Driver;
use arco_proto::{ContentBlock, Item, ItemKind, ThreadEvent};
use cpui::{
    Context, Offscreen, Theme,
    accesskit::{Node, Role},
};
use serde_json::json;

const FIRST: &str = "First paragraph keeps the complete conversation width. Its words deliberately continue across several lines so that a narrow last paragraph cannot be mistaken for naturally short text.";
const LAST: &str = "Final paragraph must keep the same complete conversation width. Its copy action belongs beneath the paragraph and must never consume half of the horizontal space beside these words.";
const SHORT: &str = "Next short user message";
const LONG: &str = "Next long user message changes this same virtual row from a short bubble to a wrapped bubble. Its right edge must stay aligned with the conversation and its copy action must stay below the entire message.";

struct Page {
    conversation: Conversation,
    child: bool,
    preview: bool,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.conversation.product.prefs, ui.theme().is_dark());
        ui.column().fill().children(|ui| {
            if self.preview {
                self.conversation.desktop_content(ui);
            } else if self.child {
                self.conversation.child_ui(ui);
            } else {
                self.conversation.conversation(ui);
            }
        });
    }
}

fn user(ordinal: u64, text: &str) -> Item {
    Item {
        id: format!("user-{ordinal}"),
        ordinal,
        ts: Some(1_700_000_000_000),
        turn_id: Some(format!("turn-{ordinal}")),
        kind: ItemKind::user(vec![ContentBlock::Text { text: text.into() }]),
    }
}

fn fixture(child: bool, zoom: f32) -> Page {
    let mut conversation = crate::render_tests::conversation_fixture();
    conversation.product.prefs = json!({"language":"en","theme":"light","themeId":"default","chatFontSize":14.,"uiZoom":zoom});
    conversation.timeline = Timeline::default();
    let mut items: Vec<_> = (0..160)
        .map(|i| user(i, &format!("Earlier virtual row {i}")))
        .collect();
    items.push(user(160, "Short preceding message"));
    items.push(Item {
        id: "two-paragraph-answer".into(),
        ordinal: 161,
        ts: None,
        turn_id: Some("turn-160".into()),
        kind: ItemKind::AgentMessage {
            streaming: false,
            text: format!("{FIRST}\n\n{LAST}"),
        },
    });
    items.push(user(162, SHORT));
    if child {
        let mut summary = conversation.product.thread.clone().unwrap();
        summary.id = "codex:geometry-child".into();
        summary.title = "Geometry child".into();
        conversation.upsert(vec![summary.clone()]);
        conversation.child.id = summary.id.clone();
        conversation.child.epoch = 1;
        conversation.child_reply(1,crate::child::Read::Open,json!({"thread":summary,"items":items,"seq":0,"hasMore":false,"options":[],"commands":[],"queue":[],"usage":arco_proto::ThreadUsage::default()}));
        conversation.finish_history_for_test();
    } else {
        for item in items {
            conversation.timeline.set(item);
        }
    }
    Page {
        conversation,
        child,
        preview: false,
    }
}

fn driver(page: Page, width: f32, height: f32) -> Driver<Page> {
    let fonts = assets::fonts(&page.conversation.product.prefs);
    let mut d = Driver {
        r: Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: page,
    };
    for _ in 0..5 {
        d.frame();
    }
    d
}

#[test]
fn a_press_opens_and_folds_the_long_code_of_a_finished_thought() {
    for lines in [20, 21] {
        let mut page = fixture(false, 1.);
        let code: String = (1..=lines).map(|n| format!("code line {n}\n")).collect();
        let timeline = &mut page.conversation.timeline;
        timeline.set(Item {
            id: "long-thought".into(),
            ordinal: 163,
            ts: None,
            turn_id: Some("turn-162".into()),
            kind: ItemKind::Reasoning {
                text: ["```text\n", &code, "```"].concat(),
                streaming: false,
            },
        });
        timeline.projection.expand(163);
        timeline.thoughts.get_mut("long-thought").unwrap().open();
        let mut d = driver(page, 880., 720.);
        let shown = |d: &Driver<Page>| {
            let thought = &d.app.conversation.timeline.thoughts["long-thought"];
            let rows = thought.content.as_ref().unwrap().rows.iter();
            rows.filter(|row| matches!(row.block.content(), crate::document::Block::Highlighted(_)))
                .count()
        };
        let control = |d: &Driver<Page>, label: &'static str| {
            let found = |(_, node): &(_, Node)| {
                node.role() == Role::Button && node.label() == Some(assets::t(label))
            };
            d.nodes().into_iter().find(found).map(|(_, node)| node)
        };
        if lines == 20 {
            assert_eq!(shown(&d), 20);
            assert!(control(&d, "files.more").is_none());
            continue;
        }
        for _ in 0..2 {
            assert_eq!(shown(&d), 12);
            let more = control(&d, "files.more").expect("the control below the code");
            d.click_node(&more);
            assert_eq!(shown(&d), 21);
            // The body scrolls by itself, and the control is at its end.
            for _ in 0..4 {
                d.ctx.input.scroll = 2000.;
                d.frame();
            }
            let less = control(&d, "item.showLess").expect("the control of the open code");
            d.click_node(&less);
            for _ in 0..4 {
                d.frame();
            }
        }
        assert_eq!(shown(&d), 12);
    }
}

fn align_clocks(retained: &mut Driver<Page>, full: &mut Driver<Page>) -> std::time::Instant {
    // Warmup uses wall time. Both hover fades need the same previous frame time.
    let clock = std::time::Instant::now();
    for d in [retained, full] {
        d.ctx.input.time = Some(clock);
        d.frame();
    }
    clock
}

#[test]
fn partial_chat_redraw_matches_a_full_frame_after_scroll_and_message_changes() {
    use std::time::Duration;
    for width in [440., 880.] {
        // Compare the same frame in two independent contexts. Comparing adjacent frames
        // allows animated overlays or an in-flight scroll to move between captures.
        let mut retained = driver(fixture(false, 1.), width, 720.);
        let mut full = driver(fixture(false, 1.), width, 720.);
        let mut clock = align_clocks(&mut retained, &mut full);
        let mut partial_frames = 0;
        for (step, delta) in [
            0., -160., -420., 120., 1_000_000., 0., -30., -62., -58., -80., -165., 32., 64., 177.,
            55., 52., 15., 1_000_000.,
        ]
        .into_iter()
        .enumerate()
        {
            let text = if step % 2 == 0 {
                LONG
            } else {
                "新消息和 English `code` 混排"
            };
            for d in [&mut retained, &mut full] {
                if step < 6 {
                    d.app.conversation.timeline.set(user(162, text));
                }
                d.ctx.input.pointer = Some((width * 0.6, 210.));
                d.ctx.input.scroll = delta;
            }
            for frame in 0..4 {
                clock += Duration::from_millis(16);
                retained.ctx.input.time = Some(clock);
                full.ctx.input.time = Some(clock);
                full.r.invalidate();
                let output = retained.frame();
                full.frame();
                if output.damaged > 0. && output.damaged < width * 720. {
                    partial_frames += 1;
                }
                let a = retained.r.snapshot();
                let b = full.r.snapshot();
                assert_eq!(a.pixels.len(), b.pixels.len());
                if a.pixels != b.pixels {
                    crate::render_tests::save(&retained.r, "partial-mismatch");
                    crate::render_tests::save(&full.r, "full-mismatch");
                    assert_unchanged_pixels(a, b, width, step, frame);
                }
            }
        }
        assert!(
            partial_frames > 0,
            "the fixture must exercise a partial redraw"
        );
    }
}

fn assert_unchanged_pixels(
    a: &cpui::Snapshot,
    b: &cpui::Snapshot,
    width: f32,
    step: usize,
    frame: i32,
) {
    let diffs: Vec<_> = a
        .pixels
        .iter()
        .zip(&b.pixels)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| (i % a.width as usize, i / a.width as usize))
        .collect();
    panic!(
        "width {width}, step {step}, frame {frame}, {} pixels, {:?}..{:?}",
        diffs.len(),
        diffs.first(),
        diffs.last()
    );
}

fn buttons(d: &Driver<Page>, label: &str) -> Vec<cpui::accesskit::Rect> {
    let mut found: Vec<_> = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .collect();
    found.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    found
}

fn middle(rect: cpui::accesskit::Rect) -> (f32, f32) {
    (
        ((rect.x0 + rect.x1) * 0.5) as f32,
        ((rect.y0 + rect.y1) * 0.5) as f32,
    )
}

fn assert_geometry(d: &Driver<Page>, user_text: &str, logical_width: f32) {
    const HORIZONTAL_PADDING: f64 = 14.;
    let first = text(d, FIRST).bounds().unwrap();
    let last = text(d, LAST).bounds().unwrap();
    assert!(
        (first.x0 - last.x0).abs() < 1. && (first.x1 - last.x1).abs() < 1.,
        "Final paragraph width changed beside its footer: first={first:?}, last={last:?}"
    );
    assert!(
        last.x1 - last.x0 > f64::from(logical_width * 0.7),
        "Final paragraph lost the available conversation width: {last:?}"
    );
    let user = text(d, user_text).bounds().unwrap();
    assert!(
        user.x1 - user.x0 + 2. * HORIZONTAL_PADDING <= (last.x1 - last.x0) * 0.8 + 1.5,
        "User bubble exceeds the 80% maximum: user={user:?}, paragraph={last:?}"
    );
    assert!(
        (user.x1 + HORIZONTAL_PADDING - last.x1).abs() < 1.5,
        "User bubble lost right alignment: user={user:?}, paragraph={last:?}"
    );
    let copy_answer = d
        .node(
            Role::Button,
            &assets::text(&d.app.conversation.product.prefs, "item.copyAnswer"),
        )
        .bounds()
        .unwrap();
    assert!(
        copy_answer.y0 >= last.y1,
        "Answer footer must be below the final paragraph: text={last:?}, footer={copy_answer:?}"
    );
    let copy_name = assets::text(&d.app.conversation.product.prefs, "common.copy");
    let user_copy = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(copy_name.as_str()))
        .filter_map(|(_, node)| node.bounds())
        .find(|bounds| bounds.y0 >= user.y1 && bounds.y0 < user.y1 + 48.)
        .unwrap_or_else(|| panic!("No copy footer below user message {user:?}"));
    assert!(
        (user_copy.x1 - last.x1).abs() < 2.,
        "User footer should share the conversation right edge: text={last:?}, footer={user_copy:?}"
    );
}

#[path = "conversation_layout_tests/navigation.rs"]
mod navigation;
#[path = "conversation_layout_tests/viewport.rs"]
mod viewport;
use viewport::*;
#[path = "conversation_layout_tests/narrow.rs"]
mod narrow;
#[path = "conversation_layout_tests/scrolling.rs"]
mod scrolling;

#[test]
fn conversation_columns_scale_with_text_and_shrink_without_forgetting_a_drag() {
    let mut app = Conversation::default();
    app.product.prefs = json!({});
    assert_eq!(app.column_target(), 728.);
    app.product.prefs["chatWidth"] = json!("wide");
    assert_eq!(app.column_target(), 1088.);
    app.product.prefs["chatFontSize"] = json!(15.);
    assert_eq!(app.column_target(), 1160.);
    app.product.prefs["chatColumnWidth"] = json!(900);
    assert_eq!(app.column_margin(640.), 42.);
    assert_eq!(app.column_margin(1600.), 350.);
    app.pref("chatWidth", json!("standard"));
    assert!(app.product.prefs["chatColumnWidth"].is_null());
    assert_eq!(app.column_target(), 776.);
}

#[test]
fn conversation_columns_follow_either_edge_and_reset_without_touching_the_sidebar() {
    let mut d = driver(fixture(false, 1.), 1440., 850.);
    let handles = |d: &Driver<Page>| {
        let mut handles = d
            .nodes()
            .into_iter()
            .filter(|(_, n)| {
                n.role() == Role::Slider && n.label() == Some(assets::t("settings.chatWidth"))
            })
            .map(|(_, n)| middle(n.bounds().unwrap()))
            .collect::<Vec<_>>();
        handles.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(handles.len(), 2);
        handles
    };
    let width = |d: &Driver<Page>| text(d, FIRST).bounds().unwrap().width();
    assert!((width(&d) - 728.).abs() < 3., "{:?}", width(&d));
    for i in [0, 1] {
        let (x, y) = handles(&d)[i];
        let to = x + if i == 0 { -40. } else { 40. };
        d.ctx.input.pointer = Some((x, y));
        d.ctx.input.pressed = true;
        d.ctx.input.down = true;
        d.frame();
        d.ctx.input.pointer = Some((to, y));
        d.frame();
        d.ctx.input.down = false;
        d.ctx.input.released = true;
        d.frame();
        d.frame();
        assert_eq!(d.app.conversation.column_target(), 808.);
        assert!((width(&d) - 808.).abs() < 3.);
        d.key(cpui::Key::Home);
        d.frame();
        assert_eq!(d.app.conversation.column_target(), 728.);
    }
    let at = handles(&d)[1];
    d.click_at(at);
    d.key(cpui::Key::Right);
    d.frame();
    assert_eq!(d.app.conversation.column_target(), 776.);
    let at = handles(&d)[1];
    d.click_at(at);
    d.click_at(at);
    d.frame();
    assert_eq!(d.app.conversation.column_target(), 728.);
    assert!(d.app.conversation.product.prefs["sidebarWidth"].is_null());
}
