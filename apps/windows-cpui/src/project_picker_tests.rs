//! The new conversation's project picker, worktree switcher and new worktree mode, driven in
//! real rendered frames. With `ARCO_SNAPSHOT_DIR` each state is also written as PNG.
use crate::{Conversation, backend::Command, test_driver::Driver};
use arco_proto::rpc::{AppInfo, WorktreeInfo, WorktreesResult};
use cpui::{App, Context, Key, Offscreen, Theme, Ui, accesskit::Role};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

const HOME: &str = "C:/Users/fixture";
const CWD: &str = "C:/Users/fixture/code/arco";
const DAY: i64 = 86_400_000;

struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

fn worktree(path: &str, branch: Option<&str>, main: bool) -> WorktreeInfo {
    WorktreeInfo {
        path: path.into(),
        branch: branch.map(str::to_owned),
        head: Some("3f2a9c1d0b7e".into()),
        is_main: main,
        is_current: main,
        detached: branch.is_none(),
    }
}

fn fixture(dark: bool, language: &str) -> (Conversation, UnboundedReceiver<Command>) {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
    app.product.prefs["language"] = json!(language);
    // The sidebar lists the same project names; collapsed, every named button is the picker's.
    app.product.prefs["sidebarCollapsed"] = json!(true);
    let (backend, commands) = crate::backend::Backend::recording();
    app.backend = Some(backend);
    configure_agent(&mut app);
    app.product.worktrees.cache.replace(
        CWD,
        0,
        WorktreesResult {
            is_repo: true,
            main_root: Some(CWD.into()),
            worktrees: vec![
                worktree(CWD, Some("main"), true),
                worktree(
                    "C:/Users/fixture/code/arco-worktrees/picker",
                    Some("feature/picker"),
                    false,
                ),
                worktree("C:/Users/fixture/.arco/worktrees/1a2b/arco", None, false),
            ],
        },
    );
    app.product.new_options.begin("codex", CWD, None, false);
    let prefs = app.product.prefs.clone();
    app.product
        .new_options
        .accept(&prefs, "codex", CWD, &mut app.product.options, false);
    (app, commands)
}

fn configure_agent(app: &mut Conversation) {
    app.product.connected = true;
    app.product.agents = vec![serde_json::from_value(json!({"id":"codex","name":"Codex","kind":"codex","installed":true,"auth":{"state":"ok","methods":[]},"capabilities":{"imageInput":true,"midTurnInput":false,"resume":true,"listSessions":true}})).unwrap()];
    app.selected.clear();
    app.product.thread = None;
    app.product.new_thread_open = true;
    app.product.cwd = CWD.into();
    app.product.host.app_info = Some(AppInfo {
        version: "0.0.0".into(),
        protocol_version: 1,
        platform: "windows".into(),
        hostname: "fixture".into(),
        home_dir: HOME.into(),
        data_dir: format!("{HOME}/.arco"),
        remote_client: false,
        full_access: true,
        content_connections: false,
        relay_actions_v1: false,
    });
    app.product.catalogue.projects = serde_json::from_value(json!([
        project(CWD, "arco", 12, 1, false),
        project("C:/Users/fixture/code/arco-docs", "arco-docs", 4, 3, false),
        project("C:/Users/fixture/code/infra", "infra", 2, 60, true),
        project(
            "C:/Users/fixture/code/beta-service",
            "beta-service",
            7,
            5,
            false
        ),
        project("D:/work/中文项目", "中文项目", 3, 2, false),
        project("C:/Users/fixture/code/new-idea", "new-idea", 0, 400, false),
        project(
            "C:/Users/fixture/code/legacy-tool",
            "legacy-tool",
            9,
            90,
            false
        ),
        project("C:/Users/fixture/code/old-site", "old-site", 1, 200, false),
        project(
            "C:/Users/fixture/.arco/worktrees/1a2b/arco",
            "arco",
            1,
            1,
            false
        ),
    ]))
    .unwrap();
}

fn driver(app: Conversation, width: f32, height: f32) -> Driver<Page> {
    let fonts = crate::assets::fonts(&app.product.prefs);
    let mut driver = Driver {
        r: Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap(),
        ctx: Context::new(Theme {
            motion: 0.,
            ..Theme::light()
        }),
        app: Page(app),
    };
    for _ in 0..4 {
        driver.frame();
    }
    driver
}

fn rpcs(commands: &mut UnboundedReceiver<Command>) -> Vec<(u64, &'static str, Value)> {
    let mut out = Vec::new();
    while let Ok(command) = commands.try_recv() {
        match command {
            Command::Rpc(id, method, params) => out.push((id, method, params)),
            // A message with a picture.
            Command::Submission(id, method, params) => {
                out.push((id, method, std::sync::Arc::unwrap_or_clone(params)));
            }
            _ => {}
        }
    }
    out
}

fn has(driver: &Driver<Page>, role: Role, label: &str) -> bool {
    driver
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == role && node.label() == Some(label))
}

fn save(d: &mut Driver<Page>, name: &str) {
    let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
        return;
    };
    // Frames come faster than real time here, and a frame moves a transition at most 1/15 s:
    // let a popover's fade-in finish first.
    for _ in 0..4 {
        std::thread::sleep(std::time::Duration::from_millis(70));
        d.frame();
    }
    let target = &d.r;
    std::fs::create_dir_all(&directory).unwrap();
    let path = std::path::PathBuf::from(directory).join(format!("{name}.png"));
    let frame = target.snapshot();
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    let pixels: Vec<u8> = frame
        .pixels
        .iter()
        .flat_map(|value| {
            [
                (value >> 16) as u8,
                (value >> 8) as u8,
                *value as u8,
                (value >> 24) as u8,
            ]
        })
        .collect();
    writer.write_image_data(&pixels).unwrap();
}

fn t(key: &'static str) -> &'static str {
    crate::assets::t(key)
}

fn settle(driver: &mut Driver<Page>) {
    for _ in 0..3 {
        driver.frame();
    }
}

#[path = "project_picker_tests/composer.rs"]
mod composer;
use composer::*;
#[path = "project_picker_tests/approvals.rs"]
mod approvals;
#[path = "project_picker_tests/children.rs"]
mod children;
#[path = "project_picker_tests/mentions.rs"]
mod mentions;
#[path = "project_picker_tests/questions.rs"]
mod questions;
#[path = "project_picker_tests/takeover.rs"]
mod takeover;
#[path = "project_picker_tests/usage.rs"]
mod usage;
use usage::*;
#[path = "project_picker_tests/models.rs"]
mod models;
#[path = "project_picker_tests/projects.rs"]
mod projects;
#[path = "project_picker_tests/worktrees.rs"]
mod worktrees;
use models::*;
#[path = "project_picker_tests/planning.rs"]
mod planning;
