use super::{
    Conversation, Ui, access_control, assets, composer_style, group_label, json, quota_card,
    quota_words, speed_meter, usage_meter,
};

impl Conversation {
    /// A new conversation's agent in the tray, as its icon and name; the list of agents opens
    /// above it.
    pub(crate) fn agent_picker(&mut self, ui: &mut Ui<'_>) {
        let Some(current) = self.picker_agent() else {
            return;
        };
        let muted = ui.theme().muted_foreground;
        let trigger = Self::agent_trigger(ui, current, muted);
        let Some(trigger) = trigger else {
            return;
        };
        let mut next = None;
        let mut manage = false;
        let (width, height) = ui.window_size();
        ui.popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w((width - 24.).clamp(160., 280.))
            .compact()
            .children(|ui| {
                group_label(ui, assets::t("composer.agent"));
                ui.scroll()
                    .w_fill()
                    .max_h((height - 180.).clamp(128., 400.))
                    .gap(0)
                    .children(|ui| {
                        for agent in self.product.usable_agents() {
                            let icon = assets::icon_color_at(ui, &agent.id, true, muted, 16.);
                            let mut item = ui
                                .menu_item(&agent.name)
                                .icon(&icon)
                                .checked(agent.id == self.product.agent);
                            if agent.auth.state == arco_proto::AuthState::Required {
                                item = item.description(crate::settings::agents::services::lacks(
                                    &agent.id,
                                ));
                            }
                            if item.clicked() {
                                next = Some(agent.id.clone());
                                ui.close_popover();
                            }
                        }
                    });
                crate::settings::divider(ui);
                let icon = assets::icon_color_at(ui, "settings", false, muted, 15.);
                let item = ui.menu_item(assets::t("composer.manageAgents")).icon(&icon);
                if item.clicked() {
                    manage = true;
                    ui.close_popover();
                }
            });
        if manage {
            self.product.settings_page = Some("agents".into());
        } else if let Some(next) = next.filter(|next| *next != self.product.agent) {
            self.select_new_agent(next);
        }
    }

    fn picker_agent(&self) -> Option<&arco_proto::AgentInfo> {
        let mut agents = self.product.usable_agents();
        let first = agents.next()?;
        if first.id == self.product.agent {
            return Some(first);
        }
        agents.find(|a| a.id == self.product.agent).or(Some(first))
    }
    fn agent_trigger(
        ui: &mut Ui<'_>,
        current: &arco_proto::AgentInfo,
        muted: cpui::Color,
    ) -> Option<cpui::Response> {
        let hover = assets::color(&assets::current_palette()["accent"]);
        let size = ui.theme().text_size(13.);
        let name = current.name.as_str();
        let text = ui.font_system().measure(cpui::Font::ui(size), name).ceil() + 1.;
        // px-2, the 16-pixel icon and a 6-pixel gap.
        let width = (8. + 16. + 6. + text + 8.).min(220.);
        let icon = assets::icon_color_at(ui, &current.id, true, muted, 16.);
        let mut trigger = None;
        ui.row().w(width).children(|ui| {
            trigger = Some(
                ui.action_row(assets::t("composer.agent"), None, |ui, response| {
                    let background = if response.hovered() {
                        hover
                    } else {
                        hover.alpha(0.)
                    };
                    ui.row()
                        .w_fill()
                        .h(28)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(6)
                        .bg(background)
                        .children(|ui| {
                            ui.image(&icon).size(16, 16);
                            ui.text(name)
                                .text_size(13.)
                                .text_color(muted)
                                .truncate()
                                .w_fill();
                        });
                }),
            );
        });
        trigger
    }
    pub(crate) fn select_new_agent(&mut self, next: String) {
        #[cfg(windows)]
        self.cancel_voice();
        self.product.agent = next;
        self.product.composer.request_focus = true;
        if self.product.new_parent().is_none() {
            self.pref("lastAgent", json!(self.product.agent));
        } else {
            let key = self.product.new_draft_key.clone();
            self.product
                .composer
                .drafts
                .child_models
                .insert(key.clone(), (self.product.agent.clone(), None));
            self.mark_draft(&key);
        }
        self.load_options(false);
    }
    // New threads and native model switches submit the composer's options directly.
    pub(crate) fn native_dario_selection(&self, owner: &str) -> bool {
        let agent = self
            .product
            .thread
            .as_ref()
            .map_or(self.product.agent.as_str(), |t| &t.agent_id);
        agent == "dario"
            && self
                .product
                .continuity
                .routes
                .get(owner)
                .is_some_and(|r| r.target.agent_id == agent)
    }

