use super::*;
use arco_agent_api::WireLog;
use std::fmt::Write as _;
use std::io::{Seek, SeekFrom};

/// Arco's own log never takes more room than this.
const CORE_LOG: usize = 256 * 1024;

/// What the file of a conversation's raw log holds, so that a save writes only what is new.
#[derive(Default)]
pub(crate) struct RawSave {
    /// The session that wrote it. One that was replaced never writes over a newer one.
    pub generation: u64,
    file: Option<RawFile>,
}

struct RawFile {
    /// Where the log goes on.
    cursor: String,
    bytes: u64,
    /// The part that was written in one piece.
    whole: u64,
    /// The log can have dropped some of these in the meantime.
    entries: usize,
}

impl RawFile {
    fn add(&mut self, path: &Path, entries: &[RawEntry]) -> io::Result<()> {
        let mut file = OpenOptions::new().write(true).open(path)?;
        if file.metadata()?.len() != self.bytes {
            return Err(io::Error::other("the file changed"));
        }
        if entries.is_empty() {
            return Ok(());
        }
        let mut lines = Vec::new();
        write_entries(&mut lines, entries)?;
        file.seek(SeekFrom::End(0))?;
        if let Err(error) = file.write_all(&lines).and_then(|()| file.sync_data()) {
            let _ = file.set_len(self.bytes);
            return Err(error);
        }
        self.bytes += lines.len() as u64;
        self.entries += entries.len();
        Ok(())
    }
}

fn write_entries(output: &mut impl Write, entries: &[RawEntry]) -> io::Result<()> {
    for entry in entries {
        serde_json::to_writer(&mut *output, entry)?;
        output.write_all(b"\n")?;
    }
    Ok(())
}

impl Home {
    pub(crate) fn read_raw(&self, thread_id: &str) -> Result<Vec<RawEntry>> {
        let path = self.raw_path(thread_id);
        let mut file = match File::open(path) {
            Ok(file) => BufReader::new(file),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(internal(error)),
        };
        let mut entries = Vec::new();
        let mut line = Vec::new();
        while file.read_until(b'\n', &mut line).map_err(internal)? > 0 {
            // Arco or the computer can stop while lines are added, which costs only the last one.
            entries.extend(serde_json::from_slice::<RawEntry>(&line).ok());
            line.clear();
        }
        Ok(entries)
    }

    /// Brings a saved log up to date. While the session runs, new entries are added at the end of
    /// the file, which then also holds some that the log has dropped. They leave it when they take
    /// as much room as the rest, and when the session ends.
    pub(crate) fn save_raw(
        &self,
        thread_id: &str,
        log: &WireLog,
        saved: &mut RawSave,
        end: bool,
    ) -> Result<()> {
        let path = self.raw_path(thread_id);
        let file = saved.file.take();
        let cursor = file.as_ref().map(|file| file.cursor.as_str());
        let mut page = log.read_page(cursor, usize::MAX);
        if let Some(mut file) = file.filter(|_| page.append) {
            let dropped = file.entries + page.entries.len() > page.retained;
            let full = end || file.bytes >= file.whole.saturating_mul(2);
            if !(dropped && full) && file.add(&path, &page.entries).is_ok() {
                file.cursor = page.cursor;
                saved.file = Some(file);
                return Ok(());
            }
            page = log.read_page(None, usize::MAX);
        }
        if page.entries.is_empty() {
            return Ok(());
        }
        let bytes = self.replace_raw(&path, &page.entries)?;
        saved.file = Some(RawFile {
            cursor: page.cursor,
            bytes,
            whole: bytes,
            entries: page.entries.len(),
        });
        Ok(())
    }

    pub fn write_raw(&self, thread_id: &str, entries: &[RawEntry]) -> Result<()> {
        if !entries.is_empty() {
            self.replace_raw(&self.raw_path(thread_id), entries)?;
        }
        Ok(())
    }

    fn replace_raw(&self, path: &Path, entries: &[RawEntry]) -> Result<u64> {
        let mut bytes = 0;
        atomic(path, |file| {
            let mut writer = BufWriter::new(file);
            write_entries(&mut writer, entries)?;
            writer.flush()?;
            bytes = writer.get_ref().metadata()?.len();
            Ok(())
        })?;
        Ok(bytes)
    }

    pub(crate) fn remove_raw(&self, thread_id: &str) -> Result<()> {
        match fs::remove_file(self.raw_path(thread_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(internal(error)),
        }
    }

    fn raw_path(&self, thread_id: &str) -> PathBuf {
        self.root
            .join("raw")
            .join(format!("{}.jsonl", crate::sha256_hex(thread_id.as_bytes())))
    }

    pub(crate) fn log(&self, message: &str) {
        let _guard = self.log_lock.lock().unwrap();
        // Allow up to 20 bytes for the timestamp, a space and a newline.
        let mut line = String::with_capacity(CORE_LOG.min(message.len() + 22));
        write!(line, "{} ", now()).unwrap();
        let room = CORE_LOG - line.len() - 1;
        if message.len() > room {
            line.push_str(&message[..message.floor_char_boundary(room - 3)]);
            line.push_str("...");
        } else {
            line.push_str(message);
        }
        line.push('\n');
        let _ = add_line(&self.root.join("logs/core.log"), line.as_bytes());
    }
}

/// Adds a line. When there is no room for it, the oldest quarter of the file goes at once, so that
/// few lines cost more than themselves.
fn add_line(path: &Path, line: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(internal)?;
    let length = file.metadata().map_err(internal)?.len();
    if length + line.len() as u64 <= CORE_LOG as u64 {
        return file.write_all(line).map_err(internal);
    }
    let room = (CORE_LOG / 4 * 3).saturating_sub(line.len()) as u64;
    let mut kept = Vec::new();
    file.seek(SeekFrom::Start(length.saturating_sub(room)))
        .and_then(|_| file.take(room).read_to_end(&mut kept))
        .map_err(internal)?;
    let from = kept
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(kept.len(), |end| end + 1);
    atomic(path, |file| {
        file.write_all(&kept[from..])?;
        file.write_all(line)
    })
}

#[cfg(test)]
#[path = "logs/tests.rs"]
mod tests;
