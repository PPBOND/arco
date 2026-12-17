use super::*;

#[test]
fn search_preview_backfills_old_indexes_and_does_not_truncate_full_search() {
    let root = tempfile::tempdir().unwrap();
    let thread = batch_thread(1);
    let preview = SearchScope {
        titles_only: true,
        ..EVERYTHING
    };
    {
        let index = Index::open(root.path()).unwrap();
        let title = format!("alpha {} omega", "字".repeat(TITLE_PREVIEW_CHARS));
        index
            .index(&thread, Some("m"), &Projection::default(), &title)
            .unwrap();
        index
            .0
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE search_titles")
            .unwrap();
    }
    let index = Index::open(root.path()).unwrap();
    let find = |q, scope| index.search(q, 10, "{}", scope, |_| true).unwrap();
    assert_eq!(find("alp", preview).len(), 1);
    assert!(find("omega", preview).is_empty());
    assert_eq!(find("ome", EVERYTHING).len(), 1);
    index.rename(&thread.id, "beta").unwrap();
    assert!(find("alp", preview).is_empty());
    assert_eq!(find("bet", preview).len(), 1);
}

#[test]
fn search_cache_reuses_only_safe_empty_prefixes() {
    let mut cache = SearchCache::default();
    cache.remember("xyz", 6, EVERYTHING, &[], &[]);
    assert!(cache.lookup(0, "", "", "xyzabc", 100, EVERYTHING).is_some());
    assert!(cache.lookup(0, "", "", "xy", 6, EVERYTHING).is_none());
    assert!(cache.lookup(0, "", "", "xyz-abc", 6, EVERYTHING).is_none());
    assert!(
        cache
            .lookup(
                0,
                "",
                "",
                "xyzabc",
                6,
                SearchScope {
                    titles_only: true,
                    ..EVERYTHING
                }
            )
            .is_none()
    );
    assert!(cache.lookup(1, "", "", "xyzabc", 6, EVERYTHING).is_none());
    // Pages ranked before the list predicate changed are dropped.
    cache.remember("xyz", 6, EVERYTHING, &[], &[]);
    assert!(cache.lookup(1, "", "", "xyzabc", 6, EVERYTHING).is_some());
    assert!(
        cache
            .lookup(1, "", "hidden", "xyzabc", 6, EVERYTHING)
            .is_none()
    );
}

#[test]
fn search_cache_shares_unchanged_summaries_only() {
    let mut cache = SearchCache::default();
    let mut hit = SearchHit {
        thread: batch_thread(1),
        item_id: None,
        snippet: "one".into(),
    };
    cache.remember("a", 20, EVERYTHING, std::slice::from_ref(&hit), &[1]);
    hit.snippet = "two".into();
    cache.remember("ab", 20, EVERYTHING, std::slice::from_ref(&hit), &[1]);
    let first = &cache.recent[1].hits[0];
    let second = &cache.recent[0].hits[0];
    assert!(Arc::ptr_eq(&first.thread, &second.thread));
    assert_eq!(first.to_hit().snippet, "one");
    assert_eq!(second.to_hit().snippet, "two");
    hit.thread.title.push('!');
    cache.remember("abc", 20, EVERYTHING, &[hit], &[1]);
    assert!(!Arc::ptr_eq(
        &cache.recent[0].hits[0].thread,
        &cache.recent[1].hits[0].thread
    ));
}
