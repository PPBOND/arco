// The real store on the real transport. Only the socket is a stand-in, with a small host behind it.
import assert from "node:assert/strict";
import test, { after } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { createServer, createServerModuleRunner } from "vite";

const listeners = new Map();
const listen = (type, listener) => void listeners.set(type, [...(listeners.get(type) ?? []), listener]);
const memory = () => {
  const map = new Map();
  return { getItem: (key) => map.get(key) ?? null, setItem: (key, value) => void map.set(key, String(value)), removeItem: (key) => void map.delete(key) };
};
const element = () => ({ classList: { add() {}, remove() {}, toggle() {}, contains: () => false }, style: { setProperty() {}, removeProperty() {} }, dataset: {}, append() {} });
const page = { ...element(), hidden: false, visibilityState: "visible", documentElement: element(), addEventListener: listen, querySelector: () => null };
// The heartbeat of the transport would keep the test alive.
const { setTimeout: later } = globalThis;
Object.assign(globalThis, {
  window: globalThis, document: page, addEventListener: listen, removeEventListener() {},
  history: { pushState() {}, replaceState() {} }, location: { protocol: "http:", host: "arco.test", pathname: "/", search: "" },
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  setTimeout: (...call) => { const timer = later(...call); timer.unref(); return timer; },
});

