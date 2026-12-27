//! The index reads Claude Code's and Pi's sessions from where the scan found them.
use super::*;
use std::path::{Path, PathBuf};

const PROJECTS: usize = 10;

fn time(n: usize) -> String {
    let (hour, minute, second) = (n / 3600, n / 60 % 60, n % 60);
    format!("2026-12-20T{hour:02}:{minute:02}:{second:02}.000Z")
}

fn id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// Writes a session with one message. No two of them are from the same time.
fn write(agent: &str, root: &Path, project: usize, n: usize, text: &str) -> PathBuf {
    let folder = root.join(format!("project-{project}"));
    fs::create_dir_all(&folder).unwrap();
    let (id, time) = (id(n), time(n));
    // Both write the kind and the role of a message in front.
    let (name, rows) = if agent == "pi" {
        let head = format!(
            r#"{{"type":"session","version":3,"id":"{id}","timestamp":"{time}","cwd":"/work"}}"#
        );
        let row = format!(
            r#"{{"type":"message","id":"a","parentId":null,"timestamp":"{time}","message":{{"role":"user","content":"{text}","timestamp":1797724800000}}}}"#
        );
        (format!("time_{id}.jsonl"), format!("{head}\n{row}\n"))
    } else {
        let row = format!(
            r#"{{"type":"user","uuid":"{id}","parentUuid":null,"sessionId":"{id}","cwd":"/work","entrypoint":"cli","timestamp":"{time}","message":{{"role":"user","content":"{text}"}}}}"#
        );
        (format!("{id}.jsonl"), format!("{row}\n"))
    };
    let path = folder.join(name);
    fs::write(&path, rows).unwrap();
    path
}

fn core(home: PathBuf, agents: &[(Arc<dyn Agent>, &Path)]) -> Arc<Core> {
    let registry = Registry::new(agents.iter().map(|(agent, _)| agent.clone())).unwrap();
    let registry = agents.iter().fold(registry, |registry, (agent, root)| {
        registry.watch_history(agent.id(), vec![root.to_path_buf()])
    });
    let user = home.parent().unwrap().to_owned();
    Core::new(Home::open(home, user).unwrap(), registry)
}

fn installed(agent: &str, root: &Path) -> Arc<dyn Agent> {
    if agent == "pi" {
        let program = arco_agent_api::process::SpawnSpec::new("no-such-pi");
        Arc::new(arco_agent_pi::PiAgent::new(program, root.to_owned()))
    } else {
        Arc::new(arco_agent_claude::ClaudeAgent::from_spec(None, root))
    }
}

async fn scan(core: &Core, agent: &Arc<dyn Agent>) -> Synced {
    let past = PastReads::default();
    let registry = core.registry();
    let synced = core.scan(&registry, agent, false, true, &past).await;
    synced.unwrap()
}

async fn drain(core: &Core, agent: &Arc<dyn Agent>, mut synced: Synced) -> usize {
    let registry = core.registry();
    let drained = core.drain(&registry, agent, &mut synced, None).await;
    drained.unwrap();
    assert_eq!(synced.failed, 0);
    synced.indexed
}

fn found(core: &Core, query: &str) -> Vec<String> {
    let query: SearchParams = serde_json::from_value(json!({"query":query})).unwrap();
    let hits = core.search(query).unwrap().hits;
    hits.into_iter().map(|hit| hit.thread.id).collect()
}

/// Indexes the same files twice. The first agent cannot find any session by its id, so all that
/// gets into that index comes from the files of the scan. The other core looks for each session.
async fn indexes_alike(name: &'static str, count: usize) {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    for n in 0..count {
        write(name, &sessions, n % PROJECTS, n, &format!("question{n}"));
    }
    let blind: Arc<dyn Agent> = CountingAgent::new(name, Vec::new());
    let agent = installed(name, &sessions);
    let mut indexes = Vec::new();
    for (home, agent) in [("scanned", blind), ("looked-up", agent)] {
        let core = core(
            root.path().join(home),
            &[(agent.clone(), sessions.as_path())],
        );
        let synced = scan(&core, &agent).await;
        assert_eq!(synced.queue.len(), count);
        if home == "looked-up" {
            core.native_reads.scanned.forget();
        }
        let started = Instant::now();
        assert_eq!(drain(&core, &agent, synced).await, count);
        println!("{name}, {count} files, {home}: {:.2?}", started.elapsed());
        let last = format!("question{}", count - 1);
        assert_eq!(found(&core, &last), [format!("{name}:{}", id(count - 1))]);
        assert!(scan(&core, &agent).await.queue.is_empty());
        indexes.push(core.store.pi_rows());
    }
    assert_eq!(indexes[0], indexes[1]);
}

