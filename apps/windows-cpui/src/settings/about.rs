use super::*;
use crate::document::{Block, PreparedBlock};
use std::sync::mpsc::{self, TryRecvError};

#[derive(Default)]
pub(crate) enum ReleaseNotes {
    #[default]
    Empty,
    Preparing(mpsc::Receiver<Vec<PreparedBlock>>),
    Ready(Vec<Block>),
}

impl ReleaseNotes {
    fn blocks(&mut self, ui: &mut Ui<'_>, text: &str) -> Option<&[Block]> {
        match self {
            Self::Empty => {
                let (send, receive) = mpsc::channel();
                let wake = ui.waker();
                let source = text.to_owned();
                if crate::history_load::background(move || {
                    if send.send(crate::document::prepare_answer(&source)).is_ok() {
                        wake.wake();
                    }
                })
                .is_ok()
                {
                    *self = Self::Preparing(receive);
                } else {
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                }
                None
            }
            Self::Preparing(rx) => match rx.try_recv() {
                Ok(blocks) => {
                    *self =
                        Self::Ready(blocks.into_iter().map(crate::document::localize).collect());
                    self.blocks(ui, text)
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    *self = Self::Empty;
                    ui.request_repaint();
                    None
                }
            },
            Self::Ready(blocks) => Some(blocks),
        }
    }
}

impl Conversation {
    pub(super) fn about_settings(&mut self, ui: &mut Ui<'_>) {
        group(ui, |ui| {
            self.version_header(ui);
            row_divider(ui);
            let (checking, busy) = self.update_activity();
            self.update_controls(ui, checking, busy);
            self.update_progress(ui, busy);
            self.release_notes(ui);
        });
        self.host_info(ui);
    }

