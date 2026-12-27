use super::*;

#[test]
fn large_local_tool_and_markdown_images_have_bounded_previews() {
    let root = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    let project = root.path().join("workspace");
    fs::create_dir(&project).unwrap();
    let image = root.path().join("pages-1-4.png");
    let mut original = Vec::new();
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let encoder = PngEncoder::new_with_quality(
        &mut original,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    );
    image::RgbaImage::new(2304, 512)
        .write_with_encoder(encoder)
        .unwrap();
    assert!(original.len() > IMAGE_LIMIT);
    fs::write(&image, &original).unwrap();
    let raw = image.to_str().unwrap();
    for content in [
        read_file(None, raw).unwrap().content,
        read_inline_image(&project, raw).unwrap(),
    ] {
        let FilePreviewContent::Image {
            mime_type, base64, ..
        } = content
        else {
            panic!("missing thumbnail")
        };
        assert_eq!(mime_type, "image/png");
        let bytes = STANDARD.decode(base64).unwrap();
        assert!(bytes.len() <= IMAGE_LIMIT);
        let preview = image::load_from_memory(&bytes).unwrap();
        assert_eq!(preview.width(), 2048);
    }
    for named_by_tool in [true, false] {
        let whole = local_picture(&project, raw, named_by_tool);
        assert!(matches!(whole, Some(LocalPicture::Still(image)) if image.width() == 2304));
        assert!(local_picture(&project, "missing.png", named_by_tool).is_none());
    }
    assert_eq!(fs::read(&image).unwrap(), original);
}

#[test]
fn the_size_of_a_picture_is_read_from_its_header_alone() {
    let root = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    let picture = image::RgbImage::from_fn(900, 700, |x, y| {
        image::Rgb([(x * y) as u8, (x * 7) as u8, (y * 5) as u8])
    });
    for name in ["a.png", "a.jpg", "a.webp", "a.gif"] {
        let file = root.path().join(name);
        picture.save(&file).unwrap();
        let shown = Some((900, 700));
        assert_eq!(image_size(root.path(), name, false), shown, "{name}");
        // What follows the header does not matter, so a large file costs no more than a small one.
        let data = fs::read(&file).unwrap();
        fs::write(&file, &data[..4096]).unwrap();
        assert_eq!(image_size(root.path(), name, false), shown, "{name}");
        let format = image_format(&file_extension(&file)).unwrap();
        assert_eq!(embedded_size(format.0, &data[..4096]), shown, "{name}");
    }
    fs::write(root.path().join("words.png"), "no picture at all").unwrap();
    assert_eq!(image_size(root.path(), "words.png", false), None);
}