#[tokio::test]
async fn sessions_are_read_from_where_the_scan_found_them() {
    for name in ["claude", "pi"] {
        indexes_alike(name, 100).await;
    }
}

#[tokio::test]
#[ignore = "prints how long 1,000 small sessions take in both ways"]
async fn a_thousand_sessions_are_read_from_where_the_scan_found_them() {
    for name in ["claude", "pi"] {
        indexes_alike(name, 1000).await;
    }
}

#[tokio::test]
async fn the_newest_copy_counts_and_a_lost_one_is_looked_for() {
    for name in ["claude", "pi"] {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let written = |project: usize, text: &str, age: u64| {
            let path = write(name, &sessions, project, 1, text);
            let time = std::time::SystemTime::now() - Duration::from_secs(age);
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
            path
        };
        // The newest one is neither the first nor the last by its name.
        written(1, "oldest", 300);
        let newest = written(2, "newest", 100);
        written(3, "middle", 200);
        let agent = installed(name, &sessions);
        let core = core(
            root.path().join("home"),
            &[(agent.clone(), sessions.as_path())],
        );
        let synced = scan(&core, &agent).await;
        assert_eq!(drain(&core, &agent, synced).await, 1);
        let thread = [format!("{name}:{}", id(1))];
        assert_eq!(found(&core, "newest"), thread);
        assert!(found(&core, "middle").is_empty());

        // It changes and is gone before its turn comes.
        written(2, "newest again", 50);
        let synced = scan(&core, &agent).await;
        assert_eq!(synced.queue.len(), 1);
        fs::remove_file(newest).unwrap();
        assert_eq!(drain(&core, &agent, synced).await, 1);
        assert_eq!(found(&core, "middle"), thread);
    }
}

/// Two accounts can have a session with the same id.
#[tokio::test]
async fn each_account_reads_its_own_copy() {
    const OTHER: &str = "claude-0123456789abcdef";
    let root = tempfile::tempdir().unwrap();
    let accounts = [("claude", "mine"), (OTHER, "theirs")].map(|(name, text)| {
        let sessions = root.path().join(text);
        write(name, &sessions, 0, 1, text);
        let agent: Arc<dyn Agent> = CountingAgent::new(name, Vec::new());
        (agent, sessions)
    });
    let agents = accounts.each_ref();
    let agents = agents.map(|(agent, sessions)| (agent.clone(), sessions.as_path()));
    let core = core(root.path().join("home"), &agents);
    let mut rounds = Vec::new();
    for (agent, _) in &accounts {
        // The listing was saved, but the scan stopped before indexing its transcript.
        let first = scan(&core, agent).await;
        assert_eq!((first.total, first.queue.len()), (1, 1));
        rounds.push(scan(&core, agent).await);
    }
    let scanned = &core.native_reads.scanned;
    let read = |agent: &str, folder: &PathBuf| {
        let read = scanned.read(agent, std::slice::from_ref(folder), &id(1));
        read.unwrap().map(|transcript| transcript.items.len())
    };
    assert!(read("claude", &accounts[0].1).is_some());
    // The folder of an account changed in the settings.
    assert_eq!(read("claude", &accounts[1].1), None);
    for ((agent, _), synced) in accounts.iter().zip(rounds) {
        assert_eq!(drain(&core, agent, synced).await, 1);
    }
    assert_eq!(found(&core, "mine"), [format!("claude:{}", id(1))]);
    assert_eq!(found(&core, "theirs"), [format!("{OTHER}:{}", id(1))]);
}
