//! Where the last scan of an account found the sessions that still have to be indexed. Claude Code
//! and Pi keep them in a folder for each project, and nothing but a look into all of these tells
//! where a session is. A scan has just done that, and noted the state of the very file.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Mutex,
};

use arco_agent_api::{Result, Transcript};
use arco_proto::ThreadSummary;

/// By the id of the agent, which every account has its own of.
#[derive(Default)]
pub(in crate::history) struct Scanned(Mutex<HashMap<String, Account>>);

struct Account {
    /// The folders that were scanned. With others the account is not the same one any more.
    roots: Vec<PathBuf>,
    /// The file of each session by its id. Of several copies the scan takes the newest.
    paths: HashMap<String, PathBuf>,
    #[cfg(feature = "claude")]
    reads: std::sync::Arc<arco_agent_claude::IndexReads>,
}

/// Whether this can read the sessions of an agent from their files.
pub(in crate::history) fn reads(agent: &str) -> bool {
    let harness = arco_proto::harness_of(agent);
    (cfg!(feature = "claude") && harness == "claude") || (cfg!(feature = "pi") && harness == "pi")
}

impl Scanned {
    /// Keeps the files of the sessions in the queue. `folders` are those of all accounts.
    pub fn keep(
        &self,
        folders: &BTreeMap<String, Vec<PathBuf>>,
        agent: &str,
        mut paths: HashMap<String, PathBuf>,
        queue: &[(ThreadSummary, String)],
    ) {
        let Some(roots) = folders.get(agent).filter(|_| reads(agent)) else {
            return;
        };
        let queued = queue.iter();
        let paths = queued
            .filter_map(|(thread, _)| paths.remove_entry(&thread.native_id))
            .collect();
        let mut accounts = self.0.lock().unwrap();
        accounts.retain(|agent, account| folders.get(agent) == Some(&account.roots));
        match accounts.get_mut(agent) {
            Some(account) => account.paths = paths,
            None => {
                let account = Account {
                    roots: roots.clone(),
                    paths,
                    #[cfg(feature = "claude")]
                    reads: Default::default(),
                };
                accounts.insert(agent.to_owned(), account);
            }
        }
    }

    /// Reads a session of the account with these folders. Nothing comes back if the scan did not
    /// name its file, or that is gone, and then the agent has to look for it.
    pub fn read(&self, agent: &str, roots: &[PathBuf], id: &str) -> Result<Option<Transcript>> {
        let accounts = self.0.lock().unwrap();
        let account = accounts.get(agent).filter(|account| account.roots == roots);
        let Some((account, path)) = account.and_then(|a| Some((a, a.paths.get(id)?.clone())))
        else {
            return Ok(None);
        };
        #[cfg(feature = "claude")]
        if crate::history::is_claude(agent) {
            let reads = account.reads.clone();
            drop(accounts);
            return reads.read_file(&path, id);
        }
        let _ = account;
        drop(accounts);
        #[cfg(feature = "pi")]
        if agent == "pi" {
            return arco_agent_pi::read_file(&path);
        }
        let _ = path;
        Ok(None)
    }

    #[cfg(all(test, feature = "claude", feature = "pi"))]
    pub fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}