const vite = await createServer({
  root: fileURLToPath(new URL("..", import.meta.url)), appType: "custom", logLevel: "error",
  server: { middlewareMode: true, hmr: false, ws: false }, optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());

test("workflow actions bind team operations to the displayed run without changing ordinary requests", async () => {
  const { runner, host } = await connect();
  const { workflowActions, upsertRun } = await runner.import("/src/state/workflows.ts");
  const requests = [];
  for (const method of ["resume", "decide", "setLimit", "stopStep"]) host.answer["workflows." + method] = args => {
    requests.push([method, args]);
    return { run: { id: "R", updatedAt: 55, team: {} } };
  };
  const run = { id: "R", updatedAt: 33, team: {} };
  upsertRun(run);
  await workflowActions.resume(run, "review");
  await workflowActions.setLimit({ ...run, updatedAt: 55 }, "review", 3);
  await workflowActions.stopStep(run, "review");
  await workflowActions.resumeNotDelivered(run, "review");
  await workflowActions.decide(run, "accept", "accept_report");
  await workflowActions.resume({ ...run, team: null }, "review");
  const step = { runId: "R", stepId: "review", runVersion: 33 };
  assert.deepEqual(requests, [
    ["resume", step], ["setLimit", { ...step, limit: 3, runVersion: 55 }], ["stopStep", step],
    ["resume", { ...step, notDelivered: true }], ["decide", { ...step, stepId: "accept", decision: "accept_report" }],
    ["resume", { runId: "R", stepId: "review" }],
  ]);
});

const PARENT = "claude:parent";
const thread = (id, status, more = {}) => ({
  id, agentId: id.split(":")[0], nativeId: id, title: id, preview: null, cwd: "/work", createdAt: 1, updatedAt: 1, source: "arco", origin: null, status,
  live: true, resumable: true, parent: null, childCount: 0, model: null, archived: false, pinned: false, internal: false, unseenFailureId: null, ...more,
});
/** Started by the agent of the parent, or by the user if there is no `callId`. */
const child = (name, status, more = {}, callId = name) =>
  thread(`codex:${name}`, status, { parent: { threadId: PARENT, delegated: true, callId, confidence: "exact" }, ...more });
const ended = (stopReason = "end_turn") => ({ live: false, lastTurn: { stopReason, endedAt: 2 } });

/** A page that is connected to a host with these sessions, and knows all of them. */
async function connect(...sessions) {
  const host = { threads: new Map(), calls: [], answer: {} };
  const put = (...rows) => { for (const row of rows) host.threads.set(row.id, row); };
  put(...sessions);
  const asks = (row) => row.status === "awaiting_input" || (!!row.unseenFailureId && (!row.parent.callId || !!row.lastTurn?.forUser));
  const works = (row) => ["running", "awaiting_input"].includes(row.status) || (row.status === "error" && !!row.unseenFailureId);
  const answers = {
    "app.hello": () => ({ version: "1", protocolVersion: 1, platform: "windows", hostname: "host", homeDir: "/", dataDir: "/data", remoteClient: true, fullAccess: false }),
    "agents.list": () => ({ agents: [] }), "projects.list": () => ({ projects: [] }), "settings.get": () => ({ agents: {} }),
    "prefs.get": () => ({ prefs: {} }), "voice.status": () => ({ models: [] }),
    // As in the core: the list has no children, and the second one none that failed for its parent.
    "threads.list": ({ sources }) => ({ threads: [...host.threads.values()].filter((row) => !row.parent && (!sources || sources.includes(row.source))), nextCursor: null }),
    "threads.active": () => ({ threads: [...host.threads.values()].filter((row) => works(row) && (!row.parent || row.status === "running" || asks(row))), nextCursor: null }),
    "threads.lookup": ({ threadIds }) => {
      assert(threadIds.length <= 128, `asked for ${threadIds.length} sessions at once`);
      return { threads: threadIds.flatMap((id) => host.threads.get(id) ?? []), nextCursor: null };
    },
  };
  let socket;
  globalThis.WebSocket = class {
    static OPEN = 1;
    readyState = 1;
    constructor() { socket = this; setImmediate(() => this.onopen()); }
    async send(frame) {
      const { id, method, params } = JSON.parse(frame);
      host.calls.push(method);
      const answer = async () => ({ id, result: await (host.answer[method] ?? answers[method] ?? (() => ({})))(params) });
      const reply = await answer().catch(({ code = "internal", message }) => ({ id, error: { code, message } }));
      if (socket === this) this.onmessage({ data: JSON.stringify(reply) });
    }
    close() {}
  };
  listeners.clear();
  globalThis.localStorage = memory();
  globalThis.sessionStorage = memory();
  // Each page has modules, and so a store, of its own.
  const runner = createServerModuleRunner(vite.environments.ssr, { hmr: false });
  const { initClient } = await runner.import("/src/api/client.ts");
  const { actions, startSync, useStore } = await runner.import("/src/state/store.ts");
  const { busyParents, liftThreads } = await runner.import("/src/lib/sidebarPlaces.ts");
  const state = useStore.getState;
  const send = (event, data) => socket.onmessage({ data: JSON.stringify({ event, data: structuredClone(data) }) });
  const settled = async (began) => {
    for (let n = 0; n < 200 && !(host.calls.slice(began).includes("threads.list") && !state().refreshingThreads); n++) await delay(5);
    assert.equal(state().refreshingThreads, false);
  };
  await initClient();
  startSync();
  await settled(0);
  send("threads.upserted", { threads: [...host.threads.values()] });
  return {
    host, put, send, state, actions, runner,
    open: (threadId) => useStore.setState({ route: { view: "thread", threadId } }),
    /** Shows only the conversations from there, and reads the lists again. */
    async filter(...sources) {
      const began = host.calls.length;
      actions.setFilters({ sources });
      await settled(began);
    },
    /** The connection ends. What `meanwhile` does reaches the page only through the lists. */
    async reconnect(meanwhile, during = () => {}) {
      socket.onclose({ code: 1006, wasClean: false });
      meanwhile();
      const began = host.calls.length;
      for (const back of listeners.get("online")) back();
      await during();
      await settled(began);
    },
    /** The connection stays, but the host could not tell all that happened. */
    async resync(meanwhile) {
      meanwhile();
      const began = host.calls.length;
      send("app.resync", {});
      await settled(began);
    },
    status: (name) => state().threads[`codex:${name}`]?.status,
    lists() {
      const { threads, unreadCompleted } = state();
      const { waiting, finished } = liftThreads(threads, { unreadCompleted, showArchived: false, showInternal: false, opened: null });
      const names = (rows) => rows.map(({ id }) => id.split(":")[1]).sort();
      return { waiting: names(waiting), finished: names(finished), busy: [...busyParents(threads)] };
    },
  };
}

test("a successful update check clears only earlier progress and cannot race an install", async () => {
  const { actions, host, send, state } = await connect();
  const available = { available: true, canAutoInstall: true, latestVersion: "2" };
  host.answer["app.checkUpdate"] = () => available;
  send("update.progress", { stage: "error", done: true, error: "transfer interrupted" });
  assert.equal(state().updateProgress.error, "transfer interrupted");
  await actions.checkUpdate();
  assert.equal(state().updateProgress, null);
  const pending = Promise.withResolvers();
  host.answer["app.checkUpdate"] = () => pending.promise;
  const check = actions.checkUpdate();
  await actions.installUpdate();
  assert.equal(state().updateConfirm, false);
  send("update.progress", { stage: "downloading", done: false });
  pending.resolve(available);
  await check;
  assert.equal(state().updateProgress.stage, "downloading");
  assert.equal(await actions.checkUpdate(), null);
  assert.equal(host.calls.filter((name) => name === "app.checkUpdate").length, 2);
  assert(!host.calls.includes("app.installUpdate"));
});

test("a restart confirmation is valid only on the same connection and only once", async () => {
  const { actions, host, reconnect, state } = await connect();
  host.answer["app.checkUpdate"] = () => ({ available: true, canAutoInstall: true, latestVersion: "2" });
  await actions.checkUpdate();
  await actions.installUpdate();
  assert.equal(state().updateConfirm, true);
  await reconnect(() => {});
  assert.equal(state().updateConfirm, false);
  await actions.installUpdate(true);
  assert(!host.calls.includes("app.installUpdate"));
  await actions.installUpdate();
  const installs = [];
  host.answer["app.installUpdate"] = (params) => { installs.push(params); return { restarting: false }; };
  await actions.installUpdate(true);
  await actions.installUpdate(true);
  assert.deepEqual(installs, [{ force: true }]);
});

test("a confirmed start leaves only the new thread to open again", async () => {
  const { actions, host, state } = await connect();
  const created = thread("claude:created", "running");
  host.answer["threads.start"] = () => ({ thread: created });
  host.answer["threads.open"] = () => { throw Object.assign(Error("Opening is busy"), { code: "busy" }); };
  const content = [{ type: "text", text: "Begin" }];
  await actions.start("claude", "/work", content, {});
  assert.deepEqual(state().route, { view: "thread", threadId: created.id });
  assert.equal(state().threads[created.id].id, created.id);
  // ThreadView can retry the open without returning to the new-message composer.
  await assert.rejects(actions.openThread(created.id), { code: "busy" });
  host.answer["threads.open"] = () => ({ thread: created, items: [], seq: 1, hasMore: false });
  await actions.openThread(created.id);
  assert.equal(state().open[created.id].summary.id, created.id);
  assert.deepEqual(host.calls.filter((method) => method === "threads.start" || method === "threads.open"),
    ["threads.start", "threads.open", "threads.open"]);
});

test("the last view closes a start subscription even if the first open was busy", async () => {
  const { actions, host, state } = await connect();
  const created = thread("claude:created", "running");
  host.answer["threads.start"] = () => ({ thread: created });
  host.answer["threads.open"] = () => { throw Object.assign(Error("Opening is busy"), { code: "busy" }); };
  const closed = [];
  host.answer["threads.close"] = ({ threadId }) => { closed.push(threadId); return {}; };
  await actions.start("claude", "/work", [{ type: "text", text: "Begin" }], {});
  actions.retain(created.id);
  actions.retain(created.id);
  await assert.rejects(actions.openThread(created.id), { code: "busy" });
  assert.equal(state().open[created.id], undefined);
  actions.release(created.id);
  await delay(5);
  assert.deepEqual(closed, []);
  actions.release(created.id, true);
  await delay(5);
  actions.closeThread(created.id);
  assert.deepEqual(closed, [created.id]);
});

for (const back of ["resync", "reconnect"]) {
  test(`a ${back} after a failed first open closes only subscriptions on the same socket`, async () => {
    const app = await connect();
    const { actions, host } = app;
    const created = thread("claude:created", "running");
    host.answer["threads.start"] = () => ({ thread: created });
    host.answer["threads.open"] = () => { throw Object.assign(Error("Opening is busy"), { code: "busy" }); };
    await actions.start("claude", "/work", [{ type: "text", text: "Begin" }], {});
    actions.retain(created.id);
    await assert.rejects(actions.openThread(created.id), { code: "busy" });
    await app[back](() => {});
    actions.release(created.id);
    await delay(5);
    assert.equal(host.calls.filter((name) => name === "threads.close").length, back === "resync" ? 1 : 0);
  });
}

test("removal closes an in-flight Web open before its stale reply and permits a fresh open", async () => {
  const created = thread(PARENT, "idle");
  const { actions, host, send, state } = await connect(created);
  const old = Promise.withResolvers();
  host.answer["threads.open"] = () => old.promise;
  actions.navigate({ view: "thread", threadId: PARENT });
  actions.retain(PARENT);
  const opening = actions.openThread(PARENT);
  send("threads.removed", { threadIds: [PARENT] });
  const closes = () => host.calls.filter((name) => name === "threads.close").length;
  assert.equal(closes(), 1);
  assert.equal(state().route.view, "empty");
  send("threads.upserted", { threads: [created] });
  const snapshot = { thread: created, items: [], seq: 2, hasMore: false };
  host.answer["threads.open"] = () => snapshot;
  actions.retain(PARENT);
  const fresh = actions.openThread(PARENT);
  assert.notEqual(fresh, opening);
  await fresh;
  old.resolve({ ...snapshot, seq: 1 });
  await opening;
  assert.equal(state().open[PARENT].snapshotSeq, 2);
  assert.equal(closes(), 1);
});

test("returning during the first open keeps responsibility for the start subscription", async () => {
  const { actions, host } = await connect();
  const pending = Promise.withResolvers();
  host.answer["threads.start"] = () => ({ thread: thread(PARENT, "running") });
  host.answer["threads.open"] = () => pending.promise;
  await actions.start("claude", "/work", [{ type: "text", text: "Begin" }], {});
  actions.retain(PARENT);
  const opening = actions.openThread(PARENT);
  actions.release(PARENT);
  await delay(5);
  actions.retain(PARENT);
  pending.reject(Object.assign(Error("Opening is busy"), { code: "busy" }));
  await assert.rejects(opening, { code: "busy" });
  assert(!host.calls.includes("threads.close"));
  actions.release(PARENT);
  await delay(5);
  assert.equal(host.calls.filter((method) => method === "threads.close").length, 1);
});

test("an unconfirmed start still recovers by its original message ID", async () => {
  const { actions, host, state } = await connect();
  const attempts = [];
  host.answer["threads.start"] = (params) => {
    attempts.push(params);
    if (attempts.length === 1) throw Object.assign(Error("Lost reply"), { code: "disconnected" });
    return { thread: thread(PARENT, "running") };
  };
  const start = () => actions.start("claude", "/work", [{ type: "text", text: "Begin" }], {});
  await assert.rejects(start(), { code: "disconnected" });
  await start();
  assert.deepEqual(attempts[1], { ...attempts[0], recoverOnly: true });
  assert.equal(state().route.threadId, PARENT);
  actions.closeThread(PARENT);
  assert(!host.calls.includes("threads.close"), "recoverOnly did not subscribe");
});

test("a Web history page covers only its own items through its own sequence", async () => {
  const { actions, host, send, state } = await connect();
  const message = (id, ordinal, text) => ({ type: "agent_message", id, ordinal, text, streaming: false });
  const tail = message("tail", 3, "Tail");
  const older = message("older", 2, "Page");
  const first = message("first", 1, "First");
  host.answer["threads.open"] = () => ({ thread: thread(PARENT, "running"), items: [tail], seq: 1, hasMore: true });
  host.answer["threads.items"] = ({ before }) => before === 3
    ? { items: [older], seq: 4, hasMore: true } : { items: [first], seq: 6, hasMore: false };
  await actions.openThread(PARENT);
  assert.equal(await actions.loadOlder(PARENT), "loaded");
  const event = (seq, event) => send("thread.event", { threadId: PARENT, seq, event });
  const delta = (seq, itemId, delta) => event(seq, { type: "text_delta", itemId, delta });
  const current = () => state().open[PARENT];
  delta(2, "older", "duplicate");
  delta(3, "tail", "!");
  event(4, { type: "item_updated", item: { ...older, text: "stale" } });
  delta(5, "older", "+");
  delta(6, "first", "duplicate");
  delta(7, "first", "?");
  assert.deepEqual(current().items.map((item) => item.text), ["First?", "Page+", "Tail!"]);
  assert.equal(current().snapshotSeq, 1);
  assert.equal(host.calls.filter((method) => method === "threads.open").length, 1);
});

test("a Web page overtaken by a change outside the loaded range is read again", async () => {
  const { actions, host, send, state } = await connect();
  const item = { type: "agent_message", id: "older", ordinal: 1, text: "Before", streaming: false };
  const tail = { ...item, id: "tail", ordinal: 2, text: "Tail" };
  host.answer["threads.open"] = () => ({ thread: thread(PARENT, "running"), items: [tail], seq: 1, hasMore: true });
  const pending = Promise.withResolvers();
  host.answer["threads.items"] = () => pending.promise;
  await actions.openThread(PARENT);
  const reading = actions.loadOlder(PARENT);
  send("thread.event", { threadId: PARENT, seq: 2, event: { type: "text_delta", itemId: item.id, delta: "!" } });
  host.answer["threads.items"] = () => ({ items: [{ ...item, text: "Before!" }], seq: 2, hasMore: false });
  pending.resolve({ items: [item], seq: 1, hasMore: false });
  assert.equal(await reading, "loaded");
  assert.equal(state().open[PARENT].items[0].text, "Before!");
});

test("a Web search jump repairs only the earlier page overtaken while reading the next one", async () => {
  const { actions, host, send, state } = await connect();
  const item = (ordinal, text) => ({ type: "agent_message", id: String(ordinal), ordinal, text, streaming: false });
  host.answer["threads.open"] = () => ({ thread: thread(PARENT, "running"), items: [item(3, "Tail")], seq: 1, hasMore: true });
  const cursors = [];
  host.answer["threads.items"] = ({ before }) => {
    cursors.push(before);
    if (before === 2) {
      send("thread.event", { threadId: PARENT, seq: 2, event: { type: "text_delta", itemId: "2", delta: "!" } });
      return { items: [item(1, "Match")], seq: 2, hasMore: false };
    }
    return cursors.length === 1 ? { items: [item(2, "Before")], seq: 1, hasMore: true }
      : { items: [item(2, "Before!!")], seq: 3, hasMore: true };
  };
  await actions.openThread(PARENT);
  await actions.loadThrough(PARENT, 1);
  assert.deepEqual(cursors, [3, 2, 3]);
  send("thread.event", { threadId: PARENT, seq: 3, event: { type: "text_delta", itemId: "2", delta: "!" } });
  assert.deepEqual(state().open[PARENT].items.map((entry) => entry.text), ["Match", "Before!!", "Tail"]);
});

test("a repeatedly stale Web page fails visibly and the same jump can retry", async () => {
  const { actions, host, send, state } = await connect();
  const item = { type: "agent_message", id: "older", ordinal: 1, text: "Match" };
  host.answer["threads.open"] = () => ({ thread: thread(PARENT, "running"), items: [{ ...item, id: "tail", ordinal: 2 }], seq: 1, hasMore: true });
  let seq = 1;
  host.answer["threads.items"] = async () => {
    const page = { items: [item], seq, hasMore: false };
    await Promise.resolve();
    send("thread.event", { threadId: PARENT, seq: ++seq, event: { type: "item_updated", item } });
    return page;
  };
  await actions.openThread(PARENT);
  await assert.rejects(actions.loadThrough(PARENT, 1), Error);
  assert.equal(seq, 3);
  assert.equal(state().open[PARENT].loadingOlder, false);
  assert.equal(state().open[PARENT].items.length, 1);
  host.answer["threads.items"] = () => ({ items: [item], seq, hasMore: false });
  await actions.loadThrough(PARENT, 1);
  assert.equal(state().open[PARENT].items[0].id, item.id);
});

test("project choices keep POSIX spelling and never adopt ambiguous old keys", async () => {
  const { runner } = await connect();
  const { savePrefs, getPrefs, rememberAgentOption, resolveSavedAgentOptions } = await runner.import("/src/state/prefs.ts");
  const option = { id: "access", category: "mode", currentValue: "ask",
    choices: [{ value: "ask", danger: false }, { value: "allow", danger: true }] };
  const save = (cwd, value = "allow") => rememberAgentOption("pi", cwd, option, value, "ask", undefined, "project");
  const read = (cwd) => resolveSavedAgentOptions("pi", cwd, [option], "project");
  const allow = { access: "allow" };
  savePrefs({ agentOptions: { pi: { dangerByProject: { "/work/alpha": allow } } } });
  assert.deepEqual(read("/work/alpha"), {});
  save("/work/Alpha///");
  assert.deepEqual(read("/work/alpha"), {});
  save("/work/alpha");
  save("/work/alpha", "ask");
  assert.deepEqual(read("/work/Alpha"), allow);
  assert.deepEqual(read("/work/alpha"), {});
  save("/work/alpha\\");
  assert.deepEqual(read("/work/alpha"), {});
  save("/");
  assert.deepEqual(read("///"), allow);
  assert.deepEqual(getPrefs().agentOptions.pi.dangerByProject,
    { "/work/alpha": allow, "posix:/work/Alpha": allow, "posix:/work/alpha\\": allow, "posix:/": allow });
  save("\\\\?\\C:\\Work\\Alpha\\");
  assert.deepEqual(read("c:\\work\\alpha"), allow);
});

for (const back of ["reconnect", "resync"]) {
  test(`what ended while no events came is over after a ${back}`, async () => {
    const app = await connect(thread(PARENT, "running", { childCount: 3 }), child("works", "running"), child("asks", "awaiting_input"), child("users", "running", {}, null));
    assert.deepEqual(app.lists(), { waiting: ["asks"], finished: [], busy: [PARENT] });
    await app[back](() => app.put(thread(PARENT, "idle", { live: false }), child("works", "idle", ended()), child("asks", "idle", ended()), child("users", "idle", ended(), null)));
    // The agent that started the other two hears of their end itself.
    assert.deepEqual(app.lists(), { waiting: [], finished: ["parent", "users"], busy: [] });
  });
}

test("a parent that ends later is not held back by a child that ended before", async () => {
  const app = await connect(thread(PARENT, "running", { childCount: 1 }), child("works", "running"));
  await app.reconnect(() => app.put(child("works", "idle", ended())));
  const done = thread(PARENT, "idle", { live: false });
  app.send("threads.upserted", { threads: [done] });
  app.send("thread.completed", { thread: done });
  assert.deepEqual(app.lists(), { waiting: [], finished: ["parent"], busy: [] });
});

test("children that need the user, still work or are gone show as the host has them", async () => {
  const app = await connect(thread(PARENT, "running", { childCount: 6 }), child("asks", "running"), child("asks later", "idle"), child("failed", "running", {}, null),
    child("seen", "error", { unseenFailureId: "1" }, null), child("works", "running"), child("deleted", "running", {}, null));
  await app.reconnect(() => {
    app.put(child("asks", "awaiting_input"), child("asks later", "awaiting_input"), child("seen", "error", {}, null),
      child("failed", "error", { ...ended("error"), unseenFailureId: "2" }, null));
    app.host.threads.delete("codex:deleted");
  });
  assert.deepEqual(app.lists(), { waiting: ["asks", "asks later", "failed"], finished: [], busy: [PARENT] });
  assert.equal(app.status("works"), "running");
  assert.equal(app.status("deleted"), undefined);
});

test("only what ended by itself and out of sight counts as finished", async () => {
  const names = ["stopped", "archived", "in view", "done"];
  const app = await connect(...names.map((name) => child(name, "running", {}, null)), thread("claude:halted", "running"), thread("claude:ready", "awaiting_input"));
  app.open("codex:in view");
  await app.reconnect(() => app.put(child("stopped", "idle", ended("cancelled"), null), child("archived", "idle", { ...ended(), archived: true }, null),
    child("in view", "idle", ended(), null), child("done", "idle", ended(), null),
    // Of a conversation that is no child the host says only that it did not get done.
    thread("claude:halted", "idle", ended("cancelled")), thread("claude:ready", "idle", { live: false })));
  assert.deepEqual(app.lists().finished, ["done", "ready"]);
});

for (const back of ["reconnect", "resync"]) {
  test(`what the filter leaves out is over too after a ${back}`, async () => {
    const elsewhere = (name, status, more = {}) => thread(`claude:${name}`, status, { source: "cli", ...more });
    const app = await connect(thread(PARENT, "idle"), ...["done", "halted", "deleted", "works"].map((name) => elsewhere(name, "running")), elsewhere("asks", "awaiting_input"));
    await app.filter("arco");
    assert.deepEqual(app.lists().waiting, ["asks"]);
    await app[back](() => {
      app.put(elsewhere("done", "idle"), elsewhere("halted", "idle", ended("cancelled")), elsewhere("asks", "running"));
      app.host.threads.delete("claude:deleted");
    });
    const status = (name) => app.state().threads[`claude:${name}`]?.status;
    assert.deepEqual(["done", "halted", "deleted", "works", "asks"].map(status), ["idle", "idle", undefined, "running", "running"]);
    assert.deepEqual(app.lists(), { waiting: [], finished: ["done"], busy: [] });
  });
}

test("a child that began meanwhile makes its parent busy and asks for nothing", async () => {
  const app = await connect(thread(PARENT, "idle", { childCount: 1 }));
  const begun = child("begun", "running");
  await app.reconnect(() => app.put(begun));
  assert.deepEqual(app.lists(), { waiting: [], finished: [], busy: [PARENT] });

  // An older host does not tell of it before something happens there.
  const older = await connect(thread(PARENT, "idle", { childCount: 1 }));
  older.host.answer["threads.active"] = () => ({ threads: [], nextCursor: null });
  await older.reconnect(() => older.put(begun));
  assert.deepEqual(older.lists(), { waiting: [], finished: [], busy: [] });
  older.send("threads.upserted", { threads: [begun] });
  assert.deepEqual(older.lists().busy, [PARENT]);
});

test("many children are asked for in parts, and together with the lists", async () => {
  const names = Array.from({ length: 300 }, (_, n) => `child ${n}`);
  const app = await connect(...names.map((name) => child(name, "running")), child("done", "idle"));
  const asked = [];
  let began = 0;
  const { host } = app;
  host.answer["threads.lookup"] = async ({ threadIds }) => {
    asked.push(threadIds.length);
    assert(!threadIds.includes("codex:done"), "nothing changes there without an event or a list");
    return { threads: threadIds.map((id) => host.threads.get(id)), nextCursor: null };
  };
  host.answer["threads.list"] = async () => {
    // All are under way before the first one is answered.
    await delay(20);
    began = asked.length;
    return { threads: [], nextCursor: null };
  };
  await app.reconnect(() => app.put(...names.map((name) => child(name, "idle", ended()))));
  assert.deepEqual([asked, began], [[128, 128, 44], 3]);
  assert(names.every((name) => app.status(name) === "idle"));
});

test("an event that comes during the refresh is newer than its answers", async () => {
  const app = await connect(child("again", "running"), child("removed", "running"), child("late", "running"));
  let answer;
  app.host.answer["threads.lookup"] = () => new Promise((resolve) => { answer = resolve; });
  await app.reconnect(() => {}, async () => {
    for (let n = 0; !answer && n < 200; n++) await delay(5);
    assert(answer, "nobody asked for the children");
    app.send("threads.upserted", { threads: [child("again", "awaiting_input"), child("late", "idle", ended())] });
    app.send("threads.removed", { threadIds: ["codex:removed"] });
    answer({ threads: [child("again", "idle", ended()), child("removed", "idle", ended())], nextCursor: null });
  });
  assert.deepEqual(["again", "removed", "late"].map(app.status), ["awaiting_input", undefined, "idle"]);
});

test("a host that cannot look children up leaves them as they were and the lists come through", async () => {
  const app = await connect(thread(PARENT, "running"), child("works", "running"));
  app.host.answer["threads.lookup"] = () => { throw new Error("Local authentication required"); };
  await app.reconnect(() => app.put(thread(PARENT, "idle", { title: "Renamed" }), child("works", "idle", ended())));
  assert.equal(app.status("works"), "running");
  assert.equal(app.state().threads[PARENT].title, "Renamed");
});
