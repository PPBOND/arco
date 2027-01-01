#[cfg(windows)]
mod activation;
mod activity;
mod appearance;
mod application;
mod assets;
mod backend;
#[cfg(windows)]
mod browser;
mod callback;
mod catalogue;
mod chat;
mod chrome;
mod code_view;
mod codex_manager;
mod colors;
mod completions;
mod continuity;
#[path = "../../desktop/src/core.rs"]
mod core_host;
#[path = "../../desktop/src/desktop_state.rs"]
mod desktop_state;
mod file_download;
mod file_links;
mod quit;
#[cfg(windows)]
mod relay;
#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    not(target_feature = "crt-static")
))]
mod ucrt;
mod web_links;
mod host_runtime {
    pub use reqwest::Url;
    pub use tokio::spawn;
}
mod blame;
mod child;
#[cfg(windows)]
mod chime;
#[cfg(all(test, windows))]
mod conversation_layout_tests;
#[cfg(all(test, windows))]
mod conversation_open_tests;
#[cfg(all(test, windows))]
mod conversation_perf_tests;
mod diagrams;
mod document;
mod document_table;
mod document_view;
mod drafts;
mod fade;
#[cfg(windows)]
mod font_picker;
mod git_history;
mod history_actions;
mod history_load;
mod hot_sessions;
mod image_viewer;
mod inline_images;
mod instance;
mod math;
mod message_source;
#[cfg(windows)]
mod native_updater;
mod notices;
mod options;
#[cfg(all(test, windows))]
mod panel_perf_tests;
mod preferences;
#[cfg(all(test, windows))]
mod project_picker_tests;
mod rail;
mod reading;
mod reasoning;
#[cfg(windows)]
mod remote_project;
#[cfg(test)]
mod render_tests;
mod replies;
mod review;
mod search;
mod session_navigation;
mod settings;
#[cfg(windows)]
mod side_panel;
mod side_questions;
mod sidebar;
mod split;
mod startup_trace;
mod surface;
mod syntax;
#[cfg(test)]
#[allow(dead_code)]
mod test_driver;
mod theme_editor;
mod timeline;
mod timeline_view;
mod tool_diff;
mod tool_log;
mod tool_panel;
mod tool_terminal;
mod typography;
mod ui_updates;
mod usage_board;
mod user_message;
#[cfg(windows)]
mod voice;
#[cfg(any(windows, test))]
mod voice_audio;
mod wall_time;
mod welcome;
#[cfg(all(test, windows))]
mod wheel_glide_tests;
mod work_header;
mod work_log;
mod work_projection;
mod workflows;
mod workspace;
#[cfg(windows)]
mod workspace_watch;
mod worktree_cache;
use math::Math;
#[cfg(windows)]
#[path = "../../desktop/src/autostart.rs"]
mod autostart;
#[cfg(windows)]
#[path = "../../desktop/src/fonts.rs"]
#[allow(dead_code)]
mod fonts;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod ssh;
#[cfg(windows)]
mod ssh_hosts;

use arco_proto::{ThreadEvent, ThreadSummary, rpc::ServerEvent};
use backend::{Backend, Command, Update};
use cpui::{App, Ui};
#[cfg(not(windows))]
use cpui::{Bitmap, Options};
use document::{Block, Picture, Run};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};
use timeline::Timeline;

#[derive(Default)]
enum Shutdown {
    #[default]
    Running,
    Drafts(ExitAction),
    #[cfg(windows)]
    PreparingUpdate(native_updater::Preparation),
    Backend(ExitAction),
    FinalDrafts(ExitAction),
    Failed(String),
}

enum ExitAction {
    Quit,
    #[cfg(windows)]
    Update(native_updater::Installer),
    #[cfg(windows)]
    PrepareUpdate(native_updater::Installer),
}

