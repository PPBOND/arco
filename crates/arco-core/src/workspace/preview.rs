use super::*;
use image::ImageDecoder as _;

/// What a previewed page is told about a file that it may not have.
pub(super) const PRIVATE_FILE: &str = "This file stays private to the host";

/// A file as `raw` names it: by its place, or inside `cwd`.
pub(crate) fn read_file(cwd: Option<&Path>, raw: &str) -> Result<WorkspaceFileResult> {
    read_preview(cwd, raw, None, None)
}

/// What the scripts of a previewed page never read, although its user may: Arco's own state, which
/// holds the desktop's token, and the sign-ins of agents and SSH.
pub(crate) struct Private {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Private {
    /// Resolves each path once per request. A path that does not exist protects nothing.
    pub(crate) fn new(dirs: Vec<PathBuf>, sign_ins: Vec<PathBuf>) -> Self {
        let resolve = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
            paths
                .into_iter()
                .filter_map(|path| fs::canonicalize(path).ok().map(files::display_path))
                .collect()
        };
        Self {
            dirs: resolve(dirs),
            files: resolve(sign_ins),
        }
    }

    pub(crate) fn check(&self, resolved: &Path) -> Result<()> {
        if self.dirs.iter().any(|dir| resolved.starts_with(dir))
            || self.files.iter().any(|file| file == resolved)
        {
            return Err(arco_agent_api::AgentError::new(
                arco_proto::rpc::ErrorCode::Unauthorized,
                PRIVATE_FILE,
            ));
        }
        Ok(())
    }
}

/// Whether `raw` names where a file is, such as `D:\report\index.html` or `~/notes.md`,
/// rather than a path inside the workspace.
pub(crate) fn names_location(raw: &str) -> bool {
    expand_tilde(raw).is_ok_and(|path| path.is_absolute())
}

/// The path of the file `raw` names relative to `cwd`, when it is inside by resolved location.
pub(crate) fn inside(cwd: &Path, raw: &str) -> Option<String> {
    let resolved = fs::canonicalize(expand_tilde(raw).ok()?)
        .ok()
        .map(files::display_path)?;
    let relative = resolved.strip_prefix(cwd).ok()?;
    (!relative.as_os_str().is_empty()).then(|| preview_relative(relative))
}

pub(crate) fn read_preview(
    cwd: Option<&Path>,
    raw: &str,
    edge: Option<u32>,
    known_snapshot: Option<&str>,
) -> Result<WorkspaceFileResult> {
    let path = expand_tilde(raw)?;
    if !valid_preview_path(&path) {
        return Err(bad_request("Invalid file preview path"));
    }
    let target = match cwd {
        Some(cwd) => cwd.join(path),
        None if path.is_absolute() => path,
        None => return Err(bad_request("File preview requires a workspace directory")),
    };
    let (file, metadata, resolved) = open_preview_file(&target, cwd)?;

    let extension = file_extension(&target);
    let image = image_format(&extension);
    let limit = if image.is_some() {
        LOCAL_IMAGE_LIMIT
    } else {
        TEXT_LIMIT
    };
    let mut data = Vec::new();
    if image.is_none() || metadata.len() <= limit as u64 {
        file.take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(internal)?;
    }
    let size_bytes = metadata.len().max(data.len() as u64);
    let (content, review) = if let Some(format) = image {
        let content = match edge {
            Some(edge) => scaled_image(&data, size_bytes, format, edge),
            None => local_image_content(&data, size_bytes, format),
        };
        (content, None)
    } else if let Some((text, truncated)) = text_preview(&data) {
        // Fingerprint the validated slice before allocating a copy for the reply.
        let mut review = review::file_snapshot(text, truncated);
        review.text_omitted = !text.is_empty() && known_snapshot == Some(review.snapshot.as_str());
        let content = FilePreviewContent::Text {
            text: if review.text_omitted {
                String::new()
            } else {
                text.to_owned()
            },
            language: language(&extension),
            truncated,
        };
        (content, Some(review))
    } else {
        (unsupported("Binary file cannot be previewed"), None)
    };
    Ok(WorkspaceFileResult {
        path: raw.into(),
        resolved_path: resolved.to_string_lossy().into_owned(),
        size_bytes,
        content,
        review,
    })
}

