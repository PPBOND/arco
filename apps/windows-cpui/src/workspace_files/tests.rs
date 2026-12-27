use super::*;

#[test]
fn tree_selection_matches_normalized_paths() {
    for path in [
        "",
        "main.rs",
        "src/子目录/main.rs",
        r"src\子目录/main.rs",
        "src/main.RS",
    ] {
        for selected in ["", "main.rs", "src/子目录/main.rs", "src/main.rs"] {
            assert_eq!(selected_path(selected, path), selected == slash(path));
        }
    }
}
fn entry(name: &str, path: &str, directory: bool) -> Value {
    json!({"name":name,"path":path,"isDir":directory})
}
fn root(browser: &mut Browser, entries: Value) {
    browser.rebuild();
    let read = browser.requests().pop().expect("root request");
    browser.receive(read, Ok(entries));
    browser.rebuild();
}
#[test]
fn directory_pages_keep_folders_before_files_and_reveal_a_selected_later_page() {
    let mut browser = Browser::default();
    browser.start(10);
    let mut entries = (0..300)
        .map(|i| entry(&format!("f{i:04}"), &format!("f{i:04}"), false))
        .collect::<Vec<_>>();
    entries.push(entry("folder", "folder", true));
    root(&mut browser, json!(entries));
    assert_eq!(browser.rows[0].path, "folder");
    assert_eq!(browser.rows.last().unwrap().kind, Kind::More);
    assert_eq!(
        browser
            .rows
            .iter()
            .filter(|row| row.kind == Kind::File)
            .count(),
        PAGE - 1
    );
    browser.reveal("f0299");
    browser.rebuild();
    assert!(browser.paths.contains_key("f0299"));
    assert!(browser.rows.iter().all(|row| row.kind != Kind::More));
    assert!(browser.top.is_some());
}
#[test]
fn selecting_visible_files_reuses_both_trees_and_scrolls_each_to_its_own_row() {
    let mut browser = Browser::default();
    browser.start(10);
    let entries = (0..20)
        .map(|i| {
            let name = format!("f{i:02}");
            entry(&name, &name, false)
        })
        .collect::<Vec<_>>();
    root(&mut browser, json!(entries));
    browser
        .changes
        .receive(&json!({
            "isRepo":true,"root":"C:/repo","branch":"main","dirty":true,
            "files":[
                {"path":"f10","status":"modified","additions":1,"deletions":0},
                {"path":"f19","status":"modified","additions":1,"deletions":0}
            ]
        }))
        .unwrap();
    browser.changes.rebuild();
    for (path, top) in [("f19", 17), ("f10", 8)] {
        browser.reveal(path);
        assert!(!browser.dirty && !browser.changes.dirty);
        assert_eq!(browser.top, Some(top));
        assert_eq!(browser.changes.top, Some(0));
    }
    browser.dirty = true;
    browser.changes.dirty = true;
    browser.reveal("f19");
    assert!(browser.reveal_selected && browser.changes.reveal);
}
#[test]
fn lazy_directory_reads_are_bounded_and_do_not_rescan_when_nothing_changed() {
    let mut browser = Browser::default();
    browser.start(1);
    root(
        &mut browser,
        json!(
            (0..8)
                .map(|i| entry(&format!("d{i}"), &format!("d{i}"), true))
                .collect::<Vec<_>>()
        ),
    );
    for i in 0..8 {
        browser.expanded.insert(format!("d{i}"));
    }
    browser.dirty = true;
    browser.rebuild();
    let reads = browser.requests();
    assert_eq!(reads.len(), READS);
    assert!(browser.requests().is_empty());
    browser.receive(reads[0].clone(), Ok(json!([])));
    browser.rebuild();
    assert_eq!(browser.requests().len(), 1);
}
#[test]
fn refreshing_the_same_workspace_rejects_an_old_directory_result() {
    let mut browser = Browser::default();
    browser.start(7);
    browser.rebuild();
    let old = browser.requests().pop().unwrap();
    browser.start(7);
    browser.rebuild();
    let current = browser.requests().pop().unwrap();
    browser.receive(old, Ok(json!([entry("old", "old", false)])));
    assert!(!browser.dirs[""].loaded);
    browser.receive(current, Ok(json!([entry("current", "current", false)])));
    browser.rebuild();
    assert_eq!(browser.rows[0].path, "current");
}
#[test]
fn mismatched_directory_entries_require_explicit_retry_without_a_busy_loop() {
    let mut browser = Browser::default();
    browser.start(1);
    root(&mut browser, json!([entry("escape", "../escape", false)]));
    assert!(!browser.dirs[""].loaded);
    assert!(!browser.dirs[""].error.is_empty());
    assert!(browser.requests().is_empty());
    assert!(browser.rows.iter().any(|row| row.kind == Kind::Error));
    browser.dirs.get_mut("").unwrap().error.clear();
    browser.dirty = true;
    browser.rebuild();
    assert_eq!(browser.requests().len(), 1);
}
#[cfg(windows)]
#[test]
fn search_files_show_basename_and_path_in_both_themes() {
    struct Page(bool);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let prefs = json!({"themeId":"default","language":"zh"});
            assets::set_current(&prefs, self.0);
            let theme = assets::theme(&prefs, self.0);
            ui.with_theme(theme, |ui| {
                ui.column()
                    .fill()
                    .p(8)
                    .gap(2)
                    .bg(theme.background)
                    .children(|ui| {
                        for (i, path) in [
                            "src/storage/nas.rs",
                            "deploy/dev/nas.conf",
                            "config/网络服务/nas.yaml",
                            "tests/integration/remote/nas_check.rs",
                        ]
                        .iter()
                        .enumerate()
                        {
                            file_result(ui, path, "nas", i == 0);
                        }
                    });
            });
        }
    }
    for dark in [false, true] {
        let mut d = crate::test_driver::Driver::with_size(Page(dark), 325., 220.);
        for _ in 0..3 {
            d.frame();
        }
        crate::render_tests::save(&d.r, if dark { "files-dark" } else { "files-light" });
        assert!(
            d.node(cpui::accesskit::Role::Button, "src/storage/nas.rs")
                .bounds()
                .unwrap()
                .height()
                >= 46.
        );
    }
}