#[test]
fn a_thumbnail_carries_only_the_size_that_is_shown() {
    let root = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    let photo = image::RgbaImage::from_fn(1536, 1024, |x, y| {
        let noise = (x * 31 + y * 17) as u8;
        image::Rgba([noise, (x / 6) as u8, (y / 4) as u8, 255])
    });
    let mut glass = photo.clone();
    glass.get_pixel_mut(5, 5)[3] = 0;
    for (name, picture) in [("photo.png", &photo), ("glass.png", &glass)] {
        picture.save(root.path().join(name)).unwrap();
    }
    let icon = image::RgbaImage::from_pixel(48, 32, image::Rgba([9, 8, 7, 255]));
    icon.save(root.path().join("icon.png")).unwrap();
    let content = |name: &str, edge: u32| {
        let path = root.path().join(name);
        read_preview(None, path.to_str().unwrap(), Some(edge), None)
            .unwrap()
            .content
    };
    let FilePreviewContent::Image {
        mime_type,
        base64,
        full_size,
    } = content("photo.png", 192)
    else {
        panic!("missing thumbnail")
    };
    assert_eq!(
        (mime_type.as_str(), full_size),
        ("image/jpeg", Some((1536, 1024)))
    );
    let bytes = STANDARD.decode(base64).unwrap();
    let shown = image::load_from_memory(&bytes).unwrap();
    assert_eq!((shown.width(), shown.height()), (192, 128));
    let whole = fs::metadata(root.path().join("photo.png")).unwrap().len();
    assert!(bytes.len() < 24 * 1024 && bytes.len() as u64 * 20 < whole);
    // Transparency survives, and a small picture is sent as it is.
    let FilePreviewContent::Image { mime_type, .. } = content("glass.png", 192) else {
        panic!("missing thumbnail")
    };
    assert_eq!(mime_type, "image/png");
    let original = fs::read(root.path().join("icon.png")).unwrap();
    assert_eq!(
        content("icon.png", 192),
        FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: STANDARD.encode(original),
            full_size: None,
        }
    );
    assert_eq!(
        inline_image(root.path(), "photo.png", Some(192)).unwrap(),
        content("photo.png", 192)
    );
    fs::write(root.path().join("broken.png"), b"\x89PNG\r\n\x1a\ndata").unwrap();
    assert!(matches!(
        content("broken.png", 192),
        FilePreviewContent::Unsupported { .. }
    ));
    // A photo that a phone saved on its side stands upright in the copy.
    let mut sideways = Vec::new();
    let lying = image::RgbImage::from_fn(640, 320, |x, _| image::Rgb([(x / 3) as u8, 90, 40]));
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut sideways, 90);
    lying.write_with_encoder(encoder).unwrap();
    let exif =
        b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    sideways.splice(2..2, exif.iter().copied());
    fs::write(root.path().join("phone.jpg"), &sideways).unwrap();
    let FilePreviewContent::Image {
        base64, full_size, ..
    } = content("phone.jpg", 96)
    else {
        panic!("missing thumbnail")
    };
    assert_eq!(full_size, Some((320, 640)));
    // The size known in front is that of the copy, and of the bytes where these are sent.
    let size = |name: &str, copies| image_size(root.path(), name, copies);
    assert_eq!(size("phone.jpg", true), full_size);
    assert_eq!(size("phone.jpg", false), Some((640, 320)));
    let upright = image::load_from_memory(&STANDARD.decode(base64).unwrap()).unwrap();
    assert_eq!((upright.width(), upright.height()), (48, 96));
    // A size changes nothing for a text file.
    fs::write(root.path().join("notes.md"), "words").unwrap();
    assert!(matches!(
        content("notes.md", 192),
        FilePreviewContent::Text { .. }
    ));
}

#[test]
fn inline_preview_accepts_local_images_outside_the_workspace_but_not_links() {
    // macOS spells the system temp directory through /var, a symlink.
    // Only the explicit link inside this fixture should fail O_NOFOLLOW.
    let root = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    fs::write(root.path().join("diagram.png"), b"\x89PNG\r\n\x1a\ndata").unwrap();
    assert!(matches!(
        read_inline_image(root.path(), "diagram.png").unwrap(),
        FilePreviewContent::Image { .. }
    ));
    assert!(read_inline_image(root.path(), "https://example.org/photo.jpg").is_err());
    assert!(read_inline_image(root.path(), "//host/share/photo.jpg").is_err());
    assert!(read_inline_image(root.path(), "document.svg").is_err());

    let nested = root.path().join("nested");
    fs::create_dir(&nested).unwrap();
    let photo = root.path().join("AGY result.jpg");
    fs::write(&photo, b"\xff\xd8\xff\xe0data").unwrap();
    for path in ["../AGY result.jpg", photo.to_str().unwrap()] {
        assert!(matches!(
            read_inline_image(&nested, path).unwrap(),
            FilePreviewContent::Image { .. }
        ));
    }
    fs::write(&photo, b"not an image").unwrap();
    assert!(matches!(
        read_inline_image(&nested, "../AGY result.jpg").unwrap(),
        FilePreviewContent::Unsupported { .. }
    ));
    fs::copy(root.path().join("diagram.png"), nested.join("diagram.png")).unwrap();
    let link = root.path().join("linked");
    #[cfg(unix)]
    let symlink = std::os::unix::fs::symlink(&nested, &link);
    #[cfg(windows)]
    let symlink = std::os::windows::fs::symlink_dir(&nested, &link);
    #[cfg(unix)]
    symlink.as_ref().unwrap();
    if symlink.is_ok() {
        assert!(read_inline_image(root.path(), "linked/diagram.png").is_err());
    }
}

