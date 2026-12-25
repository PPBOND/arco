//! Several conversations in one window.
use super::at_work::*;
use super::*;

/// Opens a conversation beside the others, as if its history had been read.
fn beside(app: &mut Conversation, id: &str, fill: impl FnOnce(&mut Conversation)) {
    app.open_beside(id.into());
    assert_eq!(app.selected, id);
    app.opening = false;
    app.snapshot_ready = true;
    fill(app);
}

fn asked(app: &mut Conversation, question: &str, answer: &str) {
    let content = json!([{"type":"text","text":question}]);
    put(
        app,
        10,
        "one",
        json!({"type":"user_message","content":content}),
    );
    put(
        app,
        11,
        "one",
        step("search", "rotate", "completed", json!([])),
    );
    put(app, 12, "one", said(answer, false));
    let end = json!({"type":"turn_end","stopReason":"end_turn","durationMs":21_000,"usage":null});
    put(app, 13, "one", end);
}

const ANSWER: &str = "日志默认写进一个文件，不会自己分开。建议这样配：\n\n- 每个文件最多 **20 MB**\n- 保留最近 7 个，旧的压缩\n- 启动时检查一次，之后每次写入前检查\n\n```toml\n[log.rotate]\nsize = \"20MB\"\nkeep = 7\ncompress = true\n```\n\n改完要重启服务，已有的日志不会动。";

#[test]
fn snapshot_side_by_side() {
    for theme in ["light", "dark"] {
        let mut scene = draw(several(theme), 1500., 900., "split-before");
        let app = &mut scene.app.0;
        beside(app, "codex:quiet", |app| {
            asked(app, "日志轮转怎么配置？", ANSWER)
        });
        scene.frames(4);
        save(&scene.target, &["split-two-", theme].concat());
        let app = &mut scene.app.0;
        beside(app, "claude:works", running_turn);
        scene.frames(4);
        save(&scene.target, &["split-three-", theme].concat());
        let app = &mut scene.app.0;
        beside(app, "codex:five", |app| {
            asked(app, "首页在手机上溢出了，看看哪一块。", ANSWER)
        });
        scene.frames(4);
        save(&scene.target, &["split-four-", theme].concat());
    }
}

/// What can stand beside the conversations, and windows of other shapes.
#[test]
fn snapshot_side_by_side_with_panels() {
    let two = |width: f32, height: f32, name: &str| {
        let mut scene = draw(several("light"), width, height, "split-before");
        let app = &mut scene.app.0;
        beside(app, "codex:quiet", |app| {
            asked(app, "日志轮转怎么配置？", ANSWER)
        });
        scene.frames(4);
        save(&scene.target, name);
        scene
    };
    let mut scene = two(1900., 900., "split-wide");
    scene.app.0.show_workspace("files");
    scene.frames(4);
    save(&scene.target, "split-files");
    let app = &mut scene.app.0;
    app.workspace.open = false;
    app.panel_picker = true;
    scene.frames(4);
    save(&scene.target, "split-picker");
    scene.app.0.panel_picker = false;
    #[cfg(windows)]
    {
        scene.app.0.ssh.open = true;
        scene.frames(4);
        save(&scene.target, "split-terminal");
        scene.app.0.ssh.open = false;
    }
    scene.context.set_window_maximized(true);
    scene.frames(4);
    save(&scene.target, "split-maximized");

    let mut scene = two(1180., 800., "split-default");
    scene.app.0.show_workspace("changes");
    scene.frames(4);
    save(&scene.target, "split-default-changes");
    let mut scene = two(1000., 860., "split-narrow");
    scene.app.0.show_workspace("changes");
    scene.frames(4);
    save(&scene.target, "split-narrow-changes");
}
