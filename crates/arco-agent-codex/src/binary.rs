use arco_agent_api::detection::{path_index, search_directories, usable};
use std::{
    env,
    path::{Path, PathBuf},
};

const EXE: &str = if cfg!(windows) { "codex.exe" } else { "codex" };

pub fn resolve_binary(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return resolve(path);
    }
    let index = path_index();
    // npm on Windows puts only `codex.cmd` on PATH, beside the package that holds `codex.exe`.
    let shims = index.candidates("codex.cmd").filter(|_| cfg!(windows));
    let found = index
        .candidates(EXE)
        .chain(env::var_os("APPDATA").map(|home| PathBuf::from(home).join("npm").join(EXE)))
        .chain(shims)
        .find_map(|path| resolve(&path));
    found.or_else(desktop)
}

/// Enumerate the same launchers as automatic detection without executing candidates.
pub fn installed_binaries() -> Vec<PathBuf> {
    let index = path_index();
    let mut binaries = Vec::new();
    for path in index
        .candidates(EXE)
        .chain(env::var_os("APPDATA").map(|home| PathBuf::from(home).join("npm").join(EXE)))
        .chain(index.candidates("codex.cmd").filter(|_| cfg!(windows)))
        .filter_map(|p| resolve(&p))
        .chain(desktop())
    {
        let canonical = path.canonicalize().unwrap_or(path);
        if !binaries.contains(&canonical) {
            binaries.push(canonical);
        }
    }
    binaries
}

fn resolve(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if (!cfg!(windows)
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe")))
        && let Ok(actual) = path.canonicalize()
        && usable(&actual)
        && actual.file_name().is_some_and(|name| name != "codex.js")
        && !windows_binary_or_shim(&actual)
    {
        return Some(if path.is_absolute() {
            path.to_owned()
        } else {
            actual
        });
    }
    if !["codex", "codex.exe", "codex.cmd", "codex.ps1"]
        .iter()
        .any(|shim| shim.eq_ignore_ascii_case(name))
    {
        return None;
    }
    resolve_sibling(path)
}

fn resolve_sibling(path: &Path) -> Option<PathBuf> {
    let directory = path.parent()?;
    let arch = match env::consts::ARCH {
        "x86_64" => ("x64", "x86_64"),
        "aarch64" => ("arm64", "aarch64"),
        _ => return None,
    };
    let (platform, target) = match env::consts::OS {
        "windows" => ("win32", "pc-windows-msvc"),
        "linux" => ("linux", "unknown-linux-musl"),
        "macos" => ("darwin", "apple-darwin"),
        _ => return None,
    };
    let package = format!("@openai/codex-{platform}-{}", arch.0);
    let vendor = PathBuf::from("vendor").join(format!("{}-{target}", arch.1));
    [
        directory.join("node_modules"),
        directory.join("../lib/node_modules"),
        directory.join("global/5/node_modules"),
    ]
    .into_iter()
    .find_map(|npm| {
        let wrapper = npm.join("@openai/codex");
        let real_siblings = wrapper
            .canonicalize()
            .ok()
            .and_then(|actual| actual.parent()?.parent().map(Path::to_path_buf));
        [
            Some(wrapper.join("node_modules").join(&package)),
            Some(npm.join(&package)),
            real_siblings.map(|root| root.join(&package)),
            Some(wrapper),
        ]
        .into_iter()
        .flatten()
        .find_map(|root| {
            ["bin", "codex"].into_iter().find_map(|dir| {
                root.join(&vendor)
                    .join(dir)
                    .join(EXE)
                    .canonicalize()
                    .ok()
                    .filter(|path| usable(path))
            })
        })
    })
}

#[cfg(any(target_os = "macos", all(test, unix)))]
fn mac_bundle(applications: &Path) -> Option<PathBuf> {
    ["ChatGPT.app", "Codex.app"].into_iter().find_map(|app| {
        let resources = applications.join(app).join("Contents/Resources");
        ["codex-cli/bin/codex", "codex"]
            .into_iter()
            .map(|relative| resources.join(relative))
            .find(|path| usable(path))
    })
}

fn desktop() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        mac_bundle(Path::new("/Applications"))
            .or_else(|| mac_bundle(&env::home_dir()?.join("Applications")))
    }
    #[cfg(windows)]
    {
        desktop_packages()
            .into_iter()
            .filter_map(|root| {
                let version = root
                    .file_name()?
                    .to_str()?
                    .strip_prefix("OpenAI.Codex_")?
                    .split('_')
                    .next()?;
                let version = version
                    .split('.')
                    .map(str::parse::<u64>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                let path = root.join("app/resources/codex.exe");
                (usable(&path) && executable(&path)).then_some((version, path))
            })
            .max()
            .map(|(_, path)| path)
            .or_else(|| {
                let path = PathBuf::from(env::var_os("LOCALAPPDATA")?)
                    .join("Programs/Codex/resources/codex.exe");
                usable(&path).then_some(path)
            })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    None
}

/// Store apps keep their files under WindowsApps, where only the app's own execution aliases may
/// start them; Codex's package has no alias for its CLI, so starting it fails with access denied.
#[cfg(windows)]
fn executable(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_EXECUTE: u32 = 0x20;
    std::fs::OpenOptions::new()
        .access_mode(FILE_EXECUTE)
        .open(path)
        .is_ok()
}

#[cfg(windows)]
fn desktop_packages() -> Vec<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily},
    };

    let family: Vec<_> = "OpenAI.Codex_2p2nqsd0c76g0\0".encode_utf16().collect();
    let mut count = 0;
    let mut length = 0;
    let result = unsafe {
        GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            ptr::null_mut(),
            &mut length,
            ptr::null_mut(),
        )
    };
    if result != ERROR_INSUFFICIENT_BUFFER {
        return Vec::new();
    }
    let mut names = vec![ptr::null_mut(); count as usize];
    let mut buffer = vec![0; length as usize];
    let result = unsafe {
        GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut length,
            buffer.as_mut_ptr(),
        )
    };
    if result != ERROR_SUCCESS {
        return Vec::new();
    }
    names.truncate(count as usize);
    names
        .into_iter()
        .filter_map(|name| {
            let mut length = 0;
            if unsafe { GetPackagePathByFullName(name, &mut length, ptr::null_mut()) }
                != ERROR_INSUFFICIENT_BUFFER
            {
                return None;
            }
            let mut path = vec![0; length as usize];
            (unsafe { GetPackagePathByFullName(name, &mut length, path.as_mut_ptr()) }
                == ERROR_SUCCESS)
                .then(|| {
                    PathBuf::from(OsString::from_wide(
                        &path[..length.saturating_sub(1) as usize],
                    ))
                })
        })
        .collect()
}

