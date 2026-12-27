//! A page shows what a step was, and what it returned only when the user opens it. Both are in one
//! JSON text, the result at its end. A long one lies on pages of its own in the database, so of
//! such an item only the start is read. The same goes for a picture that Codex made: its text
//! holds all of the picture, and the picture is a file as well.

use rusqlite::{MAIN_DB, blob::Blob};
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, Visitor};

use super::*;
use crate::transcript::page::leave_out_result;

/// Pictures that Codex keeps in the text of an item. No reader wants them from there.
pub(super) const PICTURES: &str = "(item_type='imageGeneration' AND octet_length(item_json)>8192)";
/// What a page leaves out beside them.
pub(super) const LONG: &str = "(item_type='mcpToolCall' AND octet_length(item_json)>4096
    OR item_type IN ('commandExecution','imageGeneration') AND octet_length(item_json)>8192)";

/// What stands before the result for nearly all of them, and what covers long commands.
const SIZES: [usize; 2] = [2048, 16 * 1024];

/// Reads the starts of items of one file.
pub(super) struct Starts<'c> {
    conn: &'c Connection,
    /// The folders in which Codex saves the pictures of that file.
    pictures: Vec<PathBuf>,
    items: Option<Blob<'c>>,
    bytes: Vec<u8>,
}

impl<'c> Starts<'c> {
    /// `root` is Codex's folder.
    pub fn new(conn: &'c Connection, root: Option<&Path>, span: &Span) -> Self {
        // Codex names a folder by the file, or by the conversation that the file belongs to.
        let owner = span.path.as_deref().and_then(rollout_id);
        let owner = owner.filter(|owner| *owner != span.file);
        let folders = [Some(span.file.as_str()), owner].into_iter().flatten();
        let folders = root.map(|root| {
            let folder = root.join("generated_images");
            folders.map(|name| folder.join(name)).collect()
        });
        Self {
            conn,
            pictures: folders.unwrap_or_default(),
            items: None,
            bytes: Vec::new(),
        }
    }

    /// Reads the item of a row, which came without its JSON if that is long.
    pub fn item(&mut self, row: &Row<'_>, defer: bool) -> Result<Option<ItemDraft>> {
        if row.get_ref(0).map_err(internal)? != rusqlite::types::ValueRef::Null {
            #[cfg(test)]
            tests::count(
                self.conn.path(),
                row.get_ref(0).unwrap().as_bytes().unwrap(),
            );
            return projection_item(row, defer);
        }
        let at: i64 = row.get(6).map_err(internal)?;
        let turn: Option<String> = row.get(1).map_err(internal)?;
        let ts: Option<i64> = row.get(2).map_err(internal)?;
        let completed: Option<i64> = row.get(3).map_err(internal)?;
        for size in SIZES {
            let start = self.read(at, size).and_then(Start::parse);
            let Some(start) = start else { continue };
            if let Some(item) = start.item(&turn, ts, completed, &self.pictures) {
                return Ok(Some(item));
            }
        }
        // The rest decides, for example in a command that failed.
        let mut whole = self
            .conn
            .prepare_cached(
                "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms), completed_at_ms,
                    rollout_ordinal, item_type FROM thread_items WHERE rowid=?1",
            )
            .map_err(internal)?;
        let mut rows = whole.query([at]).map_err(internal)?;
        let row = rows.next().map_err(internal)?;
        let Some(row) = row else { return Ok(None) };
        #[cfg(test)]
        tests::count(
            self.conn.path(),
            row.get_ref(0).unwrap().as_bytes().unwrap(),
        );
        projection_item(row, defer)
    }

    /// The id of an item if `item` shows it. The JSON of a long one is left out here too.
    pub fn shown_id(&mut self, row: &Row<'_>) -> Result<Option<String>> {
        /// Whatever else they say, a reader sees these.
        const ALWAYS: [&str; 4] = [
            "commandExecution",
            "mcpToolCall",
            "reasoning",
            "imageGeneration",
        ];
        let json = row.get_ref(0).map_err(internal)?;
        let mut start = Start::default();
        let text = if json == rusqlite::types::ValueRef::Null {
            self.read(row.get(6).map_err(internal)?, 512)
        } else {
            json.as_bytes().ok()
        };
        if let Some(text) = text {
            let _ = start.deserialize(&mut serde_json::Deserializer::from_slice(text));
        }
        let kind = start.kind.as_deref().unwrap_or_default();
        let id = start.id.filter(|id| !id.trim().is_empty());
        if ALWAYS.contains(&kind)
            && let Some(id) = id
        {
            return Ok(Some(id));
        }
        Ok(self.item(row, true)?.map(|item| item.id))
    }

