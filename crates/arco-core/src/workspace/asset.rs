//! The files a previewed HTML page loads: the page itself and its styles, scripts, images, fonts
//! and data. The page's own scripts receive these bytes, so every caller, the desktop included,
//! is held to the page's folder, common web file types and the private-file guard.
use super::*;
use arco_proto::rpc::WorkspaceAssetResult;
use std::io::{Seek, SeekFrom};

/// The most one response carries. The client asks again from where the last chunk ended.
pub(super) const ASSET_CHUNK: u64 = 2 * 1024 * 1024;
/// The largest file served at all.
pub(super) const ASSET_LIMIT: u64 = 64 * 1024 * 1024;

/// Up to [`ASSET_CHUNK`] bytes from `offset` of the file at `raw`, a path relative to `root`,
/// the folder of the previewed page. `private` is checked against the file actually opened,
/// before any of it is read.
pub(crate) fn read_asset(
    root: &Path,
    raw: &str,
    offset: u64,
    private: &Private,
) -> Result<WorkspaceAssetResult> {
    let chunk = read_asset_bytes(root, raw, offset, private)?;
    Ok(WorkspaceAssetResult {
        mime_type: chunk.mime_type,
        base64: STANDARD.encode(chunk.data),
        size_bytes: chunk.size_bytes,
    })
}

pub(crate) fn read_asset_bytes(
    root: &Path,
    raw: &str,
    offset: u64,
    private: &Private,
) -> Result<arco_relay_channel::packet::Asset> {
    let root = files::directory(root)?;
    let path = relative_path(raw)?;
    if raw.split(std::path::is_separator).any(hidden) || !valid_preview_path(&path) {
        return Err(bad_request("Invalid asset path"));
    }
    let mime_type = asset_type(&path).ok_or_else(unsupported_asset)?;
    let (mut file, metadata, resolved) = open_preview_file(&root.join(&path), Some(&root))?;
    private.check(&resolved)?;
    // The file opened passes the same rules as its name, so neither a link nor another
    // spelling, such as a Windows short name, reaches a hidden file or another type.
    let opened = resolved.strip_prefix(&root).map_err(internal)?;
    if opened.iter().any(|part| hidden(&part.to_string_lossy())) {
        return Err(bad_request("Invalid asset path"));
    }
    asset_type(opened).ok_or_else(unsupported_asset)?;

    let size_bytes = metadata.len();
    if size_bytes > ASSET_LIMIT {
        return Err(bad_request("Asset exceeds the 64 MiB limit"));
    }
    let wanted = size_bytes.saturating_sub(offset).min(ASSET_CHUNK);
    let mut data = Vec::with_capacity(wanted as usize + mime_type.len() + 18);
    if wanted > 0 {
        file.seek(SeekFrom::Start(offset)).map_err(internal)?;
        file.take(wanted).read_to_end(&mut data).map_err(internal)?;
    }
    // A file cut short since it was opened ends where the read stopped, so a client that asks
    // again from `offset` plus the bytes it got until it reaches `size_bytes` always finishes.
    let size_bytes = if (data.len() as u64) < wanted {
        offset + data.len() as u64
    } else {
        size_bytes
    };
    Ok(arco_relay_channel::packet::Asset {
        mime_type: mime_type.into(),
        data,
        size_bytes,
    })
}

/// A name the page may not ask for: `.`, `..` and hidden files and folders such as `.git`,
/// `.ssh` or `.env`.
fn hidden(part: &str) -> bool {
    part.starts_with('.')
}

fn unsupported_asset() -> arco_agent_api::AgentError {
    bad_request("Unsupported asset type")
}

/// The content type of a file a page may load, by its extension in any case.
fn asset_type(path: &Path) -> Option<&'static str> {
    Some(match file_extension(path).as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" | "log" | "md" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "tsv" => "text/tab-separated-values; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "pdf" => "application/pdf",
        _ => return None,
    })
}