#[derive(Default)]
struct Conversation {
    #[cfg(target_os = "macos")]
    fitted_window: bool,
    #[cfg(windows)]
    relay: relay::Panel,
    /// Set when this view shows a paired computer inside the local window.
    #[cfg(windows)]
    guest: Option<Box<relay::Guest>>,
    panel_picker: bool,
    file_menu: Option<file_links::FileMenu>,
    download: Option<file_download::Download>,
    saved_download: Option<file_download::Saved>,
    composer_bounds: Option<cpui::Rect>,
    #[cfg(windows)]
    download_bounds: Option<cpui::Rect>,
    #[cfg(windows)]
    browser: Option<Box<browser::Browser>>,
    #[cfg(windows)]
    browser_wake: Option<(Instant, tokio::task::JoinHandle<()>)>,
    #[cfg(windows)]
    detached_windows: browser::DetachedWindows,
    #[cfg(windows)]
    web_comment: Option<Box<browser::comments::Editor>>,
    #[cfg(windows)]
    link_ui: web_links::LinkUi,
    #[cfg(windows)]
    remote_projects: Option<Box<remote_project::State>>,
    #[cfg(windows)]
    theme_import: Option<std::sync::mpsc::Receiver<Option<Result<serde_json::Value, String>>>>,
    theme_previews: settings::PreviewCache,
    codex_manager: codex_manager::Manager,
    /// The port that a sign-in on another computer comes back to, and whoever waits on it here.
    callback_port: Option<u16>,
    callback: Option<callback::Waiting>,
    quit_check: quit::Check,
    core: std::sync::Weak<arco_core::Core>,
    core_runtime: Option<tokio::runtime::Handle>,
    draft_warmup: Option<chat::DraftWarmup>,
    product: application::Product,
    /// The other conversations of a split window.
    split: split::Split,
    workspace: workspace::Workspace,
    child: child::State,
    #[cfg(windows)]
    ssh: ssh::Terminals,
    #[cfg(windows)]
    shell: Option<shell::Shell>,
    backend: Option<Backend>,
    shutdown: Shutdown,
    catalog: Vec<ThreadSummary>,
    catalog_pending: bool,
    selected: String,
    restoring_thread: bool,
    foreground_launch: bool,
    launch_began: Option<std::time::Instant>,
    generation: u64,
    /// The generation that opened this conversation. It stays when that is only read again, and
    /// so does all that the window keeps by it: the list, the focus and the message box.
    view: u64,
    opening: bool,
    open_error: Option<String>,
    loading: bool,
    has_more: bool,
    snapshot_seq: u64,
    history_before: Option<u64>,
    seq: u64,
    pending: history_load::PendingEvents,
    history: history_load::History,
    upward: history_load::Upward,
    timeline: Timeline,
    recent: hot_sessions::Cache,
    snapshot_ready: bool,
    /// The panel had events of the open conversation to itself, so that is read again once it shows.
    behind: bool,
    drafts: HashMap<String, String>,
    bookmarks: HashMap<String, reading::Place>,
    restore: Option<reading::Place>,
    find_reveal: Option<u64>,
    search_jump: Option<(String, String)>,
    /// One scroll request, scoped to the view that accepted a local submission.
    follow_sent: Option<u64>,
    status: String,
    /// Counts statuses set through `report`, so the same failure from a new attempt shows again.
    status_serial: u64,
    /// The status last shown as a toast, so each new one shows once.
    toasted_status: (String, u64),
    math: Math,
    inline_images: inline_images::Images,
    #[cfg(windows)]
    voice: voice::Voice,
    viewer: image_viewer::Viewer,
    /// Items that arrived live, fading in.
    arrivals: fade::Arrivals,
    /// The view and timeline live revision last seen at the end, for the unseen dot.
    seen_latest: (u64, u64),
}

/// The round button that follows the latest again, at the conversation's right edge `end`
/// pixels from the viewport's, 12 above its bottom. A dot tells that content arrived out of view.
/// The icons and buttons in the capsule at the end of the header.
const HEADER_ICON: f32 = 17.;
const HEADER_BUTTON: f32 = 28.;

/// Where a line of code sits in its block, which only a caller that sees the next row knows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeLine {
    Inside,
    /// The last line shown above a fold, fading into its control.
    Fading,
    /// The last line so far of a block still streaming, which closes the card until its end
    /// arrives.
    Last,
}

