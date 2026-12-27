//! One outstanding request and one temporary file per receiving computer view.
use crate::{Conversation, application::Pending, assets};
use arco_proto::rpc::{WorkspaceDownloadParams, WorkspaceDownloadResult};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cpui::{FileDialog, FileDialogOutcome, Ui};
use serde_json::Value;
use std::{io::Write, path::PathBuf, sync::mpsc};

const SAVE: &str = "remote-save";
const PROGRESS: &str = "remote-download";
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
    chunks: mpsc::Sender<Result<Value, String>>,
    progress: mpsc::Receiver<Result<Progress, String>>,
}

enum Progress {
    Next(u64, u64, String),
    Saved,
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
    #[test]
    fn escape_beats_final_write_and_background_transfer_keeps_advancing() {
        let mut driver = crate::test_driver::Driver::new(View(Conversation::default()));
        for background in [false, true] {
            let (chunks, rx) = mpsc::channel();
            let (tx, progress) = mpsc::channel();
            driver.app.0.download = Some(Download {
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
                    destination: "output.zip".into(),
                    chunks,
                    progress,
                }),
            });
            driver.frame();
            driver.frame();
            if background {
                tx.send(Ok(Progress::Next(3, 6, "same".into()))).unwrap();
                driver.app.0.advance_download(None);
                assert_eq!(driver.app.0.download.as_ref().unwrap().request.offset, 3);
            }
            tx.send(Ok(Progress::Next(6, 6, "same".into()))).unwrap();
            if background {
                driver.app.0.advance_download(None);
                assert!(matches!(rx.try_recv(), Ok(Ok(Value::Null))));
                tx.send(Ok(Progress::Saved)).unwrap();
                driver.app.0.advance_download(None);
                assert_eq!(driver.app.0.saved_download.as_deref(), Some("output.zip"));
                assert_ne!(driver.app.0.status, "output.zip");
                driver.frame();
                assert!(driver.app.0.saved_download.is_none());
            } else {
                driver.key(cpui::Key::Escape);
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
    pub(crate) fn download_label(&self) -> &'static str {
        match assets::language(&self.product.prefs) {
            "zh" => "下载到本机",
            "zh-Hant" => "下載到本機",
            "en" => "Download to this computer",
            _ => assets::t("voice.download"),
        }
    }

    pub(crate) fn download_file(&mut self, ui: &mut Ui<'_>, cwd: &str, path: &str) {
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

    pub(crate) fn download_ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(path) = self.saved_download.take() {
            ui.toast(&path).success();
        }
        let Some(mut download) = self.download.take() else {
            return;
        };
        let key = (PROGRESS, download.key);
        if download.transfer.is_none() {
            let Some(outcome) = ui.file_dialog_outcome((SAVE, download.key)) else {
                self.download = Some(download);
                return;
            };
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
                chunks,
                progress,
            });
        }
        if !ui.is_dialog_open(key) {
            ui.open_dialog(key);
        }
        let job = download.transfer.as_ref().unwrap();
        let mut cancel = false;
        ui.dialog(key)
            .title(self.download_label())
            .w(420)
            .children(|ui| {
                ui.text(job.destination.display()).text_sm().w_fill();
                if job.size > 0 {
                    let fraction = download.request.offset as f64 / job.size as f64;
                    ui.progress(fraction).w_fill();
                    ui.text(format!("{:.1}%", fraction * 100.))
                        .text_sm()
                        .muted();
                } else {
                    crate::activity::loading(ui, 16.);
                }
                cancel = ui
                    .button(assets::t("common.cancel"))
                    .disabled(job.id == 0)
                    .clicked();
            });
        // Decide cancellation before acknowledging the final write, including Escape this frame.
        if job.id != 0 && (cancel || ui.dialog_dismissed(key)) {
            ui.close_dialog(key);
            return;
        }
        self.download = Some(download);
        self.advance_download(Some(ui));
    }

    pub(crate) fn advance_download(&mut self, ui: Option<&mut Ui<'_>>) {
        let Some(download) = &mut self.download else {
            return;
        };
        let Some(job) = &mut download.transfer else {
            return;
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
                return;
            }
            Ok(Ok(Progress::Saved)) => Ok(job.destination.display().to_string()),
            Ok(Err(err)) => Err(err),
            Err(mpsc::TryRecvError::Disconnected) => Err("Download interrupted".into()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        let key = (PROGRESS, download.key);
        self.download = None;
        if let Some(ui) = ui {
            ui.close_dialog(key);
            if let Ok(path) = &result {
                ui.toast(path).success();
                return;
            }
        }
        match result {
            // A hidden computer has no toast surface until its next frame.
            Ok(path) => self.saved_download = Some(path),
            Err(error) => self.report(error),
        }
    }

    #[cfg(windows)]
    pub(crate) fn hide_download(&mut self, ui: &mut Ui<'_>) {
        if let Some(download) = &self.download {
            ui.close_dialog((PROGRESS, download.key));
            if download.transfer.is_none() {
                self.download = None;
                self.report("Download cancelled before choosing a destination.".into());
            }
        }
    }
}
