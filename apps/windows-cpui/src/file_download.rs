//! One outstanding request and one temporary file per receiving computer view.
use crate::{Conversation, application::Pending, assets};
use arco_proto::rpc::{WorkspaceDownloadParams, WorkspaceDownloadResult};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpui::{FileDialog, FileDialogOutcome, Ui};
use serde_json::Value;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
};

const SAVE: &str = "remote-save";
const MAX_CHUNK_BYTES: u64 = 1024 * 1024;

pub(crate) struct Download {
    key: uuid::Uuid,
    request: WorkspaceDownloadParams,
    transfer: Option<Transfer>,
}

struct Transfer {
    id: u64,
    size: u64,
    destination: PathBuf,
    hidden: bool,
    chunks: mpsc::Sender<Result<Value, String>>,
    progress: mpsc::Receiver<Result<Progress, String>>,
}

pub(crate) struct Saved {
    key: uuid::Uuid,
    destination: PathBuf,
    reveal: Reveal,
}

enum Reveal {
    Ready,
    Opening(mpsc::Receiver<io::Result<()>>),
    Failed(io::Error),
}

enum Progress {
    Next(u64, u64, String),
    Saved,
}

fn file_name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn mark(ui: &mut Ui<'_>, icon: &str, ink: cpui::Color) {
    ui.row()
        .size(34, 34)
        .center()
        .rounded(10)
        .bg(ink.alpha(0.11))
        .children(|ui| {
            ui.image(&assets::icon_color_at(ui, icon, false, ink, 18.))
                .size(18, 18);
        });
}

fn progress_card(ui: &mut Ui<'_>, job: &mut Transfer, offset: u64) -> bool {
    let mut cancel = false;
    let theme = ui.theme();
    ui.row().w_fill().items_center().gap(10).children(|ui| {
        mark(ui, "download", theme.accent);
        ui.column().w_fill().gap(4).children(|ui| {
            ui.text(file_name(&job.destination))
                .font_medium()
                .text_size(13.)
                .w_fill()
                .truncate()
                .tooltip(job.destination.display());
            if job.size > 0 {
                ui.text(format_args!(
                    "{} / {}  ·  {:.0}%",
                    crate::workspace::format_bytes(offset),
                    crate::workspace::format_bytes(job.size),
                    offset as f64 / job.size as f64 * 100.
                ))
                .text_size(11.5)
                .muted()
                .tabular_nums(true)
                .w_fill()
                .truncate();
            } else {
                ui.text(assets::t("voice.downloading"))
                    .text_size(11.5)
                    .muted();
            }
        });
        cancel = ui
            .button(assets::t("common.cancel"))
            .ghost()
            .small()
            .disabled(job.id == 0)
            .clicked();
        if assets::button(ui, "x", assets::t("download.hide")) {
            job.hidden = true;
            ui.request_repaint();
        }
    });
    if job.size > 0 {
        ui.progress(offset as f64 / job.size as f64).w_fill();
    }
    cancel
}

