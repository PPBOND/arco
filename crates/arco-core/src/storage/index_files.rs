use super::*;

pub(super) const INDEX_FILES: [&str; 4] = [
    INDEX_FILE,
    "index-v7.db-wal",
    "index-v7.db-shm",
    "index-v7.db-journal",
];

pub(super) fn validate(root: &Path) -> Result<()> {
    let canonical = fs::canonicalize(root).map_err(internal)?;
    for name in INDEX_FILES {
        let path = root.join(name);
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && (metadata.file_type().is_symlink()
                || fs::canonicalize(&path).map_err(internal)? != canonical.join(name))
        {
            return Err(internal("Index file redirects outside its location"));
        }
    }
    Ok(())
}
