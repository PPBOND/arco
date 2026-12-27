//! What was counted in each session file, so that only what agents wrote since is read again.
//! The counts stay when an agent deletes a file: its tokens were used all the same.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use arco_agent_api::Result;
use arco_proto::rpc::{UsageRow, UsageSummaryParams, UsageTokens};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::records::{Key, Position, Reading, Record, SLOT_MS};
use crate::internal;

const FILE: &str = "usage-v1.db";
const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY, agent TEXT NOT NULL, name TEXT NOT NULL, stamp TEXT NOT NULL,
    cwd TEXT, position TEXT NOT NULL, UNIQUE(agent, name)
);
CREATE TABLE IF NOT EXISTS slots (
    slot INTEGER NOT NULL, file INTEGER NOT NULL, model TEXT NOT NULL,
    turns INTEGER NOT NULL, requests INTEGER NOT NULL, input INTEGER NOT NULL,
    cached INTEGER NOT NULL, output INTEGER NOT NULL, reasoning INTEGER NOT NULL,
    PRIMARY KEY(slot, file, model)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS slots_file ON slots(file);
-- Messages that a copied session has as well, by the file that counts them.
CREATE TABLE IF NOT EXISTS messages (key INTEGER PRIMARY KEY, file INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_file ON messages(file);
";

/// The counts of a time and the files that they are from. `CROSS JOIN` keeps SQLite at the order in
/// which they stand here: all files of the past would take longer than those of a day.
const ROWS: &str = "
SELECT slot, model, turns, requests, input, cached, output, reasoning, agent, cwd
FROM slots CROSS JOIN files ON files.id = slots.file
WHERE slot >= ?1 AND slot < ?2
";

pub(super) struct Store(Connection);

impl Store {
    pub fn open(folder: &Path) -> Result<Self> {
        let path = folder.join(FILE);
        // SQLite would let other users of the computer read it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)
                .map_err(internal)?;
        }
        let conn = Connection::open(path).map_err(internal)?;
        conn.execute_batch(SCHEMA).map_err(internal)?;
        Ok(Self(conn))
    }

    pub fn temporary() -> Self {
        let conn = Connection::open_in_memory().expect("SQLite opens in memory");
        conn.execute_batch(SCHEMA).expect("the schema is valid");
        Self(conn)
    }

    /// The stamp of each file of an agent when it was last read.
    pub fn stamps(&self, agent: &str) -> Result<HashMap<String, String>> {
        let mut query = self
            .0
            .prepare_cached("SELECT name, stamp FROM files WHERE agent=?1")
            .map_err(internal)?;
        query
            .query_map([agent], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(internal)
    }

    pub fn position(&self, record: &Record) -> Result<Option<Position>> {
        let text: Option<String> = self
            .0
            .prepare_cached("SELECT position FROM files WHERE agent=?1 AND name=?2")
            .and_then(|mut query| {
                query
                    .query_row([&record.agent, &record.name], |row| row.get(0))
                    .optional()
            })
            .map_err(internal)?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    pub fn save(&mut self, record: &Record, reading: &Reading) -> Result<()> {
        let position = serde_json::to_string(&reading.position).map_err(internal)?;
        let cwd = reading.position.cwd.as_ref().map(|cwd| {
            crate::files::normalize(Path::new(cwd))
                .to_string_lossy()
                .into_owned()
        });
        let write = |tx: &Transaction<'_>| -> rusqlite::Result<()> {
            let file: i64 = tx
                .prepare_cached(
                    "INSERT INTO files(agent,name,stamp,cwd,position) VALUES (?1,?2,?3,?4,?5)
                     ON CONFLICT(agent,name) DO UPDATE SET stamp=?3, cwd=?4, position=?5
                     RETURNING id",
                )?
                .query_row(
                    params![record.agent, record.name, record.stamp, cwd, position],
                    |row| row.get(0),
                )?;
            if !reading.continues {
                tx.execute("DELETE FROM slots WHERE file=?1", [file])?;
                tx.execute("DELETE FROM messages WHERE file=?1", [file])?;
            }
            let mut slots: BTreeMap<(i64, &str), UsageTokens> = BTreeMap::new();
            for count in &reading.counts {
                if !counts_here(tx, file, count.key)? {
                    continue;
                }
                let model = count.model.as_deref().unwrap_or_default();
                add(slots.entry((count.slot, model)).or_default(), &count.tokens);
            }
            let mut insert = tx.prepare_cached(
                "INSERT INTO slots VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
                 ON CONFLICT(slot,file,model) DO UPDATE SET turns=turns+?4, requests=requests+?5,
                 input=input+?6, cached=cached+?7, output=output+?8, reasoning=reasoning+?9",
            )?;
            for ((slot, model), used) in slots {
                insert.execute(params![
                    slot,
                    file,
                    model,
                    used.turns,
                    used.requests,
                    used.input,
                    used.cached_input,
                    used.output,
                    used.reasoning
                ])?;
            }
            Ok(())
        };
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        write(&tx).and_then(|()| tx.commit()).map_err(internal)
    }

    /// The tokens of these agents in each period.
    pub fn rows(&self, params: &UsageSummaryParams, agents: &[String]) -> Result<Vec<UsageRow>> {
        let detail = params.detail == Some(true);
        let bounds = &params.bounds;
        let (Some(first), Some(last)) = (bounds.first(), bounds.last()) else {
            return Ok(Vec::new());
        };
        let agents: HashSet<&str> = agents.iter().map(String::as_str).collect();
        type Group<'a> = (usize, &'a str, Option<String>, Option<String>);
        let mut groups: BTreeMap<Group<'_>, UsageTokens> = BTreeMap::new();
        let mut query = self.0.prepare_cached(ROWS).map_err(internal)?;
        let slot = |ms: i64| ms.div_euclid(SLOT_MS) + i64::from(ms.rem_euclid(SLOT_MS) > 0);
        let mut found = query.query([slot(*first), slot(*last)]).map_err(internal)?;
        while let Some(row) = found.next().map_err(internal)? {
            let agent = row.get_ref(8).map_err(internal)?;
            let Some(agent) = agents.get(agent.as_str().map_err(internal)?).copied() else {
                continue;
            };
            let start = row.get::<_, i64>(0).map_err(internal)? * SLOT_MS;
            let period = bounds.partition_point(|bound| *bound <= start) - 1;
            let (model, cwd) = if detail {
                let model: String = row.get(1).map_err(internal)?;
                let model = Some(model).filter(|model| !model.is_empty());
                (model, row.get(9).map_err(internal)?)
            } else {
                (None, None)
            };
            let number = |index: usize| row.get::<_, u64>(index).map_err(internal);
            let used = UsageTokens {
                turns: number(2)?,
                requests: number(3)?,
                input: number(4)?,
                cached_input: number(5)?,
                output: number(6)?,
                reasoning: number(7)?,
            };
            let group = (period, agent, model, cwd);
            add(groups.entry(group).or_default(), &used);
        }
        Ok(groups
            .into_iter()
            .map(|((period, agent, model, cwd), tokens)| UsageRow {
                period: period as u32,
                agent_id: agent.to_owned(),
                model,
                cwd,
                tokens,
            })
            .collect())
    }
}

/// Whether a row counts for this file, and not for another one that has it as well.
fn counts_here(tx: &Transaction<'_>, file: i64, key: Option<Key>) -> rusqlite::Result<bool> {
    match key {
        None => Ok(true),
        Some(Key::First(key)) => Ok(tx
            .prepare_cached("INSERT OR IGNORE INTO messages VALUES (?1,?2)")?
            .execute([key, file])?
            == 1),
        Some(Key::More(key)) => tx
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE key=?1 AND file=?2)")?
            .query_row([key, file], |row| row.get(0)),
    }
}

