PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA temp_store = MEMORY;
CREATE TEMP TABLE IF NOT EXISTS attached (id TEXT PRIMARY KEY, summary TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY, agent TEXT NOT NULL, cwd TEXT, source TEXT NOT NULL,
    updated INTEGER NOT NULL, archived INTEGER NOT NULL, summary TEXT NOT NULL,
    hint TEXT, mark TEXT, prompt TEXT, indexed TEXT, internal INTEGER NOT NULL DEFAULT 0,
    first_message INTEGER, last_message INTEGER
);
CREATE INDEX IF NOT EXISTS threads_message_range ON threads(last_message,first_message)
    WHERE last_message IS NOT NULL;
CREATE INDEX IF NOT EXISTS threads_agent ON threads(agent);
-- Every scan reads the marks of all of an agent's threads, but not their summaries.
CREATE INDEX IF NOT EXISTS threads_marks ON threads(agent, id, mark, indexed);
CREATE INDEX IF NOT EXISTS threads_updated ON threads(updated DESC, id);
CREATE INDEX IF NOT EXISTS threads_hint ON threads(hint);
CREATE INDEX IF NOT EXISTS threads_source ON threads(agent, source);
CREATE INDEX IF NOT EXISTS threads_untyped_id ON threads(':' || lower(substr(id,instr(id,':')+1)));
-- Launch windows match children to calls by time; these keep linking from parsing every row's
-- JSON once per relinked thread.
CREATE INDEX IF NOT EXISTS threads_agent_created ON threads(agent, summary->>'createdAt')
    WHERE source IN ('exec','unknown');
CREATE INDEX IF NOT EXISTS threads_created ON threads(summary->>'createdAt')
    WHERE source IN ('exec','unknown');
CREATE TABLE IF NOT EXISTS calls (
    parent TEXT NOT NULL, call TEXT NOT NULL, target TEXT, evidence TEXT NOT NULL,
    PRIMARY KEY(parent, call)
);
CREATE INDEX IF NOT EXISTS calls_target ON calls(target);
CREATE INDEX IF NOT EXISTS calls_stable_id ON calls(parent, evidence->>'id');
CREATE INDEX IF NOT EXISTS calls_start ON calls(target, evidence->>'start');
CREATE TABLE IF NOT EXISTS call_sessions (
    child TEXT NOT NULL, parent TEXT NOT NULL, call TEXT NOT NULL,
    PRIMARY KEY(child,parent,call)
);
CREATE INDEX IF NOT EXISTS call_sessions_parent_key ON call_sessions(parent,call);
CREATE TABLE IF NOT EXISTS links (child TEXT PRIMARY KEY, parent TEXT NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS links_parent ON links(parent);
-- Title rows are -threads.rowid. Native history uses a contiguous range of
-- positive rows. Live edits, and reindexing that changes only some items, use
-- per-item mappings instead of moving that range.
CREATE VIRTUAL TABLE IF NOT EXISTS messages USING fts5(thread UNINDEXED, title, body);
CREATE TABLE IF NOT EXISTS message_items (row_id INTEGER PRIMARY KEY, item TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS live_messages (row_id INTEGER PRIMARY KEY, thread TEXT NOT NULL, item TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS live_message_item ON live_messages(thread,item);
CREATE TABLE IF NOT EXISTS thread_options (thread TEXT PRIMARY KEY, options TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS rollout_cursors (thread TEXT PRIMARY KEY, mark TEXT NOT NULL, cursor TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS thread_usage (thread TEXT PRIMARY KEY, usage TEXT NOT NULL);
-- What an agent's own process last returned for a conversation that no file holds.
CREATE TABLE IF NOT EXISTS histories (thread TEXT PRIMARY KEY, data BLOB NOT NULL);
