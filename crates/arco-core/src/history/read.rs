#[cfg(feature = "acp")]
use super::ErrorCode;
use super::{
    Agent, Arc, Core, Duration, Path, Result, ThreadItemsResult, ThreadSummary, Transcript,
    internal, is_codex, job, time,
};
#[cfg(feature = "codex")]
use super::{CodexLocation, blocking_history, thread_home};
#[cfg(any(feature = "codex", feature = "acp"))]
use super::{blocking, native};

impl Core {
    pub(super) async fn read_for_index(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        arco_agent_api::blocking::context(
            job("read-for-index", agent.id(), Some(&summary.id)),
            self.read_index_inner(agent, summary, allow_protocol),
        )
        .await
    }

    async fn read_index_inner(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
        allow_protocol: bool,
    ) -> Result<Option<Transcript>> {
        #[cfg(feature = "acp")]
        if agent.id() == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if matches!(snapshot, Ok(Some(_))) || !allow_protocol {
                return snapshot;
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Ok(transcript) => Ok(Some(transcript)),
                Err(error) if error.code == ErrorCode::NotResumable => snapshot,
                Err(error) => Err(error),
            };
        }
        if agent.id() == "devin" && agent.process_auth() != Some(arco_proto::AuthState::Ok) {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        if super::is_claude(agent.id()) {
            return agent.read_without_runtime(&summary.native_id).await;
        }
        if allow_protocol {
            return self.read_history_items(agent, summary).await.map(Some);
        }
        if self.history_rolled_back(summary) {
            return Ok(None);
        }
        #[cfg(feature = "codex")]
        if is_codex(agent.id()) {
            if summary
                .origin
                .as_deref()
                .is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
            {
                return Ok(Some(Transcript::default()));
            }
            return self.read_codex_store(summary).await;
        }
        agent.read_without_runtime(&summary.native_id).await
    }

    #[cfg(feature = "acp")]
    async fn read_deepseek_store(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        if summary.agent_id != "deepseek" {
            return Ok(None);
        }
        let Some(root) = self
            .registry()
            .history_paths
            .get("deepseek")
            .and_then(|paths| paths.first())
            .cloned()
        else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let cwd = summary.cwd.clone();
        blocking(job("read", "deepseek", Some(&summary.id)), move || {
            native::deepseek::read(&root, &id, cwd.as_deref().map(Path::new))
        })
        .await
    }

    #[cfg(feature = "codex")]
    pub(super) async fn codex_location(
        &self,
        summary: &ThreadSummary,
    ) -> Result<Option<CodexLocation>> {
        let agent = summary.agent_id.as_str();
        let id = summary.native_id.as_str();
        let registry = self.registry();
        let Some(roots) = registry
            .history_paths
            .get(agent)
            .filter(|roots| !roots.is_empty())
        else {
            return Ok(None);
        };
        {
            let cache = self.codex_rollouts.read().unwrap();
            if let Some(cache) = cache.get(agent).filter(|cache| cache.roots == *roots)
                && let Some(parts) = cache.paths.get(id)
            {
                let index = cache.sources.get(id).copied().unwrap_or(0);
                return Ok(Some((roots[index].clone(), Some(parts.clone()))));
            }
        }
        let mut root = roots[0].clone();
        if roots.len() > 1 {
            let homes = roots.clone();
            let native_id = id.to_owned();
            if let Some(owner) = blocking_history(
                self.history_reads.clone(),
                job("locate", agent, Some(id)),
                move || thread_home(&homes, &native_id),
            )
            .await?
            {
                root = owner;
            }
        }
        Ok(Some((root, None)))
    }

    #[cfg(feature = "codex")]
    async fn read_codex_store(&self, summary: &ThreadSummary) -> Result<Option<Transcript>> {
        let Some((root, paths)) = self.codex_location(summary).await? else {
            return Ok(None);
        };
        let id = summary.native_id.clone();
        let profile = arco_proto::is_added_agent(&summary.agent_id);
        let cache = self.native_reads.clone();
        blocking_history(
            self.history_reads.clone(),
            job("read", &summary.agent_id, Some(&id)),
            move || native::codex_fallback(&root, &id, paths, profile, &cache.codex),
        )
        .await
    }

