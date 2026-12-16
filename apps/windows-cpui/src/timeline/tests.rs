mod projection;
mod selection;
mod streaming;

use super::*;
fn range(start: [u64; 3], a: usize, end: [u64; 3], b: usize) -> cpui::SelectionRange {
    cpui::SelectionRange {
        start: cpui::SelectionPoint {
            order: start,
            byte: a,
        },
        end: cpui::SelectionPoint {
            order: end,
            byte: b,
        },
    }
}
fn item(n: u64, streaming: bool, text: &str) -> Item {
    Item {
        id: n.to_string(),
        ordinal: n,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: text.into(),
            streaming,
        },
    }
}
fn structured_signature(block: &Block) -> String {
    let mut result = String::new();
    if let Some(layout) = block.markup() {
        for indent in &layout.path {
            result.push_str(&match indent {
                crate::document::Indent::Quote { .. } => "quote/".into(),
                crate::document::Indent::List { ordered, item, .. } => {
                    format!("list:{ordered}:{item}/")
                }
            });
        }
        result.push_str(&format!("{:?}:", layout.markers));
    }
    let text = |runs: &[crate::document::Run]| {
        runs.iter().map(|run| run.text.as_str()).collect::<String>()
    };
    result.push_str(&match block.content() {
        Block::Paragraph(runs, size) => format!("p:{size}:{}", text(runs)),
        Block::CodeHeader(language, code) => format!("code:{language}:{code}"),
        Block::Highlighted(runs) => format!("highlight:{}", text(runs)),
        Block::CodeEnd => "end".into(),
        Block::Table(cells, header) => format!(
            "table:{header}:{}",
            cells
                .iter()
                .map(|runs| text(runs))
                .collect::<Vec<_>>()
                .join("\t")
        ),
        Block::Live(text) => format!("live:{text}"),
        _ => panic!("Unexpected structured fixture block"),
    });
    result
}