fn add(total: &mut UsageTokens, more: &UsageTokens) {
    total.turns += more.turns;
    total.requests += more.requests;
    total.input += more.input;
    total.cached_input += more.cached_input;
    total.output += more.output;
    total.reasoning += more.reasoning;
}

#[cfg(test)]
mod tests {
    use rusqlite::StatementStatus;

    use super::*;

    const DAYS: i64 = 400;
    const DAY: i64 = 86_400_000;

    /// Session files of three agents. Each one has counts on a single day.
    fn filled(files: i64) -> Store {
        let store = Store::temporary();
        let tx = store.0.unchecked_transaction().unwrap();
        for file in 0..files {
            let agent = ["codex", "claude", "pi"][file as usize % 3];
            let cwd = (file % 5 > 0).then(|| format!("/work/{}", file % 5));
            tx.execute(
                "INSERT INTO files VALUES (?1,?2,?3,'stamp',?4,'{}')",
                params![file, agent, file.to_string(), cwd],
            )
            .unwrap();
            let slot = (file % DAYS) * DAY / SLOT_MS + file % 7;
            for (model, n) in [("", 1), ("large", 2)] {
                tx.execute(
                    "INSERT INTO slots VALUES (?1,?2,?3,?4,?4,?4,?4,?4,?4)",
                    params![slot, file, model, file + n],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        store
    }

    /// The same from all files and slots, put together one by one.
    fn expected(store: &Store, bounds: &[i64], detail: bool, agents: &[String]) -> Vec<UsageRow> {
        let sql = "SELECT slot, model, turns, (SELECT agent FROM files WHERE id=file),
                (SELECT cwd FROM files WHERE id=file) FROM slots";
        let mut stmt = store.0.prepare(sql).unwrap();
        let mut groups = BTreeMap::new();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let at = row.get::<_, i64>(0).unwrap() * SLOT_MS;
            let period = bounds
                .windows(2)
                .position(|two| (two[0]..two[1]).contains(&at));
            let agent: String = row.get(3).unwrap();
            let Some(period) = period.filter(|_| agents.contains(&agent)) else {
                continue;
            };
            let model: Option<String> = row.get(1).unwrap();
            let model = model.filter(|model| detail && !model.is_empty());
            let cwd: Option<String> = row.get(4).unwrap();
            let group = (period, agent, model, cwd.filter(|_| detail));
            *groups.entry(group).or_insert(0) += row.get::<_, u64>(2).unwrap();
        }
        let rows = groups.into_iter();
        rows.map(|((period, agent_id, model, cwd), n)| UsageRow {
            period: period as u32,
            agent_id,
            model,
            cwd,
            tokens: UsageTokens {
                turns: n,
                requests: n,
                input: n,
                cached_input: n,
                output: n,
                reasoning: n,
            },
        })
        .collect()
    }

    #[test]
    fn rows_are_those_of_the_agents_and_the_time() {
        let store = filled(1200);
        let year: Vec<i64> = (0..=366).map(|day| day * DAY).collect();
        let two = ["codex".to_owned(), "pi".to_owned()];
        for bounds in [&[0, DAY][..], &[3 * DAY + 1, 4 * DAY, 9 * DAY], &year[..]] {
            for detail in [false, true] {
                for agents in [&two[..], &two[..1], &[]] {
                    let params = UsageSummaryParams {
                        bounds: bounds.to_vec(),
                        detail: Some(detail),
                    };
                    let rows = store.rows(&params, agents).unwrap();
                    assert_eq!(rows, expected(&store, bounds, detail, agents));
                    assert_eq!(rows.is_empty(), agents.is_empty());
                }
            }
        }
    }

    /// Ten times the history takes no more steps for a day that has the same counts.
    #[test]
    fn a_short_time_does_not_read_the_files_of_the_past() {
        let steps = |files: i64, first: i64, last: i64| {
            let store = filled(files);
            // Nothing of the older files is in the day that is asked for.
            let older = "DELETE FROM slots WHERE slot < ?1 AND file >= 400";
            store.0.execute(older, [DAY / SLOT_MS]).unwrap();
            let mut query = store.0.prepare(ROWS).unwrap();
            let mut rows = query.query([first / SLOT_MS, last / SLOT_MS]).unwrap();
            let mut count = 0;
            while rows.next().unwrap().is_some() {
                count += 1;
            }
            drop(rows);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            (count, query.get_status(StatementStatus::VmStep))
        };
        let day = steps(400, 0, DAY);
        assert_eq!(day.0, 2);
        assert_eq!(steps(4000, 0, DAY), day);
        let year = steps(4000, 0, 366 * DAY);
        println!("rows and steps of a day {day:?}, of a year {year:?}");
        assert!(year.0 > 100 * day.0);
    }
}
