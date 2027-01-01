//! The tokens that agents used on this computer, counted from the session files that they write.
//!
//! Nothing runs until somebody asks. The first request reads every file, newest first, and later
//! ones only what was written since. An answer never waits long for that: it says how much is
//! still to be read, and the client asks again.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use arco_agent_api::{Result, blocking};
use arco_proto::rpc::{UsageReading, UsageSummary, UsageSummaryParams};
use tokio::{sync::watch, time};

use crate::{Core, bad_request};

mod pricing;
mod records;
mod store;
#[cfg(test)]
mod tests;

use records::Record;
use store::Store;

/// Two readers keep the first pass short and leave the other cores to the agents.
const READERS: usize = 2;
/// Files are looked at again once the last look is this old.
const FRESH: Duration = Duration::from_secs(5);
/// How long an answer waits for a read that is nearly done, which most are.
const PATIENCE: Duration = Duration::from_millis(600);
const MAX_PERIODS: usize = 400;

pub(crate) struct Usage {
    /// Opened with the first request.
    store: Mutex<Option<Store>>,
    /// Set while files are read.
    reading: watch::Sender<Option<UsageReading>>,
    looked: Mutex<Option<Instant>>,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            store: Mutex::default(),
            reading: watch::channel(None).0,
            looked: Mutex::default(),
        }
    }
}

/// Ends the reading that a request started, however it ends.
struct Running(Arc<Usage>);

impl Drop for Running {
    fn drop(&mut self) {
        *self.0.looked.lock().unwrap() = Some(Instant::now());
        self.0.reading.send_replace(None);
    }
}

impl Core {
    pub(crate) async fn usage_summary(
        self: &Arc<Self>,
        params: UsageSummaryParams,
    ) -> Result<UsageSummary> {
        let bounds = &params.bounds;
        if !(2..=MAX_PERIODS + 1).contains(&bounds.len())
            || !bounds.is_sorted_by(|before, after| before < after)
        {
            return Err(bad_request("Send 2 to 401 ascending times"));
        }
        let registry = self.registry();
        let agents: Vec<String> = registry
            .all()
            .map(|agent| agent.id())
            .filter(|id| records::counts(id) && self.check_agent_enabled(id).is_ok())
            .map(str::to_owned)
            .collect();
        let sources = agents
            .iter()
            .filter_map(|id| {
                let roots = if id == "magpie" {
                    vec![self.home.root().join("magpie-usage")]
                } else {
                    registry.history_paths.get(id)?.clone()
                };
                Some((id.clone(), roots))
            })
            .collect();
        self.read_usage(sources);
        let mut state = self.usage.reading.subscribe();
        let _ = time::timeout(PATIENCE, state.wait_for(Option::is_none)).await;
        // Read before the rows: they may hold more than this says, and never less.
        let reading = *state.borrow();
        let core = self.clone();
        blocking::run("core.usage.rows", move || {
            let rows = core.with_usage(|store| store.rows(&params, &agents))?;
            Ok(UsageSummary {
                rows,
                agents,
                reading,
            })
        })
        .await
    }

    fn with_usage<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut store = self.usage.store.lock().unwrap();
        work(store.get_or_insert_with(|| {
            Store::open(self.home.root()).unwrap_or_else(|error| {
                self.home.log(&format!("Usage counts unavailable: {error}"));
                Store::temporary()
            })
        }))
    }

    /// Reads what agents wrote since the last look, unless that is under way or just happened.
    fn read_usage(self: &Arc<Self>, sources: Vec<(String, Vec<PathBuf>)>) {
        let looked = *self.usage.looked.lock().unwrap();
        if looked.is_some_and(|looked| looked.elapsed() < FRESH) {
            return;
        }
        let start = |reading: &mut Option<UsageReading>| {
            let idle = reading.is_none();
            if idle {
                *reading = Some(UsageReading::default());
            }
            idle
        };
        if !self.usage.reading.send_if_modified(start) {
            return;
        }
        let running = Running(self.usage.clone());
        let core = self.clone();
        tokio::spawn(async move {
            let _running = running;
            let started = Instant::now();
            match core.read_changed_usage(sources).await {
                Ok((0, _)) => {}
                Ok((read, failed)) => core.home.log(&format!(
                    "Usage: {read} session files read, {failed} failed ({:.2?})",
                    started.elapsed()
                )),
                Err(error) => core.home.log(&format!("Usage: {error}")),
            }
        });
    }

    async fn read_changed_usage(
        self: &Arc<Self>,
        sources: Vec<(String, Vec<PathBuf>)>,
    ) -> Result<(usize, usize)> {
        let core = self.clone();
        let changed = blocking::run("core.usage.list", move || {
            let mut changed = Vec::new();
            for (agent, roots) in &sources {
                let known = core.with_usage(|store| store.stamps(agent))?;
                changed.extend(
                    records::records(agent, roots)?
                        .into_iter()
                        .filter(|record| known.get(&record.name) != Some(&record.stamp)),
                );
            }
            // Today's numbers come first and those of last year last.
            changed.sort_by_key(|record| record.modified);
            Ok(changed)
        })
        .await?;
        let total = changed.len();
        self.usage.reading.send_replace(Some(UsageReading {
            done: 0,
            total: total as u32,
        }));
        let queue = Arc::new(Mutex::new((changed, 0usize)));
        let readers = (0..READERS.min(total)).map(|_| {
            let (core, queue) = (self.clone(), queue.clone());
            blocking::run("core.usage.read", move || {
                loop {
                    let next = queue.lock().unwrap().0.pop();
                    let Some(record) = next else {
                        return Ok(());
                    };
                    if core.count_record(&record).is_err() {
                        // Stopped, or a file that cannot be read now. It keeps its old stamp and
                        // is tried again with the next look.
                        blocking::check()?;
                        queue.lock().unwrap().1 += 1;
                    }
                    core.usage.reading.send_modify(|reading| {
                        if let Some(reading) = reading {
                            reading.done += 1;
                        }
                    });
                }
            })
        });
        futures_util::future::try_join_all(readers).await?;
        let failed = queue.lock().unwrap().1;
        Ok((total, failed))
    }

    fn count_record(&self, record: &Record) -> Result<()> {
        let known = self.with_usage(|store| store.position(record))?;
        let reading = records::read(record, known)?;
        self.with_usage(|store| store.save(record, &reading))
    }
}
