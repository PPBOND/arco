use std::{
    env, fs,
    path::{Component, Path, PathBuf},
};

pub fn search_directories() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
        .filter(|path| path.is_absolute())
        .collect();
    if let Some(home) = env::home_dir() {
        dirs.extend([
            home.join(".local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            home.join(".npm-global/bin"),
            home.join(".bun/bin"),
            home.join(".cargo/bin"),
            home.join(".local/share/pnpm"),
            home.join("Library/pnpm"),
        ]);
        add_toolchain_paths(&home, &mut dirs);
        let nvm = env_path("NVM_DIR")
            .or_else(|| env_path("XDG_CONFIG_HOME").map(|root| root.join("nvm")))
            .unwrap_or_else(|| home.join(".nvm"));
        dirs.push(nvm.join("current/bin"));
        dirs.extend(nvm_default_bin(&nvm));
        let fnm = env_path("FNM_DIR")
            .or_else(|| env_path("XDG_DATA_HOME").map(|root| root.join("fnm")))
            .unwrap_or_else(|| {
                home.join(if cfg!(target_os = "macos") {
                    "Library/Application Support/fnm"
                } else {
                    ".local/share/fnm"
                })
            });
        for root in [fnm, home.join(".fnm")] {
            dirs.push(root.join("aliases/default/bin"));
            dirs.push(root.join("aliases/default/installation/bin"));
        }
        let volta = env_path("VOLTA_HOME").unwrap_or_else(|| home.join(".volta"));
        dirs.push(volta.join("bin"));
        dirs.extend(volta_default_bin(&volta));
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
            dirs.push(appdata.join("npm"));
        }
        if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local.join("pnpm"));
        }
        dirs.extend(windows_registry_path_dirs());
    }
    dirs.into_iter().filter(|path| path.is_absolute()).collect()
}

fn add_toolchain_paths(home: &std::path::Path, dirs: &mut Vec<PathBuf>) {
    for (variable, default, suffix) in [
        ("NVM_BIN", "", ""),
        ("FNM_MULTISHELL_PATH", "", "bin"),
        ("BUN_INSTALL", ".bun", "bin"),
        ("CARGO_HOME", ".cargo", "bin"),
        ("NPM_CONFIG_PREFIX", ".npm-global", "bin"),
        ("PNPM_HOME", "", ""),
    ] {
        if let Some(root) = env::var_os(variable)
            .map(PathBuf::from)
            .or_else(|| (!default.is_empty()).then(|| home.join(default)))
        {
            dirs.push(if suffix.is_empty() {
                root
            } else {
                root.join(suffix)
            });
        }
    }
}

#[cfg(windows)]
pub fn windows_registry_path_dirs() -> Vec<PathBuf> {
    use winreg::{RegKey, enums::*};

    let mut dirs = Vec::new();
    for (hive, subkey) in [
        (HKEY_CURRENT_USER, r"Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ] {
        let Ok(key) = RegKey::predef(hive).open_subkey_with_flags(subkey, KEY_READ) else {
            continue;
        };
        let Ok(raw) = key.get_value::<String, _>("Path") else {
            continue;
        };
        for entry in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let expanded = expand_windows_env(entry);
            let path = PathBuf::from(expanded);
            if path.is_absolute() {
                dirs.push(path);
            }
        }
    }
    dirs
}

#[cfg(windows)]
fn expand_windows_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                if let Ok(value) = env::var(name) {
                    out.push_str(&value);
                } else {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[end + 1..];
        } else {
            out.push('%');
            rest = after;
            break;
        }
    }
    out.push_str(rest);
    out
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn nvm_default_bin(root: &Path) -> Option<PathBuf> {
    let aliases = root.join("alias");
    let mut value = fs::read_to_string(aliases.join("default")).ok()?;
    for _ in 0..8 {
        let alias = value.trim();
        let prefix = alias.trim_start_matches('v');
        let latest = matches!(alias, "node" | "stable");
        if latest || prefix.starts_with(|prefix: char| prefix.is_ascii_digit()) {
            return fs::read_dir(root.join("versions/node"))
                .ok()?
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name();
                    let version = name.to_str()?.strip_prefix('v')?;
                    let numbers = version
                        .split('.')
                        .map(str::parse::<u64>)
                        .collect::<Result<Vec<_>, _>>()
                        .ok()?;
                    (latest
                        || version == prefix
                        || version
                            .strip_prefix(prefix)
                            .is_some_and(|rest| rest.starts_with('.')))
                    .then(|| (numbers, entry.path()))
                })
                .max()
                .map(|(_, path)| path.join("bin"));
        }
        if alias.is_empty()
            || !Path::new(alias)
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
        {
            return None;
        }
        value = fs::read_to_string(aliases.join(alias)).ok()?;
    }
    None
}

