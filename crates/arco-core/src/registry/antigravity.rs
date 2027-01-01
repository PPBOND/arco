use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use arc_swap::ArcSwap;
use arco_agent_acp::AcpAgent;
use arco_agent_api::{
    Agent, AgentError, AgentOptions, EventSink, Result, Session, SessionPage, SessionRecord,
    StartRequest, Transcript, async_trait,
};
use arco_proto::{AgentInfo, ThreadSource, rpc::ErrorCode};
use arco_store_antigravity::Store;

use crate::{bad_request, internal};

pub(crate) struct Antigravity {
    acp: AcpAgent,
    skills: PathBuf,
    roots: [PathBuf; 2],
    /// Kept, because a listing reads only what changed since the one before it.
    stores: [Store; 2],
    acp_records: ArcSwap<Vec<SessionRecord>>,
}

impl Antigravity {
    pub(crate) fn new(acp: AcpAgent, home: PathBuf) -> Self {
        let gemini = home.join(".gemini");
        let roots = [gemini.join("antigravity"), gemini.join("antigravity-cli")];
        Self {
            acp,
            skills: gemini.join("config/skills"),
            stores: roots.clone().map(Store::open),
            roots,
            acp_records: ArcSwap::from_pointee(Vec::new()),
        }
    }

    fn with_store_capabilities(&self, mut info: AgentInfo) -> AgentInfo {
        info.capabilities.mention_targets = true;
        info.capabilities.list_sessions |= self.roots.iter().any(|path| path.is_dir());
        info
    }

    async fn acp_list(&self) -> Result<Option<Vec<SessionRecord>>> {
        let mut sessions = Vec::new();
        let mut cursor = None;
        let mut seen = HashSet::new();
        loop {
            let page = self.acp.list(cursor).await?;
            if page.incomplete {
                return Ok(None);
            }
            sessions.extend(page.sessions);
            let Some(next) = page.next_cursor else {
                return Ok(Some(sessions));
            };
            if !seen.insert(next.clone()) {
                return Err(internal("ACP returned a repeated history cursor"));
            }
            cursor = Some(next);
        }
    }

    async fn list_combined(&self, use_acp: bool) -> Result<SessionPage> {
        let stores = self.stores.clone();
        let disk = arco_agent_api::blocking::run("antigravity.history.inventory", move || {
            Ok(stores.map(|store| store.list_with_native_activity()))
        });
        let (disk, acp) = tokio::join!(disk, async {
            if use_acp {
                self.acp_list().await
            } else {
                Ok(None)
            }
        });
        let acp_incomplete = use_acp && !matches!(&acp, Ok(Some(_)));
        let (snapshot, acp_error) = match acp {
            Ok(Some(records)) => {
                let snapshot = Arc::new(records);
                self.acp_records.store(snapshot.clone());
                (snapshot, None)
            }
            other => (self.acp_records.load_full(), other.err()),
        };
        // Only ACP records without a disk copy need to be cloned for the returned page.
        let mut sessions: HashMap<_, _> = snapshot
            .iter()
            .map(|row| (Cow::Borrowed(row.native_id.as_str()), Cow::Borrowed(row)))
            .collect();
        let mut disk_error = None;
        for result in disk? {
            match result {
                Ok(records) => {
                    for (mut record, native_activity) in records {
                        if let Some(previous) = sessions.get_mut(record.native_id.as_str()) {
                            if Self::prefer_disk_session(&record, previous) {
                                continue;
                            }
                            merge_acp_record(&mut record, native_activity, previous);
                            *previous = Cow::Owned(record);
                        } else {
                            sessions.insert(record.native_id.clone().into(), Cow::Owned(record));
                        }
                    }
                }
                Err(error) => disk_error = Some(error),
            }
        }
        let incomplete = disk_error.is_some() || acp_incomplete;
        if let Some(error) = acp_error
            && sessions.is_empty()
        {
            return Err(disk_error.unwrap_or(error));
        }
        let mut sessions: Vec<_> = sessions.into_values().map(Cow::into_owned).collect();
        sessions.sort_unstable_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.native_id.cmp(&right.native_id))
        });
        Ok(SessionPage {
            sessions,
            next_cursor: None,
            incomplete,
        })
    }

    fn prefer_disk_session(
        record: &arco_agent_api::SessionRecord,
        acp: &arco_agent_api::SessionRecord,
    ) -> bool {
        // Both stores may list the same id. An empty CLI placeholder
        // must not mask the desktop copy, which can hold the transcript.
        record.internal && record.source == ThreadSource::Cli && acp.source == ThreadSource::Desktop
    }

    async fn read_saved(&self, native_id: &str) -> Result<Option<Transcript>> {
        let roots = self.roots.clone();
        let id = native_id.to_owned();
        arco_agent_api::blocking::run("antigravity.history.read", move || {
            arco_store_antigravity::read_saved(&roots, &id)
        })
        .await
    }
}

