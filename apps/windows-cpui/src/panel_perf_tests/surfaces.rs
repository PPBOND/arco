use super::*;

pub(super) fn surfaces() -> Vec<Surface> {
    let mut list = workspace_surfaces();
    list.extend(dialog_surfaces());
    list.extend(composer_surfaces());
    for page in [
        "general",
        "threads",
        "appearance",
        "notifications",
        "agents",
        "voice",
        "remote",
        "about",
    ] {
        let open: fn(&mut Conversation) = match page {
            "general" => |app| app.product.settings_page = Some("general".into()),
            "threads" => |app| app.product.settings_page = Some("threads".into()),
            "appearance" => |app| app.product.settings_page = Some("appearance".into()),
            "notifications" => |app| app.product.settings_page = Some("notifications".into()),
            "agents" => |app| app.product.settings_page = Some("agents".into()),
            "voice" => |app| app.product.settings_page = Some("voice".into()),
            "remote" => |app| app.product.settings_page = Some("remote".into()),
            _ => |app| app.product.settings_page = Some("about".into()),
        };
        list.push(Surface {
            name: Box::leak(format!("settings-{page}").into_boxed_str()),
            setup: vec![],
            open: vec![Act::State(open)],
            close: vec![Act::State(|app| app.product.settings_page = None)],
        });
    }
    list
}

fn workspace_surfaces() -> Vec<Surface> {
    vec![
        Surface {
            name: "sidebar-collapse",
            setup: vec![],
            open: vec![Act::Shortcut('b')],
            close: vec![Act::Shortcut('b')],
        },
        Surface {
            name: "search",
            setup: vec![],
            open: vec![Act::Shortcut('k')],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "filters",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec![assets::t("sidebar.filter").into()]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "workspace-files",
            setup: vec![],
            open: vec![Act::State(|app| app.show_workspace("files"))],
            close: vec![Act::State(|app| app.workspace.open = false)],
        },
        Surface {
            name: "workspace-git",
            setup: vec![],
            open: vec![Act::State(|app| app.show_workspace("git"))],
            close: vec![Act::State(|app| app.workspace.open = false)],
        },
        Surface {
            name: "child-drawer",
            setup: vec![],
            open: vec![Act::State(|app| {
                let parent = app.selected.clone();
                app.open_child("codex:child-fixture".into(), Some(parent));
            })],
            close: vec![Act::State(|app| app.close_child())],
        },
    ]
}

fn dialog_surfaces() -> Vec<Surface> {
    vec![
        Surface {
            name: "raw-log",
            setup: vec![],
            open: vec![Act::State(|app| app.product.tools.raw_open = true)],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "image-viewer",
            setup: vec![],
            open: vec![Act::Hook(image_hook)],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "confirm-quit",
            setup: vec![],
            open: vec![Act::State(|app| {
                app.product.dialogs.confirm = Some((
                    "quit",
                    json!({}),
                    "仍有会话或后台任务运行，确认退出？".into(),
                ))
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "ssh-panel",
            setup: vec![],
            open: vec![Act::State(|app| app.ssh.open = true)],
            close: vec![Act::State(|app| app.ssh.open = false)],
        },
        Surface {
            name: "usage-panel",
            setup: vec![],
            open: vec![
                Act::Click(Role::Button, || vec!["用量".into(), "Usage".into()]),
                Act::State(|app| {
                    app.product.continuity.usage = Some((
                        app.selected.clone(),
                        json!({
                            "active":app.selected,"exposure":34260,"limit":60000,
                            "measured":{"input":28920,"output":5340},
                            "models":{"codex / example":{"input":28920,"output":5340}},
                            "policies":[{"agent":"codex","model":"example","spent":34260,
                                         "warning":30000,"limit":90000}]
                        }),
                    ));
                }),
            ],
            close: vec![Act::Key(Key::Escape)],
        },
    ]
}

fn composer_surfaces() -> Vec<Surface> {
    vec![
        Surface {
            name: "model-picker",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec![
                    "gpt-5.5 Medium".into(),
                    "gpt-5.5".into(),
                    "gpt-5.5 · medium".into(),
                    "gpt-5.5 medium".into(),
                ]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "mode-picker",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec!["workspace-write".into(), "sandbox".into()]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "agent-picker",
            setup: vec![Act::State(|app| app.new_thread(None))],
            open: vec![Act::Click(Role::Button, || vec!["Codex".into()])],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "command-completion",
            setup: vec![Act::State(|app| app.product.composer.request_focus = true)],
            open: vec![Act::Text("/")],
            close: vec![Act::Key(Key::Escape), Act::Key(Key::Backspace)],
        },
        Surface {
            name: "mention-completion",
            setup: vec![Act::State(|app| app.product.composer.request_focus = true)],
            open: vec![Act::Text("@")],
            close: vec![Act::Key(Key::Escape), Act::Key(Key::Backspace)],
        },
        Surface {
            name: "theme-editor",
            setup: vec![Act::State(|app| {
                app.product.settings_page = Some("appearance".into())
            })],
            open: vec![Act::Hook(|| {
                Box::new(|app, ui| app.edit_theme_named(ui, "ocean", false))
            })],
            close: vec![Act::Key(Key::Escape)],
        },
    ]
}

pub(super) fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return -1.;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}
