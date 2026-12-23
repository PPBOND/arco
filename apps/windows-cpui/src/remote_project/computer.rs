//! Choosing a folder of the paired computer that this view shows. The folders arrive over the
//! connection the view already has, and that computer decides which of them it lists and adds.
use super::{
    Conversation, ID, Ui,
    browser::{self, Finder, Kind, Opened},
};
use crate::{settings::divider, sidebar::path_key, work_header::token};
use arco_proto::rpc::FsListResult;
use serde_json::{Value, json};

/// The computer whose folders these are.
struct Host<'a> {
    name: &'a str,
    home: &'a str,
}

enum Problem {
    /// The computer runs an Arco that cannot do this yet.
    Outdated,
    Other(String),
}

#[derive(Default)]
pub(super) struct Folders {
    shown: Option<FsListResult>,
    finder: Finder,
    /// The name of a new folder, while the user enters one.
    name: Option<String>,
    waiting: bool,
    problem: Option<Problem>,
}

enum Action {
    List(String),
    /// Adds the folder, or a new one of this name in it.
    Add(String, Option<String>),
    Close,
}

/// Whether the computer takes this folder as a project. It keeps whole drives and the folders
/// around its user's home to itself, and says so for whatever else it refuses.
fn addable(path: &str, home: &str) -> bool {
    let (path, home) = (path_key(path), path_key(home));
    !path.is_empty()
        && !path.ends_with(':')
        && path != home
        && !home.starts_with(&format!("{path}/"))
}

impl Folders {
    fn show(&mut self, mut listed: FsListResult) {
        // A host that does not know this dialog yet also lists files.
        listed.entries.retain(|entry| entry.is_dir);
        let names = listed.entries.iter().map(|entry| entry.name.as_str());
        self.finder.reset(names);
        self.shown = Some(listed);
    }

    fn view(&mut self, ui: &mut Ui<'_>, host: &Host<'_>, zh: bool, online: bool) -> Option<Action> {
        if matches!(self.problem, Some(Problem::Outdated)) {
            return outdated(ui, host.name, zh).then_some(Action::Close);
        }
        let ready = online && !self.waiting;
        let height = (ui.window_size().1 - 252.).clamp(120., 288.);
        let title = if zh { "添加项目" } else { "Add project" };
        let hint = if zh {
            "筛选文件夹，或粘贴路径"
        } else {
            "Filter folders or paste a path"
        };
        let mut action = None;
        let leave = browser::frame(ui, title, false, zh, |ui, width| {
            let (changed, entered) = self.finder.field(ui, hint);
            if changed && let Some(shown) = &self.shown {
                let names = shown.entries.iter().map(|entry| entry.name.as_str());
                self.finder.filter(names);
            }
            let path = self.shown.as_ref().map_or("", |shown| shown.path.as_str());
            let opened = browser::trail(ui, ("monitor", host.name), path, !ready, width);
            action = opened.map(Action::List);
            divider(ui);
            let mut named = false;
            ui.column().w_fill().h(height).gap(0).children(|ui| {
                named = self.naming(ui, zh);
                if let Some(path) = self.entries(ui, zh, entered) {
                    action = Some(Action::List(path));
                }
                if !online {
                    browser::notice(
                        ui,
                        if zh {
                            "连接已断开，正在重新连接…"
                        } else {
                            "Disconnected. Reconnecting…"
                        },
                    );
                } else if let Some(Problem::Other(text)) = &self.problem {
                    browser::notice(ui, text);
                }
            });
            if let Some(next) = self.footer(ui, host, zh, width, ready.then_some(named)) {
                action = Some(next);
            }
        });
        if leave.is_some() {
            return Some(Action::Close);
        }
        action.filter(|action| ready || matches!(action, Action::Close))
    }

    /// The row for the name of a new folder. True when Enter was pressed in it.
    fn naming(&mut self, ui: &mut Ui<'_>, zh: bool) -> bool {
        let Some(name) = &mut self.name else {
            return false;
        };
        let ink = token("infoForeground");
        let hint = if zh {
            "新文件夹名称"
        } else {
            "New folder name"
        };
        let (mut entered, mut dropped) = (false, false);
        ui.row().w_fill().px(8).pt(8).children(|ui| {
            ui.row()
                .w_fill()
                .h(40)
                .pl(12)
                .pr(6)
                .gap(10)
                .items_center()
                .rounded(9)
                .bg(ink.alpha(0.06))
                .border(1, ink.alpha(0.4))
                .children(|ui| {
                    let icon = crate::assets::icon_color_at(ui, "folder-plus", false, ink, 17.);
                    ui.image(&icon).size(17, 17);
                    entered = ui
                        .text_input(name)
                        .unframed()
                        .w_fill()
                        .max_length(120)
                        .placeholder(hint)
                        .aria_label(hint)
                        .autofocus()
                        .submitted()
                        && ui.input().preedit.is_empty();
                    dropped = crate::assets::button(ui, "x", if zh { "不新建" } else { "Discard" });
                });
        });
        if dropped {
            self.name = None;
        }
        entered && !dropped
    }