fn volta_default_bin(root: &Path) -> Option<PathBuf> {
    let platform: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("tools/user/platform.json")).ok()?).ok()?;
    let version = platform["node"]["runtime"].as_str()?;
    if !version.split('.').all(|part| part.parse::<u64>().is_ok()) {
        return None;
    }
    Some(root.join("tools/image/node").join(version).join("bin"))
}

/// One listing of every search directory, shared by the lookups of a detection pass. About two
/// dozen agents probe up to three names each; probing every directory for every name cost
/// thousands of file-system calls and repeated registry reads before the window could show
/// history.
pub struct PathIndex {
    /// Each directory once, in search order, with its file names; `None` when it could not be
    /// listed, so its candidates are probed directly.
    dirs: Vec<(PathBuf, Option<FileNames>)>,
}

type FileNames = std::collections::HashSet<std::ffi::OsString>;

/// A lookup made within this time of the last one reuses its listing, so a registry rebuild
/// shares one pass while an agent installed later is still found on the next refresh.
const PATH_INDEX_FRESH: std::time::Duration = std::time::Duration::from_secs(2);

pub fn path_index() -> std::sync::Arc<PathIndex> {
    use std::sync::{Arc, Mutex};
    static CACHE: Mutex<Option<(std::time::Instant, Arc<PathIndex>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    if let Some((_, index)) = cache
        .as_ref()
        .filter(|(built, _)| built.elapsed() < PATH_INDEX_FRESH)
    {
        return index.clone();
    }
    let index = Arc::new(PathIndex::scan(search_directories()));
    *cache = Some((std::time::Instant::now(), index.clone()));
    index
}

/// `None` when the directory does not exist, `Some(None)` when it exists but cannot be listed.
fn list_names(dir: &Path) -> Option<Option<FileNames>> {
    match fs::read_dir(dir) {
        Ok(entries) => Some(Some(
            entries
                .flatten()
                .map(|entry| name_key(&entry.file_name()))
                .collect(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(None),
    }
}

fn name_key(name: &std::ffi::OsStr) -> std::ffi::OsString {
    if cfg!(windows) {
        name.to_string_lossy().to_lowercase().into()
    } else {
        name.to_owned()
    }
}

impl PathIndex {
    pub fn scan(directories: Vec<PathBuf>) -> Self {
        let mut seen = std::collections::HashSet::new();
        let directories: Vec<_> = directories
            .into_iter()
            .filter(|dir| seen.insert(name_key(dir.as_os_str())))
            .collect();
        // Listing a directory is a blocking system call whose cost is mostly waiting on the file
        // system, so a few threads list the PATH directories side by side.
        let threads = directories.len().div_ceil(4).clamp(1, 8);
        let mut listed: Vec<Option<Option<FileNames>>> = Vec::with_capacity(directories.len());
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|worker| {
                    let directories = &directories;
                    scope.spawn(move || {
                        directories
                            .iter()
                            .skip(worker)
                            .step_by(threads)
                            .map(|dir| list_names(dir))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut results: Vec<_> = workers
                .into_iter()
                .map(|worker| worker.join().unwrap().into_iter())
                .collect();
            for index in 0..directories.len() {
                listed.push(results[index % threads].next().unwrap());
            }
        });
        let dirs = directories
            .into_iter()
            .zip(listed)
            .filter_map(|(dir, names)| names.map(|names| (dir, names)))
            .collect();
        Self { dirs }
    }

    /// The directories in search order that may hold `name`.
    pub fn candidates<'a>(&'a self, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
        let key = name_key(name.as_ref());
        self.dirs
            .iter()
            .filter(move |(_, names)| names.as_ref().is_none_or(|names| names.contains(&key)))
            .map(move |(dir, _)| dir.join(name))
    }

    /// The first usable file named one of `names`, trying every name in one directory before
    /// the next directory.
    pub fn find(&self, names: &[String]) -> Option<PathBuf> {
        let keys: Vec<_> = names.iter().map(|name| name_key(name.as_ref())).collect();
        self.dirs.iter().find_map(|(dir, listed)| {
            names
                .iter()
                .zip(&keys)
                .filter(|(_, key)| listed.as_ref().is_none_or(|listed| listed.contains(*key)))
                .map(|(name, _)| dir.join(name))
                .find(|candidate| usable(candidate))
        })
    }
}

/// npm starts a program on Windows through a batch file. The Node.js and the script behind it can
/// run without the command interpreter, which would rewrite some arguments.
pub fn npm_script(program: &Path) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(windows) || !program.extension()?.eq_ignore_ascii_case("cmd") {
        return None;
    }
    let folder = program.parent()?;
    let text = std::fs::read_to_string(program).ok()?;
    let script = text.split('"').find_map(|part| {
        let part = part.strip_prefix(r"%dp0%\")?;
        part.ends_with(".js").then(|| folder.join(part))
    })?;
    let node = std::iter::once(folder.join("node.exe"))
        .chain(
            search_directories()
                .into_iter()
                .map(|folder| folder.join("node.exe")),
        )
        .find(|node| node.is_file())?;
    script.is_file().then_some((node, script))
}

#[cfg(all(test, windows))]
#[test]
fn an_npm_batch_file_leads_to_its_script() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("pi.cmd");
    let script = folder.path().join(r"node_modules\pi\cli.js");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "").unwrap();
    std::fs::write(folder.path().join("node.exe"), "").unwrap();
    std::fs::write(
        &program,
        "@ECHO off\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n)\r\n\"%_prog%\"  \"%dp0%\\node_modules\\pi\\cli.js\" %*\r\n",
    )
    .unwrap();
    let (node, found) = npm_script(&program).unwrap();
    assert_eq!((node, found), (folder.path().join("node.exe"), script));
    std::fs::write(&program, "@echo off\r\nother.exe %*\r\n").unwrap();
    assert_eq!(npm_script(&program), None);
}

pub fn usable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_scan_matches_a_serial_listing_in_search_order() {
        let root = std::env::temp_dir().join(format!("arco-path-index-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut directories = Vec::new();
        for index in 0..23 {
            let dir = root.join(format!("dir-{index}"));
            if index % 5 != 3 {
                fs::create_dir_all(&dir).unwrap();
                for file in 0..index % 4 {
                    fs::write(dir.join(format!("Agent-{file}.exe")), b"").unwrap();
                }
            }
            directories.push(dir);
        }
        fs::write(root.join("not-a-directory"), b"").unwrap();
        directories.insert(7, root.join("not-a-directory"));
        directories.insert(9, directories[2].clone());
        directories.push(directories[0].clone());

        let mut seen = std::collections::HashSet::new();
        let serial: Vec<_> = directories
            .iter()
            .filter(|dir| seen.insert(name_key(dir.as_os_str())))
            .filter_map(|dir| list_names(dir).map(|names| (dir.clone(), names)))
            .collect();
        let parallel = PathIndex::scan(directories.clone());
        assert_eq!(parallel.dirs, serial);
        assert!(serial.iter().any(|(_, names)| names.is_none()));
        assert!(serial.iter().all(|(dir, _)| !dir.ends_with("dir-3")));
        #[cfg(windows)]
        assert_eq!(
            parallel.find(&["agent-2.exe".into()]),
            Some(root.join("dir-7").join("agent-2.exe"))
        );
        assert!(PathIndex::scan(Vec::new()).dirs.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
