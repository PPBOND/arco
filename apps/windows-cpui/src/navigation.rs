use super::*;

impl Conversation {
    pub(super) fn refresh(&mut self) {
        if !self.product.ready || self.drafts_loading() {
            self.product.catalogue.again = true;
            return;
        }
        if self.catalog_pending {
            self.product.catalogue.again = true;
            return;
        }
        self.catalog_pending = true;
        self.product.catalogue.again = false;
        self.product.catalogue.started = self.product.catalogue.clock;
        self.request(Command::Catalog(serde_json::json!(catalogue::root_params(
            &self.product.prefs,
            None
        ))))
    }

    pub(crate) fn more_catalogue(&mut self) {
        if self.catalog_pending || !self.product.connected {
            return;
        }
        if let Some(cursor) = self.product.catalogue.cursor.clone() {
            self.catalog_pending = true;
            self.product.catalogue.started = self.product.catalogue.clock;
            self.request(Command::More(serde_json::json!(catalogue::root_params(
                &self.product.prefs,
                Some(cursor)
            ))));
        }
    }

    pub(super) fn earlier(&mut self) {
        if self.opening
            || self.history.active(history_load::Lane::Main)
            || self.loading
            || !self.has_more
        {
            return;
        }
        if let Some(before) = self.history_before {
            self.loading = true;
            self.request(Command::Earlier(
                self.generation,
                self.selected.clone(),
                before,
                self.snapshot_seq,
            ));
        }
    }
}
