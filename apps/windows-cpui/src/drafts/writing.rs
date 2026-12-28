use super::*;

/// Writes one record and returns the stored images it references.
pub(super) fn save(
    root: &Path,
    key: &str,
    draft: &Saved,
    serial: u64,
) -> Result<Vec<String>, String> {
    directory(root)?;
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    directory(root)?;
    let path = root.join(filename(key));
    let empty = draft.target.is_none()
        && draft.child_model.is_none()
        && draft.text.is_empty()
        && draft.attachments.is_empty()
        && draft.reviews.is_empty()
        && draft.replies.is_empty()
        && draft.attempt.is_none()
        && draft.queued_edits.is_empty();
    if empty {
        match fs::remove_file(path) {
            Ok(()) => return Ok(Vec::new()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.to_string()),
        }
    }
    let dir = root.join(IMAGE_DIR);
    let (attachments, mut hashes) = store_images(&dir, draft, serial)?;
    // Restored version-one intents may still carry inline images. Only copy their
    // transaction fields here, never the restored composer attachment bodies.
    let mut stored;
    let resolve_images = draft.attempt.as_ref().is_some_and(|attempt| {
        !attempt.image_slots.is_empty()
            || attempt.params["content"].as_array().is_some_and(|parts| {
                parts
                    .iter()
                    .any(|part| part["type"] == "image" && part["data"].is_string())
            })
    });
    let draft = if resolve_images || !draft.queued_edits.is_empty() {
        stored = Saved {
            child_model: draft.child_model.clone(),
            target: draft.target.clone(),
            text: draft.text.clone(),
            mentioned: draft.mentioned.clone(),
            reviews: draft.reviews.clone(),
            replies: draft.replies.clone(),
            attempt: draft.attempt.clone(),
            queued_edits: draft.queued_edits.clone(),
            ..Default::default()
        };
        let mut images = draft.transaction_images.clone();
        if resolve_images && let Some(attempt) = &mut stored.attempt {
            let attempt = Arc::make_mut(attempt);
            // Hash on the draft worker, never in the input or paint handler.
            for (index, blob) in &attempt.image_slots {
                attempt.params["content"][*index]["uri"] =
                    format!("{IMAGE_REF}{}", blob.hash()).into();
            }
            compact_attempt(attempt, &mut images);
        }
        for edit in &mut stored.queued_edits {
            compact_edit(edit, &mut images);
        }
        for blob in images {
            let hash = blob.hash();
            if !hashes.iter().any(|stored| stored == hash) {
                write_blob(&dir, hash, &blob.data, serial)?;
                hashes.push(hash.into());
            }
        }
        &stored
    } else {
        draft
    };
    persist_draft(root, path, serial, key, draft, attachments)?;
    Ok(hashes)
}

fn persist_draft(
    root: &Path,
    path: PathBuf,
    serial: u64,
    key: &str,
    draft: &crate::drafts::Saved,
    attachments: Vec<arco_proto::ContentBlock>,
) -> Result<(), String> {
    write_atomic(root, &path, serial, |output| {
        serde_json::to_writer(
            &mut Limited {
                inner: output,
                remaining: MAX_RECORD_BYTES,
            },
            &FileRef {
                version: 2,
                key,
                draft: DraftRef { draft, attachments },
            },
        )
        .map_err(std::io::Error::other)
    })?;
    Ok(())
}

pub(super) fn store_images(
    dir: &Path,
    draft: &Saved,
    serial: u64,
) -> Result<(Vec<ContentBlock>, Vec<String>), String> {
    let mut shared = draft.images.iter();
    let mut hashes = Vec::new();
    let mut blocks = Vec::with_capacity(draft.attachments.len());
    for block in &draft.attachments {
        let ContentBlock::Image {
            mime_type,
            data,
            uri,
        } = block
        else {
            blocks.push(block.clone());
            continue;
        };
        let (data, hash) = match (data, uri) {
            (Some(data), _) => (data.as_str(), digest(data)),
            (None, None) => {
                let blob = shared
                    .next()
                    .ok_or_else(|| "A draft image lost its data.".to_string())?;
                (blob.data.as_str(), blob.hash().to_owned())
            }
            (None, Some(_)) => {
                blocks.push(block.clone());
                continue;
            }
        };
        write_blob(dir, &hash, data, serial)?;
        blocks.push(ContentBlock::Image {
            mime_type: mime_type.clone(),
            data: None,
            uri: Some(format!("{IMAGE_REF}{hash}")),
        });
        hashes.push(hash);
    }
    Ok((blocks, hashes))
}

pub(super) fn write_blob(dir: &Path, hash: &str, data: &str, serial: u64) -> Result<(), String> {
    if data.len() > MAX_RECORD_BYTES {
        return Err("A draft image exceeds the supported size.".into());
    }
    directory(dir)?;
    let path = dir.join(format!("{hash}.b64"));
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() == data.len() as u64 => return Ok(()),
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err("A saved draft image is not a regular file.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    directory(dir)?;
    write_atomic(dir, &path, serial, |output| {
        output.write_all(data.as_bytes())
    })
}

pub(super) fn write_atomic(
    dir: &Path,
    path: &Path,
    serial: u64,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<(), String> {
    let temp = dir.join(format!(
        ".draft-{}-{serial}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut created = false;
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&temp)?;
        created = true;
        write(&mut output)?;
        output.flush()?;
        output.sync_all()?;
        drop(output);
        replace(&temp, path)
    })()
    .map_err(|error: std::io::Error| error.to_string());
    if result.is_err() && created {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(windows)]
pub(super) fn move_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "A draft path contains a NUL",
        ));
    }
    let path = std::path::absolute(path)?;
    let wide: Vec<_> = path.as_os_str().encode_wide().collect();
    let prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "A draft path has no absolute Windows prefix",
            ));
        }
    };
    let mut normalized = match prefix {
        Prefix::Verbatim(_)
        | Prefix::VerbatimDisk(_)
        | Prefix::VerbatimUNC(_, _)
        | Prefix::DeviceNS(_) => wide,
        Prefix::UNC(_, _) => {
            let mut result: Vec<_> = r"\\?\UNC\".encode_utf16().collect();
            result.extend_from_slice(&wide[2..]);
            result
        }
        Prefix::Disk(_) => {
            let mut result: Vec<_> = r"\\?\".encode_utf16().collect();
            result.extend_from_slice(&wide);
            result
        }
    };
    normalized.push(0);
    Ok(normalized)
}

#[cfg(windows)]
pub(super) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from = move_path(from)?;
    let to = move_path(to)?;
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 1 | 8) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
pub(super) fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}
