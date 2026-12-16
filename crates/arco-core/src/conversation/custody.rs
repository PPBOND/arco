//! Publish blobs before references and collect them only from the serialized writer.
use crate::{bad_request, internal};
use arco_agent_api::Result;
use arco_proto::ContentBlock;
use rusqlite::{Connection, params};
pub(super) const BODY_LIMIT: usize = 64 * 1024 * 1024;
pub(super) const STORE_LIMIT: usize = 256 * 1024 * 1024;
const INLINE_CUSTODY: usize = 32 * 1024;

pub(super) fn custody_dir(db: &Connection) -> Option<std::path::PathBuf> {
    db.path()
        .filter(|p| !p.is_empty())
        .map(|path| std::path::Path::new(path).with_extension("custody"))
}
fn blob_name(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn body_bytes(blocks: &[ContentBlock]) -> Result<Vec<u8>> {
    let mut total = 0usize;
    for block in blocks {
        let size = match block {
            ContentBlock::Text { text } => text.len(),
            ContentBlock::Image { data, uri, .. } => {
                data.as_ref().map_or(0, String::len) + uri.as_ref().map_or(0, String::len)
            }
            ContentBlock::File { path, .. } => path.len(),
        };
        total = total.saturating_add(size);
        if total > BODY_LIMIT {
            return Err(bad_request(
                "Message exceeds local recovery storage capacity",
            ));
        }
    }
    let bytes = serde_json::to_vec(blocks).map_err(internal)?;
    if bytes.len() > BODY_LIMIT {
        return Err(bad_request(
            "Message exceeds local recovery storage capacity",
        ));
    }
    Ok(bytes)
}

/// Inline small drafts. Large payloads are synced before the SQLite reference can commit.
/// The single ledger writer serializes quota checks and publication of shared blobs.
pub(super) fn stage_body(
    db: &Connection,
    owner: String,
    root: &str,
    body: Vec<u8>,
) -> Result<Vec<u8>> {
    use std::io::Write;
    let (total,local):(usize,usize)=db.query_row(
        "SELECT (SELECT bytes FROM staged_size WHERE root=''),coalesce((SELECT bytes FROM staged_size WHERE root=?),0)",[root],
        |r|Ok((r.get(0)?,r.get(1)?))).map_err(internal)?;
    if body.len() > BODY_LIMIT.saturating_sub(local)
        || body.len() > STORE_LIMIT.saturating_sub(total)
    {
        return Err(bad_request(
            "Recovery storage full. Review held messages before sending.",
        ));
    }
    let file = custody_dir(db).filter(|_| body.len() > INLINE_CUSTODY);
    let hash = file.as_ref().map(|_| crate::sha256_hex(&body));
    db.execute(
        "INSERT INTO staged(owner,root,bytes,hash) VALUES(?,?,?,?)",
        params![owner, root, body.len(), hash],
    )
    .map_err(internal)?;
    let (Some(dir), Some(hash)) = (file, hash) else {
        return Ok(body);
    };
    std::fs::create_dir_all(&dir).map_err(internal)?;
    if std::fs::symlink_metadata(&dir)
        .map_err(internal)?
        .file_type()
        .is_symlink()
    {
        return Err(internal("Invalid recovery directory"));
    }
    let path = dir.join(&hash);
    if path.try_exists().map_err(internal)? {
        if read_body(db, format!("blob:{hash}").into_bytes())? != body {
            return Err(internal("Recovery data mismatch"));
        }
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(&dir).map_err(internal)?;
        temp.write_all(&body).map_err(internal)?;
        temp.as_file().sync_all().map_err(internal)?;
        temp.persist_noclobber(&path).map_err(internal)?;
        #[cfg(unix)]
        std::fs::File::open(&dir)
            .and_then(|d| d.sync_all())
            .map_err(internal)?;
    }
    Ok(format!("blob:{hash}").into_bytes())
}
pub(super) fn read_body(db: &Connection, body: Vec<u8>) -> Result<Vec<u8>> {
    let Some(key) = body.strip_prefix(b"blob:") else {
        return Ok(body);
    };
    let hash = std::str::from_utf8(key).map_err(internal)?;
    if !blob_name(hash) {
        return Err(internal("Invalid recovery identifier"));
    }
    let dir = custody_dir(db).ok_or_else(|| internal("Missing recovery store"))?;
    let path = dir.join(hash);
    let meta = std::fs::symlink_metadata(&path).map_err(internal)?;
    if !meta.is_file()
        || meta.len() > BODY_LIMIT as u64
        || std::fs::symlink_metadata(&dir)
            .map_err(internal)?
            .file_type()
            .is_symlink()
    {
        return Err(internal("Invalid recovery data"));
    }
    let bytes = std::fs::read(path).map_err(internal)?;
    if crate::sha256_hex(&bytes) != hash {
        return Err(internal("Recovery digest mismatch"));
    }
    Ok(bytes)
}
pub(super) fn reap_blobs(db: &Connection, startup: bool) -> rusqlite::Result<()> {
    if !startup
        && !db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM retired_blob)")?
            .query_row([], |r| r.get::<_, bool>(0))?
    {
        return Ok(());
    }
    let Some(dir) = custody_dir(db) else {
        return Ok(());
    };
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    if startup && let Ok(files) = std::fs::read_dir(&dir) {
        for f in files.flatten() {
            let key = f.file_name().to_string_lossy().to_string();
            if blob_name(&key)
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM staged WHERE hash=?)",
                    [&key],
                    |row| row.get::<_, bool>(0),
                )?
            {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    let mut q = db.prepare("SELECT hash FROM retired_blob LIMIT 8")?;
    let keys = q
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for key in keys {
        if blob_name(&key)
            && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM staged WHERE hash=?)",
                [&key],
                |r| r.get::<_, bool>(0),
            )?
            && let Err(e) = std::fs::remove_file(dir.join(&key))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            continue;
        }
        db.execute("DELETE FROM retired_blob WHERE hash=?", [&key])?;
    }
    Ok(())
}
