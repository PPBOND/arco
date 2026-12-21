use super::*;
use cpui::{App, accesskit::Role};
use std::collections::HashMap;

struct Forms {
    cards: Vec<((String, String), arco_proto::InteractionRequest)>,
    drafts: HashMap<(String, String), crate::application::AnswerDraft>,
}

impl App for Forms {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.row().w_fill().items_start().children(|ui| {
            for (key, request) in &self.cards {
                ui.column().w(350).children(|ui| {
                    let _ = request_form(ui, key.clone(), request, &mut self.drafts, false);
                });
            }
        });
    }
}

#[test]
fn same_page_cards_isolate_clicks_and_text_for_one_thread_and_parent_child() {
    for child in [false, true] {
        for text_only in [false, true] {
            let keys = [
                ("parent".to_owned(), "ask".to_owned()),
                (
                    if child { "child" } else { "parent" }.to_owned(),
                    if child { "ask" } else { "second" }.to_owned(),
                ),
            ];
            let request: arco_proto::InteractionRequest = serde_json::from_value(json!({
                "requestId":"request", "title":"Question", "body":{"type":"questions", "questions":[{
                    "id":"q", "text":"Which?", "multiSelect":false, "allowFreeText":true,
                    "choices": if text_only { json!([]) } else { json!([{"label":"Same"}]) }
                }]}
            })).unwrap();
            let app = Forms {
                cards: keys
                    .iter()
                    .map(|key| (key.clone(), request.clone()))
                    .collect(),
                drafts: HashMap::new(),
            };
            let mut d = crate::test_driver::Driver::with_size(app, 800., 600.);
            for _ in 0..3 {
                d.frame();
            }
            let role = if text_only {
                Role::MultilineTextInput
            } else {
                Role::RadioButton
            };
            let label = if text_only {
                assets::t("request.otherPlaceholder")
            } else {
                "Same"
            };
            let controls: Vec<_> = d
                .nodes()
                .into_iter()
                .filter(|(_, node)| node.role() == role && node.label() == Some(label))
                .collect();
            assert_eq!(controls.len(), 2);
            assert_ne!(controls[0].0, controls[1].0);
            d.click_node(&controls[0].1);
            if text_only {
                d.type_text("first");
                assert_eq!(d.app.drafts[&keys[0]].free["q"], "first");
                assert_eq!(d.app.drafts[&keys[1]].free["q"], "");
                d.click_node(&controls[1].1);
                d.type_text("second");
                assert_eq!(d.app.drafts[&keys[0]].free["q"], "first");
                assert_eq!(d.app.drafts[&keys[1]].free["q"], "second");
            } else {
                assert_eq!(d.app.drafts[&keys[0]].selected["q"], ["Same"]);
                assert!(d.app.drafts[&keys[1]].selected.is_empty());
            }
        }
    }
}
