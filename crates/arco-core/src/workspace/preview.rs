use super::*;

/// The refusal a paired device gets for what stays on the host. Clients match its start.
pub(crate) const PRIVATE_FILE: &str = "This file stays private to the host";

pub(crate) fn read_file(
    cwd: Option<&Path>,
    raw: &str,
    remote: bool,
) -> Result<WorkspaceFileResult> {
    if remote && cwd.is_none() {
        return Err(bad_request("File preview requires a workspace directory"));
    }
    preview(cwd, raw, remote, None)
}

/// A preview for a paired device, which reads like the desktop: a path relative to `cwd`, or
/// any absolute path when there is none. `private` is checked against the file actually
/// opened, before reading it, so no link or other spelling of its path reaches it.
pub(crate) fn read_shared(
    cwd: Option<&Path>,
    raw: &str,
    private: &Private,
) -> Result<WorkspaceFileResult> {
    preview(cwd, raw, cwd.is_some(), Some(private))
}

/// What a paired device never reads, although it may preview anything else on the host:
/// Arco's own state, which holds the desktop's token, and the sign-ins of agents and SSH.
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

    pub(super) fn check(&self, resolved: &Path) -> Result<()> {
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

fn preview(
    cwd: Option<&Path>,
    raw: &str,
    relative: bool,
    private: Option<&Private>,
) -> Result<WorkspaceFileResult> {
    let relative = if relative {
        Some(relative_path(raw)?)
    } else {
        None
    };
    let path = match &relative {
        Some(path) => path.clone(),
        None => expand_tilde(raw)?,
    };
    if !valid_preview_path(&path) {
        return Err(bad_request("Invalid file preview path"));
    }
    let target = match cwd {
        Some(cwd) => cwd.join(path),
        None if path.is_absolute() => path,
        None => return Err(bad_request("File preview requires a workspace directory")),
    };
    let (file, metadata, resolved) = open_preview_file(&target, cwd)?;
    if let Some(private) = private {
        private.check(&resolved)?;
    }

    let extension = file_extension(&target);
    let image = image_format(&extension);
    let local = private.is_none() && relative.is_none();
    let limit = if image.is_some() && local {
        LOCAL_IMAGE_LIMIT
    } else if image.is_some() {
        IMAGE_LIMIT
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
    let content = if let Some(format) = image {
        if local {
            local_image_content(&data, size_bytes, format)
        } else {
            image_content(&data, size_bytes, format)
        }
    } else {
        text_preview(&data, &extension)
    };
    let (path, resolved_path) = match (cwd, relative) {
        (Some(cwd), Some(relative)) => (
            preview_relative(&relative),
            preview_relative(resolved.strip_prefix(cwd).map_err(internal)?),
        ),
        _ => (raw.into(), resolved.to_string_lossy().into_owned()),
    };
    let review = review::file_snapshot(&content);
    Ok(WorkspaceFileResult {
        path,
        resolved_path,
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
        }
    } else {
        unsupported("Binary file cannot be previewed")
    }
}

// Large local screenshots are decoded on the blocking reader and reduced
// before crossing the RPC boundary. Paired clients retain the original limit.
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
            return image_content(&bytes, bytes.len() as u64, image_format("png").unwrap());
        }
    }
    unsupported("Cannot fit the image into a preview")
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
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut decoder = reader();
    decoder.limits(limits);
    decoder.decode().map_err(|_| "Cannot decode the image")
}

pub(crate) fn read_inline_image(cwd: &Path, raw: &str) -> Result<FilePreviewContent> {
    let (file, format, size) = inline_file(cwd, raw)?;
    if size > LOCAL_IMAGE_LIMIT as u64 {
        return Ok(unsupported("Local image exceeds 64 MiB"));
    }
    let mut data = Vec::new();
    file.take(LOCAL_IMAGE_LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(internal)?;
    Ok(local_image_content(&data, data.len() as u64, format))
}

/// Only these sizes can be downscaled by the local preview reader.
pub fn may_be_reduced(size: (u32, u32)) -> bool {
    PREVIEW_EDGES.contains(&size.0.max(size.1))
}

/// Native viewer only. Keep the preview if the file changed or became inaccessible.
pub fn original_for_preview(
    cwd: &Path,
    raw: &str,
    size: (u32, u32),
    rgba: &[u8],
) -> Option<image::RgbaImage> {
    let edge = size.0.max(size.1);
    if !may_be_reduced(size) {
        return None;
    }
    let (file, format, len) = inline_file(cwd, raw).ok()?;
    if !(IMAGE_LIMIT as u64 + 1..=LOCAL_IMAGE_LIMIT as u64).contains(&len) {
        return None;
    }
    let mut data = Vec::with_capacity(len as usize);
    file.take(len + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 != len {
        return None;
    }
    let decoded = decode_local(&data, format).ok()?;
    drop(data);
    if decoded.width().max(decoded.height()) <= edge {
        return None;
    }
    let check = reduced_image(&decoded, edge);
    if check.dimensions() != size || check.as_raw() != rgba {
        return None;
    }
    drop(check);
    Some(decoded.into_rgba8())
}

fn inline_file(cwd: &Path, raw: &str) -> Result<(fs::File, ImageFormat, u64)> {
    // This RPC is desktop-only. Resolve local agent output outside the project
    // without granting general file reads or following a link to another volume.
    if raw.is_empty() || raw.starts_with('\\') || raw.starts_with("//") || raw.contains("://") {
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

pub(super) fn text_preview(data: &[u8], extension: &str) -> FilePreviewContent {
    let binary = || unsupported("Binary file cannot be previewed");
    let truncated = data.len() > TEXT_LIMIT;
    if data
        .iter()
        .any(|byte| *byte < b' ' && !matches!(byte, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return binary();
    }
    let text = match std::str::from_utf8(data) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).expect("validated UTF-8 prefix")
        }
        Err(_) => return binary(),
    };
    let mut end = text.len().min(TEXT_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let language = match extension {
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
    };
    FilePreviewContent::Text {
        text: text[..end].into(),
        language: language.map(str::to_owned),
        truncated,
    }
}

pub(super) fn unsupported(reason: &str) -> FilePreviewContent {
    FilePreviewContent::Unsupported {
        reason: reason.into(),
    }
}