#[test]
fn previews_utf8_source_images_and_unsupported_files() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = files::normalize(temp.path());
    let mut source = "x".repeat(TEXT_LIMIT - 1);
    source.push_str("🙂\n");
    fs::write(cwd.join("source.rs"), &source).unwrap();
    let result = read_file(Some(&cwd), "source.rs").unwrap();
    assert_eq!(result.path, "source.rs");
    assert_eq!(
        result.resolved_path,
        cwd.join("source.rs").to_string_lossy()
    );
    assert_eq!(result.size_bytes, source.len() as u64);
    assert_eq!(
        result.content,
        FilePreviewContent::Text {
            text: "x".repeat(TEXT_LIMIT - 1),
            language: Some("rust".into()),
            truncated: true,
        }
    );
    let svg = "<svg><script>example()</script></svg>";
    fs::write(cwd.join("sample.svg"), svg).unwrap();
    assert_eq!(
        read_file(Some(&cwd), "sample.svg").unwrap().content,
        FilePreviewContent::Text {
            text: svg.into(),
            language: Some("xml".into()),
            truncated: false,
        }
    );
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a1X8AAAAASUVORK5CYII=";
    fs::write(cwd.join("image.png"), STANDARD.decode(png).unwrap()).unwrap();
    assert_eq!(
        read_file(Some(&cwd), "image.png").unwrap().content,
        FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: png.into(),
            full_size: None,
        }
    );
    for (name, data) in [
        ("invalid.png", b"text in a PNG file".as_slice()),
        ("binary.bin", b"text\0with NUL".as_slice()),
        ("invalid.txt", b"invalid \xff".as_slice()),
    ] {
        fs::write(cwd.join(name), data).unwrap();
        assert_eq!(
            read_file(Some(&cwd), name).unwrap().content,
            unsupported("Binary file cannot be previewed"),
        );
    }
}

#[test]
fn known_file_snapshot_rechecks_paths_bytes_and_truncation() {
    let temp = tempfile::tempdir().unwrap();
    let cwd = files::normalize(temp.path());
    let path = cwd.join("a.md");
    let read = |snapshot: &str| read_preview(Some(&cwd), "a.md", None, Some(snapshot)).unwrap();
    let mut bytes = "a\n".repeat(TEXT_LIMIT / 2);
    fs::write(&path, &bytes).unwrap();
    let original = read_file(Some(&cwd), "a.md")
        .unwrap()
        .review
        .unwrap()
        .snapshot;
    bytes.push('b');
    fs::write(&path, &bytes).unwrap();
    let changed = read(&original);
    assert!(matches!(changed.content, FilePreviewContent::Text {
        text, truncated: true, ..
    } if text == bytes[..TEXT_LIMIT]));
    let prefix = changed.review.unwrap().snapshot;
    assert_ne!(prefix, original);
    bytes.push('c');
    fs::write(&path, &bytes).unwrap();
    let hit = read(&prefix);
    assert_eq!(hit.size_bytes, bytes.len() as u64);
    assert!(hit.review.unwrap().text_omitted);
    assert_eq!(
        hit.content,
        FilePreviewContent::Text {
            text: String::new(),
            language: Some("markdown".into()),
            truncated: true,
        }
    );
    bytes.replace_range(..1, "z");
    fs::write(&path, &bytes).unwrap();
    assert!(
        matches!(read(&prefix).content, FilePreviewContent::Text { text, .. } if text.starts_with('z'))
    );
    fs::write(&path, "").unwrap();
    let empty = read(&prefix).review.unwrap();
    assert!(!empty.text_omitted && !read(&empty.snapshot).review.unwrap().text_omitted);
    fs::write(&path, [0]).unwrap();
    assert!(matches!(
        read(&prefix).content,
        FilePreviewContent::Unsupported { .. }
    ));
    for path in ["../a.md", ".git/config", "missing"] {
        assert_eq!(
            read_preview(Some(&cwd), path, None, Some(&prefix))
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );
    }
}

#[test]
fn preview_requires_an_allowed_regular_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let cwd = root.join("project");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    fs::write(cwd.join(".git/config"), "metadata").unwrap();
    fs::write(cwd.join("sample.txt"), "workspace").unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, "outside").unwrap();
    for path in [
        ".git/config",
        ".GIT/config",
        "../outside.txt",
        "any/../sample.txt",
        ".",
        "missing",
    ] {
        assert_eq!(
            read_file(Some(&cwd), path).unwrap_err().code,
            ErrorCode::BadRequest
        );
    }
    let absolute = cwd.join("sample.txt");
    let absolute = absolute.to_str().unwrap();
    assert_eq!(
        read_file(Some(&cwd), absolute).unwrap().resolved_path,
        absolute
    );
    check_preview_access(outside, cwd)
}

