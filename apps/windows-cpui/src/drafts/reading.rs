use super::*;

pub(super) fn record(root: &Path, name: &str) -> Result<File, String> {
    let path = root.join(name);
    let metadata = path.symlink_metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES as u64 {
        return Err("A saved draft is not a regular file or exceeds the supported size.".into());
    }
    let mut file: File =
        serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
            .map_err(|error| format!("Saved draft could not be read: {error}"))?;
    if !matches!(file.version, 1 | 2) || !filename(&file.key).eq_ignore_ascii_case(name) {
        return Err(
            "A saved draft has an unsupported version or a mismatched conversation key.".into(),
        );
    }
    // Check the receipt before indexing its JSON mutably or preserving it for a later write.
    if let Some(attempt) = &file.draft.attempt
        && !Conversation::valid_attempt(attempt, &file.key)
    {
        return Err("A saved send receipt has an invalid owner or message ID.".into());
    }
    read_images(root, &mut file.draft)?;
    Ok(file)
}

pub(super) fn read_images(root: &Path, draft: &mut Saved) -> Result<(), String> {
    let dir = root.join(IMAGE_DIR);
    for block in &mut draft.attachments {
        let ContentBlock::Image { data, uri, .. } = block else {
            continue;
        };
        let blob = if let Some(inline) = data.as_ref() {
            Blob::new(inline.clone())
        } else if let Some(hash) = uri.as_deref().and_then(|uri| uri.strip_prefix(IMAGE_REF)) {
            let blob = read_blob(&dir, hash)?;
            *data = Some(blob.data.clone());
            *uri = None;
            blob
        } else {
            continue;
        };
        draft.images.push(blob);
    }
    if let Some(parts) = draft
        .attempt
        .as_mut()
        .and_then(|attempt| Arc::make_mut(attempt).params["content"].as_array_mut())
    {
        for part in parts.iter_mut().filter(|part| part["type"] == "image") {
            if let Some(hash) = part["uri"]
                .as_str()
                .and_then(|uri| uri.strip_prefix(IMAGE_REF))
            {
                let blob = read_blob(&dir, hash)?;
                part.as_object_mut().unwrap().remove("uri");
                part["data"] = blob.data.clone().into();
                draft.transaction_images.push(blob);
            }
        }
    }
    for edit in &mut draft.queued_edits {
        for block in &mut edit.content {
            if let ContentBlock::Image { data, uri, .. } = block
                && let Some(hash) = uri.as_deref().and_then(|uri| uri.strip_prefix(IMAGE_REF))
            {
                let blob = read_blob(&dir, hash)?;
                *data = Some(blob.data.clone());
                *uri = None;
                draft.transaction_images.push(blob);
            }
        }
    }
    Ok(())
}

pub(super) fn read_blob(dir: &Path, hash: &str) -> Result<Arc<Blob>, String> {
    directory(dir)?;
    let damaged = || "A saved draft image is missing or damaged.".to_string();
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(damaged());
    }
    let path = dir.join(format!("{hash}.b64"));
    let metadata = path.symlink_metadata().map_err(|_| damaged())?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES as u64 {
        return Err(damaged());
    }
    let data = String::from_utf8(fs::read(path).map_err(|_| damaged())?).map_err(|_| damaged())?;
    let blob = Blob::new(data);
    if blob.hash() != hash {
        return Err(damaged());
    }
    Ok(blob)
}

pub(super) fn image_hashes(draft: &Saved) -> Vec<String> {
    draft
        .images
        .iter()
        .chain(&draft.transaction_images)
        .filter_map(|blob| blob.hash.get().cloned())
        .collect()
}

pub(super) fn collect_images(root: &Path, journal: &Journal) {
    let dir = root.join(IMAGE_DIR);
    if !journal.blocked.is_empty() || directory(&dir).is_err() {
        return;
    }
    let live: BTreeSet<&str> = journal
        .images
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(hash) = name.to_str().and_then(|name| name.strip_suffix(".b64"))
            && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !live.contains(hash)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(super) fn read_last_thread(root: &Path) -> Option<String> {
    let path = root.join(LAST_THREAD);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    let id = fs::read_to_string(path).ok()?;
    let (agent, native) = id.split_once(':')?;
    (!agent.is_empty() && !native.is_empty() && !id.chars().any(char::is_control)).then_some(id)
}

pub(super) fn save_last_thread(root: &Path, id: &str) -> Result<(), String> {
    directory(root)?;
    let path = root.join(LAST_THREAD);
    if id.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    directory(root)?;
    write_atomic(root, &path, 0, |output| output.write_all(id.as_bytes()))
}

fn read_marker<T: serde::de::DeserializeOwned>(root: &Path, name: &str) -> Option<T> {
    let path = root.join(name);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub(super) fn save_split(root: &Path, layout: Option<&crate::split::Layout>) -> Result<(), String> {
    save_marker(root, SPLIT, layout)
}

pub(super) fn save_marker<T: serde::Serialize>(
    root: &Path,
    name: &str,
    value: Option<&T>,
) -> Result<(), String> {
    directory(root)?;
    let path = root.join(name);
    let Some(value) = value else {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    };
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    directory(root)?;
    let text = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    write_atomic(root, &path, 0, |output| output.write_all(&text))
}

pub(super) fn load(root: &Path) -> Result<Load, String> {
    directory(root)?;
    let mut loaded = Load::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(loaded),
        Err(error) => return Err(error.to_string()),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == LAST_THREAD {
            loaded.last_thread = read_last_thread(root).unwrap_or_default();
            continue;
        }
        if name == SPLIT {
            loaded.split = read_marker(root, SPLIT);
            continue;
        }
        if name == PLACES {
            loaded.places = read_marker(root, PLACES).unwrap_or_default();
            continue;
        }
        if name.len() != 69
            || !name.to_ascii_lowercase().ends_with(".json")
            || !name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
        {
            continue;
        }
        match record(root, &name) {
            Ok(file) => {
                loaded.drafts.insert(file.key, file.draft);
            }
            Err(error) => {
                loaded.blocked.insert(name.to_ascii_lowercase(), error);
            }
        }
    }
    Ok(loaded)
}
