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
    fn priority(&mut self, out: &mut Vec<Row>) {
        let groups = self.groups;
        let prefs = &self.catalog.app.product.prefs;
        for (list, label, part) in [
            (&groups.waiting, "sidebar.waiting", part::WAITING),
            (&groups.finished, "sidebar.finished", part::FINISHED),
            (&groups.pins, "thread.pinned", part::PINNED),
        ] {
            if list.is_empty() {
                continue;
            }
            out.push(Row::Heading(assets::text(prefs, label)));
            if part == part::FINISHED {
                self.flat(out, list, FINISHED, part, false);
            } else {
                for thread in list {
                    self.thread(out, thread, part, false);
                }
            }
        }
    }

    /// The row of a conversation, and below it those of its sessions while it is unfolded.
    fn thread(&self, out: &mut Vec<Row>, thread: &ThreadSummary, part: u8, nested: bool) {
        enum Visit<'a> {
            Thread(&'a ThreadSummary, usize),
            More(&'a str, PageInfo, usize),
        }
        let app = self.catalog.app;
        let row = |thread: &ThreadSummary, depth| {
            let context = self.context(thread, depth, part);
            Row::Thread(Box::new(thread.clone()), depth, part, context, nested)
        };
        if !app.product.sidebar.children_open.contains(&thread.id) {
            out.push(row(thread, 0));
            return;
        }
        let mut stack = vec![Visit::Thread(thread, 0)];
        let mut seen = HashSet::new();
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Thread(thread, depth) => {
                    if !seen.insert(thread.id.as_str()) {
                        continue;
                    }
                    out.push(row(thread, depth));
                    if !app.product.sidebar.children_open.contains(&thread.id) {
                        continue;
                    }
                    let children = self.groups.children.get(thread.id.as_str());
                    let children = children.map_or(&[][..], Vec::as_slice);
                    let scope = Scope::Children(thread.id.clone());
                    let page = app.product.catalogue.pages.get(&scope);
                    let remaining = (thread.child_count as usize).saturating_sub(children.len());
                    let pending = page.is_some_and(|p| p.pending());
                    let failed = page.is_some_and(|p| p.failed());
                    let show_more = failed
                        || pending && !children.is_empty()
                        || page.is_some_and(|p| p.cursor.is_some())
                        || page.is_none() && remaining > 0;
                    if show_more {
                        let info = PageInfo {
                            count: remaining,
                            pending,
                            failed,
                        };
                        stack.push(Visit::More(&thread.id, info, depth + 1));
                    }
                    let above = &self.groups.above;
                    let below = children.iter().filter(|c| !above.contains(c.id.as_str()));
                    let (away, listed): (Vec<_>, Vec<_>) =
                        below.partition(|child| self.catalog.put_away(child));
                    let nothing = children.is_empty() || listed.is_empty() && !away.is_empty();
                    if nothing && !show_more {
                        out.push(self.no_children(
                            thread,
                            (part, nested, depth + 1),
                            pending,
                            away.len(),
                        ));
                    }
                    let listed = listed.into_iter().rev();
                    stack.extend(listed.map(|child| Visit::Thread(child, depth + 1)));
                }
                Visit::More(parent, info, depth) => out.push(Row::Remote(
                    Scope::Children(parent.into()),
                    info,
                    part,
                    nested,
                    depth,
                )),
            }
        }
    }

    /// What a row says beside its title: where the conversation belongs if it stands above the
    /// projects, and else its worktree.
    fn context(&self, thread: &ThreadSummary, depth: usize, part: u8) -> Option<String> {
        if depth == 0 && matches!(part, part::WAITING | part::FINISHED | part::PINNED) {
            return self.catalog.home(thread);
        }
        let key = path_key(thread.cwd.as_deref().unwrap_or(""));
        self.catalog
            .parents
            .get(&key)
            .map(|(_, label)| label.clone())
    }

    fn no_children(
        &self,
        thread: &ThreadSummary,
        (part, nested, depth): (u8, bool, usize),
        loading: bool,
        archived: usize,
    ) -> Row {
        let label = if loading {
            "common.loading"
        } else if archived > 0 {
            "sidebar.archived"
        } else {
            "drawer.noChildren"
        };
        let mut text = assets::text(&self.catalog.app.product.prefs, label);
        if archived > 0 && !loading {
            text = format!("{text} {archived}");
        }
        Row::Empty(
            format!("children:{}:{part}", thread.id),
            text,
            nested,
            depth,
        )
    }

    fn flat(
        &mut self,
        out: &mut Vec<Row>,
        list: &[&ThreadSummary],
        key: &str,
        part: u8,
        nested: bool,
    ) {
        let expanded = self.catalog.app.product.sidebar.expanded.contains(key);
        let limit = if expanded {
            list.len()
        } else {
            PAGE.min(list.len())
        };
        let (page, rest) = list.split_at(limit);
        let short = self.short(page, rest);
        let shown = short.as_deref().unwrap_or(page);
        // Even an unbroken prefix can overflow when the open row and all the others must stay.
        if short.is_none() {
            self.track_peers(page, part);
        }
        for thread in shown {
            self.thread(out, thread, part, nested);
        }
        let hidden = list.len() - shown.len();
        if hidden > 0 || expanded && list.len() > PAGE {
            out.push(Row::More(key.into(), hidden, nested, None));
        }
    }

    /// Only replace the natural page when a later conversation works or is open.
    fn short<'t>(
        &self,
        page: &[&'t ThreadSummary],
        rest: &[&'t ThreadSummary],
    ) -> Option<Vec<&'t ThreadSummary>> {
        let busy = &self.groups.busy_children;
        let always = |thread: &&ThreadSummary| self.catalog.always_listed(thread, busy);
        let mut late = rest.iter().copied().filter(always);
        let first = late.next()?;
        let mut shown = Vec::with_capacity(PAGE + 1);
        shown.extend_from_slice(page);
        shown.push(first);
        shown.extend(late);
        let required = shown.len() - page.len() + page.iter().copied().filter(always).count();
        let mut room = PAGE.saturating_sub(required);
        shown.retain(|thread| {
            if always(thread) {
                return true;
            }
            let fits = room > 0;
            room = room.saturating_sub(1);
            fits
        });
        Some(shown)
    }

    /// Moving among roots in the same folder cannot change project visibility or pagination while
    /// the list shows its newest anyway. A conversation that needs the user goes above the projects
    /// once another one is open.
    fn track_peers(&mut self, shown: &[&ThreadSummary], part: u8) {
        let app = self.catalog.app;
        if matches!(part, part::PROJECT | part::QUICK)
            && self.catalog.selected_parents.is_empty()
            && let Some(current) = shown.iter().find(|thread| thread.id == app.selected)
            && !current.archived
            && !current.internal
            && self.catalog.needs_user(current, false).is_none()
            && app
                .product
                .thread
                .as_ref()
                .is_none_or(|t| t.id == current.id && t.cwd == current.cwd)
        {
            self.peers = shown
                .iter()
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
            self.flat(out, quick_rows, QUICK, part::QUICK, false);
        }
    }

    fn add_group(&mut self, out: &mut Vec<Row>, group: &Group<'_>, default_open: bool) {
        let prefs = &self.catalog.app.product.prefs;
        let key = path_key(&group.path);
        let open = prefs["projectExpanded"][&group.path]
            .as_bool()
            .or_else(|| prefs["projectExpanded"][&key].as_bool())
            .unwrap_or(default_open);
        let at = out.len();
        out.push(Row::Project(
            group.path.clone(),
            group.name.clone(),
            open,
            group.count,
            group.state,
            Running {
                any: !group.running.is_empty(),
                unlisted: Vec::new(),
            },
        ));
        if open {
            self.project_rows(out, group);
        }
        if group.running.is_empty() {
            return;
        }
        let listed: HashSet<&str> = out[at + 1..]
            .iter()
            .filter_map(|row| match row {
                Row::Thread(thread, ..) => Some(thread.id.as_str()),
                _ => None,
            })
            .collect();
        let app = self.catalog.app;
        let has_row = |id: &str| listed.contains(id) || self.groups.above.contains(id);
        let stood_for = |id: &str| {
            let at = app.product.catalogue.ids.get(id);
            let thread = at.and_then(|&at| app.catalog.get(at));
            has_row(id)
                || thread.is_some_and(|thread| ancestors(app, thread).any(|(id, _)| has_row(id)))
        };
        let hidden: Vec<String> = group
            .running
            .iter()
            .filter(|id| !stood_for(id))
            .map(|id| (*id).to_owned())
            .collect();
        if let Row::Project(.., running) = &mut out[at] {
            running.unlisted = hidden;
        }
    }

    fn project_rows(&mut self, out: &mut Vec<Row>, group: &Group<'_>) {
        let prefs = &self.catalog.app.product.prefs;
        let internal = self.catalog.filters.internal;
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
        if group.count == 0 && group.page.is_none() {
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
                0,
            ));
        }
        self.flat(out, normal, &group.path, part::PROJECT, true);
        if let Some(info) = group.page {
            let scope = Scope::Project(group.path.clone());

            if let Some(Row::More(path, _, true, next)) = out.last_mut()
                && *path == group.path
            {
                *next = Some((scope, info));
            } else {
                out.push(Row::Remote(scope, info, part::PROJECT, true, 0));
            }
        }
        self.automated(out, group, automated);
    }
    fn automated(&self, out: &mut Vec<Row>, group: &Group<'_>, automated: &[&ThreadSummary]) {
        let app = self.catalog.app;
        let prefs = &app.product.prefs;
        if !automated.is_empty() {
            let id = format!("auto:{}", group.path);
            let open = section_open(
                prefs,
                &id,
                automated.iter().any(|thread| app.has_open(&thread.id)),
            );
            out.push(Row::Section(
                id,
                assets::text(prefs, "sidebar.automated"),
                automated.len(),
                open,
            ));
            if open {
                for thread in automated {
                    self.thread(out, thread, part::PROJECT, true);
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
                0,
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
            let works = |thread: &&ThreadSummary| thread.status == ThreadStatus::Running;
            let works = key == "missing" && unknown.iter().any(works);
            let open = section_open(prefs, key, works);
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
                    self.flat(out, unknown, "\0other", part::PROJECT, false);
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
                archived_rows.iter().any(|thread| app.has_open(&thread.id)),
            );
            out.push(Row::Section(
                "archived".into(),
                assets::text(prefs, "sidebar.archived"),
                archived_rows.len(),
                open,
            ));
            if open {
                self.flat(out, archived_rows, ARCHIVED, part::ARCHIVED, false);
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