fn check_preview_access(outside: PathBuf, cwd: PathBuf) {
    assert_eq!(
        read_file(None, outside.to_str().unwrap())
            .unwrap()
            .size_bytes,
        7
    );
    assert_eq!(
        read_file(None, cwd.join(".git/config").to_str().unwrap())
            .unwrap_err()
            .code,
        ErrorCode::BadRequest
    );
    assert_eq!(
        read_file(None, "sample.txt").unwrap_err().code,
        ErrorCode::BadRequest
    );

    #[cfg(windows)]
    for path in [
        "sample.txt:stream",
        "NUL.txt",
        r"\\.\NUL",
        r"\\?\C:\file.txt",
        "C:file.txt",
        ".git./config",
    ] {
        assert_eq!(
            read_file(Some(&cwd), path).unwrap_err().code,
            ErrorCode::BadRequest
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        symlink(&outside, cwd.join("escape")).unwrap();
        symlink(cwd.join(".git/config"), cwd.join("metadata")).unwrap();
        symlink(cwd.join("sample.txt"), cwd.join("alias")).unwrap();
        for path in ["escape", "metadata"] {
            assert_eq!(
                read_file(Some(&cwd), path).unwrap_err().code,
                ErrorCode::BadRequest
            );
        }
        assert_eq!(
            read_file(Some(&cwd), "alias").unwrap().resolved_path,
            cwd.join("sample.txt").to_string_lossy()
        );
    }
}

#[test]
fn a_file_is_named_by_its_place_or_inside_the_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let cwd = root.join("project");
    fs::create_dir(&cwd).unwrap();
    fs::write(cwd.join("notes.md"), "inside").unwrap();
    let (notes, report) = (cwd.join("notes.md"), root.join("report.html"));
    fs::write(&report, "<p>report</p>").unwrap();
    let (notes, report) = (notes.to_str().unwrap(), report.to_str().unwrap());
    assert!(names_location(report) && names_location("~/report.html"));
    assert!(!names_location("notes.md"));
    assert_eq!(inside(&cwd, notes).as_deref(), Some("notes.md"));
    assert_eq!(inside(&cwd, report), None);
}

#[test]
fn a_page_reads_no_sign_ins_however_it_names_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    let (state, agent) = (root.join(".arco"), root.join("agent"));
    for dir in [&state, &agent] {
        fs::create_dir(dir).unwrap();
        fs::write(dir.join("auth.json"), "{}").unwrap();
    }
    fs::write(agent.join("notes.json"), "{}").unwrap();
    let private = Private::new(
        vec![state.clone(), root.join("missing")],
        vec![agent.join("auth.json"), root.join("missing.json")],
    );
    let link = root.join("linked");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&state, &link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(&state, &link);
    #[cfg(unix)]
    linked.as_ref().unwrap();
    let mut folders = vec![&state, &agent];
    if linked.is_ok() {
        folders.push(&link);
    }
    for folder in folders {
        assert_eq!(
            read_asset(folder, "auth.json", 0, &private)
                .unwrap_err()
                .code,
            ErrorCode::Unauthorized,
            "{folder:?}"
        );
        // Its user opens the same file by hand.
        let path = folder.join("auth.json");
        assert!(read_file(None, path.to_str().unwrap()).is_ok());
    }
    assert!(read_asset(&agent, "notes.json", 0, &private).is_ok());
}

/// A page folder that nothing on the host keeps private.
fn page_folder() -> (tempfile::TempDir, PathBuf, Private) {
    let temp = tempfile::tempdir().unwrap();
    let root = files::normalize(temp.path());
    (temp, root, Private::new(Vec::new(), Vec::new()))
}

fn decoded(base64: &str) -> Vec<u8> {
    STANDARD.decode(base64).unwrap()
}

#[test]
fn page_assets_load_in_chunks_up_to_their_size() {
    let (_temp, root, private) = page_folder();
    let size = asset::ASSET_CHUNK + 5;
    let data: Vec<u8> = (0..size).map(|index| (index % 251) as u8).collect();
    fs::create_dir(root.join("assets")).unwrap();
    fs::write(root.join("assets/app.js"), &data).unwrap();
    let read = |offset| read_asset(&root, "assets/app.js", offset, &private).unwrap();

    // The client asks again from where the last chunk ended until it reaches the size.
    let mut loaded = Vec::new();
    let mut chunks = Vec::new();
    loop {
        let chunk = read(loaded.len() as u64);
        assert_eq!(
            (chunk.mime_type.as_str(), chunk.size_bytes),
            ("text/javascript; charset=utf-8", size)
        );
        let bytes = decoded(&chunk.base64);
        chunks.push(bytes.len() as u64);
        loaded.extend(bytes);
        if loaded.len() as u64 >= chunk.size_bytes {
            break;
        }
    }
    assert_eq!(chunks, [asset::ASSET_CHUNK, 5]);
    assert!(loaded == data, "the chunks join into the file");
    let from = asset::ASSET_CHUNK - 2;
    assert!(decoded(&read(from).base64) == data[from as usize..]);
    for offset in [size, size + 1, u64::MAX] {
        let end = read(offset);
        assert_eq!((end.base64.as_str(), end.size_bytes), ("", size));
    }
}