    fn entries(&mut self, ui: &mut Ui<'_>, zh: bool, entered: bool) -> Option<String> {
        let Some(shown) = &self.shown else {
            if self.waiting {
                browser::loading(ui);
            } else {
                ui.spacer();
            }
            return None;
        };
        if self.name.is_some() && shown.entries.is_empty() {
            ui.spacer();
            return None;
        }
        let kind = Kind {
            icon: "folder",
            scope: &shown.path,
            empty: if zh {
                ("这里没有子文件夹", "可以直接添加它，或在里面新建一个")
            } else {
                ("No folders here", "Add this one, or create a new one in it")
            },
            paths: true,
        };
        let name = |at: usize| shown.entries[at].name.as_str();
        match self.finder.rows(ui, &kind, zh, entered, name)? {
            Opened::Row(at) => Some(shown.entries[at].path.clone()),
            Opened::Path(path) => Some(path),
        }
    }

    fn footer(
        &mut self,
        ui: &mut Ui<'_>,
        host: &Host<'_>,
        zh: bool,
        width: f32,
        // None while the computer cannot answer, or whether Enter was pressed in the name.
        ready: Option<bool>,
    ) -> Option<Action> {
        let entered = ready == Some(true);
        let ready = ready.is_some();
        // The list of drives is no folder.
        let folder = self
            .shown
            .as_ref()
            .map(|shown| shown.path.clone())
            .filter(|path| !path.is_empty());
        let (label, usable) = match (&self.name, &folder) {
            (Some(name), _) => (
                if zh {
                    "创建并添加"
                } else {
                    "Create and add"
                }
                .to_owned(),
                !name.trim().is_empty(),
            ),
            (None, Some(path)) if addable(path, host.home) => {
                let name = browser::fitting(ui, browser::name(path), width - 300.);
                let verb = if zh { "添加" } else { "Add" };
                (format!("{verb} {name}").trim_end().to_owned(), true)
            }
            _ => (if zh { "添加" } else { "Add" }.to_owned(), false),
        };
        let usable = usable && ready && folder.is_some();
        let create = if zh { "新建文件夹" } else { "New folder" };
        let create = (self.name.is_none()).then_some((create, ready && folder.is_some()));
        let pressed = browser::footer(ui, zh, create, Some((label.as_str(), usable)));
        if pressed.create {
            self.name = Some(String::new());
            self.problem = None;
        }
        if pressed.cancel {
            return Some(Action::Close);
        }
        let folder = folder.filter(|_| usable && (pressed.confirm || entered))?;
        let name = self.name.as_ref().map(|name| name.trim().to_owned());
        Some(Action::Add(folder, name))
    }
}

/// Shown instead of the folders. True when the user is done with it.
fn outdated(ui: &mut Ui<'_>, computer: &str, zh: bool) -> bool {
    let (title, heading, text, done) = if zh {
        (
            "添加项目",
            format!("需要更新「{computer}」上的 Arco"),
            "那台电脑上的版本还不支持远程添加项目，更新后再试。",
            "知道了",
        )
    } else {
        (
            "Add project",
            format!("Update Arco on {computer}"),
            "The version there cannot add projects remotely yet.",
            "Got it",
        )
    };
    let mut closed = false;
    let leave = browser::frame(ui, title, false, zh, |ui, _| {
        ui.column()
            .w_fill()
            .px(36)
            .pt(10)
            .pb(28)
            .gap(6)
            .items_center()
            .children(|ui| {
                browser::tile(ui, "download", token("infoForeground"), 56.);
                ui.row().h(8).children(|_| {});
                ui.text(&heading)
                    .text_size(16.)
                    .font_semibold()
                    .w_fill()
                    .text_align(cpui::Align::Center);
                ui.text(text)
                    .text_size(13.)
                    .line_height(21)
                    .muted()
                    .w_fill()
                    .text_align(cpui::Align::Center);
                ui.row().h(10).children(|_| {});
                closed = ui.button(done).primary().clicked();
            });
    });
    closed || leave.is_some()
}

