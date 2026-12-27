use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};

use arco_agent_api::Result;
use arco_proto::rpc::{FsEntry, FsFindParams, FsFindResult, FsListResult};
use ignore::WalkBuilder;

use crate::{bad_request, internal, page_limit};

pub(crate) fn normalize(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let resolved = fs::canonicalize(&absolute).unwrap_or(absolute);
    display_path(resolved)
}

pub(crate) fn display_path(resolved: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = resolved.to_string_lossy();
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(local) = text.strip_prefix(r"\\?\")
            && local.as_bytes().get(1) == Some(&b':')
        {
            return PathBuf::from(local);
        }
    }
    resolved
}

pub(crate) fn directory(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(raw) = path.to_str()
        && matches!(crate::ssh_projects::project(raw), Some((_, false)))
    {
        return Err(bad_request(
            "Remote project is disconnected. Open the SSH folder again.",
        ));
    }
    if !path.is_absolute() || !path.is_dir() {
        return Err(bad_request(format!(
            "Expected an existing absolute directory: {}",
            path.display()
        )));
    }
    Ok(normalize(path))
}

pub fn list(path: &Path) -> Result<FsListResult> {
    list_directory(path, false)
}

/// The folders in a folder, or the drives, for choosing a project. Hidden folders are left out.
pub(crate) fn folders(path: &Path) -> Result<FsListResult> {
    list_directory(path, true)
}

fn list_directory(path: &Path, folders_only: bool) -> Result<FsListResult> {
    #[cfg(windows)]
    if path.as_os_str().is_empty() {
        return Ok(FsListResult {
            path: String::new(),
            parent: None,
            entries: (b'A'..=b'Z')
                .map(|letter| format!("{}:\\", char::from(letter)))
                .filter(|path| Path::new(path).is_dir())
                .map(|path| FsEntry {
                    name: path.clone(),
                    path,
                    is_dir: true,
                })
                .collect(),
        });
    }
    let path = directory(path)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(internal)? {
        let entry = entry.map_err(internal)?;
        let path = entry.path();
        let is_dir = match entry.file_type() {
            Ok(kind) if !kind.is_symlink() => kind.is_dir(),
            // Follow directory links and keep the previous fallback on lookup errors.
            _ => path.is_dir(),
        };
        if folders_only && !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if folders_only && hidden(&entry, &name) {
            continue;
        }
        entries.push(FsEntry {
            name,
            path: path.to_string_lossy().into_owned(),
            is_dir,
        });
    }
    entries
        .sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase(), entry.name.clone()));
    let parent = path
        .parent()
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| cfg!(windows).then(String::new));
    Ok(FsListResult {
        path: path.to_string_lossy().into_owned(),
        parent,
        entries,
    })
}

fn hidden(_entry: &fs::DirEntry, name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
        if _entry
            .metadata()
            .is_ok_and(|meta| meta.file_attributes() & HIDDEN_OR_SYSTEM != 0)
        {
            return true;
        }
    }
    name.starts_with('.')
}

/// The path of a new folder in `parent`. The name works on every system.
pub(crate) fn new_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    let valid = !name.is_empty()
        && name.len() <= 255
        && !name.ends_with('.')
        && !name.contains(|c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c));
    if !valid {
        return Err(bad_request("Invalid folder name"));
    }
    Ok(parent.join(name))
}

pub(crate) fn workspace_entries(root: &Path, raw: &str) -> Result<Vec<FsEntry>> {
    let path = crate::workspace::review::tree_directory(root, raw)?;
    let in_repository = root.ancestors().any(|dir| dir.join(".git").exists());
    let mut entries = Vec::new();
    for entry in WalkBuilder::new(&path)
        .hidden(!in_repository)
        .require_git(false)
        .max_depth(Some(1))
        .filter_entry(|entry| !entry.file_name().eq_ignore_ascii_case(".git"))
        .build()
    {
        let entry = entry.map_err(internal)?;
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_file() || kind.is_dir() {
            entries.push(FsEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: display_separators(
                    entry
                        .path()
                        .strip_prefix(root)
                        .map_err(internal)?
                        .to_string_lossy(),
                ),
                is_dir: kind.is_dir(),
            });
        }
    }
    entries
        .sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase(), entry.name.clone()));
    Ok(entries)
}