fn merge_acp_record(record: &mut SessionRecord, native_activity: Option<i64>, acp: &SessionRecord) {
    if record.source != ThreadSource::Desktop {
        record.resumable = acp.resumable;
        if record.resumable && record.source == ThreadSource::Cli {
            record.internal = false;
        }
    }
    record.model = record.model.take().or_else(|| acp.model.clone());
    let acp_activity = (acp.updated_at != 0)
        .then_some(acp.updated_at)
        .or(acp.created_at);
    record.updated_at = native_activity
        .max(acp_activity)
        .unwrap_or(record.updated_at);
}

#[async_trait]
impl Agent for Antigravity {
    fn validate_takeover(
        &self,
        content: &[arco_proto::ContentBlock],
        cwd: &Path,
        images: bool,
    ) -> Result<()> {
        self.acp.validate_takeover(content, cwd, images)
    }

    fn id(&self) -> &str {
        self.acp.id()
    }

    fn snapshot(&self) -> Option<AgentInfo> {
        Some(self.with_store_capabilities(self.acp.snapshot()?))
    }

    async fn info(&self) -> AgentInfo {
        self.with_store_capabilities(self.acp.info().await)
    }

    async fn refresh_info(&self) -> AgentInfo {
        self.with_store_capabilities(self.acp.refresh_info().await)
    }