#[test]
fn search_receipts_preserve_the_newer_query_and_its_pending_state() {
    let mut browser = Browser::default();
    browser.start(5);
    browser.term = "new".into();
    browser.search_serial = Some(20);
    let old = Read::Search {
        epoch: 5,
        generation: browser.generation,
        serial: 19,
        query: "old".into(),
    };
    browser.receive(old, Err("late failure".into()));
    assert_eq!(browser.search_serial, Some(20));
    assert!(browser.search_error.is_empty());
    let new = Read::Search {
        epoch: 5,
        generation: browser.generation,
        serial: 20,
        query: "new".into(),
    };
    browser.receive(new, Ok(json!({"paths":["src/new.rs","../invalid"]})));
    assert_eq!(browser.search_paths, ["src/new.rs"]);
    assert!(browser.search_ready);
}
#[test]
fn opening_a_search_result_retires_the_keyboard_selection() {
    let mut app = Conversation::default();
    app.workspace.files.term = "a".into();
    app.workspace.files.search_ready = true;
    app.workspace.files.search_paths.push("a.rs".into());
    app.files_open("a.rs".into(), None);
    assert!(app.workspace.files.term.is_empty());
    assert!(!app.workspace.files.search_ready);
    assert!(app.workspace.files.search_paths.is_empty());
}

#[test]
fn deleted_paths_follow_status_even_in_collapsed_folders() {
    let mut browser = Browser::default();
    let path = "src/file.rs";
    let mut status = json!({"isRepo":true,"dirty":true,"branch":"main",
        "files":[{"path":path,"status":"deleted"}]});
    browser.changes.receive(&status).unwrap();
    browser.changes.rebuild();
    assert!(!browser.changes.paths.contains_key(path));
    assert!(browser.deleted(path));
    status["branch"] = json!("next");
    browser.changes.receive(&status).unwrap();
    assert!(!browser.changes.dirty);
    assert_eq!(browser.changes.branch.as_deref(), Some("next"));
    status["files"][0]["status"] = json!("modified");
    browser.changes.receive(&status).unwrap();
    assert!(!browser.deleted(path));
}

