use super::*;

#[test]
fn inline_preview_requires_a_workspace_raster_file() {
    // macOS spells the system temp directory through /var, a symlink.
    // Only the explicit link inside this fixture should fail O_NOFOLLOW.
    let root = tempfile::tempdir_in(files::normalize(&std::env::temp_dir())).unwrap();
    fs::write(root.path().join("diagram.png"), b"\x89PNG\r\n\x1a\ndata").unwrap();
    assert!(matches!(
        read_inline_image(root.path(), "diagram.png").unwrap(),
        FilePreviewContent::Image { .. }
    ));
    assert!(read_inline_image(root.path(), "../diagram.png").is_err());
    assert!(read_inline_image(root.path(), "document.svg").is_err());

    let nested = root.path().join("nested");
    fs::create_dir(&nested).unwrap();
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
    let result = read_file(Some(&cwd), "./source.rs", true).unwrap();
    assert_eq!(result.path, "source.rs");
    assert_eq!(result.resolved_path, "source.rs");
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
        read_file(Some(&cwd), "sample.svg", false).unwrap().content,
        FilePreviewContent::Text {
            text: svg.into(),
            language: Some("xml".into()),
            truncated: false,
        }
    );
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a1X8AAAAASUVORK5CYII=";
    fs::write(cwd.join("image.png"), STANDARD.decode(png).unwrap()).unwrap();
    assert_eq!(
        read_file(Some(&cwd), "image.png", true).unwrap().content,
        FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: png.into()
        }
    );
    for (name, data) in [
        ("invalid.png", b"text in a PNG file".as_slice()),
        ("binary.bin", b"text\0with NUL".as_slice()),
        ("invalid.txt", b"invalid \xff".as_slice()),
    ] {
        fs::write(cwd.join(name), data).unwrap();
        assert_eq!(
            read_file(Some(&cwd), name, true).unwrap().content,
            unsupported("Binary file cannot be previewed"),
        );
    }
    let image = fs::OpenOptions::new()
        .write(true)
        .open(cwd.join("image.png"))
        .unwrap();
    image.set_len(IMAGE_LIMIT as u64 + 1).unwrap();
    drop(image);
    assert_eq!(
        read_file(Some(&cwd), "image.png", true).unwrap().content,
        unsupported("Image exceeds 4 MB preview limit"),
    );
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
        for remote in [false, true] {
            assert_eq!(
                read_file(Some(&cwd), path, remote).unwrap_err().code,
                ErrorCode::BadRequest
            );
        }
    }
    let absolute = cwd.join("sample.txt");
    let absolute = absolute.to_str().unwrap();
    assert_eq!(
        read_file(Some(&cwd), absolute, true).unwrap_err().code,
        ErrorCode::BadRequest
    );
    assert_eq!(
        read_file(Some(&cwd), absolute, false)
            .unwrap()
            .resolved_path,
        absolute
    );
    check_preview_access(outside, cwd)
}

fn check_preview_access(outside: PathBuf, cwd: PathBuf) {
    assert_eq!(
        read_file(None, outside.to_str().unwrap(), false)
            .unwrap()
            .size_bytes,
        7
    );
    assert_eq!(
        read_file(None, cwd.join(".git/config").to_str().unwrap(), false)
            .unwrap_err()
            .code,
        ErrorCode::BadRequest
    );
    assert_eq!(
        read_file(None, "sample.txt", true).unwrap_err().code,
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
            read_file(Some(&cwd), path, false).unwrap_err().code,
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
                read_file(Some(&cwd), path, true).unwrap_err().code,
                ErrorCode::BadRequest
            );
        }
        assert_eq!(
            read_file(Some(&cwd), "alias", true).unwrap().resolved_path,
            "sample.txt"
        );
    }
}
