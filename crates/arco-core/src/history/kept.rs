//! Copies of the histories that only an agent's own process can give. Starting an agent and
//! replaying a conversation takes seconds, so a conversation opens from its copy and the agent is
//! asked afterwards what changed.

use std::io::Read;

use arco_agent_api::{ItemDraft, Transcript};
use arco_proto::{ThreadStatus, ThreadSummary, ThreadUsage};

use super::{Core, Result, blocking, job};

/// Longer histories are read from the agent each time.
const LIMIT: usize = 64 << 20;
const LEVEL: i32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept<I, U> {
    items: I,
    usage: U,
}

fn pack(transcript: &Transcript) -> Option<Vec<u8>> {
    let json = serde_json::to_vec(&Kept {
        items: &transcript.items,
        usage: &transcript.usage,
    })
    .ok()
    .filter(|json| json.len() <= LIMIT)?;
    zstd::encode_all(json.as_slice(), LEVEL).ok()
}

/// `None` for a copy that another version of Arco wrote in a form this one cannot read.
fn unpack(data: &[u8]) -> Option<Transcript> {
    let mut json = Vec::new();
    zstd::Decoder::new(data)
        .ok()?
        .take(LIMIT as u64)
        .read_to_end(&mut json)
        .ok()?;
    let Kept { items, usage } =
        serde_json::from_slice::<Kept<Vec<ItemDraft>, ThreadUsage>>(&json).ok()?;
    Some(Transcript {
        items,
        usage,
        replayed: true,
        ..Transcript::default()
    })
}

impl Core {
    /// Keeps a history the agent just replayed.
    pub(super) async fn keep_history(
        &self,
        id: &str,
        transcript: Transcript,
    ) -> Result<Transcript> {
        let (transcript, packed) = blocking(job("pack", "acp", Some(id)), move || {
            let packed = pack(&transcript);
            Ok((transcript, packed))
        })
        .await?;
        if let Some(packed) = packed {
            let store = self.store.clone();
            let id = id.to_owned();
            // The index may be busy for a while, and nobody has to wait for the copy. Without
            // it the next open asks the agent, as this one did.
            tokio::task::spawn_blocking(move || store.keep_history(&id, &packed));
        }
        Ok(transcript)
    }

    /// Drops the copies of agents whose own files Arco has learned to read since.
    pub(super) async fn forget_copies(&self) {
        let read: Vec<_> = self.registry().history_paths.keys().cloned().collect();
        let store = self.store.clone();
        let done = blocking(job("forget-copies", "acp", None), move || {
            store.forget_histories(&read)
        });
        if let Err(error) = done.await {
            self.home.log(&format!("Dropping unused copies: {error}"));
        }
    }

    /// The indexed conversation with the history its agent last replayed. An agent with files
    /// that Arco reads needs no copy.
    pub(crate) fn kept_history(&self, id: &str) -> Result<Option<(ThreadSummary, Transcript)>> {
        let agent = id.split_once(':').map_or(id, |(agent, _)| agent);
        if self.registry().history_paths.contains_key(agent) {
            return Ok(None);
        }
        let Some(data) = self.store.kept_history(id)? else {
            return Ok(None);
        };
        let Some(summary) = self.store.get_catalog(id)?.filter(|summary| {
            (summary.status == ThreadStatus::Idle || summary.failed())
                && !self.history_rolled_back(summary)
        }) else {
            return Ok(None);
        };
        Ok(unpack(&data).map(|transcript| (summary, transcript)))
    }
}

#[cfg(test)]
mod tests;
