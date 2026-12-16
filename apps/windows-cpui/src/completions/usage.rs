use super::*;

impl Conversation {
    pub(crate) fn usage_button(&mut self, ui: &mut Ui<'_>, compact: bool) {
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let label = if zh { "用量" } else { "Usage" };
        let title = if zh {
            "会话用量"
        } else {
            "Conversation usage"
        };
        let chart = assets::usage_icon(ui);
        let button = ui.button(label).icon(&chart).icon_size(16.).ghost().small();
        let trigger = if compact { button.icon_only() } else { button }
            .tooltip(if zh {
                "查看 Token 用量和预算"
            } else {
                "View token usage and budget"
            })
            .response();
        let mut open = self
            .product
            .usage_view
            .owner
            .as_ref()
            .is_some_and(|(id, g)| id == &self.selected && *g == self.generation);
        if !open && !trigger.clicked() {
            if self.product.usage_view.owner.take().is_some() {
                self.product.continuity.usage = None;
            }
            return;
        }
        if trigger.clicked() {
            open = !open;
            if open {
                self.open_usage_view();
            }
        }
        let width = (ui.window_size().0 - 28.).clamp(216., 364.);
        let max_height = (ui.window_size().1 - 124.).clamp(112., 480.);
        ui.popover(&trigger)
            .open(&mut open)
            .dialog(title)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(width)
            .compact()
            .children(|ui| {
                ui.column().w_fill().p(14).gap(10).children(|ui| {
                    Self::usage_header(ui, &chart, title, zh);
                    self.usage_popover_body(ui, max_height);
                });
            });
        if !open {
            self.product.usage_view = UsageView::default();
            self.product.continuity.usage = None;
        }
    }

    fn open_usage_view(&mut self) {
        self.product.usage_view = UsageView {
            owner: Some((self.selected.clone(), self.generation)),
            opened_after: self.product.next,
            ..Default::default()
        };
        self.product.continuity.usage = None;
        self.request_conversation_usage();
    }

    fn usage_header(ui: &mut Ui<'_>, chart: &cpui::Bitmap, title: &str, zh: bool) {
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            ui.image(chart).size(16, 16);
            ui.text(title).font_medium().text_size(15.);
            ui.spacer();
            let close = if zh { "关闭用量" } else { "Close usage" };
            let icon = assets::icon_color_at(ui, "x", false, ui.theme().muted_foreground, 14.);
            if ui
                .button(close)
                .icon(&icon)
                .icon_only()
                .icon_size(14.)
                .small()
                .ghost()
                .tooltip(close)
                .clicked()
            {
                ui.close_popover();
            }
        });
    }

    fn usage_popover_body(&mut self, ui: &mut Ui<'_>, max_height: f32) {
        ui.scroll()
            .max_h(max_height)
            .w_fill()
            .gap(10)
            .children(|ui| {
                if !self.product.usage_view.error.is_empty() {
                    ui.text(&self.product.usage_view.error).text_sm().w_fill();
                    if ui.button(assets::t("common.retry")).small().clicked() {
                        self.product.usage_view.error.clear();
                        self.request_conversation_usage();
                    }
                } else if self
                    .product
                    .continuity
                    .usage
                    .as_ref()
                    .is_some_and(|(thread, _)| thread == &self.selected)
                {
                    self.usage_panel(ui);
                    if self.product.continuity.usage.is_none() {
                        ui.close_popover();
                    }
                } else {
                    ui.text(assets::t("common.loading")).muted().text_sm();
                }
            });
    }

    pub(crate) fn show_route_resolution(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        self.product.usage_view = UsageView {
            owner: Some((self.selected.clone(), self.generation)),
            opened_after: self.product.next,
            ..Default::default()
        };
        self.product.continuity.usage = None;
        self.request_conversation_usage();
    }

    pub(crate) fn request_conversation_usage(&mut self) {
        self.rpc(
            "conversations.capabilities",
            json!({}),
            crate::application::Pending::ConversationHealth(self.selected.clone(), self.generation),
        );
    }
}
