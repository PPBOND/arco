use crate::{ConfirmedDraft, Failure, Result};
use arco_relay_client::{Invitation, Target, generate_key};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroize;

/// Implemented by the OS key store adapter. All calls happen on the worker.
/// A failed read is distinct from an empty list. Writes replace one card atomically.
#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait Vault: Send + Sync {
    fn ids(&self) -> Option<Vec<String>>;
    fn load(&self, id: String) -> Option<Vec<u8>>;
    fn store(&self, id: String, data: Vec<u8>) -> bool;
    fn remove(&self, id: String) -> bool;
}

#[derive(Serialize, Deserialize)]
pub struct Card {
    schema: u8,
    pub id: String,
    pub name: String,
    pub target: Target,
    pub key: [u8; 32],
    pub device: Option<String>,
    pub seen: u64,
    pub journal: Vec<Attempt>,
}

impl Drop for Card {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
pub struct Attempt {
    #[serde(default)]
    pub project: String,
    pub id: String,
    pub method: String,
    pub params: serde_json::Value,
    /// The host has the message. The entry stays until the client has cleared the draft, which it
    /// may do only after the app was in the background and got another controller.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirmed: bool,
}

impl Attempt {
    /// The draft that a send came from.
    pub fn draft(&self) -> Option<ConfirmedDraft> {
        if !matches!(self.method.as_str(), "threads.start" | "threads.send") {
            return None;
        }
        let project = if self.project.is_empty() {
            self.params["cwd"].as_str()?
        } else {
            &self.project
        };
        Some(ConfirmedDraft {
            project: project.to_owned(),
            thread: self.params["threadId"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            text: self.params["content"][0]["text"].as_str()?.to_owned(),
        })
    }
}

impl Card {
    pub fn new(offer: &Invitation) -> Result<Self> {
        let target = offer.target();
        Ok(Self {
            schema: 1,
            id: Uuid::new_v4().to_string(),
            name: target.origin.clone(),
            target,
            key: generate_key().map_err(|_| Failure::Locked)?,
            device: None,
            seen: 0,
            journal: vec![],
        })
    }

    pub fn load(vault: &dyn Vault, id: &str) -> Result<Self> {
        if !valid_id(id) {
            return Err(Failure::Locked);
        }
        let mut data = vault.load(id.to_owned()).ok_or(Failure::Locked)?;
        let result = serde_json::from_slice::<Self>(&data);
        data.zeroize();
        result
            .ok()
            .filter(|c| c.schema == 1 && c.id == id)
            .ok_or(Failure::Locked)
    }

    pub fn save(&self, vault: &dyn Vault) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|_| Failure::Locked)?;
        if !vault.store(self.id.clone(), bytes) {
            return Err(Failure::Locked);
        }
        Ok(())
    }

    pub fn bytes(&self) -> usize {
        serde_json::to_vec(&self.journal).map_or(8 * 1024 * 1024, |v| v.len())
    }
    pub fn stage(
        &mut self,
        vault: &dyn Vault,
        attempt: Attempt,
        others: (usize, usize),
    ) -> Result<()> {
        let count = 1 + others.0 + self.journal.len();
        let bytes = serde_json::to_vec(&attempt)
            .map_err(|_| Failure::Busy)?
            .len()
            + others.1
            + self.bytes();
        // Leave space for authentication tags and platform container headers.
        if count > 32 || bytes > 8 * 1024 * 1024 - 8192 {
            return Err(Failure::Busy);
        }
        self.journal.push(attempt);
        if let Err(e) = self.save(vault) {
            self.journal.pop();
            return Err(e);
        }
        Ok(())
    }

    /// Notes that the host has the message. What came from no draft is forgotten at once.
    pub fn confirm(&mut self, vault: &dyn Vault, id: &str) -> Result<()> {
        let index = self
            .journal
            .iter()
            .position(|a| a.id == id)
            .ok_or(Failure::StaleView)?;
        if self.journal[index].draft().is_none() {
            return self.clear(vault, id);
        }
        self.journal[index].confirmed = true;
        if let Err(e) = self.save(vault) {
            self.journal[index].confirmed = false;
            return Err(e);
        }
        Ok(())
    }

    pub fn clear(&mut self, vault: &dyn Vault, id: &str) -> Result<()> {
        let index = self
            .journal
            .iter()
            .position(|a| a.id == id)
            .ok_or(Failure::StaleView)?;
        let old = self.journal.remove(index);
        if let Err(e) = self.save(vault) {
            self.journal.insert(index, old);
            return Err(e);
        }
        Ok(())
    }
}

pub fn ids(vault: &dyn Vault) -> Result<Vec<String>> {
    vault
        .ids()
        .filter(|v| v.len() <= 128 && v.iter().all(|id| valid_id(id)))
        .ok_or(Failure::Locked)
}
pub fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
}