impl Saved {
    fn card(&mut self, ui: &mut Ui<'_>) -> bool {
        if let Reveal::Opening(rx) = &self.reveal {
            match rx.try_recv() {
                Ok(Ok(())) => return true,
                Ok(Err(error)) => self.reveal = Reveal::Failed(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.reveal = Reveal::Failed(io::ErrorKind::Interrupted.into())
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let theme = ui.theme();
        let reveal = crate::file_links::reveal_label();
        let name = file_name(&self.destination);
        let label = match self.reveal {
            Reveal::Failed(_) => {
                format!("{} · {reveal} · {name}", assets::t("download.revealFailed"))
            }
            _ => format!("{reveal} · {name}"),
        };
        let mut close = false;
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            let show = ui.action_row(label, None, |ui, row| {
                ui.row().w_fill().gap(10).items_center().children(|ui| {
                    mark(ui, "circle-check", theme.success);
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(&name)
                            .font_medium()
                            .text_size(13.)
                            .truncate()
                            .w_fill();
                        if matches!(self.reveal, Reveal::Failed(_)) {
                            ui.text(assets::t("download.revealFailed"))
                                .text_size(11.5)
                                .text_color(theme.danger)
                                .w_fill()
                                .truncate();
                            return;
                        }
                        ui.row().w_fill().items_center().gap(7).children(|ui| {
                            ui.text(assets::t("download.saved")).text_size(11.5).muted();
                            let ink = if row.hovered() {
                                theme.foreground
                            } else {
                                theme.accent
                            };
                            ui.text(reveal)
                                .text_size(11.5)
                                .text_color(ink)
                                .w_fill()
                                .truncate();
                        });
                    });
                    ui.image(&assets::icon_color_at(
                        ui,
                        "folder-open",
                        false,
                        theme.muted_foreground,
                        16.,
                    ))
                    .size(16, 16);
                });
            });
            if let Reveal::Failed(error) = &self.reveal {
                ui.tooltip(&show, error);
            } else {
                ui.tooltip(&show, self.destination.display());
            }
            if show.clicked() && !matches!(self.reveal, Reveal::Opening(_)) {
                let destination = self.destination.clone();
                let wake = ui.waker();
                let (tx, rx) = mpsc::sync_channel(1);
                self.reveal = match std::thread::Builder::new()
                    .name("arco-reveal".into())
                    .spawn(move || {
                        let _ = tx.send(arco_core::workspace::reveal_download(&destination));
                        wake.wake();
                    }) {
                    Ok(_) => Reveal::Opening(rx),
                    Err(error) => Reveal::Failed(error),
                };
                ui.request_repaint();
            }
            close = assets::button(ui, "x", assets::t("download.dismiss"));
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct View(Conversation);
    impl cpui::App for View {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.download_ui(ui);
        }
    }

    fn pending_download(
        chunks: mpsc::Sender<Result<Value, String>>,
        progress: mpsc::Receiver<Result<Progress, String>>,
    ) -> Download {
        Download {
            key: uuid::Uuid::new_v4(),
            request: WorkspaceDownloadParams {
                cwd: "remote".into(),
                path: "output.zip".into(),
                offset: 0,
                snapshot: None,
            },
            transfer: Some(Transfer {
                id: 7,
                size: 0,
                hidden: false,
                destination: "output.zip".into(),
                chunks,
                progress,
            }),
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_download_finishes_after_switching_back_to_this_computer() {
        use cpui::accesskit::Role;
        let home = tempfile::tempdir().unwrap();
        let mut window = Conversation::sample_window(home.path());
        let mut guest =
            Conversation::sample_computer("card", "Studio", home.path(), Conversation::default());
        let (chunks, rx) = mpsc::channel();
        let (tx, progress) = mpsc::channel();
        guest.download = Some(pending_download(chunks, progress));
        window.relay.sample_computer(guest);
        window.return_local();
        window.product.host.visible = true;
        tx.send(Ok(Progress::Next(6, 6, "same".into()))).unwrap();
        window.update_computers(cpui::Waker::new(|| {}));
        assert!(matches!(rx.try_recv(), Ok(Ok(Value::Null))));
        tx.send(Ok(Progress::Saved)).unwrap();
        window.update_computers(cpui::Waker::new(|| {}));
        let mut driver = crate::test_driver::Driver::new(View(window));
        driver.frame();
        driver.frame();
        let label = format!("{} · output.zip", crate::file_links::reveal_label());
        driver.node(Role::Button, &label);
        driver.click(Role::Button, assets::t("download.dismiss"));
        driver.frame();
        assert!(
            !driver
                .nodes()
                .iter()
                .any(|(_, n)| n.label() == Some(&label))
        );
    }

    #[test]
    fn cancel_beats_the_final_write_and_closing_the_card_keeps_the_transfer_alive() {
        use cpui::accesskit::Role;
        let mut driver = crate::test_driver::Driver::new(View(Conversation::default()));
        for background in [false, true] {
            let (chunks, rx) = mpsc::channel();
            let (tx, progress) = mpsc::channel();
            driver.app.0.download = Some(pending_download(chunks, progress));
            driver.frame();
            driver.frame();
            driver.key(cpui::Key::Escape);
            assert!(driver.app.0.download.is_some());
            assert!(
                !driver
                    .nodes()
                    .iter()
                    .any(|(_, node)| node.role() == Role::Dialog)
            );
            if background {
                driver.click(Role::Button, assets::t("download.hide"));
                driver.frame();
                assert!(driver.app.0.download_card_key().is_none());
                tx.send(Ok(Progress::Next(3, 6, "same".into()))).unwrap();
                driver.app.0.advance_download();
                assert_eq!(driver.app.0.download.as_ref().unwrap().request.offset, 3);
            } else {
                let button = driver.node(Role::Button, assets::t("common.cancel"));
                driver.ctx.input.pointer = Some(crate::test_driver::center(&button));
                driver.ctx.input.pressed = true;
                driver.ctx.input.down = true;
                driver.frame();
            }
            tx.send(Ok(Progress::Next(6, 6, "same".into()))).unwrap();
            if background {
                driver.app.0.advance_download();
                assert!(matches!(rx.try_recv(), Ok(Ok(Value::Null))));
                driver.app.0.disconnect_download();
                tx.send(Ok(Progress::Saved)).unwrap();
                driver.app.0.advance_download();
                assert_eq!(
                    driver.app.0.saved_download.as_ref().unwrap().destination,
                    Path::new("output.zip")
                );
                driver.frame();
                driver.frame();
                driver.click(Role::Button, assets::t("download.dismiss"));
                assert!(driver.app.0.saved_download.is_none());
            } else {
                driver.ctx.input.released = true;
                driver.ctx.input.down = false;
                driver.frame();
                assert!(matches!(
                    rx.try_recv(),
                    Err(mpsc::TryRecvError::Disconnected)
                ));
            }
            assert!(driver.app.0.download.is_none());
        }
    }

    #[test]
    fn download_limits_decoded_chunks_and_writes_only_the_short_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.zip");
        let limit = MAX_CHUNK_BYTES as usize;
        let mut data = vec![0x55; limit + 1];
        data[limit] = 0xaa;
        let chunk = |offset: usize, bytes: &[u8]| {
            Ok(serde_json::json!({
                "snapshot": "same", "offset": offset, "sizeBytes": data.len(),
                "base64": STANDARD.encode(bytes)
            }))
        };

        // A full chunk and one byte more have the same encoded length.
        let (tx, rx) = mpsc::channel();
        tx.send(chunk(0, &data)).unwrap();
        tx.send(Ok(Value::Null)).unwrap();
        assert!(receive(&path, rx, |_| true).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let (tx, rx) = mpsc::channel();
        tx.send(chunk(0, &data[..limit])).unwrap();
        tx.send(chunk(limit, &data[limit..])).unwrap();
        tx.send(Ok(Value::Null)).unwrap();
        receive(&path, rx, |_| true).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), data);
    }

    #[test]
    fn cancelled_changed_and_existing_downloads_leave_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.zip");
        let chunk = |offset, stamp| {
            Ok(
                serde_json::json!({"snapshot":stamp, "offset":offset, "sizeBytes":6, "base64":"YWJj"}),
            )
        };
        for changed in [false, true] {
            let (tx, rx) = mpsc::channel();
            tx.send(chunk(0, "a")).unwrap();
            if changed {
                tx.send(chunk(3, "b")).unwrap();
            }
            drop(tx);
            assert_eq!(receive(&path, rx, |_| true).is_err(), changed);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
        std::fs::write(&path, b"original").unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(chunk(0, "a")).unwrap();
        tx.send(chunk(3, "a")).unwrap();
        tx.send(Ok(Value::Null)).unwrap();
        assert!(receive(&path, rx, |_| true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
    }
}

fn receive(
    destination: &std::path::Path,
    chunks: mpsc::Receiver<Result<Value, String>>,
    next: impl Fn(Progress) -> bool,
) -> anyhow::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(
        destination
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Invalid destination"))?,
    )?;
    let mut offset = 0;
    let mut snapshot = None;
    let mut buffer = Vec::new();
    while let Ok(chunk) = chunks.recv() {
        let part: WorkspaceDownloadResult =
            serde_json::from_value(chunk.map_err(anyhow::Error::msg)?)?;
        anyhow::ensure!(
            part.offset == offset && !part.snapshot.is_empty(),
            "Invalid download offset or snapshot"
        );
        let version = snapshot.get_or_insert_with(|| (part.snapshot.clone(), part.size_bytes));
        anyhow::ensure!(
            version.0 == part.snapshot && version.1 == part.size_bytes,
            "Remote file changed during download"
        );
        // Limit decoded bytes per workspace.downloadFile, including the last padded quartet.
        if offset == 0 {
            buffer.resize(part.size_bytes.min(MAX_CHUNK_BYTES) as usize, 0);
        }
        let len = STANDARD
            .decode_slice(part.base64, &mut buffer)
            .map_err(|e| anyhow::anyhow!("Invalid download chunk: {e}"))?;
        offset = offset
            .checked_add(len as u64)
            .ok_or_else(|| anyhow::anyhow!("Invalid download length"))?;
        anyhow::ensure!(
            offset <= part.size_bytes && (len != 0 || offset == part.size_bytes),
            "Invalid download length"
        );
        temp.write_all(&buffer[..len])?;
        if offset == part.size_bytes {
            temp.as_file().sync_all()?;
            // The receiver is gone if the user cancelled while the last chunk was written.
            if next(Progress::Next(offset, part.size_bytes, part.snapshot))
                && matches!(chunks.recv(), Ok(Ok(Value::Null)))
            {
                temp.persist_noclobber(destination)?;
                next(Progress::Saved);
            }
            break;
        }
        if !next(Progress::Next(offset, part.size_bytes, part.snapshot)) {
            break;
        }
    }
    Ok(())
}

impl Conversation {
    pub(crate) fn disconnect_download(&mut self) {
        // Once acknowledged, the final write belongs entirely to the receiving computer.
        if self
            .download
            .as_ref()
            .and_then(|d| d.transfer.as_ref())
            .is_none_or(|job| job.id != 0)
        {
            self.download = None;
        }
    }

    pub(crate) fn download_label(&self) -> &'static str {
        match assets::language(&self.product.prefs) {
            "zh" => "下载到本机",
            "zh-Hant" => "下載到本機",
            "en" => "Download to this computer",
            _ => assets::t("voice.download"),
        }
    }

    pub(crate) fn download_file(&mut self, ui: &mut Ui<'_>, cwd: &str, path: &str) {
        if let Some(job) = self
            .download
            .as_mut()
            .and_then(|download| download.transfer.as_mut())
        {
            job.hidden = false;
            ui.request_repaint();
            return;
        }
        if self.download.is_some() || !self.product.connected {
            return;
        }
        let name = path.rsplit(['/', '\\']).next().unwrap_or("");
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains(':')
            || name.chars().any(char::is_control)
        {
            self.report("Invalid download name".into());
            return;
        }
        let key = uuid::Uuid::new_v4();
        ui.show_file_dialog(
            (SAVE, key),
            FileDialog::save_file()
                .title(self.download_label())
                .file_name(name),
        );
        self.download = Some(Download {
            key,
            request: WorkspaceDownloadParams {
                cwd: cwd.into(),
                path: path.into(),
                offset: 0,
                snapshot: None,
            },
            transfer: None,
        });
    }

    pub(crate) fn download_reply(&mut self, id: u64, value: Result<Value, String>) {
        if let Some(job) = self.download.as_ref().and_then(|d| d.transfer.as_ref())
            && job.id == id
        {
            let _ = job.chunks.send(value);
        }
    }

    fn download_card_key(&self) -> Option<uuid::Uuid> {
        if let Some(saved) = &self.saved_download {
            return Some(saved.key);
        }
        let download = self.download.as_ref()?;
        (!download.transfer.as_ref()?.hidden).then_some(download.key)
    }

    fn download_card(&mut self, ui: &mut Ui<'_>) {
        let Some(key) = self.download_card_key() else {
            return;
        };
        let theme = ui.theme();
        ui.key(("download", key), |ui| {
            ui.column()
                .w_fill()
                .gap(10)
                .p(12)
                .rounded(12)
                .border(1, theme.border)
                .bg(theme.surface)
                .shadow_md()
                .children(|ui| {
                    if let Some(saved) = &mut self.saved_download {
                        if saved.card(ui) {
                            self.saved_download = None;
                            ui.request_repaint();
                        }
                    } else if let Some(download) = &mut self.download
                        && let Some(job) = &mut download.transfer
                        && progress_card(ui, job, download.request.offset)
                    {
                        self.download = None;
                        ui.request_repaint();
                    }
                });
        });
    }

    pub(crate) fn download_ui(&mut self, ui: &mut Ui<'_>) {
        self.start_download(ui);
        #[cfg(windows)]
        let others = self.relay.computers.as_ref().map_or(0, |computers| {
            computers
                .guests
                .values()
                .filter(|view| view.download_card_key().is_some())
                .count()
        });
        #[cfg(not(windows))]
        let others = 0;
        let count = others + usize::from(self.download_card_key().is_some());
        #[cfg(windows)]
        {
            self.download_bounds = None;
        }
        if count > 0 {
            let (width, height) = ui.window_size();
            let card_width = (width - 32.).clamp(1., 350.);
            let right = width - 16.;
            let bottom = self
                .composer_bounds
                .filter(|r| r.right() > right - card_width && !ui.overlay_covers(*r))
                .map_or(height - 16., |r| r.y - 6.);
            let anchor = cpui::Rect::new(right, bottom, 0., 0.);
            let place = cpui::Place::Anchored {
                anchor,
                side: cpui::Side::Top,
                align: cpui::Align::End,
            };
            let mut cards = |ui: &mut Ui<'_>| {
                self.download_card(ui);
                #[cfg(windows)]
                if let Some(computers) = &mut self.relay.computers {
                    for view in computers.guests.values_mut() {
                        view.download_card(ui);
                    }
                }
            };
            let (_, frame) = ui
                .overlay(place)
                .w(card_width)
                .gap(8)
                .children_with_response(|ui| {
                    if count > 1 {
                        ui.scroll()
                            .w_fill()
                            .max_h((height * 0.4).min(bottom - 12.).max(96.))
                            .gap(8)
                            .children(cards);
                    } else {
                        cards(ui);
                    }
                });
            #[cfg(windows)]
            {
                self.download_bounds = Some(frame.rect());
            }
            if frame.rect().h <= 0. {
                ui.request_repaint();
            }
        }
        // A cancel click must win over the receiver's request to publish the final chunk.
        if self.advance_download() {
            ui.request_repaint();
        }
    }