/// Popovers, menus and tooltips fade in and out over this long, on a strong ease-out.
const OVERLAY_SECONDS: f32 = 0.16;
/// Hover highlights come and go over this long.
const HOVER_SECONDS: f32 = 0.12;
fn draw_picture(
    ui: &mut Ui<'_>,
    picture: &RefCell<Picture>,
    actual: bool,
    max_h: f32,
    max_w: Option<f32>,
) -> Option<inline_images::Act> {
    let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
    draw_picture_frame(ui, picture, frame, actual, max_h, max_w)
}

fn draw_picture_frame(
    ui: &mut Ui<'_>,
    picture: &RefCell<Picture>,
    frame: Option<(cpui::Bitmap, Option<std::time::Duration>)>,
    actual: bool,
    max_h: f32,
    max_w: Option<f32>,
) -> Option<inline_images::Act> {
    let Some((bitmap, delay)) = frame else {
        if picture.borrow().loading() {
            ui.text(assets::t("common.loading"));
            if let Some(retry) = picture.borrow().retry() {
                ui.request_repaint_after(retry);
            }
        } else {
            ui.text(assets::t("native.imageUnavailable"));
        }
        return None;
    };
    if let Some(delay) = delay {
        ui.request_repaint_after(delay);
    }
    let (w, h) = bitmap.size();
    let most = if actual {
        (f32::MAX, f32::MAX)
    } else {
        let across = inline_images::across(ui);
        (across.min(max_w.unwrap_or(f32::MAX)), max_h)
    };
    let size = inline_images::room(ui, (w, h), most);
    let mut picture = picture.borrow_mut();
    let display = match &mut *picture {
        Picture::Preview(_, scaled) => scaled.display(ui, &bitmap, size),
        _ => &bitmap,
    };
    let target = ui
        .image(display)
        .size(size.0, size.1)
        .button(assets::t("native.previewImage"))
        .response();
    image_viewer::picture_act(ui, &target)
}
enum PaintAction {
    Picture(inline_images::Opening),
    Link(String),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockStyle {
    Message,
    Preamble,
    Reasoning,
}

pub fn run() -> anyhow::Result<()> {
    #[cfg(windows)]
    arco_agent_api::process::handle_packaged_launch();
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--browser-mcp")) {
        return browser::mcp::serve();
    }
    if arco_core::computer::entry()? {
        return Ok(());
    }
    #[cfg(windows)]
    arco_core::computer::require_desktop_bar();
    startup_trace::process_mark("run-entered");
    #[cfg(windows)]
    let _instance = match shell::SingleInstance::acquire()? {
        Some(instance) => instance,
        None => return Ok(()),
    };
    #[cfg(windows)]
    if autostart::launched_at_login() {
        return cpui::run_in_background(shell::options(), Conversation::default())
            .map_err(Into::into);
    }
    #[cfg(windows)]
    return {
        // The core, agent discovery and product assets get ready while the window is created.
        std::thread::spawn(|| {
            arco_agent_api::detection::path_index();
        });
        Backend::prestart(true);
        std::thread::spawn(|| {
            assets::product();
        });
        let (options, mut app) = (shell::options(), Conversation::default());
        // CPUI builds the first frame before Windows reports the window as visible.
        app.foreground_launch = true;
        startup_trace::process_mark("event-loop-handoff");
        let result = cpui::run(options, app);
        drop(Backend::take_early());
        result.map_err(Into::into)
    };
    #[cfg(not(windows))]
    cpui::run(
        Options::new("Arco")
            .size(1280, 820)
            .decorations(false)
            .app_id("io.github.eveningstudy.arco")
            .icon(Bitmap::from_png(crate::assets::APP_MARK).expect("bundled icon"))
            .font(cpui::FontSpec::Bytes(crate::assets::INTER_REGULAR))
            .min_size(900, 600)
            .locale(assets::locale(&serde_json::Value::Null)),
        Conversation::default(),
    )
    .map_err(Into::into)
}

mod chrome_controls;
mod conversation_header;
mod conversation_view;
mod events;
mod lifecycle;
mod navigation;
mod turn_changes;
pub(crate) use chrome_controls::single_line;
use chrome_controls::*;
mod code_blocks;
pub(crate) use code_blocks::code_fold_row;
use code_blocks::*;
mod rich_text;
use rich_text::*;
mod painting;
use painting::*;
mod app_frame;
mod commands;
