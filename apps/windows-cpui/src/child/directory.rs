//! The list of all children of a conversation: those that need the user stand first, then those
//! that work, and the archived ones are folded at the end.
use super::*;
use crate::sidebar::model::{Mark, arco_worktree, mark};
use arco_proto::ThreadSummary;

/// What a row of the list is about.
pub(super) enum Place {
    Child(usize),
    /// Shows and hides the archived ones.
    Archived,
    Footer,
}

/// Puts the children in order. Returns how many of them are not archived.
pub(super) fn arrange(children: &mut [&ThreadSummary]) -> usize {
    children.sort_by_key(|child| {
        // Nothing marks one that is done, and it comes last.
        let mark = mark(child, &Value::Null);
        let state = mark.map_or(3, |mark| match mark {
            Mark::Input => 0,
            Mark::Error => 1,
            Mark::Running => 2,
            Mark::Unread => 3,
        });
        let started = child.created_at.unwrap_or(child.updated_at);
        (child.archived, state, started)
    });
    children.partition_point(|child| !child.archived)
}

impl Directory {
    /// How many rows the list has. `unfolded` shows the archived children.
    pub(super) fn rows(&self, unfolded: bool) -> usize {
        let archived = self.children.len() - self.kept;
        let fold = usize::from(archived > 0);
        self.kept + fold + if unfolded { archived } else { 0 } + 1
    }

    pub(super) fn place(&self, at: usize, unfolded: bool) -> Place {
        match at.checked_sub(self.kept) {
            None => Place::Child(at),
            Some(0) if self.kept < self.children.len() => Place::Archived,
            Some(_) if at + 1 == self.rows(unfolded) => Place::Footer,
            // The row that folds them stands between.
            Some(_) => Place::Child(at - 1),
        }
    }

    pub(super) fn key(&self, at: usize, unfolded: bool) -> &str {
        match self.place(at, unfolded) {
            Place::Child(at) => &self.children[at],
            Place::Archived => "archived",
            Place::Footer => "footer",
        }
    }

    pub(super) fn archived(&self) -> usize {
        self.children.len() - self.kept
    }
}

/// The line that shows and hides the archived children.
pub(super) fn archived_row(ui: &mut Ui<'_>, count: usize, unfolded: bool) -> bool {
    let theme = ui.theme();
    let label = [assets::t("sidebar.archived"), " ", &count.to_string()].concat();
    let row = ui.disclosure_row(&label, Some(unfolded), |ui, row| {
        let ink = if row.hovered() || row.focused() {
            theme.foreground
        } else {
            theme.muted_foreground
        };
        let chevron = if unfolded {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let chevron = assets::icon_color_at(ui, chevron, false, ink, 14.);
        let line = ui.row().w_fill().h(34).px(8).gap(10).items_center();
        line.children(|ui| {
            ui.row().w(16).center().children(|ui| {
                ui.image(&chevron).size(14, 14);
            });
            ui.text(&label).text_size(12.5).text_color(ink);
        });
    });
    row.clicked()
}

/// The name that Arco gave a worktree: `<data dir>/worktrees/<name>/<repository>`.
pub(crate) fn worktree_name(path: &str) -> Option<&str> {
    let mut parts = path.split(['/', '\\']);
    parts.find(|part| part.eq_ignore_ascii_case("worktrees"))?;
    parts.next().filter(|name| !name.is_empty())
}

/// The folder that Arco made for this child. One that works where its parent does has none.
pub(crate) fn own_worktree<'a>(
    child: &'a ThreadSummary,
    parent: Option<&ThreadSummary>,
    data: &str,
) -> Option<&'a str> {
    let cwd = child.cwd.as_deref()?;
    child.parent.as_ref().filter(|link| link.delegated)?;
    let key = crate::sidebar::path_key(cwd);
    let shared = parent
        .and_then(|parent| parent.cwd.as_deref())
        .is_some_and(|cwd| crate::sidebar::path_key(cwd) == key);
    (!shared && arco_worktree(cwd, data)).then_some(cwd)
}

/// What the user can do with a child from its row in the list.
pub(super) fn row_action(ui: &mut Ui<'_>, child: &ThreadSummary) -> Option<Action> {
    if stoppable(child) {
        return stop_button(ui).then(|| Action::Stop(child.id.clone()));
    }
    let (icon, label) = if child.archived {
        ("rotate-ccw", assets::t("thread.unarchive"))
    } else {
        ("archive", assets::t("thread.archive"))
    };
    let mut theme = ui.theme();
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    let image = assets::icon_color_at(ui, icon, false, theme.muted_foreground, 14.);
    let clicked = ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&image)
            .icon_size(14.)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    });
    clicked.then(|| Action::Archive(child.id.clone(), !child.archived))
}

impl Conversation {
    pub(crate) fn archive_child(&mut self, id: &str, archived: bool) {
        if self.product.connected {
            let params = json!({"threadId": id, "archived": archived});
            self.action("threads.update", params);
        }
    }

    /// The folder of its own in which a child works, if its parent asked for one.
    pub(crate) fn worktree_of<'a>(&self, child: &'a ThreadSummary) -> Option<&'a str> {
        let parent = &child.parent.as_ref()?.thread_id;
        let at = self.product.catalogue.ids.get(parent);
        let parent = at.and_then(|at| self.catalog.get(*at));
        let data = self.product.host.app_info.as_ref();
        let data = data.map_or("", |info| info.data_dir.as_str());
        own_worktree(child, parent, data)
    }
}
