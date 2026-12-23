use super::*;

/// Most cases read a store once, so nothing is known from an earlier read.
fn inventory(root: &Path, profile: bool) -> Result<Inventory> {
    super::inventory(root, profile, &StoreCache::default())
}

fn fallback(
    root: &Path,
    id: &str,
    cached: Option<Vec<PathBuf>>,
    profile: bool,
) -> Result<Option<Transcript>> {
    super::fallback(root, id, cached, profile, &StoreCache::default())
}

/// The reader of whole rollouts, or the one that reads only their usage.
fn read_rollouts(parts: &[PathBuf], id: &str, include_items: bool) -> Result<Transcript> {
    if include_items {
        super::read_rollouts(parts, id)
    } else {
        StoreCache::default().usage(parts, None)
    }
}

#[path = "tests/cache.rs"]
mod cache;
#[path = "tests/catalog.rs"]
mod catalog;
#[path = "tests/paging.rs"]
mod paging;
#[path = "tests/projection.rs"]
mod projection;
#[path = "tests/resume.rs"]
mod resume;
#[path = "tests/rollouts.rs"]
mod rollouts;
