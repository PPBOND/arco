//! Bound both work per walk and retained path memory. Only the current project
//! is kept, and all requests still validate their root before using this list.
use super::{FsFindParams, FsFindResult, Result, directory, display_separators, page_limit};
use ignore::WalkBuilder;
use std::{
    collections::BinaryHeap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const VISIT_LIMIT: usize = 100_000;
const CACHE_BYTES: usize = 24 * 1024 * 1024;

struct Entry {
    path: String,
    folded: String,
    name: usize,
    file: bool,
    mask: u64,
}

fn mask(s: &str) -> u64 {
    // False positives are fine. Every byte of a subsequence must be present.
    s.bytes().fold(0, |bits, b| bits | (1u64 << (b & 63)))
}
impl Entry {
    fn new(path: String, file: bool) -> Self {
        let folded = path.to_lowercase();
        let name = folded.rfind('/').map_or(0, |i| i + 1);
        let mask = mask(&folded);
        Self {
            path,
            folded,
            name,
            file,
            mask,
        }
    }
}

struct Query {
    text: String,
    mask: u64,
    length: usize,
    words: Vec<String>,
}
type Rank = (u8, usize, usize, usize);

impl Query {
    fn new(text: &str) -> Self {
        let text = display_separators(text.trim().to_lowercase());
        let length = text.chars().count();
        let words: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
        let mask = words.iter().fold(0, |bits, v| bits | mask(v));
        Self {
            text,
            mask,
            length,
            words,
        }
    }

    fn rank(&self, e: &Entry) -> Option<Rank> {
        if e.mask & self.mask != self.mask {
            return None;
        }
        let path = &e.folded;
        let name = &path[e.name..];
        let q = self.text.as_str();
        let key = |tier, offset| Some((tier, offset, path.len(), name.len()));
        if q.is_empty() {
            return Some((0, 0, 0, path.len()));
        }
        if path == q && q.contains('/') {
            return key(0, 0);
        }
        if name == q {
            return key(1, 0);
        }
        if name.rsplit_once('.').is_some_and(|(stem, _)| stem == q) {
            return key(2, 0);
        }
        if name.starts_with(q) {
            return key(3, 0);
        }
        if let Some(at) = name.find(q) {
            let boundary = name[..at]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_alphanumeric());
            return key(if boundary { 4 } else { 5 }, at);
        }
        if let Some(at) = path.find(q) {
            return key(6, at);
        }
        if self.words.len() > 1 {
            let mut name_hits = 0;
            for word in &self.words {
                if name.contains(word) {
                    name_hits += 1;
                } else if !path.contains(word) {
                    return None;
                }
            }
            return key(7, self.words.len() - name_hits);
        }
        if self.length < 2 {
            return None;
        }
        if self.length <= 3 && q.is_ascii() && Self::matches_initials(e, q) {
            return key(8, 0);
        }
        if let Some(span) = subsequence(name, q)
            && (self.length >= 4 || span <= self.length * 2)
        {
            return key(8, span);
        }
        if self.length >= 4 {
            return key(9, subsequence(path, q)?);
        }
        None
    }

    fn matches_initials(e: &Entry, q: &str) -> bool {
        // Short initials such as NAS should find NetworkAdapterService, but
        // must not pick up unrelated characters spread across a directory tree.
        let original = e.path.rsplit('/').next().unwrap_or(&e.path);
        let mut previous = None;
        let mut initials = original.chars().filter_map(|ch| {
            let boundary = previous.is_none_or(|p: char| {
                !p.is_alphanumeric() || (p.is_lowercase() && ch.is_uppercase())
            });
            previous = Some(ch);
            (boundary && ch.is_ascii_alphanumeric()).then(|| ch.to_ascii_lowercase())
        });
        q.chars().all(|ch| initials.next() == Some(ch))
    }
}

// Count characters, not UTF-8 bytes, so CJK and Latin abbreviations have
// the same gap penalty. Match a compact suffix after the first forward pass.
fn subsequence(candidate: &str, query: &str) -> Option<usize> {
    let mut chars = candidate.char_indices();
    let mut end = 0;
    for c in query.chars() {
        end = chars.find(|&(_, v)| v == c)?.0 + c.len_utf8();
    }
    let mut backwards = candidate[..end].chars().rev().enumerate();
    let mut span = 0;
    for c in query.chars().rev() {
        span = backwards.find(|&(_, v)| v == c)?.0 + 1;
    }
    Some(span)
}

