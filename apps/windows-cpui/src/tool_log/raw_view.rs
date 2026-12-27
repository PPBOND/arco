use super::*;

impl Raw {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn receive(&mut self, result: arco_proto::rpc::ThreadRawResult) {
        self.loading = false;
        let budget = result.retained.unwrap_or(RAW_LIMIT).min(RAW_LIMIT) as usize;
        let append = result.append == Some(true) && !self.entries.is_empty();
        let mut additions = result.entries;
        if !append {
            self.prefix = result
                .prefix_len
                .unwrap_or(0)
                .min(RAW_LIMIT)
                .min(additions.len() as u32) as usize;
            self.entries.clear();
            let budget = budget.max(self.prefix);
            let drop_end = additions
                .len()
                .saturating_sub(budget)
                .saturating_add(self.prefix);
            if drop_end > self.prefix {
                additions.drain(self.prefix..drop_end);
            }
        } else {
            let budget = budget.max(self.prefix);
            let skip = additions.len().saturating_sub(budget - self.prefix);
            additions.drain(..skip);
            let keep = self
                .prefix
                .max((self.entries.len() + self.prefix + additions.len()).saturating_sub(budget))
                .min(self.entries.len());
            self.entries.drain(self.prefix..keep);
        }
        self.entries.extend(additions.into_iter().map(|entry| {
            self.next += 1;
            RawEntry::new(self.next, entry)
        }));
        self.cursor = result.cursor;
        if self.filter.is_none() {
            // With every row visible, even a rotating window keeps the same indices.
            self.shown.truncate(self.entries.len());
            self.shown.extend(self.shown.len()..self.entries.len());
        } else {
            self.filter_rows();
        }
    }

    pub(super) fn filter_rows(&mut self) {
        self.shown.clear();
        self.shown
            .extend(self.entries.iter().enumerate().filter_map(|(i, entry)| {
                self.filter
                    .is_none_or(|direction| direction == entry.entry.direction)
                    .then_some(i)
            }));
    }

    pub(crate) fn controls(&mut self, ui: &mut Ui<'_>) {
        use arco_proto::RawDirection::*;
        ui.row()
            .w_fill()
            .gap(8)
            .flex_wrap()
            .items_center()
            .children(|ui| {
                if ui
                    .segmented(&mut self.filter)
                    .small()
                    .aria_label(assets::t("raw.title"))
                    .children(|group| {
                        group.item(None, assets::t("raw.filterAll"));
                        for direction in [Spawn, Sent, Received, Stderr] {
                            group.item(Some(direction), assets::t(direction_key(direction)));
                        }
                    })
                {
                    self.filter_rows();
                }
                ui.spacer();
                if ui
                    .button(assets::t("raw.copyAll"))
                    .ghost()
                    .small()
                    .disabled(self.shown.is_empty())
                    .clicked()
                {
                    ui.copy_text(
                        self.shown
                            .iter()
                            .map(|&i| {
                                serde_json::to_string(&self.entries[i].entry).unwrap_or_default()
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
            });
    }
}