pub(super) fn file_extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub(super) fn image_format(extension: &str) -> Option<ImageFormat> {
    match extension {
        "png" => Some(("image/png", b"\x89PNG\r\n\x1a\n".as_slice())),
        "jpg" | "jpeg" => Some(("image/jpeg", b"\xff\xd8\xff".as_slice())),
        "webp" => Some(("image/webp", b"RIFF".as_slice())),
        "gif" => Some(("image/gif", b"GIF".as_slice())),
        _ => None,
    }
}

pub(super) fn image_content(
    data: &[u8],
    size_bytes: u64,
    (mime_type, magic): ImageFormat,
) -> FilePreviewContent {
    if size_bytes > IMAGE_LIMIT as u64 {
        return unsupported("Image exceeds 4 MB preview limit");
    }
    if data.starts_with(magic)
        && match mime_type {
            "image/webp" => data.get(8..12) == Some(b"WEBP"),
            "image/gif" => data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a"),
            _ => true,
        }
    {
        FilePreviewContent::Image {
            mime_type: mime_type.into(),
            base64: STANDARD.encode(data),
            full_size: None,
        }
    } else {
        unsupported("Binary file cannot be previewed")
    }
}

// Large screenshots are decoded on the blocking reader and reduced before
// crossing the RPC boundary.
const LOCAL_IMAGE_LIMIT: usize = 64 * 1024 * 1024;
const PREVIEW_EDGES: [u32; 3] = [2048, 1280, 640];

fn local_image_content(data: &[u8], size: u64, format: ImageFormat) -> FilePreviewContent {
    if size <= IMAGE_LIMIT as u64 {
        return image_content(data, size, format);
    }
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return unsupported("Local image exceeds 64 MiB");
    }
    let decoded = match decode_local(data, format) {
        Ok(image) => image,
        Err(reason) => return unsupported(reason),
    };
    for edge in PREVIEW_EDGES {
        let preview = reduced_image(&decoded, edge);
        let mut bytes = io::Cursor::new(Vec::new());
        if image::DynamicImage::ImageRgba8(preview)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .is_err()
        {
            return unsupported("Cannot encode the image preview");
        }
        let bytes = bytes.into_inner();
        if bytes.len() <= IMAGE_LIMIT {
            return FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: STANDARD.encode(bytes),
                full_size: Some((decoded.width(), decoded.height())),
            };
        }
    }
    unsupported("Cannot fit the image into a preview")
}

/// Decoding a photo takes hundreds of megabytes, and a gallery asks for many at once.
pub(crate) async fn scaling() -> Result<tokio::sync::SemaphorePermit<'static>> {
    static SCALING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    SCALING.acquire().await.map_err(internal)
}

/// A copy at no more than `edge` pixels on its longest side: a JPEG, or a PNG where the image is
/// transparent. A file that is no larger than its copy stays as it is.
fn scaled_image(data: &[u8], size: u64, format: ImageFormat, edge: u32) -> FilePreviewContent {
    /// From here on an animation plays, and a copy would stop it.
    const PLAYS: u32 = 512;
    let edge = edge.clamp(16, 4096);
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return unsupported("Image exceeds 64 MiB");
    }
    let sendable = size <= IMAGE_LIMIT as u64;
    if format.0 == "image/gif" && edge >= PLAYS && sendable {
        return image_content(data, size, format);
    }
    let decoded = match decode_local(data, format) {
        Ok(image) => image,
        Err(reason) => return unsupported(reason),
    };
    let smaller = PREVIEW_EDGES.into_iter().filter(|smaller| *smaller < edge);
    for edge in std::iter::once(edge).chain(smaller) {
        let Some((mime, bytes)) = small_copy(&decoded, edge) else {
            return unsupported("Cannot encode the image preview");
        };
        if sendable && data.len() <= bytes.len() {
            return image_content(data, size, format);
        }
        if bytes.len() <= IMAGE_LIMIT {
            return FilePreviewContent::Image {
                mime_type: mime.into(),
                base64: STANDARD.encode(bytes),
                full_size: Some((decoded.width(), decoded.height())),
            };
        }
    }
    unsupported("Cannot fit the image into a preview")
}