    fn start_download(&mut self, ui: &mut Ui<'_>) {
        if let Some(picker) = self.download.as_ref().filter(|d| d.transfer.is_none())
            && let Some(outcome) = ui.file_dialog_outcome((SAVE, picker.key))
        {
            let mut download = self.download.take().unwrap();
            let destination = match outcome {
                FileDialogOutcome::Chosen([path]) => path.clone(),
                FileDialogOutcome::Cancelled => return,
                _ => {
                    self.report("Could not open the save dialog".into());
                    return;
                }
            };
            let (chunks, rx) = mpsc::channel();
            let (tx, progress) = mpsc::channel();
            let wake = ui.waker();
            let save = destination.clone();
            let spawn = std::thread::Builder::new()
                .name("arco-download".into())
                .spawn(move || {
                    let task = receive(&save, rx, |update| {
                        let active = tx.send(Ok(update)).is_ok();
                        wake.wake();
                        active
                    });
                    if let Err(error) = task {
                        let _ = tx.send(Err(error.to_string()));
                        wake.wake();
                    }
                });
            if let Err(e) = spawn {
                self.report(e.to_string());
                return;
            }
            self.rpc(
                "workspace.downloadFile",
                serde_json::json!(download.request),
                Pending::Download,
            );
            download.transfer = Some(Transfer {
                id: self.product.next,
                size: 0,
                destination,
                hidden: false,
                chunks,
                progress,
            });
            self.saved_download = None;
            self.download = Some(download);
        }
    }