    pub(super) fn switch_access_control(&mut self, ui: &mut Ui<'_>, owner: &str, room: f32) {
        let Some(route) = self.product.continuity.routes.get_mut(owner) else {
            return;
        };
        let Some(mode) = &mut route.access_mode else {
            return;
        };
        let (choice, _) = access_control(ui, std::slice::from_ref(mode), &[0], None, 0, room);
        if let Some((_, value)) = choice {
            mode.current_value.clone_from(&value);
            route.target.permission_mode = Some(value);
            route.dismiss_review();
            route.send_error = None;
            self.mark_draft(owner);
            self.product.composer.request_focus = true;
        }
    }

    pub(super) fn option_controls(&mut self, ui: &mut Ui<'_>, budget: f32) {
        let options = &self.product.options;
        let chip = composer_style::chip(options);
        let plan = composer_style::plan(options);
        let access = composer_style::access(options, plan);
        let rest = (0..options.len()).filter(|&index| {
            !chip.contains(index) && options[index].category != arco_proto::ConfigCategory::Mode
        });
        let mut changed = None;
        let mut rest = rest.peekable();
        let has_more = rest.peek().is_some();
        let room = budget - if has_more { 30. } else { 0. };
        let shown = composer_style::access_shown(options, &access);
        let mut reserve = 0.;
        if let Some(index) = shown {
            let available = room
                - if plan.is_some() {
                    composer_style::COMPACT_PLAN + 2.
                } else {
                    0.
                };
            let (change, used) = access_control(ui, options, &access, plan, index, available);
            changed = change;
            reserve = used + 2.;
        }
        if let Some(plan) = plan
            && composer_style::plan_switch(ui, plan, room - reserve)
        {
            changed = Some((options[plan.index].id.clone(), plan.target().value.clone()));
        }
        if has_more && let Some(selection) = Self::more_options(ui, options, rest) {
            changed = Some(selection);
        }
        if let Some((id, value)) = changed {
            self.product.composer.request_focus = true;
            self.change_option(&id, &value);
        }
    }

    fn more_options(
        ui: &mut Ui<'_>,
        options: &[arco_proto::ConfigOption],
        rest: impl Iterator<Item = usize>,
    ) -> Option<(String, String)> {
        let mut changed = None;
        let icon = assets::icon_color_at(
            ui,
            "sliders-horizontal",
            false,
            ui.theme().muted_foreground,
            16.,
        );
        let response = ui.with_theme(composer_style::controls(ui), |ui| {
            ui.button(crate::assets::t("composer.moreOptions"))
                .icon(&icon)
                .icon_size(16.)
                .icon_only()
                .ghost()
                .small()
                .tooltip(crate::assets::t("composer.moreOptions"))
                .response()
        });
        let (width, height) = ui.window_size();
        ui.popover(&response)
            .side(cpui::Side::Top)
            .w((width - 24.).clamp(160., 320.))
            .compact()
            .children(|ui| {
                ui.scroll()
                    .w_fill()
                    .max_h((height - 180.).clamp(128., 320.))
                    .gap(0)
                    .children(|ui| {
                        for (group, index) in rest.enumerate() {
                            if group > 0 {
                                ui.menu_separator();
                            }
                            let option = &options[index];
                            group_label(ui, &option.name);
                            for choice in &option.choices {
                                let checked = choice.value == option.current_value;
                                let mut item = ui.menu_item(&choice.name).checked(checked);
                                if let Some(detail) = choice
                                    .description
                                    .as_deref()
                                    .filter(|value| !value.trim().is_empty())
                                {
                                    item = item.tooltip(detail);
                                }
                                if item.clicked() {
                                    if !checked {
                                        changed = Some((option.id.clone(), choice.value.clone()));
                                    }
                                    ui.close_popover();
                                }
                            }
                        }
                    });
            });
        changed
    }
    pub(super) fn usage_footer(&mut self, ui: &mut Ui<'_>) {
        let mut changed = None;
        let prefs = &self.product.prefs;
        let empty = arco_proto::ThreadUsage::default();
        let usage = if self.selected.is_empty() {
            &empty
        } else {
            &self.product.usage
        };
        let limits = self.display_limits(usage);
        let context = Self::context_usage(usage);
        let show_limits = prefs["composerShowLimits"] != false && !limits.is_empty();
        let show_context = prefs["composerShowContext"] != false && context.is_some();
        let speed = usage.output_speed.and_then(|s| Some((s, s.per_second()?)));
        if !show_limits && !show_context && speed.is_none() {
            return;
        }
        ui.row().gap(2).items_center().children(|ui| {
            if show_limits {
                changed = Self::quota_meter(ui, limits, prefs);
            }
            if show_context && let Some((used, window)) = context {
                Self::context_meter(ui, prefs, used, window);
            }
            if let Some((speed, rate)) = speed {
                speed_meter(ui, speed, rate, assets::language(prefs).starts_with("zh"));
            }
        });
        if let Some(used) = changed {
            self.pref(
                "usageDisplay",
                json!(if used { "used" } else { "remaining" }),
            );
        }
    }