fn small_copy(decoded: &image::DynamicImage, edge: u32) -> Option<(&'static str, Vec<u8>)> {
    const QUALITY: u8 = 85;
    let longest = decoded.width().max(decoded.height());
    // Averaging whole pixels is fast, but leaves steps in text unless many of them share one.
    let scaled = if longest <= edge {
        decoded.to_rgba8()
    } else if longest / edge >= 3 {
        reduced_image(decoded, edge)
    } else {
        decoded
            .resize(edge, edge, image::imageops::FilterType::Triangle)
            .into_rgba8()
    };
    let mut bytes = io::Cursor::new(Vec::new());
    let opaque = scaled.pixels().all(|pixel| pixel[3] == u8::MAX);
    let scaled = image::DynamicImage::ImageRgba8(scaled);
    let mime = if opaque {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, QUALITY);
        scaled.into_rgb8().write_with_encoder(encoder).ok()?;
        "image/jpeg"
    } else {
        scaled.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        "image/png"
    };
    Some((mime, bytes.into_inner()))
}

/// An image that a conversation embeds, with the limits and the size of a file preview.
pub(crate) fn embedded_image(
    mime: &str,
    base64: &str,
    edge: Option<u32>,
) -> Result<FilePreviewContent> {
    let format = mime
        .strip_prefix("image/")
        .and_then(image_format)
        .ok_or_else(|| bad_request("Expected a raster image"))?;
    let data = STANDARD
        .decode(base64)
        .map_err(|_| bad_request("Invalid image data"))?;
    let size = data.len() as u64;
    Ok(match edge {
        Some(edge) => scaled_image(&data, size, format, edge),
        None => local_image_content(&data, size, format),
    })
}

fn reduced_image(decoded: &image::DynamicImage, edge: u32) -> image::RgbaImage {
    decoded
        .thumbnail(edge.min(decoded.width()), edge.min(decoded.height()))
        .into_rgba8()
}

fn decode_local(
    data: &[u8],
    format: ImageFormat,
) -> std::result::Result<image::DynamicImage, &'static str> {
    let kind = image::ImageFormat::from_mime_type(format.0).ok_or("Unsupported image format")?;
    let reader = || image::ImageReader::with_format(io::Cursor::new(data), kind);
    let Ok((width, height)) = reader().into_dimensions() else {
        return Err("Invalid image header");
    };
    if u64::from(width) * u64::from(height) > 64_000_000 || width.max(height) > 32768 {
        return Err("Image dimensions exceed the preview limit");
    }
    const MEMORY: u64 = 256 * 1024 * 1024;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MEMORY);
    let mut reader = reader();
    reader.limits(limits);
    let failed = |_| "Cannot decode the image";
    let mut decoder = reader.into_decoder().map_err(failed)?;
    if decoder.total_bytes() > MEMORY {
        return Err("Image dimensions exceed the preview limit");
    }
    // A phone saves a photo as the sensor saw it, with a note on how to turn it. A copy has no
    // such note.
    let turn = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(failed)?;
    decoded.apply_orientation(turn);
    Ok(decoded)
}

#[cfg(test)]
pub(crate) fn read_inline_image(cwd: &Path, raw: &str) -> Result<FilePreviewContent> {
    inline_image(cwd, raw, None)
}