    pub(crate) fn advance_download(&mut self) -> bool {
        let Some(download) = &mut self.download else {
            return false;
        };
        let Some(job) = &mut download.transfer else {
            return false;
        };
        let result = match job.progress.try_recv() {
            Ok(Ok(Progress::Next(offset, size, snapshot))) => {
                download.request.offset = offset;
                download.request.snapshot = Some(snapshot);
                job.size = size;
                if offset == size {
                    job.id = 0;
                    let _ = job.chunks.send(Ok(Value::Null));
                } else {
                    job.id = self.product.next + 1;
                    let request = serde_json::json!(download.request);
                    self.rpc("workspace.downloadFile", request, Pending::Download);
                }
                return true;
            }
            Ok(Ok(Progress::Saved)) => Ok(Saved {
                key: download.key,
                destination: std::mem::take(&mut job.destination),
                reveal: Reveal::Ready,
            }),
            Ok(Err(err)) => Err(err),
            Err(mpsc::TryRecvError::Disconnected) => Err("Download interrupted".into()),
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        self.download = None;
        match result {
            Ok(saved) => self.saved_download = Some(saved),
            Err(error) => self.report(error),
        }
        true
    }

    #[cfg(windows)]
    pub(crate) fn abandon_save_picker(&mut self) {
        if self.download.as_ref().is_some_and(|d| d.transfer.is_none()) {
            self.download = None;
            self.report("Download cancelled before choosing a destination.".into());
        }
    }
}
