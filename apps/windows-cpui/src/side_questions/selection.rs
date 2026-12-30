use super::{Answer, Block, Panel, Ui};

impl Panel {
    pub(super) fn selection_group(&self) -> (&'static str, u64, u64) {
        ("side-document", crate::instance::scope(), self.chat)
    }

    pub(super) fn copy_selection(&self, ui: &mut Ui<'_>, cancelled: &str) {
        let group = self.selection_group();
        if !ui.has_overlay()
            && let Some((range, false)) = ui.document_selection(group)
            && range.start.order[0] == range.end.order[0]
            && ui.key_pressed(cpui::Key::SelectAll)
            && ui.take_key(cpui::Key::SelectAll)
        {
            let id = range.start.order[0];
            ui.set_document_selection(
                group,
                cpui::SelectionRange {
                    start: cpui::SelectionPoint {
                        order: [id, range.start.order[1].min(1), 0],
                        byte: 0,
                    },
                    end: cpui::SelectionPoint {
                        order: [id, u64::MAX, u64::MAX],
                        byte: usize::MAX,
                    },
                },
            );
        }
        if let Some(range) = ui.take_selection_copy(group) {
            // Entry IDs survive scrolling and insertion. Never retarget an evicted endpoint.
            if [range.start, range.end]
                .iter()
                .all(|p| self.entries.iter().any(|e| e.id == p.order[0]))
            {
                ui.copy_text(self.selection_text(range, cancelled));
            } else {
                ui.clear_document_selection(group);
            }
        }
    }

    fn selection_text(&self, range: cpui::SelectionRange, cancelled: &str) -> String {
        let mut out = String::new();
        let mut scratch = String::new();
        let mut previous = None;
        let mut push = |order: [u64; 3], value: &str, join: bool| {
            if order < range.start.order || order > range.end.order {
                return;
            }
            let start = if order == range.start.order {
                value.floor_char_boundary(range.start.byte)
            } else {
                0
            };
            let end = if order == range.end.order {
                value.floor_char_boundary(range.end.byte)
            } else {
                value.len()
            };
            if let Some(last) = previous {
                if order[1] != 0 && last == (order[0], order[1]) {
                    out.push('\t');
                } else if !join {
                    out.push('\n');
                }
            }
            out.push_str(&value[start..end]);
            previous = Some((order[0], order[1]));
        };
        for entry in &self.entries {
            let id = entry.id;
            if id < range.start.order[0] || id > range.end.order[0] {
                continue;
            }
            push([id, 0, 0], &entry.question, false);
            for (i, text) in entry.guidance.iter().enumerate() {
                push([id, 0, i as u64 + 1], text, false);
            }
            if let Answer::Text(text) = &entry.state {
                // A drag can cross an offscreen answer before it has been laid out.
                let parsed;
                let blocks = if let Some(blocks) = &entry.blocks {
                    blocks
                } else {
                    if id == range.end.order[0] && range.end.order[1] == 0 {
                        continue;
                    }
                    parsed = crate::document::markdown(text);
                    &parsed
                };
                for (i, block) in blocks.iter().enumerate() {
                    let part = i as u64 + 1;
                    if [id, part, u64::MAX] < range.start.order {
                        continue;
                    }
                    if [id, part, 0] > range.end.order {
                        break;
                    }
                    let join = block.markup().is_some_and(|layout| layout.join_previous);
                    if let Block::InlineImage { alt, .. } = block.content() {
                        push([id, part, 0], alt, join);
                    } else {
                        crate::timeline::visit_cells(block, false, &mut scratch, |cell, value| {
                            push([id, part, cell as u64], value, join);
                        });
                    }
                }
            } else if let Answer::Error(error) = &entry.state {
                push([id, u64::MAX, 0], error, false);
            } else if matches!(entry.state, Answer::Cancelled) {
                push([id, u64::MAX, 0], cancelled, false);
            }
        }
        out
    }
}