    fn read(&mut self, row: i64, size: usize) -> Option<&[u8]> {
        // A handle that could not go to a row is of no use for the next one either.
        let mut items = match self.items.take() {
            Some(mut items) => {
                items.reopen(row).ok()?;
                items
            }
            None => {
                let conn = self.conn;
                conn.blob_open(MAIN_DB, "thread_items", "item_json", row, true)
                    .ok()?
            }
        };
        self.bytes.clear();
        let start = (&mut items).take(size as u64);
        { start }.read_to_end(&mut self.bytes).ok()?;
        self.items = Some(items);
        #[cfg(test)]
        tests::count(self.conn.path(), &self.bytes);
        Some(&self.bytes)
    }
}

/// Whether an id is a plain name, and no path to somewhere else.
fn plain_name(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

/// The fields of an item before its result.
#[derive(Default)]
struct Start {
    kind: Option<String>,
    id: Option<String>,
    server: Value,
    tool: Value,
    status: Option<String>,
    arguments: Value,
    command: Option<String>,
    cwd: Option<String>,
    /// All of them were there.
    complete: bool,
}

impl Start {
    fn parse(text: &[u8]) -> Option<Self> {
        let mut start = Self::default();
        // The text ends somewhere, so this fails in any case.
        let _ = start.deserialize(&mut serde_json::Deserializer::from_slice(text));
        start.complete.then_some(start)
    }

    fn item(
        self,
        turn: &Option<String>,
        ts: Option<i64>,
        completed: Option<i64>,
        pictures: &[PathBuf],
    ) -> Option<ItemDraft> {
        let mut item = match self.kind.as_deref()? {
            "imageGeneration" if self.status.as_deref() == Some("completed") => {
                let id = self.id.filter(|id| plain_name(id))?;
                let name = format!("{id}.png");
                let saved = pictures.iter().map(|folder| folder.join(&name));
                let saved = saved.into_iter().find(|path| path.is_file())?;
                let saved = json!({"savedPath":saved.to_string_lossy(),"status":"completed"});
                let tool = arco_agent_codex::recorded_image(&id, true, &saved, false);
                return Some(ItemDraft {
                    id,
                    ts,
                    turn_id: turn.clone(),
                    kind: ItemKind::ToolCall(tool),
                });
            }
            "mcpToolCall" => {
                let call = json!({"type":"mcpToolCall","id":self.id?,"server":self.server,
                    "tool":self.tool,"status":self.status,"arguments":self.arguments});
                arco_agent_codex::recorded_item(&call, turn.clone(), ts)?
            }
            // Only then the exit code, which stands behind the output, is known to be 0.
            "commandExecution" if self.status.as_deref() == Some("completed") => {
                let call = json!({"type":"commandExecution","id":self.id?,"command":self.command,
                    "cwd":self.cwd,"status":"completed","exitCode":0,"completedAtMs":completed});
                projected_item(call, ts, turn.clone(), false)?
            }
            _ => return None,
        };
        let ItemKind::ToolCall(tool) = &mut item.kind else {
            return None;
        };
        leave_out_result(tool);
        Some(item)
    }
}

impl<'de> DeserializeSeed<'de> for &mut Start {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, json: D) -> std::result::Result<(), D::Error> {
        json.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for &mut Start {
    type Value = ();

    fn expecting(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        text.write_str("an item")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> std::result::Result<(), A::Error> {
        while let Some(name) = fields.next_key::<Cow<'de, str>>()? {
            match name.as_ref() {
                "type" => self.kind = fields.next_value()?,
                "id" => self.id = fields.next_value()?,
                "server" => self.server = fields.next_value()?,
                "tool" => self.tool = fields.next_value()?,
                "status" => self.status = fields.next_value()?,
                "arguments" => self.arguments = fields.next_value()?,
                "command" => self.command = fields.next_value()?,
                "cwd" => self.cwd = fields.next_value()?,
                "result" | "aggregatedOutput" => {
                    self.complete = self.status.is_some();
                    return Err(A::Error::custom("the result"));
                }
                _ => {
                    fields.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}