struct Snapshot {
    root: PathBuf,
    entries: Vec<Entry>,
    dirty: Arc<AtomicBool>,
    created: Instant,
    watcher: Option<notify::RecommendedWatcher>,
}

impl Snapshot {
    fn valid(&self) -> bool {
        let ttl = if self.watcher.is_some() {
            Duration::from_secs(10)
        } else {
            Duration::from_millis(750)
        };
        self.created.elapsed() < ttl && !self.dirty.load(Ordering::Acquire)
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn watch(root: &Path, dirty: Arc<AtomicBool>) -> Option<notify::RecommendedWatcher> {
        use notify::{EventKind, RecursiveMode, Watcher, event::ModifyKind};
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let changed = match event {
                    Err(_) => true,
                    Ok(e) => {
                        e.need_rescan()
                            || match e.kind {
                                EventKind::Access(_) => false,
                                EventKind::Modify(
                                    ModifyKind::Data(_) | ModifyKind::Metadata(_),
                                ) => e.paths.iter().any(|path| {
                                    path.file_name().is_some_and(|n| {
                                        n == ".gitignore" || n == ".ignore" || n == "exclude"
                                    })
                                }),
                                _ => true,
                            }
                    }
                };
                if changed {
                    dirty.store(true, Ordering::Release);
                }
            })
            .ok()?;
        watcher.watch(root, RecursiveMode::Recursive).ok()?;
        Some(watcher)
    }
    // Avoid a second recursive walk to establish per-directory inotify watches.
    #[cfg(not(any(windows, target_os = "macos")))]
    fn watch(_: &Path, _: Arc<AtomicBool>) -> Option<notify::RecommendedWatcher> {
        None
    }

    fn build(root: PathBuf, params: &FsFindParams, cache: bool) -> (Self, FsFindResult) {
        let query = Query::new(&params.query);
        let limit = page_limit(params.limit, 50, 500);
        let mut best = BinaryHeap::with_capacity(limit);
        let mut keep = cache;
        let dirty = Arc::new(AtomicBool::new(false));
        let watcher = if cache {
            Self::watch(&root, dirty.clone())
        } else {
            None
        };
        let in_repo = root.ancestors().any(|dir| dir.join(".git").exists());
        let mut entries = Vec::new();
        let mut size = 0;
        for entry in WalkBuilder::new(&root)
            .hidden(!in_repo)
            .require_git(false)
            .filter_entry(|entry| !entry.file_name().eq_ignore_ascii_case(".git"))
            .build()
            .take(VISIT_LIMIT)
            .flatten()
        {
            if entry.depth() == 0 {
                continue;
            }
            let Ok(path) = entry.path().strip_prefix(&root) else {
                continue;
            };
            let path = display_separators(path.to_string_lossy().into_owned());
            let e = Entry::new(path, entry.file_type().is_some_and(|kind| kind.is_file()));
            if (params.files_only != Some(true) || e.file)
                && let Some(rank) = query.rank(&e)
            {
                offer(&mut best, limit, rank, &e.path, |s| s.to_owned());
            }
            if keep && !Self::retain_entry(&mut entries, &mut size, e) {
                keep = false;
                dirty.store(true, Ordering::Release);
            }
        }
        entries.shrink_to_fit();
        let result = FsFindResult {
            paths: best
                .into_sorted_vec()
                .into_iter()
                .map(|(_, path)| path)
                .collect(),
        };
        (
            Self {
                root,
                entries,
                dirty,
                watcher,
                created: Instant::now(),
            },
            result,
        )
    }

    fn retain_entry(entries: &mut Vec<Entry>, size: &mut usize, e: Entry) -> bool {
        *size += e.path.capacity() + e.folded.capacity();
        if *size + (entries.len() + 1) * size_of::<Entry>() > CACHE_BYTES {
            // Continue the single pass for this result without keeping
            // an over*sized or incomplete index for the next query.
            *entries = Vec::new();
            return false;
        }
        entries.push(e);
        true
    }

    fn search(&self, params: &FsFindParams) -> FsFindResult {
        let query = Query::new(&params.query);
        let limit = page_limit(params.limit, 50, 500);
        let mut best = BinaryHeap::with_capacity(limit);
        for e in &self.entries {
            if params.files_only == Some(true) && !e.file {
                continue;
            }
            let Some(rank) = query.rank(e) else {
                continue;
            };
            offer(&mut best, limit, rank, &e.path, |s| s);
        }
        FsFindResult {
            paths: best
                .into_sorted_vec()
                .into_iter()
                .map(|(_, p)| p.to_owned())
                .collect(),
        }
    }
}

