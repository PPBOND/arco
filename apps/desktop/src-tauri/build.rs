fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return webview_build();
    }
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=windows/arco.rc.in");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("arco.rc");
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
    let resource = include_str!("windows/arco.rc.in")
        .replace("@ICON@", &icon.to_string_lossy().replace('\\', "/"))
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@MAJOR@", env!("CARGO_PKG_VERSION_MAJOR"))
        .replace("@MINOR@", env!("CARGO_PKG_VERSION_MINOR"))
        .replace("@PATCH@", env!("CARGO_PKG_VERSION_PATCH"));
    std::fs::write(&out, resource).expect("write Windows resource script");
    embed_resource::compile_for(&out, ["arco-desktop"], embed_resource::NONE)
        .manifest_required()
        .expect("compile Arco version information and icon");

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        // MinGW's automatic exports can exhaust the PE export ordinal table.
        let direct = std::env::var_os("RUSTC_LINKER").is_some_and(|linker| {
            std::path::Path::new(&linker).file_stem() == Some(std::ffi::OsStr::new("rust-lld"))
        });
        let prefix = if direct { "" } else { "-Wl," };
        println!("cargo:rustc-link-arg-cdylib={prefix}--exclude-all-symbols");
    }

    if cfg!(not(target_os = "windows"))
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var("PROFILE").as_deref() == Ok("release")
    {
        // Cross release builds strip debug info, so imported CRT PDBs are unnecessary.
        println!("cargo:rustc-link-arg=/DEBUG:NONE");
    }
}

#[cfg(all(feature = "webview-build", not(windows)))]
fn webview_build() {
    for path in [
        "tauri.conf.json",
        "icons",
        "icons/icon.ico",
        "icons/icon.png",
        "icons/32x32.png",
        "icons/64x64.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
        "icons/icon.icns",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    tauri_build::build();
}

#[cfg(not(all(feature = "webview-build", not(windows))))]
fn webview_build() {
    panic!("macOS and Linux desktop builds require --features webview-build");
}
