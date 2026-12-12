import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

export const corpus = { sessions: 512, small: 60, text: 3000, heavy: 30_000, stream: 5 };
export const earlyMatch = "arcobenchearlymatch";
export const catalogMatch = "arcobenchcatalogmatch";
export const textMatch = "arcobenchbodymatch";

const terminalText = Array.from({ length: 384 }, (_, index) =>
  "Build log line " + index + " · 编译状态 · deterministic workspace diagnostics").join("\n");

export function createFixture(root) {
  const data = join(root, "data");
  const profile = join(root, "profile");
  const native = join(profile, ".codex");
  const workspace = join(root, "workspace");
  for (const folder of [data, native, workspace]) mkdirSync(folder, { recursive: true });

  const disabled = "claude amp auggie pi codebuddy cursor vibe qwen-code kimi goose copilot kilo droid grok antigravity devin kiro deepseek gemini opencode cline";
  const agents = Object.fromEntries(disabled.split(" ").map((id) => [id, { enabled: false }]));
  agents.codex = {
    enabled: true,
    binaryPath: process.execPath,
    env: { CODEX_HOME: native, NODE_OPTIONS: "--import=" + new URL("./replay.mjs", import.meta.url).href },
  };
  writeFileSync(join(data, "config.json"), JSON.stringify({
    port: 0, agents, language: "en", closeToTray: false, notificationsEnabled: false, remoteResume: false,
  }));

  const catalog = new DatabaseSync(join(native, "state_1.sqlite"));
  const history = new DatabaseSync(join(native, "thread_history_1.sqlite"));
  const ids = {};
  try {
    catalog.exec("CREATE TABLE threads(id TEXT PRIMARY KEY, rollout_path TEXT, source TEXT, originator TEXT, cwd TEXT, name TEXT, title TEXT, preview TEXT, archived INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER); BEGIN");
    history.exec(`CREATE TABLE thread_history_projection_state(thread_id TEXT PRIMARY KEY, next_rollout_ordinal INTEGER);
      CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_json TEXT, turn_id TEXT, started_at_ms INTEGER,
        created_at_ms INTEGER, completed_at_ms INTEGER, item_type TEXT NOT NULL DEFAULT '', PRIMARY KEY(thread_id, rollout_ordinal)); BEGIN`);
    const thread = catalog.prepare("INSERT INTO threads VALUES (?, '', 'cli', 'codex_cli_rs', ?, NULL, ?, ?, 0, ?, ?)");
    const item = history.prepare("INSERT INTO thread_items VALUES(?,?,?,NULL,?, ?,NULL,?)");
    const projected = history.prepare("INSERT INTO thread_history_projection_state VALUES(?,?)");
    const cases = ["small", "text", "heavy", "stream"];
    for (let index = 0; index < corpus.sessions; index++) {
      const kind = cases[index];
      const count = corpus[kind] ?? 1;
      const id = "01a07c95-7d45-7983-a759-" + (index + 1).toString(16).padStart(12, "0");
      const stamp = Date.UTC(2026, 0, 1) - index * 60_000;
      const title = kind ? "Benchmark " + kind : "Benchmark catalog " + index;
      const last = index === corpus.sessions - 1;
      thread.run(id, workspace, last ? title + " " + catalogMatch : title, "Benchmark fixture", stamp - 50_000, stamp);
      if (kind) ids[kind] = "codex:" + id;
      if (last) ids.catalog = "codex:" + id;
      for (let ordinal = 0; ordinal < count; ordinal++) {
        let value = {
          type: "agentMessage",
          id: "row-" + ordinal,
          text: ordinal === count - 1 ? "Tail " + (kind ?? index) :
            "Message " + ordinal + ("\nMixed language · 会话正文与换行。").repeat(ordinal % 4),
        };
        if (kind === "heavy" && ordinal >= count - 2000 && ordinal < count - 10 && ordinal % 5 === 0) {
          value = { type: "commandExecution", id: "tool-" + ordinal, command: "cargo check",
            status: "completed", exitCode: 0, aggregatedOutput: terminalText + "\nItem " + ordinal };
        }
        if (kind === "heavy" && ordinal === 79) value.text += "\n" + earlyMatch;
        if (kind === "text" && ordinal === 3) value.text += "\n" + textMatch;
        item.run(id, ordinal, JSON.stringify(value), stamp + ordinal, stamp + ordinal, value.type);
      }
      projected.run(id, count);
    }
    catalog.exec("COMMIT");
    history.exec("COMMIT");
  } finally {
    catalog.close();
    history.close();
  }
  return { data, profile, native, ids };
}

export function fullTerminalOutput(ordinal) {
  return terminalText + "\nItem " + (ordinal - 1);
}
