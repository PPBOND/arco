use super::*;
#[path = "accounting/budgets.rs"]
mod budgets;
#[path = "accounting/details.rs"]
mod details;
#[path = "accounting/recovery.rs"]
mod recovery;
#[path = "accounting/summary.rs"]
mod summary;
fn labels(zh: bool) -> impl Fn(&'static str, &'static str) -> &'static str {
    move |cn, en| if zh { cn } else { en }
}
fn number(value: Option<u64>) -> String {
    value.map(count).unwrap_or_else(|| "—".into())
}
impl Conversation {
    pub(crate) fn usage_panel(&mut self, ui: &mut Ui<'_>) {
        let Some((thread, _)) = &self.product.continuity.usage else {
            return;
        };
        if thread != &self.selected {
            return;
        }
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        if self.ledger_recovery(ui, zh)
            || self.reservation_controls(ui, zh)
            || self.member_controls(ui, zh)
            || self.held_message(ui, zh)
            || self.unknown_delivery(ui, zh)
        {
            return;
        }
        self.period_summary(ui, zh);
        let (_, data) = self
            .product
            .continuity
            .usage
            .as_ref()
            .expect("usage panel is open");
        let has_models = data["policies"].as_array().is_some_and(|v| !v.is_empty());
        let has_details = data["closable"].is_array()
            || ["gaps", "partial", "sideEstimated", "carried"]
                .iter()
                .any(|k| data[*k].as_u64().unwrap_or(0) > 0)
            || ["models", "turns", "segments"].iter().any(|key| {
                data[*key].as_array().is_some_and(|v| !v.is_empty())
                    || data[*key].as_object().is_some_and(|v| !v.is_empty())
            });
        let (save, reset) = if self.product.usage_view.edit {
            self.budget_fields(ui, zh);
            self.budget_buttons(ui, zh)
        } else {
            self.budget_tabs(ui, zh, has_models, has_details);
            (false, false)
        };
        if self.product.usage_view.models && !self.product.usage_view.edit {
            self.model_totals(ui, zh);
            self.model_policies(ui, zh);
        }
        if save || reset {
            self.save_budget(zh, reset);
            return;
        }
        if !self.product.usage_view.details || !has_details || self.product.usage_view.edit {
            return;
        }
        if !self.close_estimate(ui, zh) {
            self.usage_details(ui, zh);
        }
    }
}