#[test]
fn page_assets_are_common_web_files_of_known_types() {
    let (_temp, root, private) = page_folder();
    for (extension, mime_type) in [
        ("html", "text/html; charset=utf-8"),
        ("htm", "text/html; charset=utf-8"),
        ("css", "text/css; charset=utf-8"),
        ("js", "text/javascript; charset=utf-8"),
        ("mjs", "text/javascript; charset=utf-8"),
        ("cjs", "text/javascript; charset=utf-8"),
        ("json", "application/json"),
        ("map", "application/json"),
        ("txt", "text/plain; charset=utf-8"),
        ("log", "text/plain; charset=utf-8"),
        ("md", "text/plain; charset=utf-8"),
        ("csv", "text/csv; charset=utf-8"),
        ("tsv", "text/tab-separated-values; charset=utf-8"),
        ("xml", "application/xml"),
        ("svg", "image/svg+xml"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("gif", "image/gif"),
        ("webp", "image/webp"),
        ("avif", "image/avif"),
        ("bmp", "image/bmp"),
        ("ico", "image/x-icon"),
        ("woff", "font/woff"),
        ("woff2", "font/woff2"),
        ("ttf", "font/ttf"),
        ("otf", "font/otf"),
        ("wasm", "application/wasm"),
        ("mp4", "video/mp4"),
        ("webm", "video/webm"),
        ("mp3", "audio/mpeg"),
        ("wav", "audio/wav"),
        ("ogg", "audio/ogg"),
        ("pdf", "application/pdf"),
    ] {
        // An extension matches in any case.
        for name in [
            format!("asset.{extension}"),
            format!("UPPER.{}", extension.to_ascii_uppercase()),
        ] {
            fs::write(root.join(&name), extension).unwrap();
            let asset = read_asset(&root, &name, 0, &private).unwrap();
            assert_eq!(asset.mime_type, mime_type, "{name}");
            assert_eq!(decoded(&asset.base64), extension.as_bytes());
        }
    }
    for name in [
        "main.rs",
        "key.pem",
        "config.yaml",
        "Makefile",
        "bundle.zip",
        "setup.ps1",
        "page.html.bak",
    ] {
        fs::write(root.join(name), "data").unwrap();
        assert_eq!(
            read_asset(&root, name, 0, &private).unwrap_err().code,
            ErrorCode::BadRequest,
            "{name}"
        );
    }
}

#[test]
fn page_assets_stay_in_the_visible_part_of_the_page_folder() {
    let (_temp, base, private) = page_folder();
    let root = base.join("page");
    for dir in ["assets", ".hidden", "folder.js"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    for (path, text) in [
        ("index.html", "<p>page</p>"),
        ("assets/app.js", "app()"),
        (".hidden/data.json", "{}"),
        (".env.json", "{}"),
        ("notes.rs", "fn main() {}"),
    ] {
        fs::write(root.join(path), text).unwrap();
    }
    fs::write(base.join("outside.html"), "outside").unwrap();
    let read = |root: &Path, path: &str| read_asset(root, path, 0, &private);
    let loaded = |path: &str| decoded(&read(&root, path).unwrap().base64);
    assert_eq!(loaded("assets/app.js"), b"app()");

    let absolute = root.join("index.html");
    for path in [
        "",
        "/",
        "../outside.html",
        "assets/../index.html",
        "./index.html",
        "assets/./app.js",
        ".hidden/data.json",
        ".env.json",
        ".git/config.json",
        "missing.html",
        "folder.js",
        "index.html\0",
        absolute.to_str().unwrap(),
    ] {
        assert_eq!(
            read(&root, path).unwrap_err().code,
            ErrorCode::BadRequest,
            "{path:?}"
        );
    }
    // The page's folder is an existing absolute folder.
    for folder in [
        Path::new("page"),
        base.join("missing").as_path(),
        absolute.as_path(),
    ] {
        assert_eq!(
            read(folder, "index.html").unwrap_err().code,
            ErrorCode::BadRequest,
            "{folder:?}"
        );
    }
    #[cfg(windows)]
    for path in [
        "index.html:stream",
        r"assets\..\index.html",
        r".hidden\data.json",
        "NUL.html",
        "index.html.",
    ] {
        assert_eq!(
            read(&root, path).unwrap_err().code,
            ErrorCode::BadRequest,
            "{path:?}"
        );
    }

    // A link may lead to a visible asset inside the folder, and nowhere else.
    let app = root.join("assets/app.js");
    let outside = base.join("outside.html");
    let secret = root.join(".hidden/data.json");
    let source = root.join("notes.rs");
    for (name, target, request, text) in [
        ("alias.js", &app, "alias.js", Some("app()")),
        ("escape.html", &outside, "escape.html", None),
        ("outer", &base, "outer/outside.html", None),
        ("shown.json", &secret, "shown.json", None),
        ("renamed.js", &source, "renamed.js", None),
    ] {
        let link = root.join(name);
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(target, &link);
        #[cfg(windows)]
        let linked = if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, &link)
        } else {
            std::os::windows::fs::symlink_file(target, &link)
        };
        #[cfg(unix)]
        linked.as_ref().unwrap();
        if linked.is_err() {
            continue;
        }
        match text {
            Some(text) => assert_eq!(loaded(request), text.as_bytes()),
            None => assert_eq!(
                read(&root, request).unwrap_err().code,
                ErrorCode::BadRequest,
                "{request}"
            ),
        }
    }
}

