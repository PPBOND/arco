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
    super::fallback(root, id, cached, profile, &StoreCache::default(), false)
}

/// Files that count from their first line to their last.
fn whole(files: &[PathBuf]) -> Vec<Span> {
    let spans = files.iter().enumerate();
    let spans = spans.map(|(at, path)| Span::whole(&at.to_string(), Some(path.clone())));
    spans.collect()
}

/// The reader of whole rollouts, or the one that reads only their usage.
fn read_rollouts(files: &[PathBuf], id: &str, include_items: bool) -> Result<Transcript> {
    if include_items {
        super::read_rollouts(&whole(files), id)
    } else {
        told(&StoreCache::default(), files, None)
    }
}

/// What the files tell of the usage, and how `turn` ended if it did.
fn told(cache: &StoreCache, files: &[PathBuf], turn: Option<&str>) -> Result<Transcript> {
    Ok(cache.log(&whole(files))?.transcript(turn))
}

#[path = "tests/cache.rs"]
mod cache;
#[path = "tests/catalog.rs"]
mod catalog;
#[path = "tests/kept.rs"]
mod kept;
#[path = "tests/lineage.rs"]
mod lineage;
#[path = "tests/mail.rs"]
mod mail;
#[path = "tests/outline.rs"]
mod outline;
pub(crate) use outline::{Counted, bytes_read, count};
#[path = "tests/paging.rs"]
mod paging;
#[path = "tests/projection.rs"]
mod projection;
#[path = "tests/resume.rs"]
mod resume;
#[path = "tests/rollouts.rs"]
mod rollouts;
