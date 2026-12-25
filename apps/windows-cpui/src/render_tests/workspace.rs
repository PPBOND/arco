use super::*;

#[test]
fn changes_keep_the_tree_and_toolbar_inside_the_split() {
    for width in [1280., 1024., 1536.] {
        let mut app = Fixture(unscaled(fixture().0));
        let cwd = "C:/fixture/workspace";
        app.0.product.prefs["workspaceChatWidth"] = json!(910.);
        app.0.workspace.cwd = cwd.into();
        app.0.workspace.status = json!({"isRepo":true,"root":cwd,"branch":"feature/very-long-branch-name-for-the-layout-check","dirty":true,
            "files":[{"path":"build.sh","status":"modified","additions":42,"deletions":5},
            {"path":"README.md","status":"modified","additions":1,"deletions":2}]});
        app.0.workspace_files_status();
        app.0.show_workspace_at("changes", cwd.into());
        app.0.workspace_files_status();
        let line = "export PROJECT_ROOT=/example/workspace/very/long/path/to/build/output";
        let rows = (1..=250)
            .map(|n| {
                json!({
                    "kind": if n % 3 == 0 { "added" } else { "context" },
                    "oldLine": n, "newLine": n,
                    "text": if n == 1 { line } else { "echo building" }
                })
            })
            .collect::<Vec<_>>();
        app.0
            .workspace
            .set_review(json!({"rows":rows,"notes":[],"gaps":[]}));
        let (context, target) = render(&mut app, width, 820.);
        save(&target, &format!("changes-{width}"));
        let tree = context.accessibility();
        let bounds = |label: &str| {
            tree.nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) || node.value() == Some(label))
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("missing {label} at {width}"))
        };
        let close = bounds(assets::t("common.close"));
        let toggle = bounds(assets::t("changes.hideTree"));
        let code = bounds(line);
        let file = bounds("README.md");
        assert!(
            toggle.x1 <= close.x0 && close.x1 <= f64::from(width - 141.),
            "{width}: {toggle:?} {close:?}"
        );
        assert!(
            code.x1 + 10. <= file.x0 && file.x1 <= f64::from(width),
            "{width}: {code:?} {file:?}"
        );
        assert_eq!(app.0.product.prefs["workspaceChatWidth"], 910.);
    }
}

#[test]
fn git_history_and_commit_keep_long_paths_and_counts_inside_the_window() {
    use crate::workspace::Detail;
    let id = "1234567890abcdef1234567890abcdef12345678";
    let path = "folder/very-long-file-name-that-must-not-hide-the-counts.rs";
    for (width, zoom) in [(1024., 1.), (1024., 1.1), (1280., 1.), (1280., 1.1)] {
        let mut app = fixture();
        app.0.product.prefs["uiZoom"] = json!(zoom);
        let cwd = "C:/fixture/workspace";
        app.0.workspace.cwd = cwd.into();
        app.0.workspace.status =
            json!({"isRepo":true,"root":cwd,"branch":"main","dirty":false,"files":[]});
        app.0.show_workspace_at("history", cwd.into());
        let status = app.0.product.next;
        app.0.receive_reply(status-1,json!({
            "snapshot":"test","loaded":1,"complete":true,"start":0,
            "commits":[{"id":id,"subject":"Keep changes visible","authorName":"Fixture","authorTime":1700000000,"parents":[],"refs":[]}],
            "graph":[{"lane":0,"width":1,"color":0,"segments":[]}]
        }));
        app.0.receive_reply(status, app.0.workspace.status.clone());
        app.0.workspace.detail = Detail::Commit(id.into());
        let author = json!({"name":"Fixture","time":1700000000});
        app.0.workspace.commit = json!({"id":id,"message":"Keep changes visible","author":author,"committer":author,
            "parents":[],"refs":[],"files":[{"path":path,"status":"modified","additions":123,"deletions":47}]});
        let (context, target) = render(&mut app, width, 820.);
        save(&target, &format!("history-{width}-{zoom}"));
        let tree = context.accessibility();
        // The action row owns its children in the accessibility tree.
        for label in [path, assets::t("git.copyId")] {
            let rect = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label) || n.value() == Some(label))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("missing {label}"));
            assert!(
                rect.x1 <= f64::from(width) / zoom + 0.5,
                "{width} at {zoom}: {label} {rect:?}"
            );
            if label == path {
                let frame = target.snapshot();
                let scale = frame.width as f64 / f64::from(width) * zoom;
                let mut added = false;
                let mut deleted = false;
                for y in (rect.y0 * scale).ceil() as usize..(rect.y1 * scale).floor() as usize {
                    for x in ((rect.x1 - 70.) * scale) as usize..(rect.x1 * scale).floor() as usize
                    {
                        let pixel = frame.pixels[y * frame.width as usize + x];
                        let red = (pixel >> 16) & 255;
                        let green = (pixel >> 8) & 255;
                        added |= green > red + 50;
                        deleted |= red > green + 50;
                    }
                }
                assert!(
                    added && deleted,
                    "missing line counts at {width}, zoom {zoom}"
                );
            }
        }
        app.0.workspace.detail = Detail::CommitDiff(id.into());
        app.0.workspace.path = path.into();
        app.0.workspace.set_review(
            json!({"rows":[{"kind":"added","text":"let ok = true;","newLine":1}],"notes":[]}),
        );
        let (_, target) = render(&mut app, width, 820.);
        save(&target, &format!("commit-diff-{width}-{zoom}"));
    }
}

#[test]
fn normal_and_workspace_composers_align_input_and_footer() {
    for (name, width, workspace) in [
        ("chat", 1152., false),
        ("workspace-wide", 1536., true),
        ("workspace-narrow", 1024., true),
    ] {
        let mut app = Fixture(unscaled(fixture().0));
        app.0.workspace.open = workspace;
        app.0.workspace.cwd = "C:/fixture/workspace".into();
        let (mut context, mut target) = render(&mut app, width, 720.);

        // The composer's tray leaves the lower part of the thumbnail in view at this height;
        // without the decoded image no pixel is this blue at all.
        // One decode thread serves every test in the process, so under a parallel run the
        // attachment can arrive a few frames late.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while name == "chat" && blue_pixels(&target) <= 1000 && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
            context.frame(&mut target, &mut app);
        }
        let tree = context.accessibility();
        let input = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(crate::assets::t("native.messageLabel")))
            .and_then(|(_, n)| n.bounds())
            .expect("composer input");
        let send = tree
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == cpui::accesskit::Role::Button
                    && n.label() == Some(crate::assets::t("composer.send"))
            })
            .and_then(|(_, n)| n.bounds())
            .expect("send control");
        save(&target, name);
        if name == "chat" {
            let blue = blue_pixels(&target);
            assert!(
                blue > 1000,
                "recovered attachment must remain visible: {blue}"
            );
        }
        assert!(
            // The original footer uses 8px padding and the input uses 16px.
            send.x0 >= input.x0 - 1. && send.x1 <= input.x1 + 9.,
            "{name}: input={input:?}, send={send:?}"
        );
    }
}

fn blue_pixels(target: &Offscreen) -> usize {
    target
        .snapshot()
        .pixels
        .iter()
        // The attachment is the app icon: a navy plate and a cyan bolt, both far bluer
        // than red, unlike anything else in the fixture.
        .filter(|&&pixel| {
            let r = (pixel >> 16) & 255;
            let b = pixel & 255;
            b > r + 20
        })
        .count()
}
