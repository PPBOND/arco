use super::*;

impl Capture {
    pub(super) fn append(&mut self, bytes: &[u8], limit: usize) {
        let available = limit.saturating_sub(self.data.len()).min(bytes.len());
        self.data.extend_from_slice(&bytes[..available]);
        self.binary |= bytes.contains(&0);
        self.truncated |= available < bytes.len();
    }

    pub(super) fn line(&self) -> &str {
        std::str::from_utf8(&self.data)
            .unwrap_or_default()
            .trim_end_matches(['\n', '\r'])
    }

    pub(super) fn text(self, truncated: &mut bool) -> String {
        // Finish any UTF-8 character crossing the cap before replacing invalid sequences.
        let prefix = &self.data[..self.data.len().min(TEXT_LIMIT + 3)];
        let mut text = String::from_utf8_lossy(prefix).into_owned();
        *truncated |= self.truncated || text.len() > TEXT_LIMIT;
        text.truncate(text.floor_char_boundary(TEXT_LIMIT));
        text
    }
}

pub(super) async fn capture_async(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
) -> io::Result<Capture> {
    let mut result = Capture::default();
    let mut chunk = [0; 8192];
    loop {
        let count = reader.read(&mut chunk).await?;
        if count == 0 {
            return Ok(result);
        }
        result.append(&chunk[..count], limit);
    }
}

pub(super) fn read_diff_file(root: &Path, path: &Path, limit: usize) -> Result<Option<Capture>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(internal(error)),
    };
    if !metadata.is_file() {
        return Err(bad_request("Expected a regular file"));
    }
    let (file, _, _) = open_preview_file(path, Some(root))?;
    let mut data = Capture::default();
    file.take(limit as u64 + 1)
        .read_to_end(&mut data.data)
        .map_err(internal)?;
    data.truncated = data.data.len() > limit;
    data.binary = data.data.contains(&0);
    Ok(Some(data))
}

/// Where `path` (relative to the work tree `root`) really is, refused when links lead outside the
/// work tree or into Git metadata.
pub(crate) fn work_tree_file(root: &Path, path: &Path) -> Result<PathBuf> {
    let full_path = contained_path(root, path)?;
    if full_path.strip_prefix(root).is_ok_and(has_git_component) {
        return Err(bad_request("Git metadata is outside the work tree files"));
    }
    Ok(full_path)
}

/// The `review.snapshot` that `read_file` reports for a text file holding `data`.
pub(crate) fn text_snapshot(data: &[u8]) -> Option<String> {
    let data = &data[..data.len().min(TEXT_LIMIT + 1)];
    let (text, truncated) = text_preview(data)?;
    Some(review::file_snapshot(text, truncated).snapshot)
}

pub(super) fn has_git_component(path: &Path) -> bool {
    path.iter().any(|part| part.eq_ignore_ascii_case(".git"))
}