// Allocate a path only for a candidate that makes the bounded result set.
// A cached search borrows paths until the final ordering is known.
fn offer<'a, T: Ord + AsRef<str>>(
    best: &mut BinaryHeap<(Rank, T)>,
    limit: usize,
    rank: Rank,
    path: &'a str,
    store: impl FnOnce(&'a str) -> T,
) {
    if best.len() < limit {
        best.push((rank, store(path)));
    } else if let Some(mut worst) = best.peek_mut()
        && (rank, path) < (worst.0, worst.1.as_ref())
    {
        *worst = (rank, store(path));
    }
}

#[derive(Default)]
pub(crate) struct Finder(Option<Snapshot>);
impl Finder {
    pub(crate) fn expire(&mut self) {
        if self.0.as_ref().is_some_and(|s| !s.valid()) {
            self.0 = None;
        }
    }
    pub(crate) fn find(&mut self, params: FsFindParams) -> Result<FsFindResult> {
        let root = directory(Path::new(&params.cwd))?;
        self.expire();
        if self.0.as_ref().is_some_and(|s| s.root != root) {
            self.0 = None;
        }
        let result = if let Some(snapshot) = &self.0 {
            snapshot.search(&params)
        } else {
            let (snapshot, result) = Snapshot::build(root, &params, true);
            self.0 = Some(snapshot);
            result
        };
        self.expire();
        Ok(result)
    }
}
pub fn find(params: FsFindParams) -> Result<FsFindResult> {
    Ok(Snapshot::build(directory(Path::new(&params.cwd))?, &params, false).1)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn params(p: &Path, q: &str, limit: u32) -> FsFindParams {
        FsFindParams {
            cwd: p.to_string_lossy().into_owned(),
            query: q.into(),
            limit: Some(limit),
            files_only: Some(true),
        }
    }
    #[test]
    fn ranks_exact_names_stems_and_boundaries_before_directory_and_fuzzy_hits() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();
        for f in [
            "nas/index.rs",
            "src/NetworkAdapterService.rs",
            "lib/NAS.rs",
            "nas",
            "nasty.rs",
            "test-nas.rs",
            "bananas.md",
            "news/a/s.rs",
            "src/配置中心.rs",
            "src/配置.rs",
        ] {
            let f = if f == "nas" { "src/nas" } else { f };
            let path = p.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let mut cache = Finder::default();
        assert_eq!(
            cache.find(params(p, "NAS", 10)).unwrap().paths,
            [
                "src/nas",
                "lib/NAS.rs",
                "nasty.rs",
                "test-nas.rs",
                "bananas.md",
                "nas/index.rs",
                "src/NetworkAdapterService.rs"
            ]
        );
        assert_eq!(
            cache.find(params(p, " 配置 ", 1)).unwrap().paths,
            ["src/配置.rs"]
        );
        assert_eq!(
            cache.find(params(p, "nas index", 2)).unwrap().paths,
            ["nas/index.rs"]
        );
        assert_eq!(
            cache.find(params(p, "lib/nas.rs", 2)).unwrap().paths,
            ["lib/NAS.rs"]
        );
        assert_eq!(cache.find(params(p, "nsy", 1)).unwrap().paths, ["nasty.rs"]);
    }
    #[test]
    fn cached_files_obey_ignores_mode_invalidation_and_root_changes() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let p = one.path();
        std::fs::write(p.join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::create_dir(p.join("docs")).unwrap();
        std::fs::write(p.join("ignored.rs"), "").unwrap();
        std::fs::write(p.join("main.rs"), "").unwrap();
        let mut finder = Finder::default();
        assert_eq!(finder.find(params(p, "", 10)).unwrap().paths, ["main.rs"]);
        let mut all = params(p, "docs", 10);
        all.files_only = None;
        assert_eq!(finder.find(all).unwrap().paths, ["docs"]);
        std::fs::rename(p.join("main.rs"), p.join("renamed.rs")).unwrap();
        if let Some(s) = &finder.0 {
            s.dirty.store(true, Ordering::Release);
        }
        assert_eq!(
            finder.find(params(p, ".rs", 10)).unwrap().paths,
            ["renamed.rs"]
        );
        assert!(
            finder
                .find(params(two.path(), ".rs", 10))
                .unwrap()
                .paths
                .is_empty()
        );
    }
}