/// An inline image at no more than `edge` pixels on its longest side.
pub(crate) fn inline_image(cwd: &Path, raw: &str, edge: Option<u32>) -> Result<FilePreviewContent> {
    let (file, format, size) = inline_file(cwd, raw)?;
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return Ok(unsupported("Local image exceeds 64 MiB"));
    }
    let mut data = Vec::new();
    file.take(LOCAL_IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(internal)?;
    let size = data.len() as u64;
    Ok(match edge {
        Some(edge) => scaled_image(&data, size, format, edge),
        None => local_image_content(&data, size, format),
    })
}

/// A picture on this computer for the native viewer, which shows every pixel of it.
pub enum LocalPicture {
    Still(image::RgbaImage),
    /// The bytes of a GIF, which plays.
    Animation(Vec<u8>),
}

/// Opens a picture past the size limits of a preview. `named_by_tool` follows links, as the file
/// preview does. A reply can name any path, so the links in one of its paths are refused.
pub fn local_picture(cwd: &Path, raw: &str, named_by_tool: bool) -> Option<LocalPicture> {
    let (file, format, size) = if named_by_tool {
        let path = expand_tilde(raw)
            .ok()
            .filter(|path| valid_preview_path(path))?;
        let target = cwd.join(path);
        let format = image_format(&file_extension(&target))?;
        let (file, metadata, _) = open_preview_file(&target, None).ok()?;
        (file, format, metadata.len())
    } else {
        inline_file(cwd, raw).ok()?
    };
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return None;
    }
    let mut data = Vec::with_capacity(size as usize);
    file.take(LOCAL_IMAGE_LIMIT as u64)
        .read_to_end(&mut data)
        .ok()?;
    if format.0 == "image/gif" {
        return Some(LocalPicture::Animation(data));
    }
    let decoded = decode_local(&data, format).ok()?;
    Some(LocalPicture::Still(decoded.into_rgba8()))
}

/// How many pictures one request measures.
pub(crate) const MEASURED: usize = 64;
/// The header of a picture ends well before this. A photo can carry a small copy of itself and a
/// color profile in front of its size.
const HEAD: usize = 256 * 1024;

/// The width and height of a picture, from its first bytes. With `turned`, as a photo is meant to be
/// looked at rather than as it is stored.
fn header_size(data: &[u8], mime: &str, turned: bool) -> Option<(u32, u32)> {
    use image::metadata::Orientation as O;
    let kind = image::ImageFormat::from_mime_type(mime)?;
    let reader = image::ImageReader::with_format(io::Cursor::new(data), kind);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let sideways = turned
        && matches!(
            decoder.orientation(),
            Ok(O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH)
        );
    Some(if sideways {
        (height, width)
    } else {
        (width, height)
    })
}

/// The width and height of a picture that a message embeds. `data` can be just its start.
pub fn embedded_size(mime: &str, data: &[u8]) -> Option<(u32, u32)> {
    header_size(data, mime, false)
}

/// The width and height that `inline_image`, or `read_preview` for a client that shows `copies`,
/// shows a picture in. Reads no more of the file than it takes.
pub(crate) fn image_size(cwd: &Path, raw: &str, copies: bool) -> Option<(u32, u32)> {
    let (mut file, (mime, _), size) = if copies {
        let path = expand_tilde(raw).ok().filter(|_| !names_network(raw))?;
        let target = valid_preview_path(&path).then(|| cwd.join(&path))?;
        let format = image_format(&file_extension(&target))?;
        let (file, metadata, _) = open_preview_file(&target, None).ok()?;
        (file, format, metadata.len())
    } else {
        inline_file(cwd, raw).ok()?
    };
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return None;
    }
    // A copy is turned the right way up. Bytes that are sent as they are show what they hold.
    let turned = copies || size > IMAGE_LIMIT as u64;
    let mut data = Vec::with_capacity(HEAD.min(size as usize));
    (&mut file).take(HEAD as u64).read_to_end(&mut data).ok()?;
    header_size(&data, mime, turned).or_else(|| {
        let rest = (size as usize).checked_sub(HEAD)?;
        file.take(rest as u64).read_to_end(&mut data).ok()?;
        header_size(&data, mime, turned)
    })
}

