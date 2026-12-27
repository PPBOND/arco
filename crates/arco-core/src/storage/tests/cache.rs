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

/// The index gets a part of what is kept for each thread. That lists, counts and finds the same as
/// all of it would, and a search stays kept beside many threads that it has nothing to do with.
#[test]
fn queries_need_only_a_part_of_the_overlays() {
    use crate::home::{State, ThreadOverlay, WorkflowLink};

    let root = tempfile::tempdir().unwrap();
    let index = Index::open(root.path()).unwrap();
    let mut threads: Vec<_> = (0..7).map(batch_thread).collect();
    for thread in &mut threads {
        thread.cwd = Some("/work".into());
    }
    // Its agent has this one in the archive, and the user took it out.
    threads[1].archived = true;
    index.index_histories(&indexed_histories(&threads)).unwrap();

    let overlays = [
        ThreadOverlay {
            title: Some("Mine".into()),
            options: [("model".to_owned(), "large".to_owned())].into(),
            ..Default::default()
        },
        ThreadOverlay {
            archived: Some(false),
            ..Default::default()
        },
        // Something happened in it since.
        ThreadOverlay {
            archived: Some(true),
            archived_at: Some(1),
            ..Default::default()
        },
        ThreadOverlay {
            archived: Some(true),
            archived_at: Some(1000),
            ..Default::default()
        },
        ThreadOverlay {
            deleted: true,
            ..Default::default()
        },
        ThreadOverlay {
            workflow: Some(WorkflowLink {
                run: "run".into(),
                step: "step".into(),
            }),
            ..Default::default()
        },
        ThreadOverlay {
            archived: Some(true),
            ..Default::default()
        },
    ];
    let mut state = State::default();
    let ids = threads.iter().map(|thread| thread.id.clone());
    state.threads.extend(ids.zip(overlays));
    let idle = |n: usize| format!("codex:01a20000-0000-7000-8000-{n:012}");
    let idle = (0..3000).map(|n| (idle(n), ThreadOverlay::default()));
    state.threads.extend(idle);
    let all = serde_json::to_string(&state.threads).unwrap();
    let listed = state.listed_threads().unwrap();
    println!(
        "{} bytes of overlays, {} are listed",
        all.len(),
        listed.len()
    );
    assert!(all.len() > 256 * 1024 && listed.len() < 1024);

    let members = threads.iter().map(|thread| thread.id.clone()).collect();
    let list = |filter: Filter<'_>, overlays: &str| -> Vec<String> {
        let listed = index.list(&filter, 50, overlays).unwrap();
        listed.into_iter().map(|thread| thread.id).collect()
    };
    let archive = || Filter {
        archived: true,
        ..Filter::default()
    };
    let steps = || Filter {
        parent: Some("workflow:run"),
        ..Filter::default()
    };
    let find = |overlays: &str| -> Vec<String> {
        let hits = index.search("Shared", 10, overlays, EVERYTHING, |_| true);
        hits.unwrap().into_iter().map(|hit| hit.thread.id).collect()
    };
    let kept = || {
        index
            .2
            .as_ref()
            .unwrap()
            .results
            .lock()
            .unwrap()
            .recent
            .len()
    };
    let answers = |overlays: &str| {
        let projects = index.projects(overlays).unwrap();
        let projects = projects.into_iter().map(|p| {
            let times = (p.last_activity_at, p.last_root_activity_at);
            (p.path, p.thread_count, p.root_thread_count, times)
        });
        (
            list(Filter::default(), overlays),
            list(archive(), overlays),
            list(steps(), overlays),
            projects.collect::<Vec<_>>(),
            index.root_coverage(overlays, &members).unwrap(),
            find(overlays),
        )
    };
    let expected = answers(&all);
    assert_eq!(kept(), 0, "all of it is too much to keep");
    assert_eq!(answers(&listed), expected);
    let names = |at: &[usize]| -> Vec<_> { at.iter().map(|at| threads[*at].id.clone()).collect() };
    assert_eq!(expected.0, names(&[2, 1, 0]));
    assert_eq!(expected.1, names(&[6, 3, 2, 1, 0]));
    assert_eq!(expected.2, names(&[5]));
    assert_eq!(expected.5.len(), 6);

    assert_eq!(kept(), 1);
    assert_eq!(find(&listed), expected.5);
    assert_eq!(kept(), 1, "the second search was answered by the first");
    let first = state.threads.get_mut(&threads[0].id).unwrap();
    first.options.insert("effort".into(), "high".into());
    assert_eq!(state.listed_threads().unwrap(), listed);
    let first = state.threads.get_mut(&threads[0].id).unwrap();
    first.deleted = true;
    let fewer = find(&state.listed_threads().unwrap());
    assert_eq!(fewer.len(), 5, "a deleted one is gone at once");
    assert!(!fewer.contains(&threads[0].id));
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