mod search;
fn display_separators(path: Cow<'_, str>) -> String {
    #[cfg(windows)]
    if path.contains('\\') {
        return path.replace('\\', "/");
    }
    path.into_owned()
}
pub(crate) use search::Finder;
pub use search::find;

#[cfg(all(test, unix))]
#[test]
fn file_search_keeps_backslashes_inside_posix_file_names() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(r"a\b.txt"), "").unwrap();
    let result = find(FsFindParams {
        cwd: root.path().to_string_lossy().into_owned(),
        query: r"a\b".into(),
        limit: None,
        files_only: None,
    })
    .unwrap();
    assert_eq!(result.paths, [r"a\b.txt"]);
}

#[cfg(test)]
#[test]
fn a_project_is_chosen_among_visible_folders() {
    let temp = tempfile::tempdir().unwrap();
    for dir in ["app", "Docs", ".cache"] {
        fs::create_dir(temp.path().join(dir)).unwrap();
    }
    fs::write(temp.path().join("notes.txt"), "").unwrap();
    let result = folders(temp.path()).unwrap();
    let names: Vec<_> = result.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["app", "Docs"]);
    assert!(result.parent.is_some());
    #[cfg(windows)]
    assert!(!folders(Path::new("")).unwrap().entries.is_empty());

    assert_eq!(
        new_folder(temp.path(), " 新项目 ").unwrap(),
        temp.path().join("新项目")
    );
    for name in [
        "", " ", ".", "..", "a/b", r"a\b", "C:x", "what?", "end.", "a\nb",
    ] {
        assert!(new_folder(temp.path(), name).is_err(), "{name:?}");
    }
}

#[cfg(all(test, unix))]
#[test]
fn listings_follow_directory_links_and_keep_broken_links_as_files() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join(".target")).unwrap();
    symlink(".target", root.join("visible")).unwrap();
    symlink("missing", root.join("broken")).unwrap();

    let all = list(root).unwrap();
    let entries: Vec<_> = all
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir))
        .collect();
    assert_eq!(
        entries,
        [(".target", true), ("visible", true), ("broken", false)]
    );
    let visible = folders(root).unwrap();
    assert_eq!(visible.entries.len(), 1);
    assert_eq!(visible.entries[0].name, "visible");
}

#[cfg(test)]
#[test]
fn file_search_ranks_names_first_and_lists_hidden_entries_in_repositories() {
    let repo = tempfile::tempdir().unwrap();
    for dir in [".git", ".github", "src", "a/b/c", "composer"] {
        fs::create_dir_all(repo.path().join(dir)).unwrap();
    }
    for file in [
        ".git/config",
        ".github/ci.yml",
        "src/Composer.tsx",
        "a/b/c/composer.rs",
        "composer/index.ts",
    ] {
        fs::write(repo.path().join(file), "").unwrap();
    }
    let search = |root: &Path, query: &str| {
        find(FsFindParams {
            cwd: root.to_string_lossy().into_owned(),
            query: query.into(),
            limit: None,
            files_only: None,
        })
        .unwrap()
        .paths
    };
    assert_eq!(
        search(repo.path(), "composer"),
        [
            "composer",
            "src/Composer.tsx",
            "a/b/c/composer.rs",
            "composer/index.ts"
        ]
    );
    assert_eq!(search(repo.path(), "ci.yml"), [".github/ci.yml"]);
    assert!(search(repo.path(), "config").is_empty());

    let plain = tempfile::tempdir().unwrap();
    fs::create_dir_all(plain.path().join(".cache")).unwrap();
    fs::write(plain.path().join(".cache/ci.yml"), "").unwrap();
    // CI may put the temporary directory inside a checkout.
    let inside = plain.path().ancestors().any(|p| p.join(".git").exists());
    let expected = if inside {
        vec![".cache/ci.yml"]
    } else {
        vec![]
    };
    assert_eq!(search(plain.path(), "ci.yml"), expected);
}
