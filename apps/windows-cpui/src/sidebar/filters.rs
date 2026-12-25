use super::*;

impl Conversation {
    /// What a folder is called: its project's name, or its own.
    pub(crate) fn folder_name<'a>(&'a self, path: &'a str) -> &'a str {
        let own = || path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']);
        self.project_by_key(&path_key(path))
            .map_or_else(|| own().next().unwrap_or(""), |project| &project.name)
    }

    pub(crate) fn search_meta(&self, thread: &ThreadSummary, now: i64) -> String {
        let project = self.folder_name(thread.cwd.as_deref().unwrap_or(""));
        let time = crate::child::relative_time(thread.updated_at, now, &self.product.prefs);
        [project, time.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    pub(super) fn filters_dialog(&mut self, ui: &mut Ui<'_>) {
        ui.dialog("filters")
            .title(assets::t("sidebar.filter"))
            .w(crate::settings::DIALOG_WIDTH)
            .children(|ui| {
                let mut filters = self.product.prefs["filters"].clone();
                if !filters.is_object() {
                    filters = json!({});
                }
                let mut changed = false;
                // What the title, the footer, the panel's padding and its margins leave.
                let room = (ui.window_size().1 - 176.).max(120.);
                ui.scroll().w_fill().max_h(room).gap(20).children(|ui| {
                    self.scope_section(ui);
                    filter_section(ui, assets::t("sidebar.filterAgents"), |ui| {
                        changed |= self.agent_chips(ui, &mut filters);
                    });
                    filter_section(ui, assets::t("sidebar.filterSources"), |ui| {
                        changed |= self.source_chips(ui, &mut filters);
                    });
                    changed |= visibility_switches(ui, &mut filters);
                });
                let (clear, close) = crate::settings::dialog_footer(ui, |ui| {
                    let clear = ui
                        .button(assets::t("sidebar.clearFilters"))
                        .ghost()
                        .disabled(!filtering(&filters))
                        .clicked();
                    let close = ui.button(assets::t("common.close")).outline().clicked();
                    (clear, close)
                });
                if clear {
                    filters = json!({
                        "agentIds": [],
                        "sources": [],
                        "showArchived": false,
                        "showHidden": false,
                        "showInternal": false
                    });
                    changed = true;
                }
                if close {
                    ui.close_dialog("filters");
                }
                if changed {
                    self.pref("filters", filters);
                    self.refresh();
                }
            });
    }

    pub(super) fn scope_section(&mut self, ui: &mut Ui<'_>) {
        let mut scope = self.product.prefs["sidebarScope"]
            .as_str()
            .unwrap_or("all")
            .to_owned();
        filter_section(ui, assets::t("sidebar.filterScope"), |ui| {
            let theme = crate::settings::segmented_theme(ui);
            let changed = ui.with_theme(theme, |ui| {
                ui.segmented(&mut scope)
                    .w_fill()
                    .aria_label(assets::t("sidebar.filterScope"))
                    .children(|group| {
                        group.item("all".to_owned(), assets::t("sidebar.scopeAllFull"));
                        group.item("arco".to_owned(), assets::t("sidebar.scopeArcoFull"));
                    })
            });
            if changed {
                self.pref("sidebarScope", json!(scope));
                self.refresh();
            }
        });
    }

    /// The agents to filter by: those installed, with loaded sessions or chosen lead, in the
    /// order of the agent list, then the rest. Returns them and how many lead.
    pub(super) fn filter_agents(
        &self,
        chosen: &BTreeSet<String>,
    ) -> (Vec<(String, String)>, usize) {
        let used: HashSet<&str> = self
            .catalog
            .iter()
            .map(|thread| thread.agent_id.as_str())
            .collect();
        let known: HashSet<&str> = self
            .product
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        let mut lead = Vec::new();
        let mut rest = Vec::new();
        for agent in &self.product.agents {
            let id = agent.id.as_str();
            let entry = (agent.id.clone(), agent.name.clone());
            if agent.installed || used.contains(id) || chosen.contains(id) {
                lead.push(entry);
            } else {
                rest.push(entry);
            }
        }
        // Sessions or a stored filter can name an agent this machine no longer lists.
        let mut unknown: Vec<&str> = used
            .iter()
            .copied()
            .chain(chosen.iter().map(String::as_str))
            .filter(|id| !known.contains(id))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        for id in unknown {
            lead.push((id.to_owned(), id.to_owned()));
        }
        let count = if lead.is_empty() {
            rest.len()
        } else {
            lead.len()
        };
        lead.append(&mut rest);
        (lead, count)
    }

    /// The agent chips: the leading agents, then a chip that shows or folds the rest.
    pub(super) fn agent_chips(&self, ui: &mut Ui<'_>, filters: &mut Value) -> bool {
        let mut chosen = chosen_values(filters, "agentIds");
        let (agents, lead) = self.filter_agents(&chosen);
        let prefs = &self.product.prefs;
        let all = ui.local("all-agents", || false);
        let shown = if all { agents.len() } else { lead };
        let mut toggled = None;
        let mut more = false;
        ui.flow().w_fill().gap(6).children(|ui| {
            // Choosing an agent reorders the chips; keys keep focus on the same agent.
            for (id, name) in &agents[..shown] {
                let clicked = ui.key(("filter-agent", id), |ui| {
                    chip(ui, name, Some(id.as_str()), Some(chosen.contains(id)))
                });
                if clicked {
                    toggled = Some(id.clone());
                }
            }
            if lead < agents.len() {
                let label = if all {
                    assets::text(prefs, "sidebar.showLess")
                } else {
                    let hidden = (agents.len() - lead).to_string();
                    assets::text(prefs, "sidebar.showMore").replace("{n}", &hidden)
                };
                more = ui.key("filter-agents-more", |ui| chip(ui, &label, None, None));
            }
        });
        if more {
            ui.local_mut("all-agents", || false, |all| *all = !*all);
        }
        let Some(id) = toggled else {
            return false;
        };
        if !chosen.remove(&id) {
            chosen.insert(id);
        }
        filters["agentIds"] = json!(chosen);
        true
    }

    pub(super) fn source_chips(&self, ui: &mut Ui<'_>, filters: &mut Value) -> bool {
        let mut chosen = chosen_values(filters, "sources");
        let mut toggled = None;
        ui.flow().w_fill().gap(6).children(|ui| {
            for source in SOURCES {
                let label = assets::text(&self.product.prefs, &format!("source.{source}"));
                if chip(ui, &label, None, Some(chosen.contains(source))) {
                    toggled = Some(source);
                }
            }
        });
        let Some(source) = toggled else {
            return false;
        };
        if !chosen.remove(source) {
            chosen.insert(source.to_owned());
        }
        filters["sources"] = json!(chosen);
        true
    }
}
