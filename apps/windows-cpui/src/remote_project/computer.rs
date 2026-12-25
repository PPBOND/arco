//! Choosing a folder or a program of the computer that this view shows, when that is another one
//! than the user's. The list arrives over the connection the view already has.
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
    /// It takes any folder. One with an older Arco keeps some to itself.
    open: bool,
}

/// What the choice is for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Purpose {
    #[default]
    Project,
    /// The account of an agent that is being added.
    Account,
    /// What the agents of this harness run.
    Program(String),
}

enum Problem {
    /// The computer runs an Arco that cannot do this yet.
    Outdated,
    Other(String),
}

#[derive(Default)]
pub(super) struct Folders {
    purpose: Purpose,
    shown: Option<FsListResult>,
    finder: Finder,
    /// The name of a new folder, while the user enters one.
    name: Option<String>,
    waiting: bool,
    problem: Option<Problem>,
    /// The path that was asked for last.
    typed: Option<String>,
    /// A program whose path the user entered.
    program: Option<String>,
}

enum Action {
    List(String),
    /// Adds the folder, or a new one of this name in it.
    Add(String, Option<String>),
    /// The folder or the program for an agent.
    Choose(String),
    Close,
}

/// Whether the computer takes this folder as a project. An older one keeps whole drives and the
/// folders around its user's home to itself.
fn addable(path: &str, host: &Host<'_>) -> bool {
    if host.open {
        return !path.is_empty();
    }
    let (path, home) = (path_key(path), path_key(host.home));
    !path.is_empty()
        && !path.ends_with(':')
        && path != home
        && !home.starts_with(&format!("{path}/"))
}

