//! Resolve Wry's two WebView2 entry points lazily on Windows x64, including GNU.
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{
    ffi::c_void, fs::OpenOptions, io::Read, os::windows::fs::OpenOptionsExt, path::Path,
    sync::OnceLock,
};
use windows::core::{HRESULT, PCWSTR, PWSTR};

const LOADER_SHA256: &str = "86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5";
const NOT_FOUND: HRESULT = HRESULT(0x8007007e_u32 as i32);

type Version = unsafe extern "system" fn(PCWSTR, *mut PWSTR) -> HRESULT;
type Create = unsafe extern "system" fn(PCWSTR, PCWSTR, *mut c_void, *mut c_void) -> HRESULT;

struct Loader {
    version: Version,
    create: Create,
    // Both function pointers borrow this module for the life of the process.
    _library: Library,
}

fn load(path: &Path) -> Option<Loader> {
    // Hold the file against replacement through LoadLibrary. Never search PATH
    // or the open project for a loader or its dependencies.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    let mut bytes = Vec::new();
    (&file).take(256 * 1024).read_to_end(&mut bytes).ok()?;
    if arco_core::sha256_hex(&bytes) != LOADER_SHA256 {
        return None;
    }
    // SAFETY: the pinned x64 Microsoft DLL exports the signatures in
    // webview2-com-sys 0.39.1. Keep it loaded as long as the exports are used.
    unsafe {
        let library = Library::load_with_flags(path, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        Some(Loader {
            version: *library
                .get::<Version>(b"GetAvailableCoreWebView2BrowserVersionString\0")
                .ok()?,
            create: *library
                .get::<Create>(b"CreateCoreWebView2EnvironmentWithOptions\0")
                .ok()?,
            _library: library,
        })
    }
}

fn loader() -> Option<&'static Loader> {
    static LOADER: OnceLock<Option<Loader>> = OnceLock::new();
    LOADER
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            load(&exe.with_file_name("WebView2Loader.dll"))
        })
        .as_ref()
}

// SAFETY: these are the two system-ABI functions declared by the bindings.
// The caller owns the pointers; the forwarding layer never dereferences them.
#[unsafe(export_name = "GetAvailableCoreWebView2BrowserVersionString")]
unsafe extern "system" fn version(folder: PCWSTR, result: *mut PWSTR) -> HRESULT {
    let Some(loader) = loader() else {
        return NOT_FOUND;
    };
    unsafe { (loader.version)(folder, result) }
}

#[unsafe(export_name = "CreateCoreWebView2EnvironmentWithOptions")]
unsafe extern "system" fn create(
    folder: PCWSTR,
    data: PCWSTR,
    options: *mut c_void,
    callback: *mut c_void,
) -> HRESULT {
    let Some(loader) = loader() else {
        return NOT_FOUND;
    };
    unsafe { (loader.create)(folder, data, options, callback) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_invalid_files_cannot_supply_browser_code() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("WebView2Loader.dll");
        assert!(load(&file).is_none());
        std::fs::write(&file, b"not a Microsoft loader").unwrap();
        assert!(load(&file).is_none());
    }

    #[test]
    #[ignore = "run from a directory without WebView2Loader.dll"]
    fn absent_loader_disables_only_the_browser() {
        let mut app = crate::Conversation::default();
        assert!(!app.browser_available());
        app.open_link("guide.html");
        assert!(app.workspace.open);
        assert_eq!(app.workspace.path, "guide.html");
        assert!(app.browser.is_none());
    }

    #[test]
    #[ignore = "run separately with the pinned DLL and installed WebView2"]
    fn browser_version_loads_the_module_on_first_use() {
        use windows::{Win32::System::LibraryLoader::GetModuleHandleW, core::w};
        let loaded = || unsafe { GetModuleHandleW(w!("WebView2Loader.dll")).is_ok() };
        assert!(!loaded());
        assert!(!wry::webview_version().unwrap().is_empty());
        assert!(loaded());
    }
}