    fn display_limits<'a>(
        &'a self,
        usage: &'a arco_proto::ThreadUsage,
    ) -> &'a [arco_proto::RateLimit] {
        let id = if self.selected.is_empty() {
            self.product.agent.as_str()
        } else {
            self.product
                .thread
                .as_ref()
                .map(|thread| thread.agent_id.as_str())
                .unwrap_or(&self.product.agent)
        };
        // The core already chose the newest reading across this agent's conversations and the
        // feed; the conversation's own one stands in only until the agent has any.
        match self.product.agents.iter().find(|agent| agent.id == id) {
            Some(agent) if !agent.rate_limits.is_empty() => agent.rate_limits.as_slice(),
            _ => usage.rate_limits.as_slice(),
        }
    }
    fn context_usage(usage: &arco_proto::ThreadUsage) -> Option<(u64, u64)> {
        usage
            .last_turn
            .as_ref()
            .and_then(|turn| {
                Some((
                    turn.context_used.or(turn.input)?,
                    turn.context_window
                        .or_else(|| usage.total.as_ref().and_then(|total| total.context_window))?,
                ))
            })
            .filter(|(used, window)| *used > 0 && *window > 0)
    }
    fn quota_meter(
        ui: &mut Ui<'_>,
        limits: &[arco_proto::RateLimit],
        prefs: &serde_json::Value,
    ) -> Option<bool> {
        let palette = assets::current_palette();
        // Format reset times and group windows only inside the visible card.
        let tightest = (0..limits.len())
            .max_by(|a, b| limits[*a].used_percent.total_cmp(&limits[*b].used_percent));
        let limit = &limits[tightest?];
        let value = if prefs["usageDisplay"] == "used" {
            limit.used_percent
        } else {
            100. - limit.used_percent
        }
        .clamp(0., 100.)
        .round();
        let color = assets::color(
            &palette[if limit.used_percent >= 100. {
                "errorForeground"
            } else if limit.used_percent >= 80. {
                "warning"
            } else {
                "primary"
            }],
        );
        let used = prefs["usageDisplay"] == "used";
        let zh = assets::language(prefs).starts_with("zh");
        let words = quota_words(limit, value, used, zh);
        let label = format!("{} {value:.0}%", limit.label);
        let trigger = usage_meter(ui, (value / 100.) as f32, color, true, &words, &label, "")?;
        Self::quota_popup(ui, limits, prefs, &label, trigger)
    }
    fn quota_popup(
        ui: &mut Ui<'_>,
        limits: &[arco_proto::RateLimit],
        prefs: &serde_json::Value,
        label: &str,
        trigger: cpui::Response,
    ) -> Option<bool> {
        let mut changed = None;
        let width = (ui.window_size().0 - 32.).clamp(208., 282.);
        let zh = assets::language(prefs).starts_with("zh");
        let used = prefs["usageDisplay"] == "used";
        let pinned = ui
            .popover(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(width)
            .compact()
            .dialog(label)
            .children(|ui| {
                ui.column().w_fill().p(12).children(|ui| {
                    changed = quota_card(ui, limits, used, zh, width);
                });
            });
        if pinned.is_none() {
            let normal = ui.theme();
            let mut card = normal;
            card.spacing = 6.;
            ui.with_theme(card, |ui| {
                ui.hover_card(&trigger)
                    .side(cpui::Side::Top)
                    .align(cpui::Align::End)
                    .w(width)
                    .children(|ui| {
                        changed =
                            ui.with_theme(normal, |ui| quota_card(ui, limits, used, zh, width));
                    })
            });
        }
        changed
    }
    fn context_meter(ui: &mut Ui<'_>, prefs: &serde_json::Value, used: u64, window: u64) {
        let palette = assets::current_palette();
        let ratio = (used as f32 / window as f32).min(1.);
        let percent = (ratio * 100.).round();
        let color = assets::color(
            &palette[if ratio >= 0.9 {
                "errorForeground"
            } else if ratio >= 0.8 {
                "warningForeground"
            } else {
                "primary"
            }],
        );
        let summary =
            assets::text(prefs, "composer.contextUsed").replace("{n}", &format!("{percent:.0}"));
        let details = assets::text(prefs, "composer.contextTokens")
            .replace("{used}", &used.to_string())
            .replace("{window}", &window.to_string());
        let _ = usage_meter(
            ui,
            ratio,
            color,
            false,
            &format!("{percent:.0}%"),
            &summary,
            &details,
        );
    }
}