impl Folders {
    fn show(&mut self, mut listed: FsListResult) {
        if !matches!(self.purpose, Purpose::Program(_)) {
            // A host that does not know this dialog yet also lists files.
            listed.entries.retain(|entry| entry.is_dir);
        }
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
        let title = match (&self.purpose, zh) {
            (Purpose::Project, true) => "添加项目",
            (Purpose::Project, false) => "Add project",
            (Purpose::Account, true) => "选择账号目录",
            (Purpose::Account, false) => "Choose account folder",
            (Purpose::Program(_), true) => "选择程序",
            (Purpose::Program(_), false) => "Choose program",
        };
        let hint = match (&self.purpose, zh) {
            (Purpose::Program(_), true) => "筛选，或粘贴程序的完整路径",
            (Purpose::Program(_), false) => "Filter, or paste the program's full path",
            (_, true) => "筛选文件夹，或粘贴路径",
            (_, false) => "Filter folders or paste a path",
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
                if let Some(next) = self.entries(ui, zh, entered) {
                    action = Some(next);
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

    fn entries(&mut self, ui: &mut Ui<'_>, zh: bool, entered: bool) -> Option<Action> {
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
            empty: match (&self.purpose, zh) {
                (Purpose::Project, true) => {
                    ("这里没有子文件夹", "可以直接添加它，或在里面新建一个")
                }
                (Purpose::Project, false) => {
                    ("No folders here", "Add this one, or create a new one in it")
                }
                (Purpose::Account, true) => ("这里没有子文件夹", "可以直接选择它"),
                (Purpose::Account, false) => ("No folders here", "You can choose this one"),
                (Purpose::Program(_), true) => ("这个文件夹是空的", "换个文件夹看看"),
                (Purpose::Program(_), false) => ("This folder is empty", "Try another one"),
            },
            paths: true,
        };
        let row = |at: usize| {
            let entry = &shown.entries[at];
            (entry.name.as_str(), entry.is_dir)
        };
        Some(match self.finder.rows(ui, &kind, zh, entered, row)? {
            Opened::Row(at) if !shown.entries[at].is_dir => {
                Action::Choose(shown.entries[at].path.clone())
            }
            Opened::Row(at) => Action::List(shown.entries[at].path.clone()),
            Opened::Path(path) => Action::List(path),
        })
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
        if matches!(self.purpose, Purpose::Program(_)) {
            // A click on a program chooses it.
            let pressed = browser::footer(ui, zh, None, None);
            return pressed.cancel.then_some(Action::Close);
        }
        let project = self.purpose == Purpose::Project;
        let verb = match (project, zh) {
            (true, true) => "添加",
            (true, false) => "Add",
            (false, true) => "选择",
            (false, false) => "Choose",
        };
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
            (None, Some(path)) if !project || addable(path, host) => {
                let name = browser::fitting(ui, browser::name(path), width - 300.);
                (format!("{verb} {name}").trim_end().to_owned(), true)
            }
            _ => (verb.to_owned(), false),
        };
        let usable = usable && ready && folder.is_some();
        let create = if zh { "新建文件夹" } else { "New folder" };
        let create =
            (project && self.name.is_none()).then_some((create, ready && folder.is_some()));
        let pressed = browser::footer(ui, zh, create, Some((label.as_str(), usable)));
        if pressed.create {
            self.name = Some(String::new());
            self.problem = None;
        }
        if pressed.cancel {
            return Some(Action::Close);
        }
        let folder = folder.filter(|_| usable && (pressed.confirm || entered))?;
        if !project {
            return Some(Action::Choose(folder));
        }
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

/// The host's words for a path that is no folder.
const NO_FOLDER: &str = "Expected an existing absolute directory";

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
            NO_FOLDER,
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
    /// Shows the folders of the host. The file dialog of this PC knows nothing about them.
    pub(crate) fn choose_on_host(&mut self, ui: &mut Ui<'_>, purpose: Purpose) {
        let state = self.remote_projects.get_or_insert_with(Default::default);
        state.picker = None;
        state.folders = Some(Folders {
            purpose,
            ..Folders::default()
        });
        self.request_folders(None);
        ui.open_dialog(ID);
    }

    pub(super) fn choosing_on_host(&self) -> bool {
        let state = self.remote_projects.as_ref();
        state.is_some_and(|state| state.folders.is_some() || state.added.is_some())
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

    /// Without a path the computer lists its user's home folder.
    fn request_folders(&mut self, path: Option<String>) {
        self.folders_requested();
        let Some(folders) = self.folders() else {
            return;
        };
        let mut params = json!({});
        if folders.purpose == Purpose::Project {
            // Accounts and programs are often in folders that are hidden.
            params["folders"] = json!(true);
        }
        if let Some(path) = path {
            folders.typed = Some(path.clone());
            params["path"] = json!(path);
        }
        self.fetch("fs.list", params, "computerFolders");
    }

    pub(super) fn computer_project_dialog(&mut self, ui: &mut Ui<'_>) {
        let zh = crate::assets::language(&self.product.prefs).starts_with("zh");
        let info = self.product.host.app_info.as_ref();
        let computer = self.host_name().to_owned();
        let open = self.full_access();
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
            open,
        };
        let entered = folders.program.take().map(Action::Choose);
        match entered.or_else(|| folders.view(ui, &host, zh, online)) {
            Some(Action::List(path)) => self.request_folders(Some(path)),
            Some(Action::Choose(path)) => self.chosen_on_host(ui, path),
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

    fn chosen_on_host(&mut self, ui: &mut Ui<'_>, path: String) {
        let folders = self.remote_projects.as_mut();
        let Some(folders) = folders.and_then(|state| state.folders.take()) else {
            return;
        };
        ui.close_dialog(ID);
        match folders.purpose {
            Purpose::Project => {}
            Purpose::Account => self.account_folder_chosen(path),
            Purpose::Program(harness) => self.use_program(&harness, Some(path)),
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
            if matches!(folders.purpose, Purpose::Program(_))
                && message.starts_with(NO_FOLDER)
                && let Some(path) = folders.typed.take()
            {
                // The path of the program itself. The agent says when there is none.
                folders.program = Some(path);
                return;
            }
            folders.problem = Some(explain(message, zh));
        }
    }
}