fn windows_binary_or_shim(path: &Path) -> bool {
    if env::consts::OS != "linux" {
        return false;
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(4096).read_to_end(&mut bytes);
    }
    let text = String::from_utf8_lossy(&bytes);
    bytes.starts_with(b"MZ")
        || (text.starts_with("#!")
            && (["node.exe", "codex.exe", "cmd.exe"]
                .iter()
                .any(|value| text.contains(value))
                || (text.contains("CYGWIN")
                    && text.contains("cygpath")
                    && text.contains("/codex.js"))))
}

pub(crate) fn missing_binary_message(configured: Option<&Path>) -> &'static str {
    if cfg!(target_os = "linux")
        && configured.map_or_else(
            || {
                search_directories().iter().any(|dir| {
                    windows_binary_or_shim(&dir.join("codex"))
                        || ["codex.cmd", "codex.exe"]
                            .iter()
                            .any(|name| dir.join(name).is_file())
                })
            },
            |path| {
                windows_binary_or_shim(path)
                    || path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
            },
        )
    {
        "The Windows Codex shim is unusable on Linux or WSL. Install a native Linux Codex binary."
    } else {
        "Codex executable not found"
    }
}

#[cfg(all(test, unix))]
#[test]
fn mac_bundle_requires_an_executable_and_accepts_both_layouts() {
    use std::os::unix::fs::PermissionsExt;
    let root = env::temp_dir().join(format!("arco-codex-bundle-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let resources = root.join("Codex.app/Contents/Resources");
    std::fs::create_dir_all(resources.join("codex-cli/bin")).unwrap();
    for relative in ["codex", "codex-cli/bin/codex"] {
        let path = resources.join(relative);
        std::fs::write(&path, b"fixture").unwrap();
        assert!(mac_bundle(&root).is_none());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(mac_bundle(&root).as_ref(), Some(&path));
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use super::*;

    #[test]
    fn an_npm_cmd_shim_on_path_leads_to_the_packaged_executable() {
        let root = env::temp_dir().join(format!("arco-codex-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root
            .join("node_modules/@openai/codex/node_modules/@openai/codex-win32-x64")
            .join("vendor/x86_64-pc-windows-msvc/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("codex.exe"), b"MZ").unwrap();
        std::fs::write(root.join("codex.cmd"), b"@echo off").unwrap();
        let found = resolve(&root.join("codex.cmd")).unwrap();
        assert_eq!(found, bin.join("codex.exe").canonicalize().unwrap());
        assert!(executable(&found));
        let _ = std::fs::remove_dir_all(&root);
    }
}