#[test]
fn page_assets_never_read_what_stays_on_the_host() {
    let (_temp, root, _) = page_folder();
    let state = root.join("state");
    let agent = root.join("agent");
    for dir in [&state, &agent] {
        fs::create_dir(dir).unwrap();
    }
    for path in ["state/state.json", "agent/auth.json", "agent/notes.json"] {
        fs::write(root.join(path), "{}").unwrap();
    }
    fs::File::create(state.join("large.json"))
        .unwrap()
        .set_len(asset::ASSET_LIMIT + 1)
        .unwrap();
    let private = Private::new(vec![state.clone()], vec![agent.join("auth.json")]);

    // Whichever folder holds the page, and before the size or any byte of the file counts.
    // The desktop passes the same guard: the page's own scripts receive the bytes.
    for (folder, path) in [
        (&root, "state/state.json"),
        (&state, "state.json"),
        (&state, "large.json"),
        (&agent, "auth.json"),
        (&root, "agent/auth.json"),
    ] {
        let error = read_asset(folder, path, 0, &private).unwrap_err();
        assert_eq!(error.code, ErrorCode::Unauthorized, "{path}");
        assert!(error.message.starts_with(PRIVATE_FILE));
    }
    let notes = read_asset(&agent, "notes.json", 0, &private).unwrap();
    assert_eq!(decoded(&notes.base64), b"{}");
    let link = root.join("linked.json");
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(state.join("state.json"), &link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(state.join("state.json"), &link);
    #[cfg(unix)]
    linked.as_ref().unwrap();
    if linked.is_ok() {
        assert_eq!(
            read_asset(&root, "linked.json", 0, &private)
                .unwrap_err()
                .code,
            ErrorCode::Unauthorized
        );
    }
}

#[test]
fn page_assets_over_64_mib_are_refused() {
    let (_temp, root, private) = page_folder();
    // A sparse file: the test writes no data.
    let video = fs::File::create(root.join("video.mp4")).unwrap();
    video.set_len(asset::ASSET_LIMIT).unwrap();
    let tail = read_asset(&root, "video.mp4", asset::ASSET_LIMIT - 3, &private).unwrap();
    assert_eq!(
        (
            tail.mime_type.as_str(),
            decoded(&tail.base64),
            tail.size_bytes
        ),
        ("video/mp4", vec![0; 3], asset::ASSET_LIMIT)
    );
    video.set_len(asset::ASSET_LIMIT + 1).unwrap();
    assert_eq!(
        read_asset(&root, "video.mp4", 0, &private)
            .unwrap_err()
            .code,
        ErrorCode::BadRequest
    );
}