/// What a refusal means for whoever chooses the folder.
fn explain(message: String, zh: bool) -> Problem {
    if [
        "Path is outside known project roots",
        "Local authentication required",
    ]
    .iter()
    .any(|start| message.starts_with(start))
    {
        return Problem::Outdated;
    }
    let known = [
        (
            "Choose a folder further inside",
            "整个磁盘、用户主目录和存放登录信息的文件夹不能加为项目，请选择里面的文件夹。",
            "A whole drive, the home folder and folders with sign-ins cannot become a project. Choose a folder further inside.",
        ),
        (
            "This file stays private to the host",
            "这个文件夹只能在那台电脑上打开。",
            "This folder only opens on that computer.",
        ),
        (
            "Expected an existing absolute directory",
            "找不到这个文件夹，请检查路径。",
            "Folder not found. Check the path.",
        ),
        (
            "Invalid folder name",
            r#"文件夹名称不能以句点结尾，也不能包含 \ / : * ? " < > |。"#,
            r#"A folder name cannot end with a period or contain \ / : * ? " < > |."#,
        ),
    ];
    let known = known.iter().find(|(start, ..)| message.starts_with(start));
    Problem::Other(match known {
        Some((_, cn, en)) => if zh { *cn } else { *en }.to_owned(),
        None => message,
    })
}

impl Conversation {
    pub(super) fn choose_computer_folder(&mut self, ui: &mut Ui<'_>) {
        let state = self.remote_projects.get_or_insert_with(Default::default);
        state.picker = None;
        state.folders = Some(Folders::default());
        // Without a path the computer lists its user's home folder.
        self.request_folders(json!({"folders": true}));
        ui.open_dialog(ID);
    }

    fn folders(&mut self) -> Option<&mut Folders> {
        self.remote_projects.as_mut()?.folders.as_mut()
    }

    fn folders_requested(&mut self) {
        if let Some(folders) = self.folders() {
            folders.waiting = true;
            folders.problem = None;
        }
    }

    fn request_folders(&mut self, params: Value) {
        self.folders_requested();
        self.fetch("fs.list", params, "computerFolders");
    }

    pub(super) fn computer_project_dialog(&mut self, ui: &mut Ui<'_>) {
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        let computer = self.computer_name().unwrap_or_default().to_owned();
        let info = self.product.host.app_info.as_ref();
        let home = info.map(|info| info.home_dir.clone()).unwrap_or_default();
        let online = self.product.connected;
        let Some(state) = self.remote_projects.as_mut() else {
            return;
        };
        if let Some(name) = state.added.take() {
            if state.folders.take().is_some() {
                ui.close_dialog(ID);
            }
            let message = if zh {
                format!("已添加到「{computer}」：{name}")
            } else {
                format!("Added {name} on {computer}")
            };
            ui.toast(&message).success();
        }
        let Some(folders) = &mut state.folders else {
            return;
        };
        if !ui.is_dialog_open(ID) {
            state.folders = None;
            return;
        }
        // A lost connection takes the reply with it, so the dialog is usable once it returns.
        folders.waiting &= online;
        let host = Host {
            name: &computer,
            home: &home,
        };
        match folders.view(ui, &host, zh, online) {
            Some(Action::List(path)) => {
                self.request_folders(json!({"path": path, "folders": true}));
            }
            Some(Action::Add(path, create)) => {
                self.folders_requested();
                let mut params = json!({"path": path});
                if let Some(name) = create {
                    params["create"] = json!(name);
                }
                self.fetch("projects.add", params, "computerProject");
            }
            Some(Action::Close) => {
                state.folders = None;
                ui.close_dialog(ID);
            }
            None => {}
        }
    }

    pub(crate) fn computer_folders(&mut self, value: Value) {
        let Some(folders) = self.folders() else {
            return;
        };
        folders.waiting = false;
        match serde_json::from_value(value) {
            Ok(listed) => folders.show(listed),
            Err(error) => folders.problem = Some(Problem::Other(error.to_string())),
        }
    }

    pub(crate) fn computer_project_added(&mut self, value: Value) {
        let Ok(project) = serde_json::from_value::<arco_proto::Project>(value) else {
            return;
        };
        if let Some(state) = &mut self.remote_projects {
            state.added = Some(project.name);
        }
        if self.selected.is_empty() {
            self.select_new_cwd(project.path);
        } else {
            self.product.cwd = project.path;
        }
    }

    pub(crate) fn computer_folders_failed(&mut self, message: String) {
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        if let Some(folders) = self.folders() {
            folders.waiting = false;
            folders.problem = Some(explain(message, zh));
        }
    }
}