#[test]
fn collapsed_directory_cache_is_bounded_without_evicting_the_working_set() {
    let mut browser = Browser::default();
    browser.start(1);
    browser.expanded.insert("visible".into());
    browser.dirs.insert(
        "visible".into(),
        Directory {
            loaded: true,
            ..Default::default()
        },
    );
    for i in 0..100 {
        browser.dirs.insert(
            format!("d{i:03}"),
            Directory {
                used: i,
                loaded: true,
                ..Default::default()
            },
        );
    }
    browser.prune();
    assert_eq!(browser.dirs.len(), CACHE_DIRECTORIES);
    assert!(browser.dirs.contains_key("visible"));
    assert!(browser.dirs.contains_key(""));
    for i in 0..100 {
        let path = format!("open{i:03}");
        browser.expanded.insert(path.clone());
        browser.dirs.insert(path, Directory::default());
    }
    browser.prune();
    assert!((0..100).all(|i| browser.dirs.contains_key(&format!("open{i:03}"))));
}
#[test]
fn changed_files_compact_deep_paths_without_recursion_or_copied_prefix_nodes() {
    let mut changes = Changes::default();
    let prefix = std::iter::repeat_n("nested", 2000)
        .collect::<Vec<_>>()
        .join("/");
    let path = format!("{prefix}/file.rs");
    changes.receive(&json!({"isRepo":true,"root":"C:/repo","branch":"main","dirty":true,"files":[{"path":path,"status":"renamed","oldPath":"old.rs","additions":2,"deletions":1}]})).unwrap();
    changes.reveal(&path);
    changes.rebuild();
    assert_eq!(changes.nodes.len(), 2001);
    assert_eq!(changes.rows.len(), 2);
    assert_eq!(changes.rows[0].name, prefix);
    assert_eq!(changes.rows[1].path, path);
    assert_eq!(changes.parents, [None, Some(0)]);
    assert_eq!(changes.files[0].old_path.as_deref(), Some("old.rs"));
}
#[test]
fn the_changes_tab_replaces_an_open_file_with_a_known_diff_at_once() {
    let mut app = Conversation::default();
    app.workspace.cwd = "C:/repo".into();
    app.workspace.status = json!({"isRepo":true,"root":"C:/repo","branch":"main","dirty":true,"files":[
            {"path":"a.rs","status":"modified","additions":1,"deletions":0},
            {"path":"b.rs","status":"modified","additions":1,"deletions":0}]});
    app.workspace_files_status();
    app.read_file("b.rs".into());
    app.show_workspace_at("changes", "C:/repo".into());
    assert_eq!(app.workspace.detail, Detail::WorktreeReview);
    assert_eq!(app.workspace.path, "b.rs");
    app.read_file("c.rs".into());
    app.show_workspace_at("changes", "C:/repo".into());
    assert_eq!(app.workspace.path, "a.rs");
    let mut empty = Conversation::default();
    empty.workspace.cwd = "C:/repo".into();
    empty.read_file("c.rs".into());
    empty.show_workspace_at("changes", "C:/repo".into());
    assert_eq!(empty.workspace.detail, Detail::Empty);
}
#[test]
fn a_compacted_child_navigates_left_to_its_displayed_parent() {
    let mut changes = Changes::default();
    changes
        .receive(
            &json!({"isRepo":true,"root":"C:/repo","branch":null,"dirty":true,"files":[
            {"path":"a/b/root.rs","status":"modified","additions":null,"deletions":null},
            {"path":"a/b/x/y/child.rs","status":"added","additions":1,"deletions":0}]}),
        )
        .unwrap();
    changes.reveal("a/b/x/y/child.rs");
    changes.rebuild();
    assert_eq!(
        changes
            .rows
            .iter()
            .map(|row| row.name.as_str())
            .collect::<Vec<_>>(),
        ["a/b", "x/y", "child.rs", "root.rs"]
    );
    assert_eq!(changes.parents, [None, Some(0), Some(1), Some(0)]);
}
#[cfg(windows)]
#[test]
fn tree_selection_uses_the_neutral_accent_and_nesting_draws_a_guide_in_light_and_dark() {
    check_selection_pixels()
}

#[cfg(windows)]
fn check_selection_pixels() {
    let near = |pixel: u32, color: cpui::Color| {
        let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
        channels
            .iter()
            .zip([color.r, color.g, color.b])
            .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 2.)
    };
    for dark in [false, true] {
        let mut d = crate::test_driver::Driver::with_size(TreeSelectionPage(dark), 320., 120.);
        d.frame();
        let theme = assets::theme(&json!({"themeId":"default"}), dark);
        let accent = assets::color(&assets::current_palette()["accent"]);
        let image = d.r.snapshot();
        let pixel = |name: &str, x: f64| {
            let bounds = d
                .node(cpui::accesskit::Role::Button, name)
                .bounds()
                .unwrap();
            let y = ((bounds.y0 + bounds.y1) / 2.) as usize;
            let x = if x < 0. { bounds.x1 + x } else { bounds.x0 + x };
            image.pixels[y * image.width as usize + x as usize]
        };
        let selected = pixel("open.rs", -4.);
        assert!(
            near(selected, accent) && !near(selected, theme.accent),
            "dark={dark}: the open file must use Web's neutral bg-accent, not the primary colour: {selected:08x}"
        );
        assert!(
            near(pixel("other.rs", -4.), theme.background),
            "dark={dark}: other rows stay on the panel background"
        );
        assert!(
            near(pixel("other.rs", 12.), theme.border),
            "dark={dark}: a nested row shows Web's border-s guide at 12px"
        );
    }
}

#[cfg(windows)]
struct TreeSelectionPage(bool);
#[cfg(windows)]
impl cpui::App for TreeSelectionPage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let prefs = json!({"themeId":"default"});
        assets::set_current(&prefs, self.0);
        let theme = assets::theme(&prefs, self.0);
        ui.with_theme(theme, |ui| {
            ui.column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children(|ui| {
                    for (name, selected) in [("open.rs", true), ("other.rs", false)] {
                        let row = Row {
                            path: format!("src/{name}"),
                            name: name.into(),
                            depth: 1,
                            kind: Kind::File,
                            change: None,
                        };
                        file_row(ui, &row, selected, None, false);
                    }
                });
        });
    }
}
