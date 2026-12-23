use super::*;

#[cfg(feature = "acp")]
mod deepseek {
    use super::*;
    const FIRST: &str = "session-00000000-0000-4000-8000-000000000001";
    const SECOND: &str = "session-00000000-0000-4000-8000-000000000002";
    const BROKEN: &str = "session-00000000-0000-4000-8000-000000000003";
    #[tokio::test]
    async fn deepseek_history_search_and_archive_work_without_acp_replay() {
        let root = tempfile::tempdir().unwrap();
        let dsh = root.path().join(".dsh");
        let workspace = dsh.join("storages/workspace.json");
        fs::create_dir_all(workspace.parent().unwrap()).unwrap();
        let project = root.path().join("workspace");
        fs::create_dir(&project).unwrap();

        let rows = seed_logs(&dsh, &project);
        let set_archived = |ids: &[&str]| {
            fs::write(
                &workspace,
                json!({"global":{"archivedSessionIds":ids}}).to_string(),
            )
            .unwrap();
        };
        set_archived(&[SECOND]);
        let core = deepseek_core(&root, dsh.clone(), &project);
        core.refresh_history().await;
        let first = format!("deepseek:{FIRST}");
        let second = format!("deepseek:{SECOND}");
        let actor = assert_history(&core, &first, &second).await;

        fs::write(&workspace, b"invalid JSON").unwrap();
        core.refresh_history().await;
        assert!(core.store.get(&second).unwrap().unwrap().archived);

        core.update_thread(arco_proto::rpc::ThreadUpdateParams {
            thread_id: first.clone(),
            title: Some("My title".into()),
            archived: Some(false),
            pinned: None,
        })
        .unwrap();
        set_archived(&[FIRST]);
        core.refresh_history().await;
        let thread = core.store.get(&first).unwrap().unwrap();
        assert!(thread.archived);
        let effective = core.overlay(thread);
        assert!(!effective.archived);
        assert_eq!(effective.title, "My title");
        assert!(!core.store.get(&second).unwrap().unwrap().archived);
        assert_eq!(search(&core, "searchable answer").len(), 2);

        verify_live_history(&core, &actor, &project, &dsh, &rows, &first).await;
    }