/// Whether a path leads to another computer, which Arco never asks by itself.
fn names_network(raw: &str) -> bool {
    raw.starts_with('\\') || raw.starts_with("//") || raw.contains("://")
}

fn inline_file(cwd: &Path, raw: &str) -> Result<(fs::File, ImageFormat, u64)> {
    // Replies load their images without a click. Resolve local agent output outside the
    // project without following a link to another volume.
    if raw.is_empty() || names_network(raw) {
        return Err(bad_request("Expected a local image path"));
    }
    let path = expand_tilde(raw)?;
    if !path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        )
    {
        return Err(bad_request("Expected a local image path"));
    }
    let mut target = PathBuf::new();
    for part in files::display_path(cwd.to_owned()).join(path).components() {
        match part {
            Component::ParentDir => {
                if !target.pop() {
                    return Err(bad_request("Invalid image path"));
                }
            }
            Component::CurDir => {}
            part => target.push(part.as_os_str()),
        }
    }
    check_preview_target(&target, None)?;
    // The system temp directories on macOS are aliases under /private.
    #[cfg(target_os = "macos")]
    let target = if target.starts_with("/tmp") || target.starts_with("/var") {
        Path::new("/private").join(target.strip_prefix("/").unwrap())
    } else {
        target
    };
    let format = image_format(&file_extension(&target))
        .ok_or_else(|| bad_request("Expected a raster image"))?;
    let file = open_inline_image(&target).map_err(internal)?;
    let metadata = file.metadata().map_err(internal)?;
    if !metadata.is_file() {
        return Err(bad_request("Expected a regular file"));
    }
    Ok((file, format, metadata.len()))
}

#[cfg(windows)]
pub(super) fn open_inline_image(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, GetDriveTypeW,
    };

    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Image preview requires a local path without links",
        )
    };
    let mut components = path.components();
    let mut prefix = match components.next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)) => {
            PathBuf::from(prefix.as_os_str())
        }
        _ => return Err(denied()),
    };
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Err(denied());
    }
    prefix.push(r"\");
    let wide: Vec<_> = prefix.as_os_str().encode_wide().chain([0]).collect();
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;
    if !matches!(
        unsafe { GetDriveTypeW(wide.as_ptr()) },
        DRIVE_FIXED | DRIVE_RAMDISK
    ) {
        return Err(denied());
    }
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    // Keep verified parents open without write or delete sharing while descending.
    let mut parents = vec![options.open(&prefix)?];
    let mut components = components.peekable();
    while let Some(component) = components.next() {
        prefix.push(component.as_os_str());
        let file = options.open(&prefix)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
        if components.peek().is_none() {
            return Ok(file);
        }
        parents.push(file);
    }
    Err(denied())
}

#[cfg(unix)]
pub(super) fn open_inline_image(path: &Path) -> io::Result<fs::File> {
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    };

    let mut parent = fs::File::open("/")?;
    let mut parts = path
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .peekable();
    while let Some(part) = parts.next() {
        let name = std::ffi::CString::new(part.as_os_str().as_bytes())?;
        let directory = if parts.peek().is_some() {
            libc::O_DIRECTORY
        } else {
            0
        };
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | libc::O_NOCTTY
            | directory;
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        parent = unsafe { fs::File::from_raw_fd(fd) };
    }
    Ok(parent)
}

