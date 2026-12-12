import assert from "node:assert/strict";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { DatabaseSync } from "node:sqlite";
import { createFixture } from "./fixture.mjs";

// Fresh, isolated desktop history. Keep native child creation after its launch.
const root = resolve(process.argv[2] ?? ".orchestra/native-child-visual");
assert(!existsSync(root), "Use a fresh native visual fixture");
mkdirSync(root, { recursive: true });
const fixture = createFixture(root);
copyFileSync(resolve("apps/desktop/src-tauri/icons/128x128.png"), join(root, "workspace", "attachment.png"));
const baselineScenario = resolve(".orchestra/cpui-baseline/fixtures/scenario.mjs");
const scenario = existsSync(baselineScenario) ? pathToFileURL(baselineScenario).href : new URL("./replay.mjs", import.meta.url).href;
const config = JSON.parse(readFileSync(join(fixture.data, "config.json"), "utf8"));
Object.assign(config, { port: 0, closeToTray: false, notificationsEnabled: false, remoteResume: false });
config.agents.codex = { enabled: true, binaryPath: process.execPath, env: { CODEX_HOME: fixture.native, NODE_OPTIONS: `--import=${scenario}` } };
writeFileSync(join(fixture.data, "config.json"), JSON.stringify(config));
writeFileSync(join(fixture.data, "state.json"), JSON.stringify({ prefs: { local: { language: "zh", theme: "light", themeId: "default", fontStyle: "sans", chatFontSize: 14, uiZoom: 1 } } }));

const catalog = new DatabaseSync(join(fixture.native, "state_1.sqlite"));
const history = new DatabaseSync(join(fixture.native, "thread_history_1.sqlite"));
const parent = catalog.prepare("select id from threads where title='Benchmark catalog 5'").get().id;
const child = catalog.prepare("select id from threads where title='Benchmark catalog 6'").get().id;
const stamp = Date.now();
const image = readFileSync(join(root, "workspace", "attachment.png")).toString("base64");
const parentItems = [
  { type: "userMessage", id: "question", content: [{ type: "text", text: "Inspect the attachment." }, { type: "image", url: `data:image/png;base64,${image}` }] },
  { type: "commandExecution", id: "cmd", command: "echo fixture", status: "completed", aggregatedOutput: "Fixture output\nLine two", exitCode: 0 },
  { type: "collabAgentToolCall", id: "child", tool: "spawnAgent", status: "completed", receiverThreadIds: [child] },
  { type: "agentMessage", id: "final", text: "## Fixture review\n\nMixed text · 中文 · العربية\n\n| File | Result |\n| --- | --- |\n| sample.txt | OK |\n\n$$\\frac{1}{2}$$\n\n```rust\nlet n = 2;\n```" },
];
const childItems = [
  { type: "userMessage", id: "child-question", content: [{ type: "text", text: "Inspect the delegated fixture." }] },
  { type: "reasoning", id: "child-thought", summary: ["Reading the generated fixture."] },
  { type: "agentMessage", id: "child-answer", text: "Child fixture complete.\n\n中文结果与 `source.rs`。" },
];
function replaceItems(id, items, start) {
  history.prepare("delete from thread_items where thread_id=?").run(id);
  const insert = history.prepare("insert into thread_items values(?,?,?,NULL,?,?,NULL)");
  for (const [i, item] of items.entries()) insert.run(id, i, JSON.stringify(item), start + i, start + i);
  history.prepare("update thread_history_projection_state set next_rollout_ordinal=? where thread_id=?").run(items.length, id);
}
replaceItems(parent, parentItems, stamp);
replaceItems(child, childItems, stamp + 3);
catalog.prepare("update threads set title=?,updated_at_ms=? where id=?").run("Parity fixture", stamp + parentItems.length - 1, parent);
catalog.prepare("update threads set title=?,created_at_ms=?,updated_at_ms=?,source=? where id=?").run("Child fixture", stamp + 2, stamp + 3 + childItems.length - 1, JSON.stringify({ subAgent: { threadSpawn: { parentThreadId: parent } } }), child);

const created = catalog.prepare("select created_at_ms as stamp from threads where id=?").get(child).stamp;
const launch = history.prepare("select started_at_ms as stamp from thread_items where thread_id=? and rollout_ordinal=2").get(parent).stamp;
assert(created >= launch, "A child cannot predate the tool launch");
const updated = catalog.prepare("select updated_at_ms as stamp from threads where id=?").get(parent).stamp;
const latest = history.prepare("select max(created_at_ms) as stamp from thread_items where thread_id=?").get(parent).stamp;
assert(updated >= latest, "Parent catalog activity covers its last item");
assert.equal(catalog.prepare("select count(*) as n from threads").get().n, 512);
catalog.close();
history.close();
console.log(JSON.stringify({ run: root, profile: fixture.profile, data: fixture.data, parent: `codex:${parent}`, child: `codex:${child}`, stamp }));
