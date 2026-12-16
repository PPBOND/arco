use super::*;

struct RowBuilder<'a, 'b> {
    catalog: &'b Catalog<'a>,
    groups: &'b Groups<'a>,
    peers: HashSet<usize>,
}

impl Catalog<'_> {
    pub(super) fn rows(&self, groups: &Groups<'_>) -> (Vec<Row>, HashSet<usize>) {
        let mut builder = RowBuilder {
            catalog: self,
            groups,
            peers: HashSet::new(),
        };
        let mut out = Vec::new();
        builder.priority(&mut out);
        if self.app.product.prefs["sidebarOrder"] == "quickChats" {
            builder.quick(&mut out);
            builder.projects(&mut out);
        } else {
            builder.projects(&mut out);
            builder.quick(&mut out);
        }
        builder.archived(&mut out);
        if self.app.product.catalogue.cursor.is_some() {
            out.push(Row::LoadOlder);
        }
        (out, builder.peers)
    }
}

impl RowBuilder<'_, '_> {
    fn priority(&self, out: &mut Vec<Row>) {
        let app = self.catalog.app;
        let prefs = &app.product.prefs;
        let children = &self.groups.children;
        let parents = &self.catalog.parents;
        for (list, label, slot) in [
            (&self.groups.attention, "sidebar.active", 0),
            (&self.groups.pins, "thread.pinned", 1),
        ] {
            if !list.is_empty() {
                out.push(Row::Heading(assets::text(prefs, label)));
                for thread in list {
                    push_thread(out, thread, slot, children, parents, false, app);
                }
            }
        }
    }

    fn flat(
        &mut self,
        out: &mut Vec<Row>,
        list: &[&ThreadSummary],
        key: &str,
        slot: u8,
        project_nested: bool,
    ) {
        let app = self.catalog.app;
        let selected_parent = self.catalog.selected_parent;
        let expanded = app.product.sidebar.expanded.contains(key);
        let selected = list
            .iter()
            .position(|thread| {
                thread.id == app.selected || Some(thread.id.as_str()) == selected_parent
            })
            .map_or(0, |index| index + 1);
        let limit = if expanded {
            list.len()
        } else {
            PAGE.max(selected)
        };
        self.track_peers(list, slot, selected, expanded, limit);
        for thread in list.iter().take(limit) {
            push_thread(
                out,
                thread,
                slot,
                &self.groups.children,
                &self.catalog.parents,
                project_nested,
                app,
            );
        }
        if list.len() > limit || expanded {
            out.push(Row::More(
                key.into(),
                list.len().saturating_sub(limit),
                project_nested,
                None,
            ));
        }
    }
    fn track_peers(
        &mut self,
        list: &[&ThreadSummary],
        slot: u8,
        selected: usize,
        expanded: bool,
        limit: usize,
    ) {
        let app = self.catalog.app;
        let selected_parent = self.catalog.selected_parent;
        // Moving among roots in the same folder cannot change project
        // visibility or pagination while both are inside the natural page.
        // Never reuse a list extended just to reveal its selected thread.
        if (slot == 2 || slot == 3)
            && selected_parent.is_none()
            && selected > 0
            && (expanded || selected <= PAGE)
            && let Some(current) = list.get(selected - 1)
            && !current.archived
            && !current.internal
            && app
                .product
                .thread
                .as_ref()
                .is_none_or(|t| t.id == current.id && t.cwd == current.cwd)
        {
            self.peers = list
                .iter()
                .take(limit)
                .filter(|t| !t.archived && !t.internal && t.cwd == current.cwd)
                .filter_map(|t| app.product.catalogue.ids.get(&t.id).copied())
                .collect();
        }
    }

    fn quick(&mut self, out: &mut Vec<Row>) {
        let quick_rows = &self.groups.quick;
        let prefs = &self.catalog.app.product.prefs;
        if !quick_rows.is_empty() {
            out.push(Row::Heading(assets::text(prefs, "sidebar.quickChats")));
            self.flat(out, quick_rows, QUICK, 3, false);
        }
    }

    fn add_group(&mut self, out: &mut Vec<Row>, group: &Group<'_>, default_open: bool) {
        let prefs = &self.catalog.app.product.prefs;
        let internal = self.catalog.filters.internal;
        let key = path_key(&group.path);
        let open = prefs["projectExpanded"][&group.path]
            .as_bool()
            .or_else(|| prefs["projectExpanded"][&key].as_bool())
            .unwrap_or(default_open);
        out.push(Row::Project(
            group.path.clone(),
            group.name.clone(),
            open,
            group.list.len(),
            group.state,
        ));
        if !open {
            return;
        }
        let split;
        let (automated, normal) = if internal {
            split = group
                .list
                .iter()
                .copied()
                .partition::<Vec<_>, _>(|thread| thread.internal);
            (split.0.as_slice(), split.1.as_slice())
        } else {
            (&[][..], group.list.as_slice())
        };
        if group.list.is_empty() {
            out.push(Row::Empty(
                group.path.clone(),
                assets::text(
                    prefs,
                    if group.exists {
                        "sidebar.noThreads"
                    } else {
                        "sidebar.missing"
                    },
                ),
                false,
            ));
        }
        self.flat(out, normal, &group.path, 2, true);
        self.remote_page(out, group, &key);
        self.automated(out, group, automated);
    }