    #[cfg(feature = "codex")]
    pub(super) async fn history_projection(
        &self,
        summary: &ThreadSummary,
    ) -> Option<CodexLocation> {
        if !is_codex(&summary.agent_id) || summary.live || self.history_rolled_back(summary) {
            return None;
        }
        let (root, parts) = self.codex_location(summary).await.ok()??;
        let compressed = parts.as_ref().map(|paths| {
            paths
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "zst"))
        });
        let compressed = compressed.or_else(|| {
            self.store
                .history_mark(&summary.id)
                .ok()
                .flatten()
                .map(|mark| mark.contains(":compressed"))
        });
        (compressed == Some(false)).then_some((root, parts))
    }

    pub(crate) async fn read_history_page(
        &self,
        summary: &ThreadSummary,
        before: u64,
        limit: usize,
        defer: bool,
    ) -> Option<ThreadItemsResult> {
        #[cfg(feature = "codex")]
        {
            let (root, _) = self.history_projection(summary).await?;
            let id = summary.native_id.clone();
            let cache = self.projections.clone();
            blocking_history(
                self.history_reads.clone(),
                job("page", &summary.agent_id, Some(&summary.id)),
                move || cache.page(&root, &id, before, limit, defer),
            )
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, before, limit, defer);
            None
        }
    }

    pub(crate) async fn find_history_projection(
        &self,
        summary: &ThreadSummary,
        query: &str,
    ) -> Option<arco_proto::rpc::ThreadFindResult> {
        #[cfg(feature = "codex")]
        {
            let (root, _) = self.history_projection(summary).await?;
            let id = summary.native_id.clone();
            let query = query.to_owned();
            let cache = self.projections.clone();
            blocking_history(
                self.history_reads.clone(),
                job("find", &summary.agent_id, Some(&summary.id)),
                move || cache.find(&root, &id, &query),
            )
            .await
            .ok()
            .flatten()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = (summary, query);
            None
        }
    }

    pub(crate) async fn fetch_projection_usage(
        &self,
        summary: &ThreadSummary,
    ) -> Option<arco_proto::ThreadUsage> {
        #[cfg(feature = "codex")]
        {
            // Acquire this before the shared reader gate. Two background
            // scans must never occupy both slots needed by a page open.
            let scan = self.usage_scans.clone().acquire_owned().await.ok()?;
            let (root, parts) = self.history_projection(summary).await?;
            let native_id = summary.native_id.clone();
            let profile = arco_proto::is_added_agent(&summary.agent_id);
            let cache = self.native_reads.clone();
            let usage = blocking_history(
                self.history_reads.clone(),
                job("usage", &summary.agent_id, Some(&summary.id)),
                move || {
                    let _scan = scan;
                    native::codex_usage(&root, &native_id, parts, profile, &cache.codex)
                },
            )
            .await
            .ok()?;
            if usage == arco_proto::ThreadUsage::default() {
                return None;
            }
            let _history_guard = self.history_edits.read().await;
            if self.thread_purged(&summary.id) {
                return None;
            }
            let store = self.store.clone();
            let id = summary.id.clone();
            blocking(
                job("remember-usage", &summary.agent_id, Some(&summary.id)),
                move || store.remember_history_usage(&id, usage),
            )
            .await
            .ok()
        }
        #[cfg(not(feature = "codex"))]
        {
            let _ = summary;
            None
        }
    }

    pub(crate) async fn read_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        if self.history_rolled_back(summary) {
            return self.read_authoritative_history_items(agent, summary).await;
        }
        #[cfg(feature = "acp")]
        if summary.agent_id == "deepseek" {
            let snapshot = self.read_deepseek_store(summary).await;
            if let Ok(Some(transcript)) = snapshot {
                return Ok(transcript);
            }
            return match self.read_authoritative_history_items(agent, summary).await {
                Err(error) if summary.resumable && error.code == ErrorCode::NotResumable => {
                    if let Err(error) = snapshot {
                        self.home
                            .log(&format!("Reading {} history: {error}", summary.id));
                    }
                    Ok(native::deepseek::unavailable())
                }
                result => result,
            };
        }
        if is_codex(agent.id())
            && summary
                .origin
                .as_deref()
                .is_some_and(|origin| origin.starts_with("Codex desktop catalog ("))
        {
            return Ok(Transcript::default());
        }
        #[cfg(feature = "codex")]
        let local = if is_codex(agent.id()) && !summary.live {
            match self.read_codex_store(summary).await {
                Ok(Some(transcript)) => return Ok(transcript),
                result => result,
            }
        } else {
            Ok(None)
        };
        let result = self.read_authoritative_history_items(agent, summary).await;
        #[cfg(feature = "codex")]
        if is_codex(agent.id())
            && result
                .as_ref()
                .map_or(true, |transcript| transcript.items.is_empty())
        {
            let local = if summary.live {
                self.read_codex_store(summary).await
            } else {
                local
            };
            if let Some(transcript) = local? {
                return Ok(transcript);
            }
        }
        result
    }

    pub(super) fn history_rolled_back(&self, summary: &ThreadSummary) -> bool {
        self.home.read_state(|state| {
            state
                .threads
                .get(&summary.id)
                .is_some_and(|overlay| overlay.history_rolled_back)
        })
    }

    pub(crate) async fn read_authoritative_history_items(
        &self,
        agent: &Arc<dyn Agent>,
        summary: &ThreadSummary,
    ) -> Result<Transcript> {
        let read = arco_agent_api::blocking::context(
            job("native-read", agent.id(), Some(&summary.id)),
            agent.read(&summary.native_id, summary.cwd.as_deref().map(Path::new)),
        );
        if is_codex(agent.id()) {
            return time::timeout(Duration::from_secs(8), read)
                .await
                .map_err(internal)
                .and_then(std::convert::identity);
        }
        let transcript = read.await?;
        #[cfg(feature = "acp")]
        if transcript.replayed {
            return self.keep_history(&summary.id, transcript).await;
        }
        Ok(transcript)
    }
}