    async fn mentions(&self, _cwd: &Path) -> Result<Vec<arco_proto::MentionTarget>> {
        // agy reports both commands and skills as untyped availableCommands.
        // Skillshare installs junctions here. Never load a skill body or launch a session.
        let root = self.skills.clone();
        arco_agent_api::blocking::run("antigravity.skills", move || {
            let mut targets = Vec::new();
            let entries = match std::fs::read_dir(root) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(targets),
                Err(e) => return Err(internal(e)),
            };
            for entry in entries.flatten() {
                arco_agent_api::blocking::check()?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name.is_empty()
                    || name.len() > 128
                    || name.starts_with('.')
                    || !name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    || !entry.path().join("SKILL.md").is_file()
                {
                    continue;
                }
                targets.push(arco_proto::MentionTarget {
                    kind: arco_proto::MentionKind::Skill,
                    insert: format!("/{name}"),
                    name,
                    description: None,
                });
                if targets.len() == 512 {
                    break;
                }
            }
            targets.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            Ok(targets)
        })
        .await
    }

    async fn authenticate(&self, method_id: &str) -> Result<arco_agent_api::SignIn> {
        self.acp.authenticate(method_id).await
    }

    async fn sign_out(&self, method_id: Option<&str>) -> Result<Option<String>> {
        self.acp.sign_out(method_id).await
    }

    fn options_need_session(&self) -> bool {
        true
    }

    fn prepare_options_on_cache_miss(&self) -> bool {
        self.acp.prepare_options_on_cache_miss()
    }

    async fn warm_draft(
        &self,
        cwd: Option<&Path>,
        native_id: Option<&str>,
        options: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.acp.warm_draft(cwd, native_id, options).await
    }

    async fn options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        self.acp.options(cwd, selected).await
    }

    async fn prepare_options(
        &self,
        cwd: Option<&Path>,
        selected: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        self.acp.prepare_options(cwd, selected).await
    }

    async fn list(&self, cursor: Option<String>) -> Result<SessionPage> {
        if cursor.is_some() {
            return Err(bad_request("Antigravity does not return a list cursor"));
        }
        self.list_combined(true).await
    }

    async fn list_without_runtime(&self) -> Result<Option<SessionPage>> {
        self.list_combined(false).await.map(Some)
    }

    async fn read(&self, native_id: &str, cwd: Option<&Path>) -> Result<Transcript> {
        let saved = self.read_saved(native_id).await;
        if let Ok(Some(transcript)) = saved {
            return Ok(transcript);
        }
        self.acp
            .read(native_id, cwd)
            .await
            .map_err(|error| match saved {
                Err(saved) => AgentError::new(
                    error.code,
                    format!("{}; local history: {}", error.message, saved.message),
                ),
                Ok(_) => error,
            })
    }

    async fn read_without_runtime(&self, native_id: &str) -> Result<Option<Transcript>> {
        match self.read_saved(native_id).await {
            Err(error) if error.code == ErrorCode::Busy => Ok(None),
            result => result,
        }
    }

    async fn start(&self, req: StartRequest, sink: EventSink) -> Result<Arc<dyn Session>> {
        self.acp.start(req, sink).await
    }

    async fn attach(
        &self,
        native_id: &str,
        cwd: Option<&Path>,
        sink: EventSink,
    ) -> Result<Arc<dyn Session>> {
        self.acp.attach(native_id, cwd, sink).await
    }

    async fn shutdown(&self) {
        self.acp.shutdown().await;
    }

    async fn maintain(&self) {
        self.acp.maintain().await;
    }

    fn runtime_running(&self) -> bool {
        self.acp.runtime_running()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn agy_slash_skills_need_neither_an_active_agent_nor_a_model_session() {
        let temp = tempfile::tempdir().unwrap();
        let acp = AcpAgent::new(
            "antigravity",
            "Antigravity",
            arco_agent_acp::SpawnSpec::new(temp.path().join("missing.exe")),
        );
        let agent = Antigravity::new(acp, temp.path().into());
        assert!(agent.mentions(temp.path()).await.unwrap().is_empty());
        for name in ["draw-diagram", "not a command", "empty"] {
            let dir = agent.skills.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            if name != "empty" {
                std::fs::write(dir.join("SKILL.md"), "private body").unwrap();
            }
        }
        let skills = agent.mentions(temp.path()).await.unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].insert, "/draw-diagram");
        assert!(skills[0].description.is_none());
        assert!(!agent.runtime_running());
    }

    #[test]
    fn antigravity_validates_takeover_with_acp_before_starting_a_session() {
        use arco_proto::ContentBlock;
        let home = tempfile::tempdir().unwrap();
        let spec = arco_agent_acp::SpawnSpec::new(home.path().join("missing-agy.exe"));
        let agent = Antigravity::new(
            AcpAgent::new("antigravity", "Antigravity", spec),
            home.path().to_owned(),
        );
        let mut blocks = vec![
            ContentBlock::Text {
                text: format!(
                    "{}[\"Codex\",\"User\",\"Context\"]\n\n",
                    arco_proto::conversation::HANDOFF_HEADER
                ),
            },
            ContentBlock::Text {
                text: "Continue".into(),
            },
        ];
        agent
            .validate_takeover(&blocks, home.path(), false)
            .unwrap();
        blocks.push(ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("AQID".into()),
            uri: None,
        });
        let error = agent
            .validate_takeover(&blocks, home.path(), false)
            .unwrap_err();
        assert_eq!(error.message, "ACP agent does not accept images");
        agent.validate_takeover(&blocks, home.path(), true).unwrap();
    }

    fn acp_record() -> SessionRecord {
        SessionRecord {
            native_id: "conversation".into(),
            title: "Conversation".into(),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 2,
            source: ThreadSource::Unknown,
            origin: None,
            model: Some("model".into()),
            resumable: true,
            parent_native_id: None,
            internal: false,
        }
    }

    #[tokio::test]
    async fn disk_merge_preserves_the_last_complete_acp_snapshot() {
        let home = tempfile::tempdir().unwrap();
        let conversations = home.path().join(".gemini/antigravity-cli/conversations");
        std::fs::create_dir_all(&conversations).unwrap();
        std::fs::write(conversations.join("conversation.db"), b"").unwrap();
        let spec = arco_agent_acp::SpawnSpec::new(home.path().join("missing-agy.exe"));
        let agent = Antigravity::new(
            AcpAgent::new("antigravity", "Antigravity", spec),
            home.path().to_owned(),
        );
        let mut remote = acp_record();
        remote.native_id = "acp-only".into();
        let snapshot = Arc::new(vec![acp_record(), remote]);
        agent.acp_records.store(snapshot.clone());

        let offline = agent.list_without_runtime().await.unwrap().unwrap();
        let failed = agent.list(None).await.unwrap();
        assert!(!offline.incomplete);
        assert!(failed.incomplete);
        for page in [offline, failed] {
            assert_eq!(page.sessions.len(), 2);
            assert_eq!(page.sessions[0].native_id, "acp-only");
            let disk = &page.sessions[1];
            assert_eq!(disk.native_id, "conversation");
            assert_eq!(disk.source, ThreadSource::Cli);
            assert!(disk.resumable);
            assert_eq!(disk.updated_at, 2);
        }
        assert!(Arc::ptr_eq(&snapshot, &agent.acp_records.load_full()));
        assert_eq!(snapshot[0].source, ThreadSource::Unknown);
    }

    #[test]
    fn only_cli_records_inherit_protocol_resumability() {
        let acp = acp_record();
        for (source, resumable) in [(ThreadSource::Desktop, false), (ThreadSource::Cli, true)] {
            let mut disk = SessionRecord {
                source,
                internal: source == ThreadSource::Cli,
                resumable: false,
                model: None,
                updated_at: 1,
                ..acp.clone()
            };
            merge_acp_record(&mut disk, Some(1), &acp);
            assert_eq!(disk.resumable, resumable);
            assert!(!disk.internal);
            assert_eq!(disk.model, acp.model);
            assert_eq!(disk.updated_at, 2);
            disk.updated_at = 3;
            merge_acp_record(&mut disk, None, &acp);
            assert_eq!(disk.updated_at, 2);
        }
    }

    #[tokio::test]
    async fn saved_empty_conversations_open_without_the_agent() {
        let home = tempfile::tempdir().unwrap();
        let conversations = home.path().join(".gemini/antigravity-cli/conversations");
        std::fs::create_dir_all(&conversations).unwrap();
        rusqlite::Connection::open(conversations.join("0000-1.db"))
            .unwrap()
            .execute_batch(
                "CREATE TABLE steps (idx integer PRIMARY KEY, step_type integer, \
                 status integer, step_payload blob, error_details blob)",
            )
            .unwrap();
        std::fs::write(conversations.join("0000-2.db"), b"not a database").unwrap();
        let spec = arco_agent_acp::SpawnSpec::new(home.path().join("missing-agy.exe"));
        let agent = Antigravity::new(
            AcpAgent::new("antigravity", "Antigravity", spec),
            home.path().to_owned(),
        );

        assert!(agent.prepare_options_on_cache_miss());
        assert!(agent.read("0000-1", None).await.unwrap().items.is_empty());
        let indexed = agent.read_without_runtime("0000-1").await.unwrap();
        assert!(indexed.is_some_and(|transcript| transcript.items.is_empty()));

        let error = agent.read("0000-2", None).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::AgentUnavailable);
        assert!(
            error
                .message
                .contains("; local history: antigravity store:"),
            "{}",
            error.message
        );
        let error = agent.read_without_runtime("0000-2").await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Internal);
    }
}
