use crate::{Conversation, assets};
use cpui::Ui;

pub(crate) struct FileMenu {
    cwd: String,
    path: String,
    opening: bool,
}

/// Build outputs should be located, never launched through their file association.
pub(crate) fn artifact_icon(path: &str) -> Option<&'static str> {
    let mut parts = path.rsplit(['/', '\\']);
    let name = parts.next()?;
    let Some((_, ext)) = name.rsplit_once('.') else {
        return parts
            .any(|part| {
                matches!(
                    part,
                    "target" | "dist" | "build" | "bin" | "out" | "release" | "artifacts"
                )
            })
            .then_some("square-terminal");
    };
    let mut buf = [0; 8];
    let bytes = buf.get_mut(..ext.len())?;
    bytes.copy_from_slice(ext.as_bytes());
    bytes.make_ascii_lowercase();
    let ext = std::str::from_utf8(bytes).ok()?;
    match ext {
        "zip" | "tar" | "gz" | "xz" | "zst" | "tgz" | "bz2" | "rar" | "7z" => Some("archive"),
        "apk" | "aab" | "ipa" | "msi" | "msix" | "dmg" | "pkg" | "deb" | "rpm" | "iso"
        | "appimage" => Some("layers"),
        "so" | "dll" | "dylib" | "lib" | "a" | "wasm" | "jar" | "aar" | "pdb" => Some("file-cog"),
        "exe" | "bin" => Some("square-terminal"),
        _ => None,
    }
}

impl Conversation {
    pub(crate) fn local_file_manager(&self) -> bool {
        self.product.host.app_info.is_some() && !self.remote_files()
    }

    /// The conversation runs on another computer, so its files are read over a network.
    pub(crate) fn remote_files(&self) -> bool {
        #[cfg(windows)]
        if self.guest.is_some() || crate::remote_project::link::target().is_some() {
            return true;
        }
        self.product
            .host
            .app_info
            .as_ref()
            .is_some_and(|info| info.remote_client)
    }

    /// What messages call the computer that the conversation runs on.
    pub(crate) fn host_name(&self) -> &str {
        #[cfg(windows)]
        if let Some(name) = self.computer_name() {
            return name;
        }
        let info = self.product.host.app_info.as_ref();
        info.map_or("", |info| info.hostname.as_str())
    }

    pub(crate) fn file_link_action(
        &mut self,
        ui: &mut Ui<'_>,
        link: &str,
        cwd: Option<&str>,
    ) -> bool {
        let Some((path, line)) = crate::document::local_file(link) else {
            return false;
        };
        self.file_path_action(ui, &path, cwd, line.is_some())
    }

    pub(crate) fn file_path_action(
        &mut self,
        ui: &mut Ui<'_>,
        path: &str,
        cwd: Option<&str>,
        source: bool,
    ) -> bool {
        if !ui.input().secondary
            && (source || artifact_icon(path).is_none() || self.product.host.app_info.is_none())
        {
            return false;
        }
        let expanded;
        let path = if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
            && let Some(info) = self
                .product
                .host
                .app_info
                .as_ref()
                .filter(|i| !i.home_dir.is_empty())
        {
            expanded = crate::review::path(&info.home_dir, rest);
            expanded.as_str()
        } else {
            path
        };
        let cwd = cwd
            .or_else(|| self.product.thread.as_ref().and_then(|t| t.cwd.as_deref()))
            .unwrap_or(&self.product.cwd)
            .to_owned();
        if ui.input().secondary {
            self.file_menu = Some(FileMenu {
                cwd,
                path: path.into(),
                opening: true,
            });
        } else if self.local_file_manager() {
            self.reveal_link(&cwd, path);
        } else {
            self.download_file(ui, &cwd, path);
        }
        true
    }

    fn reveal_link(&mut self, cwd: &str, path: &str) {
        if path.starts_with("//") || path.starts_with(r"\\") || path.chars().any(char::is_control) {
            self.report(
                if assets::language(&self.product.prefs).starts_with("zh") {
                    "只能在本机文件管理器中定位本地路径。"
                } else {
                    "Only local paths can be shown in the file manager."
                }
                .into(),
            );
            return;
        }
        // The host can be another system, so this PC's own rule for such paths does not do.
        if path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':') {
            self.show_on_host(path);
        } else {
            let place = serde_json::json!({"cwd": cwd, "target": "folder", "path": path});
            self.action("workspace.openExternal", place);
        }
    }

    /// Shows a file or a folder in the file manager of the host.
    pub(crate) fn show_on_host(&mut self, path: &str) {
        let place = serde_json::json!({"cwd": "", "target": "folder", "path": path});
        self.action("workspace.openExternal", place);
    }

    pub(crate) fn file_link_menu(&mut self, ui: &mut Ui<'_>) {
        let Some(mut menu) = self.file_menu.take() else {
            return;
        };
        let local = self.local_file_manager();
        let opening = std::mem::take(&mut menu.opening);
        let open = ui.pointer_menu("local-file-link", opening).children(|ui| {
            let mut theme = ui.theme();
            theme.row_height = 34.;
            theme.font_size = 13.;
            theme.radius_sm = 7.;
            ui.with_theme(theme, |ui| {
                if local {
                    let label = if cfg!(windows) && assets::language(&self.product.prefs) == "zh" {
                        "在资源管理器中显示"
                    } else {
                        assets::t("open.reveal")
                    };
                    if assets::context_action(ui, "folder-open", label, true, false) {
                        self.reveal_link(&menu.cwd, &menu.path);
                    }
                } else if assets::context_action(
                    ui,
                    "download",
                    self.download_label(),
                    self.product.connected,
                    false,
                ) {
                    self.download_file(ui, &menu.cwd, &menu.path);
                }
                if !local
                    && self.full_access()
                    && assets::context_action(
                        ui,
                        "folder-open",
                        assets::t("open.revealThere"),
                        self.product.connected,
                        false,
                    )
                {
                    self.reveal_link(&menu.cwd, &menu.path);
                }
                ui.menu_separator();
                if assets::context_action(ui, "copy", assets::t("open.copyFilePath"), true, false) {
                    ui.copy_text(crate::review::path(&menu.cwd, &menu.path));
                }
            })
        });
        if open.is_some() {
            self.file_menu = Some(menu);
        }
    }
}
