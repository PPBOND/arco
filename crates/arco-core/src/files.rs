use std::{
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
        entries.push(FsEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path().to_string_lossy().into_owned(),
            is_dir: entry.path().is_dir(),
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
                        .to_string_lossy()
                        .into_owned(),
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
fn display_separators(path: String) -> String {
    #[cfg(windows)]
    if path.contains('\\') {
        return path.replace('\\', "/");
    }
    path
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
    assert!(search(plain.path(), "ci.yml").is_empty());
}