    fn remote_page(&self, out: &mut Vec<Row>, group: &Group<'_>, key: &str) {
        let stats = &self.catalog.stats[key];
        let remote = if self.catalog.filters.filtered() || !stats.unfetched {
            0
        } else {
            group.total.saturating_sub(stats.loaded)
        };
        if remote > 0 || stats.has_next {
            let scope = Scope::Project(group.path.clone());
            // Project expansion and project paging are independent actions on
            // the same row. Child pagination always belongs to its own thread.
            if let Some(Row::More(path, _, true, next)) = out.last_mut()
                && *path == group.path
            {
                *next = Some((scope, remote));
            } else {
                out.push(Row::Remote(scope, remote, 2, true));
            }
        }
    }
    fn automated(&self, out: &mut Vec<Row>, group: &Group<'_>, automated: &[&ThreadSummary]) {
        let app = self.catalog.app;
        let prefs = &app.product.prefs;
        if !automated.is_empty() {
            let id = format!("auto:{}", group.path);
            let open = section_open(
                prefs,
                &id,
                automated.iter().any(|thread| thread.id == app.selected),
            );
            out.push(Row::Section(
                id,
                assets::text(prefs, "sidebar.automated"),
                automated.len(),
                open,
            ));
            if open {
                for thread in automated {
                    push_thread(
                        out,
                        thread,
                        2,
                        &self.groups.children,
                        &self.catalog.parents,
                        true,
                        app,
                    );
                }
            }
        }
    }
    fn projects(&mut self, out: &mut Vec<Row>) {
        let groups = self.groups;
        let prefs = &self.catalog.app.product.prefs;
        out.push(Row::Heading(assets::text(prefs, "sidebar.projects")));
        let any_expanded = groups.workspaces.iter().any(expand_by_default);
        for (index, group) in groups.workspaces.iter().enumerate() {
            self.add_group(
                out,
                group,
                expand_by_default(group) || !any_expanded && index == 0,
            );
        }
        self.project_sections(out);
        if groups.workspaces.is_empty()
            && groups.older.is_empty()
            && groups.missing.is_empty()
            && groups.unknown.is_empty()
        {
            out.push(Row::Empty(
                "projects".into(),
                assets::text(
                    prefs,
                    if self.catalog.filters.filtered() {
                        "sidebar.noMatches"
                    } else {
                        "sidebar.noProjects"
                    },
                ),
                false,
            ));
        }
    }
    fn project_sections(&mut self, out: &mut Vec<Row>) {
        let prefs = &self.catalog.app.product.prefs;
        let Groups {
            older,
            missing,
            unknown,
            ..
        } = self.groups;
        for (key, label, list) in [
            ("older", "sidebar.olderProjects", older),
            ("missing", "sidebar.missingFolders", missing),
        ] {
            let count = list.len()
                + if key == "missing" && !unknown.is_empty() {
                    1
                } else {
                    0
                };
            if count == 0 {
                continue;
            }
            let open = section_open(prefs, key, false);
            out.push(Row::Section(
                key.into(),
                assets::text(prefs, label),
                count,
                open,
            ));
            if open {
                for group in list {
                    self.add_group(out, group, false);
                }
                if key == "missing" && !unknown.is_empty() {
                    out.push(Row::Heading(assets::text(prefs, "sidebar.other")));
                    self.flat(out, unknown, "\0other", 2, false);
                }
            }
        }
    }
    fn archived(&mut self, out: &mut Vec<Row>) {
        let app = self.catalog.app;
        let prefs = &app.product.prefs;
        let archived_rows = &self.groups.archived;
        if !archived_rows.is_empty() {
            let open = section_open(
                prefs,
                "archived",
                archived_rows.iter().any(|thread| thread.id == app.selected),
            );
            out.push(Row::Section(
                "archived".into(),
                assets::text(prefs, "sidebar.archived"),
                archived_rows.len(),
                open,
            ));
            if open {
                self.flat(out, archived_rows, ARCHIVED, 4, false);
            }
        }
    }
}
fn expand_by_default(group: &Group<'_>) -> bool {
    group.pinned
        || group.selected
        || group.list.iter().any(|thread| {
            matches!(
                thread.status,
                ThreadStatus::Running | ThreadStatus::AwaitingInput
            )
        })
}