    fn version_header(&self, ui: &mut Ui<'_>) {
        let app = &self.product.host.app_info;
        ui.row()
            .w_fill()
            .px(16)
            .py(16)
            .gap(12)
            .items_center()
            .children(|ui| {
                assets::arco_mark(ui, 32.);
                ui.text("Arco").text_size(19.).font_semibold().w_fill();
                let version = app
                    .as_ref()
                    .map(|app| app.version.as_str())
                    .unwrap_or(env!("CARGO_PKG_VERSION"));
                ui.text(format!("{}  {version}", assets::t("settings.version")))
                    .text_sm()
                    .muted()
                    .selectable();
            });
    }
    fn update_activity(&self) -> (bool, bool) {
        let (mut checking, mut installing) = (false, false);
        for pending in self.product.pending.values() {
            match pending {
                crate::application::Pending::Data("update", _, _) => checking = true,
                crate::application::Pending::Action {
                    method: "app.installUpdate",
                    ..
                } => installing = true,
                _ => {}
            }
        }
        let progress = &self.product.updates.status["progress"];
        (
            checking,
            installing || progress.is_object() && progress["done"] != true,
        )
    }
    fn update_controls(&mut self, ui: &mut Ui<'_>, checking: bool, busy: bool) {
        let update = &self.product.updates.status;
        let available = update["available"] == true;
        let auto = update["canAutoInstall"] == true;
        let status = update_status(update, &self.product.prefs, busy);
        let read_only = self.settings_read_only();
        let title = assets::t("update.title");
        row_with(
            ui,
            |ui| {
                ui.text(title).font_medium().line_height(20).w_fill();
            },
            Some(&status),
            |ui| {
                ui.row()
                    .gap(8)
                    .flex_wrap()
                    .justify_end()
                    .items_center()
                    .children(|ui| {
                        if checking {
                            crate::activity::loading(ui, 14.);
                        }
                        if ui
                            .button(caption(if checking {
                                "update.checking"
                            } else {
                                "update.check"
                            }))
                            .outline()
                            .small()
                            .disabled(checking || busy)
                            .clicked()
                        {
                            self.fetch("app.checkUpdate", json!({}), "update");
                        }
                        if available
                            && !read_only
                            && ui
                                .button(caption(if auto {
                                    "update.installRestart"
                                } else {
                                    "update.downloadPage"
                                }))
                                .primary()
                                .small()
                                .disabled(checking || busy)
                                .clicked()
                        {
                            self.install_update();
                        }
                    });
            },
        );
    }
    /// Another computer asks nothing on its own screen, because nobody may be there. Here the
    /// question comes before the download, and a release page opens where it can be read.
    fn install_update(&mut self) {
        let update = &self.product.updates.status;
        if update["canAutoInstall"] != true {
            if let Some(url) = update["releaseUrl"]
                .as_str()
                .filter(|url| url.starts_with("https://"))
                .map(str::to_owned)
            {
                self.open_link(&url);
            }
        } else if self.remote_files() {
            let question = assets::t("update.thereConfirm").replace("{computer}", self.host_name());
            let params = json!({"force": true});
            self.product.dialogs.confirm = Some(("app.installUpdate", params, question));
        } else {
            self.action("app.installUpdate", json!({}));
        }
    }
    fn update_progress(&self, ui: &mut Ui<'_>, busy: bool) {
        let progress = &self.product.updates.status["progress"];
        if busy && progress["stage"] == "downloading" {
            let total = progress["totalBytes"].as_u64().unwrap_or(0);
            let downloaded = progress["downloadedBytes"].as_u64().unwrap_or(0);
            if total > 0 {
                ui.column().w_fill().px(16).pb(12).children(|ui| {
                    ui.progress((downloaded as f64 / total as f64).clamp(0., 1.))
                        .w_fill();
                });
            }
        }
    }
    fn release_notes(&mut self, ui: &mut Ui<'_>) {
        let update = &self.product.updates.status;
        let available = update["available"] == true;
        let latest = update["latestVersion"].as_str().unwrap_or("");
        let mut open = None;
        if available && (update["notes"].is_string() || update["releaseUrl"].is_string()) {
            row_divider(ui);
            ui.column().w_fill().px(16).py(12).gap(8).children(|ui| {
                ui.row().w_fill().gap(12).items_center().children(|ui| {
                    ui.text(
                        assets::t("update.whatsNew").replace("{version}", &format!("v{latest}")),
                    )
                    .font_medium()
                    .line_height(20)
                    .w_fill();
                    let mut theme = ui.theme();
                    theme.control_height_sm = 24.;
                    theme.font_size_sm = 12.;
                    if let Some(url) = update["releaseUrl"].as_str()
                        && ui.with_theme(theme, |ui| {
                            ui.button(assets::t("update.viewRelease"))
                                .ghost()
                                .small()
                                .clicked()
                        })
                    {
                        open = Some(url.to_owned());
                    }
                });
                if let Some(notes) = update["notes"].as_str().filter(|s| !s.is_empty()) {
                    let Some(blocks) = self.product.updates.notes.blocks(ui, notes) else {
                        crate::activity::loading(ui, 14.);
                        return;
                    };
                    let group = ("release-notes", crate::instance::scope(), latest);
                    ui.key(group, |ui| {
                        ui.scroll().w_fill().max_h(288).gap(0).children(|ui| {
                            for (i, block) in blocks.iter().enumerate() {
                                let gap = if i == 0
                                    || block.markup().is_some_and(|m| m.before.is_some())
                                {
                                    0.
                                } else {
                                    crate::document::block_gap(&blocks[i - 1], block)
                                };
                                ui.selection_block(group, [0, i as u64, 0], |ui| {
                                    ui.column().w_fill().pt(gap).children(|ui| {
                                        // Release text is external and has no workspace context.
                                        if let Block::InlineImage { alt, .. } = block.content() {
                                            ui.text(alt).text_sm().muted().selectable().w_fill();
                                        } else if let Some(crate::PaintAction::Link(link)) =
                                            crate::paint_block(
                                                ui,
                                                block,
                                                &mut self.math,
                                                &mut self.inline_images,
                                                "",
                                            )
                                            && link.starts_with("https://")
                                        {
                                            open = Some(link);
                                        }
                                    });
                                });
                            }
                        });
                        if let Some(range) = ui.take_selection_copy(group) {
                            ui.copy_text(crate::Timeline::selected_blocks(blocks, range));
                        }
                    });
                }
            });
        }
        if let Some(url) = open {
            self.open_link(&url);
        }
    }
    fn host_info(&self, ui: &mut Ui<'_>) {
        if let Some(app) = &self.product.host.app_info {
            group(ui, |ui| {
                row(ui, "settings.dataDir", None, |ui| {
                    ui.text(&app.data_dir)
                        .mono()
                        .text_size(12.)
                        .muted()
                        .truncate()
                        .text_align(cpui::Align::End)
                        .w_fill()
                        .tooltip(&app.data_dir);
                });
                row_divider(ui);
                row(ui, "settings.host", None, |ui| {
                    value_text(ui, &format!("{} · {}", app.hostname, app.platform));
                });
                row_divider(ui);
                row(ui, "settings.protocol", None, |ui| {
                    value_text(ui, &format!("v{}", app.protocol_version));
                });
            });
        }
    }
}