    fn log(dsh: &std::path::Path, id: &str) -> std::path::PathBuf {
        let path = dsh
            .join("sessions/project")
            .join(id)
            .join("session.v4.jsonl.zstd");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn seed_logs(dsh: &std::path::Path, project: &std::path::Path) -> Vec<serde_json::Value> {
        let rows = [
            json!({"type":"turn/start","time":1000,"data":{"turn":1}}),
            json!({"type":"user/message","time":1001,"data":{"id":"user-1","source":{"kind":"user"},"content":[{"type":"text","text":"A searchable question"}]}}),
            json!({"type":"user/message","time":1002,"data":{"source":{"kind":"runtime-context"},"content":[{"type":"text","text":"Private runtime snapshot"}]}}),
            json!({"type":"assistant/message","time":1003,"data":{"message":{"id":"assistant-1","content":[{"type":"reasoning","text":"A hidden thought"},{"type":"text","text":"A searchable answer"}]}}}),
            json!({"type":"session/title","time":1004,"data":{"title":"Native DSH title"}}),
            json!({"type":"turn/end","time":1005,"data":{"turn":1,"reason":{"kind":"completed"}}}),
        ];
        for id in [FIRST, SECOND] {
            let header =
                json!({"type":"session","version":4,"id":id,"cwd":project,"createdAt":999});
            let mut bytes = Vec::new();
            for row in std::iter::once(&header).chain(&rows) {
                let line = format!("{row}\n");
                if id == FIRST {
                    bytes.extend(zstd::encode_all(line.as_bytes(), 1).unwrap());
                } else {
                    bytes.extend_from_slice(line.as_bytes());
                    if row["type"] == "user/message" {
                        bytes.extend_from_slice(b"corrupt row\n");
                    }
                }
            }
            let path = log(dsh, id);
            if id == FIRST {
                let mut tail =
                    zstd::encode_all(b"{\"type\":\"incomplete\"}\n".as_slice(), 1).unwrap();
                tail.truncate(tail.len() - 4);
                bytes.extend(tail);
                fs::write(path, bytes).unwrap();
            } else {
                bytes.extend_from_slice(b"{\"type\":\"torn row");
                fs::write(path.with_file_name("session.v4.jsonl"), bytes).unwrap();
            }
        }
        fs::write(log(dsh, BROKEN), b"bad compressed frame").unwrap();
        rows.into()
    }

    fn deepseek_core(
        root: &tempfile::TempDir,
        dsh: std::path::PathBuf,
        project: &std::path::Path,
    ) -> Arc<Core> {
        let agent = Arc::new(InventoryAgent {
            id: "deepseek",
            auth: Mutex::new(None),
            listing: Mutex::new(Ok(SessionPage {
                sessions: [FIRST, SECOND, BROKEN]
                    .into_iter()
                    .map(|id| {
                        let mut entry = record(id);
                        entry.cwd = Some(project.to_owned());
                        entry
                    })
                    .collect(),
                ..SessionPage::default()
            })),
            initial_usage: None,
        });
        let registry = Registry::new([agent as Arc<dyn Agent>])
            .unwrap()
            .watch_history("deepseek", vec![dsh]);
        let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
        Core::new(home, registry)
    }

    fn search(core: &Core, query: &str) -> Vec<arco_proto::rpc::SearchHit> {
        core.search(SearchParams {
            interactive: None,
            titles_only: None,
            query: query.into(),
            limit: None,
            include_hidden: None,
            include_internal: None,
        })
        .unwrap()
        .hits
    }

    async fn assert_history(
        core: &Arc<Core>,
        first: &str,
        second: &str,
    ) -> Arc<crate::sessions::Thread> {
        let (snapshot, actor) = core.open(first, None).await.unwrap();
        assert_eq!(snapshot.thread.title, "Native DSH title");
        assert_eq!(snapshot.thread.updated_at, 1005);
        assert!(snapshot.thread.resumable);
        assert_eq!(snapshot.items.len(), 5);
        assert_eq!(snapshot.items[1].id, "message:thought:assistant-1");
        assert_eq!(snapshot.items[2].id, "message:agent:assistant-1");
        assert!(matches!(
            snapshot.items[4].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        let (plain, _) = core.open(second, None).await.unwrap();
        assert_eq!(plain.items[2].id, "message:agent:assistant-1");
        assert!(matches!(
            plain.items[4].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        assert_eq!(search(core, "searchable answer")[0].thread.id, first);
        assert!(search(core, "hidden thought").is_empty());
        assert!(search(core, "Private runtime snapshot").is_empty());
        assert!(core.store.get(second).unwrap().unwrap().archived);
        assert!(
            core.store
                .get(&format!("deepseek:{BROKEN}"))
                .unwrap()
                .is_some()
        );

        let (broken, _) = core
            .open(&format!("deepseek:{BROKEN}"), None)
            .await
            .unwrap();
        assert!(matches!(
            broken.items[0].kind,
            arco_proto::ItemKind::Notice { .. }
        ));
        assert!(broken.thread.resumable);
        actor
    }

    async fn verify_live_history(
        core: &Arc<Core>,
        actor: &Arc<crate::sessions::Thread>,
        project: &std::path::Path,
        dsh: &std::path::Path,
        rows: &[serde_json::Value],
        first: &str,
    ) {
        actor
            .send(
                vec![ContentBlock::Text {
                    text: "Continue".into(),
                }],
                None,
                None,
            )
            .await
            .unwrap();
        assert!(actor.is_live());
        write_updated_log(project, dsh, rows);
        core.refresh_history().await;
        assert_eq!(
            core.store.get(first).unwrap().unwrap().title,
            "Native DSH title"
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while actor.snapshot(None).thread.status == ThreadStatus::Running {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        actor.detach(true).await.unwrap();
        core.refresh_history().await;
        assert_eq!(
            core.store.get(first).unwrap().unwrap().title,
            "Refreshed DSH title"
        );

        fs::write(
            log(dsh, FIRST).with_file_name("session.v5.jsonl"),
            b"unsupported version",
        )
        .unwrap();
        core.refresh_history().await;
        assert_eq!(
            core.store.get(first).unwrap().unwrap().title,
            "Refreshed DSH title"
        );
        assert_eq!(search(core, "searchable answer").len(), 2);
    }

    fn write_updated_log(
        project: &std::path::Path,
        dsh: &std::path::Path,
        rows: &[serde_json::Value],
    ) {
        let updated =
            json!({"type":"session/title","time":1006,"data":{"title":"Refreshed DSH title"}});
        let header = json!({"type":"session","version":4,"id":FIRST,"cwd":project,"createdAt":999});
        let updated_rows = std::iter::once(&header)
            .chain(rows)
            .chain(std::iter::once(&updated))
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        fs::write(
            log(dsh, FIRST),
            zstd::encode_all(updated_rows.as_bytes(), 1).unwrap(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn live_status_survives_stale_index_rows_and_history_publication() {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let agent = Arc::new(InventoryAgent {
        id: "kiro",
        auth: Mutex::new(None),
        listing: Mutex::new(Ok(SessionPage::default())),
        initial_usage: None,
    });
    let core = Core::new(home, Registry::new([agent as Arc<dyn Agent>]).unwrap());
    let (live, _actor) = core
        .start(ThreadStartParams {
            parent_id: None,
            agent_id: "kiro".into(),
            cwd: root.path().to_string_lossy().into_owned(),
            options: BTreeMap::new(),
            content: Vec::new(),
            client_message_id: None,
            recover_only: None,
        })
        .await
        .unwrap();
    let mut stale = summary("kiro", record("in-memory"));
    core.store.attached(&stale, &stale.title).unwrap();
    stale.title = "Indexed session".into();
    let changes = core
        .store
        .mark(&stale, None, "new history", &stale.title)
        .unwrap();
    let saved = core.store.get(&live.id).unwrap().unwrap();
    assert!(!saved.live);
    assert_eq!(saved.status, ThreadStatus::Idle);
    assert!(saved.updated_at < live.updated_at);

    let listed = core.threads(ThreadsListParams::default()).unwrap().threads;
    let indexed = core.indexed_thread(&live.id).unwrap().unwrap();
    let hits = core
        .search(SearchParams {
            interactive: None,
            titles_only: None,
            query: stale.title.clone(),
            limit: None,
            include_hidden: None,
            include_internal: None,
        })
        .unwrap()
        .hits;
    let mut events = core.events.subscribe();
    core.publish_history(changes);
    let event = events.try_recv().unwrap();
    let ServerEvent::ThreadsUpserted { threads } = &*event else {
        panic!("Expected an upsert, got {event:?}");
    };
    for thread in [&listed[0], &indexed, &hits[0].thread, &threads[0]] {
        assert_eq!(thread.id, live.id);
        assert_eq!(thread.title, stale.title);
        assert_eq!(thread.updated_at, live.updated_at);
        assert_eq!(thread.status, ThreadStatus::Running);
        assert!(thread.live);
    }
}

#[cfg(feature = "codex")]
#[tokio::test]
async fn codex_profiles_keep_identical_native_ids_in_their_own_history() {
    let root = tempfile::tempdir().unwrap();
    let profiles = [("codex", "first"), ("codex-0123456789abcdef", "second")];
    let agents = profiles.map(|(id, _)| {
        Arc::new(InventoryAgent {
            id,
            auth: Mutex::new(None),
            initial_usage: None,
            listing: Mutex::new(Err(internal("native history must not require a runtime"))),
        }) as Arc<dyn Agent>
    });
    verify_profile_isolation(agents, profiles, root).await
}

#[cfg(feature = "codex")]
async fn verify_profile_isolation(
    agents: [Arc<dyn arco_agent_api::Agent>; 2],
    profiles: [(&str, &str); 2],
    root: tempfile::TempDir,
) {
    let mut registry = Registry::new(agents).unwrap();
    for (id, text) in profiles {
        let native = root.path().join(text);
        fs::create_dir(&native).unwrap();
        let state = rusqlite::Connection::open(native.join("state_1.sqlite")).unwrap();
        state
            .execute_batch(
                "CREATE TABLE threads(id, source);
                 INSERT INTO threads VALUES ('same', 'cli');",
            )
            .unwrap();
        let db = rusqlite::Connection::open(native.join("thread_history_1.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE thread_history_projection_state(thread_id, next_rollout_ordinal);
                 INSERT INTO thread_history_projection_state VALUES ('same', 1);
                 CREATE TABLE thread_items(thread_id, rollout_ordinal, item_json, turn_id,
                    started_at_ms, created_at_ms, completed_at_ms);",
        )
        .unwrap();
        let item = json!({"id":text, "type":"agentMessage", "text":text});
        db.execute(
            "INSERT INTO thread_items VALUES ('same', 0, ?1, 'turn', NULL, 10, NULL)",
            [item.to_string()],
        )
        .unwrap();
        registry = registry.watch_history(id, vec![native]);
    }
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let core = Core::new(home, registry);
    core.refresh_history().await;
    for (id, text) in profiles {
        let thread = core.store.get(&format!("{id}:same")).unwrap().unwrap();
        assert_eq!(thread.agent_id, id);
        let (owner, cached) = core.codex_location(&thread).await.unwrap().unwrap();
        assert_eq!(owner, root.path().join(text));
        assert_eq!(cached, Some(Vec::new()));
        let page = core
            .read_history_page(&thread, u64::MAX, 1, false)
            .await
            .unwrap();
        assert_eq!(page.items[0].id, text);
        let hits = core.find_history_projection(&thread, text).await.unwrap();
        assert_eq!(hits.matches.len(), 1);
        let agent = core.registry().get(id).unwrap();
        let local = core
            .read_for_index(&agent, &thread, false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(local.items[0].id, text);
    }
}

#[cfg(feature = "pi")]
#[tokio::test]
async fn pi_conversations_are_listed_and_opened_without_pi() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let project = sessions.join("--C--work--");
    fs::create_dir_all(&project).unwrap();
    let file = |id: &str| project.join(format!("2025-12-23T14-26-40-000Z_{id}.jsonl"));
    let head = r#"{"type":"session","version":3,"id":"x","timestamp":"2025-12-23T14:26:40.000Z","cwd":"C:/work"}"#;
    let asked = r#"{"type":"message","id":"a","parentId":null,"timestamp":"2025-12-23T14:26:41.000Z","message":{"role":"user","content":"Tidy the shelf","timestamp":1766500001000}}"#;
    let said = r#"{"type":"message","id":"b","parentId":"a","timestamp":"2025-12-23T14:26:42.000Z","message":{"role":"assistant","content":[{"type":"text","text":"All tidy"}],"model":"opus","stopReason":"stop","timestamp":1766500001500}}"#;
    fs::write(file("used"), format!("{head}\n{asked}\n{said}\n")).unwrap();
    fs::write(file("other"), format!("{head}\n{asked}\n")).unwrap();
    fs::write(file("empty"), format!("{head}\n")).unwrap();

    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let program = arco_agent_api::process::SpawnSpec::new("no-such-pi");
    let agent: Arc<dyn Agent> = Arc::new(arco_agent_pi::PiAgent::new(program, sessions.clone()));
    let registry = Registry::new([agent.clone()])
        .unwrap()
        .watch_history("pi", vec![sessions]);
    let core = Core::new(home, registry);
    let registry = core.registry();
    let past = PastReads::default();
    let mut synced = core
        .scan(&registry, &agent, false, true, &past)
        .await
        .unwrap();
    assert_eq!(synced.failed, 0);
    core.drain(&registry, &agent, &mut synced, None)
        .await
        .unwrap();
    let listed = core.threads(ThreadsListParams::default()).unwrap().threads;
    let names: Vec<_> = listed
        .iter()
        .map(|thread| (thread.id.as_str(), thread.title.as_str()))
        .collect();
    let title = "Tidy the shelf";
    assert_eq!(names, [("pi:used", title), ("pi:other", title)]);
    let opened = core.open_thread("pi:used", None).await.unwrap();
    assert_eq!(opened.items.len(), 3);
    assert_eq!(opened.thread.model.as_deref(), Some("opus"));
    let found = core
        .search(serde_json::from_value(json!({"query":"tidy"})).unwrap())
        .unwrap();
    assert_eq!(found.hits.len(), 2);

    // A session that Pi deleted leaves the list.
    fs::remove_file(file("other")).unwrap();
    core.scan(&registry, &agent, false, true, &past)
        .await
        .unwrap();
    let left = core.threads(ThreadsListParams::default()).unwrap().threads;
    assert_eq!(left.len(), 1);
}