pub(super) fn open_preview_file(
    target: &Path,
    cwd: Option<&Path>,
) -> Result<(fs::File, fs::Metadata, PathBuf)> {
    let canonical = fs::canonicalize(target)
        .map(files::display_path)
        .map_err(|_| bad_request("File does not exist or cannot be opened"))?;
    check_preview_target(&canonical, cwd)?;
    if !canonical.is_file() {
        return Err(bad_request("Expected a regular file"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(&canonical).map_err(internal)?;
    let metadata = file.metadata().map_err(internal)?;
    if !metadata.is_file() {
        return Err(bad_request("Expected a regular file"));
    }
    let resolved = files::display_path(opened_file_path(&file).map_err(internal)?);
    check_preview_target(&resolved, cwd)?;
    Ok((file, metadata, resolved))
}

pub(crate) fn preview_relative(path: &Path) -> String {
    path.iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn valid_preview_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !has_git_component(path)
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Normal(name) => valid_preview_name(&name.to_string_lossy()),
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                matches!(
                    prefix.kind(),
                    std::path::Prefix::Disk(_) | std::path::Prefix::UNC(_, _)
                ) && !prefix.as_os_str().to_string_lossy().contains('\0')
            }
            _ => true,
        })
        && (!matches!(
            path.components().next(),
            Some(Component::Prefix(_)) | Some(Component::RootDir)
        ) || path.is_absolute())
}

#[cfg(not(windows))]
pub(super) fn valid_preview_name(name: &str) -> bool {
    !name.contains('\0')
}

#[cfg(windows)]
pub(super) fn valid_preview_name(name: &str) -> bool {
    if name.ends_with(['.', ' ']) || name.contains(['\0', ':', '<', '>', '"', '|', '?', '*']) {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub(super) fn check_preview_target(path: &Path, cwd: Option<&Path>) -> Result<()> {
    if !path.is_absolute() || !valid_preview_path(path) {
        return Err(bad_request("Invalid file preview path"));
    }
    if cwd.is_some_and(|cwd| !path.starts_with(cwd)) {
        return Err(bad_request("Path is outside the workspace"));
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn opened_file_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    let handle = file.as_raw_handle();
    let len = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut path = vec![0; len as usize];
    let count = unsafe { GetFinalPathNameByHandleW(handle, path.as_mut_ptr(), len, 0) };
    if count == 0 {
        return Err(io::Error::last_os_error());
    }
    if count >= len {
        return Err(io::Error::other("File path changed while opening"));
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..count as usize])))
}

#[cfg(target_os = "linux")]
pub(super) fn opened_file_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;

    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(target_os = "macos")]
pub(super) fn opened_file_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::{
        ffi::CStr,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };

    let mut path = [0 as libc::c_char; libc::MAXPATHLEN as usize];
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    let bytes = unsafe { CStr::from_ptr(path.as_ptr()) }.to_bytes();
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn opened_file_path(_file: &fs::File) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "File preview is unavailable on this platform",
    ))
}

pub(super) fn text_preview(data: &[u8]) -> Option<(&str, bool)> {
    let truncated = data.len() > TEXT_LIMIT;
    if data
        .iter()
        .any(|byte| *byte < b' ' && !matches!(byte, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return None;
    }
    let text = match std::str::from_utf8(data) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).expect("validated UTF-8 prefix")
        }
        Err(_) => return None,
    };
    let mut end = text.len().min(TEXT_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some((&text[..end], truncated))
}

fn language(extension: &str) -> Option<String> {
    match extension {
        "rs" => Some("rust"),
        "ts" | "tsx" | "mts" | "cts" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "json" | "jsonl" => Some("json"),
        "md" | "markdown" => Some("markdown"),
        "toml" => Some("toml"),
        "yml" | "yaml" => Some("yaml"),
        "py" => Some("python"),
        "css" => Some("css"),
        "html" | "htm" | "xml" | "svg" => Some("xml"),
        "sh" | "bash" | "zsh" => Some("bash"),
        "ps1" | "psm1" => Some("powershell"),
        "sql" => Some("sql"),
        "go" => Some("go"),
        "java" => Some("java"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "hpp" => Some("cpp"),
        _ => None,
    }
    .map(str::to_owned)
}

pub(super) fn unsupported(reason: &str) -> FilePreviewContent {
    FilePreviewContent::Unsupported {
        reason: reason.into(),
    }
}
