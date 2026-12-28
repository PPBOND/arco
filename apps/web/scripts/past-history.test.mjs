// The real store on the real transport, with a conversation that several threads hold.
import assert from "node:assert/strict";
import test, { after, afterEach } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { createServer, createServerModuleRunner } from "vite";
import { createHost, ids, QUOTED, socketFor, turns } from "./takeover-host.mjs";

const { FIRST, SECOND, THIRD } = ids;
const listeners = new Map();
const listen = (type, listener) => void listeners.set(type, [...(listeners.get(type) ?? []), listener]);
const memory = () => {
  const map = new Map();
  return {
    get length() { return map.size; }, key: (i) => [...map.keys()][i] ?? null,
    getItem: (key) => map.get(key) ?? null, setItem: (key, value) => void map.set(key, String(value)), removeItem: (key) => void map.delete(key),
  };
};
const element = () => ({ classList: { add() {}, remove() {}, toggle() {}, contains: () => false }, style: { setProperty() {}, removeProperty() {} }, dataset: {}, append() {} });
const { setTimeout: later } = globalThis;
Object.assign(globalThis, {
  window: globalThis, addEventListener: listen, removeEventListener() {},
  document: { ...element(), hidden: false, visibilityState: "visible", documentElement: element(), addEventListener: listen, querySelector: () => null },
  history: { pushState() {}, replaceState() {} }, location: { protocol: "http:", host: "arco.test", pathname: "/", search: "" },
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  setTimeout: (...call) => { const timer = later(...call); timer.unref(); return timer; },
});

const vite = await createServer({
  root: fileURLToPath(new URL("..", import.meta.url)), appType: "custom", logLevel: "error",
  server: { middlewareMode: true, hmr: false, ws: false }, optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());

const runners = [];
function pageRunner() {
  const runner = createServerModuleRunner(vite.environments.ssr, { hmr: false });
  runners.push(runner);
  return runner;
}
afterEach(async () => {
  for (const runner of runners.splice(0)) await runner.close();
});

async function until(check, what) {
  for (let n = 0; n < 400; n++) {
    if (check()) return;
    await delay(5);
  }
  assert.fail(`never came: ${what}`);
}

async function connect(host, session = memory()) {
  globalThis.WebSocket = socketFor(host);
  listeners.clear();
  globalThis.localStorage = memory();
  globalThis.sessionStorage = session;
  const runner = pageRunner();
  const { initClient } = await runner.import("/src/api/client.ts");
  const { actions, startSync, useStore } = await runner.import("/src/state/store.ts");
  const past = await runner.import("/src/state/pastHistory.ts");
  await initClient();
  startSync();
  await until(() => useStore.getState().threads[THIRD], "the list");
  const at = (threadId = THIRD) => past.usePast.getState()[threadId];
  return {
    actions, past, at, state: useStore.getState,
    asked: (method) => host.calls.filter((call) => call.method === method).map((call) => call.params),
    async open(threadId = THIRD) {
      await actions.openThread(threadId);
      await past.checkPast(threadId);
    },
    /** Loads back until nothing is left, as a reader does who keeps scrolling. */
    async all(threadId = THIRD) {
      for (let n = 0; past.canLoadEarlier(at(threadId).history); n++) {
        assert(n < 20, "the reading never ends");
        assert(await past.loadEarlier(threadId), at(threadId).error);
      }
      return at(threadId).history.segments;
    },
    async reconnect() {
      const began = host.calls.length;
      host.socket.drop();
      for (const back of listeners.get("online")) back();
      await until(() => host.calls.slice(began).some((call) => call.method === "threads.open"), "the thread again");
      await past.checkPast(THIRD);
      await until(() => !past.usePast.getState()[THIRD].loading, "the end of loading");
    },
  };
}

const texts = (segments) => segments.map(({ items }) => items.flatMap((item) => item.type === "user_message" ? [item.content[0].text] : []));

test("duplicate summary events keep the catalogue and open view stable", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  const thread = { ...host.summaries.get(THIRD), title: "Renamed", lastTurn: { stopReason: "end_turn", endedAt: 42 } };
  host.emit({ event: "thread.event", data: { threadId: THIRD, seq: ++host.seq, event: { type: "summary", thread } } });
  const { threads, open } = app.state();
  assert.equal(threads[THIRD].title, thread.title);
  const publish = () => host.emit({ event: "threads.upserted", data: { threads: [thread] } });
  publish();
  assert.equal(app.state().threads, threads);
  assert.equal(app.state().open, open);
  thread.lastTurn.endedAt++;
  publish();
  assert.equal(app.state().open[THIRD].summary.lastTurn.endedAt, 43);
  host.say(THIRD, "Next message");
  assert.equal(app.state().open[THIRD].items.at(-1).text, "Next message");
});

test("paired drafts write only the changed entry and stay isolated across reload and sign-out", async () => {
  const storage = memory();
  const pair = "a".repeat(32);
  const session = pair + "." + "b".repeat(64);
  const prefix = "arco:remote-drafts:" + pair;
  const other = "arco:remote-drafts:" + "c".repeat(32) + ":" + FIRST;
  storage.setItem("arco:session", session);
  storage.setItem(other, "another pairing");
  storage.setItem(prefix, JSON.stringify({ [FIRST]: { text: "x".repeat(8192) }, [SECOND]: { text: "legacy" } }));
  const load = (host = createHost()) => {
    const answer = host.answer;
    host.answer = async (method, params) => {
      const result = await answer(method, params);
      if (method === "app.hello") result.remoteClient = true;
      return result;
    };
    return connect(host, storage);
  };
  const app = await load();
  assert.equal(app.state().drafts[SECOND].text, "legacy");
  const put = storage.setItem;
  const writes = [];
  storage.setItem = (k, v) => { writes.push([k, v.length]); put(k, v); };
  for (let i = 0; i < 100; i++) app.actions.updateDraft(THIRD, (d) => ({ ...d, text: d.text + "a" }));
  app.actions.updateDraft(THIRD, (d) => d);
  assert.equal(writes.length, 100);
  assert(writes.every(([k, length]) => k === prefix + ":" + THIRD && length < 200));
  app.actions.updateDraft(SECOND, (d) => ({ ...d, text: "" }));
  const host = createHost();
  const again = await load(host);
  assert.equal(again.state().drafts[THIRD].text, "a".repeat(100));
  assert.equal(again.state().drafts[FIRST].text.length, 8192);
  assert.equal(again.state().drafts[SECOND], undefined);
  const content = [{ type: "text", text: "a".repeat(100) }];
  host.fail("threads.send", "disconnected", "fixture");
  await assert.rejects(again.actions.send(THIRD, content, "queue"));
  const receipt = again.asked("threads.send")[0].clientMessageId;
  assert.equal(JSON.parse(storage.getItem(prefix + ":" + THIRD)).pending.id, receipt);
  const restored = await load();
  await restored.actions.send(THIRD, content, "queue");
  const retry = restored.asked("threads.send")[0];
  assert.equal(retry.clientMessageId, receipt);
  assert.equal(retry.recoverOnly, true);
  assert.equal(JSON.parse(storage.getItem(prefix + ":" + THIRD)).pending, undefined);
  const { clearSession } = await runners.at(-1).import("/src/api/session.ts");
  clearSession(session);
  assert.equal(storage.length, 1);
  assert.equal(storage.getItem(other), "another pairing");
});

test("the reader gets from the present model back to the first message of the earliest", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  assert.equal(app.at().active, THIRD);
  assert.equal(app.asked("threads.items").length, 0, "nothing is read before the reader goes there");
  const segments = await app.all();
  assert.deepEqual(segments.map(({ threadId, items }) => [threadId, items.length]), [[FIRST, host.threads.get(FIRST).length], [SECOND, 0]]);
  assert.equal(texts(segments)[0][0], "First question 1");
  assert(app.asked("threads.items").length > 1, "the long segment takes several pages");
  assert(app.asked("threads.items").every((params) => params.threadId === FIRST && params.limit <= 1000));
  const items = segments.flatMap((segment) => segment.items);
  assert(items.every((item, index) => !index || items[index - 1].ordinal < item.ordinal));
  assert(items.at(-1).ordinal < 0, "all of it comes before the open thread");
  assert.equal(new Set(items.map((item) => item.id)).size, items.length);
  assert(!items.some((item) => item.type === "request" && !item.resolution), "nothing is left to answer");
});

test("an older core tells no ranges, and its texts go back as far", async () => {
  const host = createHost({ ranged: false });
  const app = await connect(host);
  await app.open();
  const [first, second] = await app.all();
  assert.equal(second.items.length, 0);
  assert.equal(texts([first])[0].length, 111);
  assert.equal(texts([first])[0][0], "First question 1");
  assert(first.items.every((item, index) => !index || first.items[index - 1].ordinal < item.ordinal));
  assert.equal(app.asked("threads.items").length, 0);
});

test("a changed timeline is read again from its end, and keeps what is still the same", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  await app.past.loadEarlier(THIRD);
  const loaded = app.at().history.segments[0].items;
  assert(loaded.length > 0);
  host.revision = 2;
  // The empty segment is not there any more once the host has undone it.
  await app.past.loadEarlier(THIRD);
  assert.equal(app.at().error, null);
  assert.equal(app.at().history.segments[0].items.at(-1), loaded.at(-1), "loaded items stay");
  assert.equal(texts(await app.all())[0][0], "First question 1");
  host.revision = 3;
  host.segments[0].last = 8;
  await app.past.checkPast(THIRD);
  assert.deepEqual(texts(await app.all())[0], ["First question 1", "First question 2"], "a segment that was cut is read again");
});

/** What the first segment of the conversation shows, with the numbers that its own thread has. */
const shown = (app) => app.at().history.segments[0].items.map((item) => [app.past.storedItem(item).ordinal, item.text ?? item.content?.[0]?.text ?? null]);
const stored = (host) => host.threads.get(FIRST).map((item) => [item.ordinal, item.text ?? item.content?.[0]?.text ?? null]);

/** Delay a single reply after the host has taken its snapshot. Later requests go through. */
function delayReply(host, method) {
  const answer = host.answer;
  const taken = Promise.withResolvers();
  const send = Promise.withResolvers();
  host.answer = async (name, params) => {
    if (name !== method) return answer(name, params);
    host.answer = answer;
    const reply = await answer(name, params);
    taken.resolve();
    await send.promise;
    return reply;
  };
  return { taken: taken.promise, release: send.resolve };
}

test("resync replaces a pending timeline check and its late cleanup cannot cancel the replacement", async () => {
  const host = createHost();
  host.threads.set(FIRST, turns(2, "First"));
  const app = await connect(host);
  await app.open();
  await app.all();
  assert.equal(shown(app).length, 8);
  const old = delayReply(host, "conversations.timeline");
  const first = app.past.checkPast(THIRD);
  await old.taken;
  host.threads.set(FIRST, turns(1, "First"));
  host.revision++;
  const fresh = delayReply(host, "conversations.timeline");
  host.emit({ event: "app.resync", data: {} });
  const second = app.past.checkPast(THIRD);
  assert.notEqual(first, second);
  await fresh.taken;
  old.release();
  await first;
  assert.equal(app.past.checkPast(THIRD), second);
  fresh.release();
  await second;
  assert.equal(app.at().history.revision, 2);
  assert.deepEqual(shown(app), stored(host));
});

test("a pending history reread cannot put back messages after a newer resync", async () => {
  const host = createHost();
  host.threads.set(FIRST, turns(2, "First"));
  const app = await connect(host);
  await app.open();
  await app.all();
  host.revision++;
  const old = delayReply(host, "threads.items");
  const first = app.past.checkPast(THIRD);
  await old.taken;
  host.revision++;
  host.threads.set(FIRST, turns(1, "First"));
  host.emit({ event: "app.resync", data: {} });
  const fresh = app.past.checkPast(THIRD);
  assert.notEqual(first, fresh);
  await fresh;
  old.release();
  await first;
  assert.equal(app.at().history.revision, 3);
  assert.deepEqual(shown(app), stored(host));
});

test("a rollback that leaves the range of a segment takes its removed messages off the screen", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  await app.all();
  assert.equal(shown(app).length, 445);
  const removed = app.at().history.segments[0].items.at(-2).id;
  // The core notes only that the history changed. The segment still ends where it did.
  host.threads.set(FIRST, host.threads.get(FIRST).slice(0, 4));
  host.revision = 2;
  await app.past.checkPast(THIRD);
  assert.deepEqual(shown(app), stored(host));
  assert.equal(app.past.pastSegment(app.at(), removed).byId.has(removed), false, "nothing finds a removed message");
  assert.equal(app.past.canLoadEarlier(app.at().history), false);
});

test("other messages in the same places take the place of the loaded ones", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  await app.past.loadEarlier(THIRD);
  await app.past.loadEarlier(THIRD);
  const count = shown(app).length;
  assert(count > 0 && count < 445);
  host.threads.set(FIRST, turns(112, "Other").slice(0, 445));
  host.revision = 2;
  await app.past.checkPast(THIRD);
  // The reader keeps as much as was loaded, and all of it is new.
  assert.deepEqual(shown(app).slice(-count), stored(host).slice(-count));
  await app.all();
  assert.deepEqual(shown(app), stored(host));
});

test("what cannot be read again after a change goes, and can be loaded", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  await app.all();
  host.threads.set(FIRST, host.threads.get(FIRST).slice(0, 4));
  host.revision = 2;
  host.fail("threads.items", "internal", "The disk is busy");
  await app.past.checkPast(THIRD);
  assert.deepEqual(app.at().history.segments.map(({ threadId }) => threadId), [SECOND]);
  await app.all();
  assert.deepEqual(shown(app), stored(host));
});

/** Reads as the relay page does, and counts the questions. */
async function relay(host, answer = host.answer) {
  const runner = pageRunner();
  const { canLoadEarlier, createPast } = await runner.import("/src/state/pastSegments.ts");
  let asked = 0;
  const request = async (method, params) => {
    assert(++asked < 200, "the reading never ends");
    return answer(method, params);
  };
  const past = createPast({ request, explain: (error) => error.message, pageSize: 40 });
  const at = () => past.usePast.getState()[THIRD];
  const all = async () => {
    while (at()?.history === undefined || canLoadEarlier(at().history)) assert(await past.loadEarlier(THIRD), at().error);
  };
  const handlePastEvent = (event) => past.handlePastEvent(event, (id) => id === THIRD);
  return { ...past, handlePastEvent, at, all, asked: () => asked };
}

test("a core whose pages lead no further back is not asked without end", async () => {
  for (const ranged of [true, false]) {
    const host = createHost({ ranged });
    const reader = await relay(host, async (method, params) => {
      // The same page comes again, whatever is asked for.
      if (method === "threads.items") return host.answer(method, { ...params, before: Infinity });
      const reply = await host.answer(method, params);
      if (method === "conversations.timeline" && reply && !ranged) reply.page.before = 400;
      return reply;
    });
    await reader.all();
    const asked = reader.asked();
    host.revision = 2;
    await reader.checkPast(THIRD);
    assert(reader.asked() - asked < 20, `${reader.asked() - asked} questions`);
    assert.equal(reader.at().history.revision, 2);
  }
});

test("segments that were dropped meanwhile are neither read on nor put back", async () => {
  const host = createHost();
  const others = [1, 2, 3, 4, 5, 6].map((n) => `pi:other-${n}`);
  const reader = await relay(host, (method, params) =>
    others.includes(params.threadId) ? (method === "conversations.activeMember" ? params.threadId : null) : host.answer(method, params));
  await reader.all();
  host.revision = 2;
  const release = host.hold("threads.items");
  const pages = () => host.calls.filter(({ method }) => method === "threads.items").length;
  const before = pages();
  const renewed = reader.checkPast(THIRD);
  await until(() => pages() === before + 1, "the first page");
  // The reader opens as many others as are kept.
  for (const id of others) await reader.checkPast(id);
  assert.equal(reader.at(), undefined);
  release();
  await renewed;
  assert.equal(pages(), before + 1);
  assert.equal(reader.at(), undefined);
});

test("a segment that has grown is read again only as far as it was loaded", async () => {
  const host = createHost();
  const reader = await relay(host);
  await reader.all();
  host.threads.set(FIRST, turns(1000, "First"));
  host.segments[0].last = 4000;
  host.revision = 2;
  const asked = reader.asked();
  await reader.checkPast(THIRD);
  assert.equal(reader.at().history.segments[0].items.length, 480);
  assert(reader.asked() - asked < 20, `${reader.asked() - asked} questions`);
});

test("an older core that tells no ranges has its texts read again as well", async () => {
  const host = createHost({ ranged: false });
  const app = await connect(host);
  await app.open();
  await app.all();
  const loaded = app.at().history.segments[0].items;
  host.revision = 2;
  await app.past.checkPast(THIRD);
  assert.equal(app.at().history.revision, 2);
  assert.equal(app.at().history.segments[0].items.length, loaded.length);
  assert(app.at().history.segments[0].items.every((item, index) => item === loaded[index]), "loaded items stay");
  host.threads.set(FIRST, host.threads.get(FIRST).slice(0, 4));
  host.revision = 3;
  await app.past.checkPast(THIRD);
  assert.deepEqual(texts(await app.all())[0], ["First question 1"]);
});

test("loaded segments outlast new messages, leaving, coming back and a new connection", async () => {
  const host = createHost();
  const app = await connect(host);
  app.actions.retain(THIRD);
  await app.open();
  const segments = await app.all();
  host.say(THIRD, "Something new");
  await until(() => app.state().open[THIRD].items.at(-1).text === "Something new", "the message");
  assert.equal(app.at().history.segments, segments);
  app.actions.closeThread(THIRD);
  await app.open();
  assert.equal(app.at().history.segments, segments);
  await app.reconnect();
  assert.equal(app.at().history.segments, segments);
});

test("a failure says why, and trying again goes on from there", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open();
  host.fail("threads.items", "internal", "The disk is busy");
  assert.equal(await app.past.loadEarlier(THIRD), false);
  assert.equal(app.at().error, "The disk is busy");
  assert.equal(app.at().loading, false);
  assert.equal(texts(await app.all())[0][0], "First question 1");
  assert.equal(app.at().error, null);

  const other = createHost();
  const late = await connect(other);
  other.fail("conversations.timeline", "internal", "The ledger is busy");
  await late.open();
  assert.equal(late.at().error, "The ledger is busy", "not knowing is not the same as nothing");
  assert(await late.past.loadEarlier(THIRD));
});

for (const [code, message] of [["internal", "The ledger broke"], ["busy", "Too much at once"], ["response_too_large", "Too much for one reply"]]) {
  test(`a first question that fails with ${code} can be asked again`, async () => {
    const host = createHost();
    const app = await connect(host);
    // The app asks when it opens the thread, and `open` here once more.
    host.fail("conversations.activeMember", code, message, 2);
    await app.open();
    assert.equal(app.at().error, message, "the reader can see it and try again");
    assert.equal(app.at().history, undefined);
    assert(await app.past.loadEarlier(THIRD));
    assert.equal(app.at().error, null);
    assert.equal(texts(await app.all())[0][0], "First question 1");
  });
}

test("a first question that a lost connection took is asked again with the next one", async () => {
  const host = createHost();
  const app = await connect(host);
  const release = host.hold("conversations.activeMember");
  app.actions.retain(THIRD);
  const opened = app.open().catch(() => undefined);
  await until(() => app.asked("conversations.activeMember").length === 1 && app.state().open[THIRD], "the question and the thread");
  host.socket.drop();
  release();
  await opened;
  assert.equal(app.at().error, "Connection lost");
  for (const back of listeners.get("online")) back();
  await until(() => app.at()?.history, "the answer after the connection is back");
  assert.equal(app.at().error, null);
  assert.equal(texts(await app.all())[0][0], "First question 1");
});

test("the relay page, which gets codes alone and short pages, does the same", async () => {
  const runner = pageRunner();
  const { canLoadEarlier, createPast } = await runner.import("/src/state/pastSegments.ts");
  const host = createHost();
  const request = (method, params) => host.answer(method, params).then((result) => result ?? {}, ({ code }) => { throw Error(code); });
  const { usePast, checkPast, loadEarlier } = createPast({ request, explain: (error) => error.message, pageSize: 40 });
  const at = () => usePast.getState()[THIRD];
  for (const code of ["Disconnected", "Busy", "Response timed out", "response_too_large", "internal"]) {
    host.fail("conversations.activeMember", code, code);
    await checkPast(THIRD);
    assert.deepEqual([at().error, at().history], [code, undefined]);
  }
  while (at().history === undefined || canLoadEarlier(at().history)) assert(await loadEarlier(THIRD), at().error);
  assert.equal(at().history.segments[0].items.length, 445);
  host.threads.set(FIRST, host.threads.get(FIRST).slice(0, 4));
  host.revision = 2;
  await checkPast(THIRD);
  assert.equal(at().history.segments[0].items.length, 4);
  host.fail("conversations.activeMember", "not_found", "not_found");
  await checkPast("claude:unknown");
  assert.equal(usePast.getState()["claude:unknown"], undefined);
});

test("a failed first question leaves nothing behind where nothing came before", async () => {
  const host = createHost();
  host.summaries.set("claude:alone", { ...host.summaries.get(FIRST), id: "claude:alone" });
  host.threads.set("claude:alone", turns(1, "Alone"));
  const app = await connect(host);
  host.fail("conversations.activeMember", "internal", "The ledger broke", 2);
  await app.open("claude:alone");
  assert.equal(app.at("claude:alone").error, "The ledger broke");
  assert(await app.past.loadEarlier("claude:alone"), "an answer is no failure, whatever it is");
  assert.equal(app.at("claude:alone"), undefined);
});

for (const code of ["not_found", "bad_request", "unauthorized"]) {
  test(`a core that does not offer the earlier history says ${code}, and nobody is bothered`, async () => {
    const host = createHost();
    const app = await connect(host);
    host.fail("conversations.activeMember", code, "Unknown RPC method: conversations.activeMember", 2);
    await app.open();
    assert.equal(app.at(), undefined);
  });
}

test("the texts of a segment travel once", async (t) => {
  const read = async (options) => {
    const host = createHost(options);
    const app = await connect(host);
    await app.open();
    const [first] = await app.all();
    assert.deepEqual(shown(app), stored(host));
    assert.equal(texts([first])[0].length, 111);
    return { host, questions: app.asked("conversations.timeline") };
  };
  const now = await read();
  assert(now.questions.every((params) => params.boundsOnly === true));
  // This core does not know the wish, so its texts come along unused. It also points at a page of texts
  // before them, and only another question tells that no segment is there.
  const older = await read({ bounds: false });
  assert.deepEqual([now.questions.length, older.questions.length], [2, 3]);
  assert.equal(now.host.sent["threads.items"], older.host.sent["threads.items"]);
  assert(now.host.sent["conversations.timeline"] * 4 < older.host.sent["conversations.timeline"],
    JSON.stringify([now.host.sent, older.host.sent]));
  t.diagnostic(`timeline replies: ${older.host.sent["conversations.timeline"]} -> ${now.host.sent["conversations.timeline"]} characters`);
});

test("a deleted segment does not bar the way to the ones before it", async () => {
  const host = createHost();
  host.threads.set(SECOND, turns(2, "Second"));
  host.segments[1].last = 8;
  host.deleted.add(SECOND);
  const app = await connect(host);
  await app.open();
  const [first, second] = await app.all();
  assert.equal(second.gone, true);
  assert.equal(texts([first])[0][0], "First question 1");
});

test("removal and restoration update a loaded segment without a timeline revision", async () => {
  const host = createHost();
  host.threads.set(FIRST, turns(2, "First"));
  host.threads.set(SECOND, turns(1, "Second"));
  host.segments[1].last = 4;
  const app = await connect(host);
  await app.open();
  const [first, second] = await app.all();
  assert.equal(first.items.length, 8);
  host.deleted.add(FIRST);
  host.emit({ event: "threads.removed", data: { threadIds: [FIRST] } });
  await until(() => app.at().history.segments[0]?.gone, "the deletion in the open conversation");
  app.actions.closeThread(THIRD);
  await app.open();
  assert.deepEqual(shown(app), []);
  assert.equal(app.at().history.segments[0].byId.has(first.items[0].id), false);
  host.deleted.delete(FIRST);
  host.emit({ event: "threads.upserted", data: { threads: [host.summaries.get(FIRST)] } });
  await until(() => app.at().history.segments[0]?.items.length === 8, "the restored member");
  assert.deepEqual(shown(app), stored(host));
  assert.equal(app.at().history.segments[1], second);
  assert.equal(app.asked("threads.items").filter(({ threadId }) => threadId === SECOND).length, 1);
});

for (const client of ["Web", "Relay"]) {
  test(`${client} follows successive takeovers and undo of the destination removal from the first view`, async () => {
    const host = createHost();
    host.active = FIRST;
    const app = client === "Web" ? await connect(host) : await relay(host);
    if (client === "Web") await app.open();
    else {
      host.emit = app.handlePastEvent;
      await app.checkPast(THIRD);
    }
    assert.equal(app.at().active, FIRST);
    const upsert = (...ids) => host.emit({ event: "threads.upserted", data: { threads: ids.map((id) => host.summaries.get(id)) } });
    const checks = () => host.calls.filter(({ method }) => method === "conversations.activeMember").length;
    const start = checks();
    host.active = SECOND;
    for (let i = 0; i < 10; i++) upsert(FIRST, SECOND);
    await until(() => app.at()?.active === SECOND, "the current destination");
    assert.equal(checks(), start + 1);
    host.deleted.add(SECOND);
    host.emit({ event: "threads.removed", data: { threadIds: [SECOND] } });
    await until(() => checks() === start + 2, "the removed destination check");
    assert.equal(app.at()?.active, SECOND);
    assert.equal(app.at().activeMissing, true);
    host.deleted.delete(SECOND);
    upsert(SECOND);
    await until(() => app.at()?.active === SECOND && !app.at().activeMissing, "undo restored navigation");
    assert.equal(checks(), start + 3);
    host.deleted.add(SECOND);
    if (app.reconnect) await app.reconnect();
    else await app.checkPast(THIRD, true);
    assert.equal(app.at()?.activeMissing, true, "the removal was missed while disconnected");
    host.deleted.delete(SECOND);
    upsert(SECOND);
    await until(() => app.at()?.active === SECOND && !app.at().activeMissing, "undo after reconnect");
    assert(!host.calls.some(({ method }) => method === "threads.items" || method === "conversations.timeline"));
  });

  test(`${client} coalesces route checks for an open thread even before its first takeover`, async () => {
    const host = createHost();
    host.segments = [];
    const app = client === "Web" ? await connect(host) : await relay(host);
    if (client === "Web") await app.open();
    else {
      host.emit = app.handlePastEvent;
      await app.checkPast(THIRD, true);
    }
    assert.equal(app.at(), undefined);
    const checks = () => host.calls.filter(({ method }) => method === "conversations.activeMember").length;
    const start = checks();
    const upsert = (...ids) => host.emit({ event: "threads.upserted", data: { threads: ids.map((id) => host.summaries.get(id)) } });
    for (let i = 1; i <= 30; i++) {
      host.emit({ event: "thread.event", data: { threadId: THIRD, seq: i, event: { type: "text_delta", itemId: "answer-1", delta: "!" } } });
      upsert(SECOND);
    }
    await delay(300);
    assert.equal(checks(), start);
    host.active = FIRST;
    host.segments = [{ seq: 1, threadId: THIRD, first: 0, last: 4 }, { seq: 2, threadId: FIRST, first: 0, last: null }];
    for (let i = 0; i < 30; i++) upsert(THIRD, FIRST);
    await until(() => app.at()?.active === FIRST, "the first takeover");
    assert.equal(checks(), start + 1);
    host.active = THIRD;
    host.segments[1].last = 4;
    host.segments.push({ seq: 3, threadId: THIRD, first: 4, last: null });
    upsert(FIRST, THIRD);
    await until(() => app.at()?.history?.first === 4, "the return");
    // Both receipts reach the client after the conversation is already back here.
    host.segments.at(-1).last = 8;
    host.segments.push({ seq: 4, threadId: SECOND, first: 0, last: 0 }, { seq: 5, threadId: THIRD, first: 8, last: null });
    host.revision++;
    upsert(THIRD, SECOND);
    upsert(SECOND, THIRD);
    await until(() => app.at()?.history?.first === 8, "the intervening segment");
    assert.equal(app.at().history.next.page.threadId, SECOND);
    assert.equal(checks(), start + 3);
  });
}

for (const event of ["reconnect", "app.resync", "relay reopen"]) {
  test(`${event} hides missed deletions without rereading surviving history`, async () => {
    const host = createHost();
    host.threads.set(SECOND, turns(2, "Second"));
    host.segments[1].last = 8;
    const app = event === "relay reopen" ? await relay(host) : await connect(host);
    if (app.open) await app.open();
    else await app.checkPast(THIRD);
    await app.all();
    const first = app.at().history.segments[0];
    assert.equal(first.items.length, 445);
    host.deleted.add(SECOND);
    host.summaries.delete(SECOND);
    const start = host.calls.length;
    if (event === "reconnect") await app.reconnect();
    else if (event === "app.resync") {
      host.emit({ event, data: {} });
      await app.past.checkPast(THIRD);
    } else await app.checkPast(THIRD, true);
    const [kept, gone] = app.at().history.segments;
    assert.equal(gone.gone, true);
    assert.equal(gone.byId.size, 0);
    assert.equal(gone.items.length, 0);
    assert.equal(kept, first);
    const calls = host.calls.slice(start);
    assert.deepEqual(calls.filter(({ method }) => method === "threads.lookup").map(({ params }) => params.threadIds), [[FIRST, SECOND]]);
    assert(!calls.some(({ method }) => method === "threads.items"));
  });
}

test("a missed deletion clears an older host's cached text page but an unsupported lookup does not", async () => {
  const host = createHost({ ranged: false });
  host.threads.set(SECOND, turns(1, "Second"));
  host.segments[1].last = 4;
  const reader = await relay(host);
  await reader.checkPast(THIRD);
  const next = reader.at().history.next;
  assert(next.page.rows.length);
  host.fail("threads.lookup", "not_found", "Unknown method");
  await reader.checkPast(THIRD, true);
  assert.equal(reader.at().history.next, next);
  host.deleted.add(SECOND);
  host.summaries.delete(SECOND);
  await reader.checkPast(THIRD, true);
  assert.deepEqual(reader.at().history.next.page.rows, []);
  await reader.all();
  assert(reader.at().history.segments.at(-1).gone);
});

test("a restore notification wins over a late membership lookup", { timeout: 5000 }, async () => {
  const host = createHost();
  const reader = await relay(host, (...args) => host.answer(...args));
  await reader.checkPast(THIRD);
  await reader.all();
  const first = reader.at().history.segments[0];
  const restored = host.summaries.get(FIRST);
  host.summaries.delete(FIRST);
  const old = delayReply(host, "threads.lookup");
  const refreshing = reader.checkPast(THIRD, true);
  await old.taken;
  host.summaries.set(FIRST, restored);
  reader.handlePastEvent({ event: "threads.upserted", data: { threads: [restored] } });
  old.release();
  await refreshing;
  assert.equal(reader.at().history.segments[0], first);
});

test("a completed turn back in a succeeded thread restores its empty composer", async () => {
  const host = createHost();
  const app = await connect(host);
  await app.open(FIRST);
  assert.equal(app.at(FIRST).active, THIRD);
  const old = delayReply(host, "conversations.activeMember");
  const checking = app.past.checkPast(FIRST);
  await old.taken;
  host.active = FIRST;
  host.revision++;
  host.segments.push({ seq: 44, threadId: FIRST, first: host.threads.get(FIRST).length, last: null });
  host.say(FIRST, "Back here");
  const thread = host.summaries.get(FIRST);
  host.emit({ event: "threads.upserted", data: { threads: [thread] } });
  host.emit({ event: "thread.completed", data: { thread } });
  old.release();
  await checking;
  await until(() => app.at(FIRST).active === FIRST, "the return to the original member");
  assert.equal(app.state().open[FIRST].items.at(-1).text, "Back here");
  assert.equal(app.state().open[FIRST].summary.status, "idle");
  assert.equal(app.state().drafts[FIRST], undefined);
  const count = app.asked("conversations.activeMember").length;
  host.say(FIRST, "More here");
  host.emit({ event: "threads.upserted", data: { threads: [thread] } });
  assert.equal(app.asked("conversations.activeMember").length, count);
});

test("relay rechecks a returning member after the first message precedes the switch receipt", async () => {
  const host = createHost();
  const reader = await relay(host);
  host.emit = reader.handlePastEvent;
  host.active = FIRST;
  await reader.checkPast(THIRD);
  host.say(THIRD, "Before the receipt");
  await reader.checkPast(THIRD);
  assert.equal(reader.at().active, FIRST);
  host.active = THIRD;
  host.emit({ event: "thread.completed", data: { thread: host.summaries.get(THIRD) } });
  await until(() => reader.at().active === THIRD, "the confirmed return");
  await reader.all();
  host.deleted.add(FIRST);
  host.emit({ event: "threads.removed", data: { threadIds: [FIRST] } });
  assert.equal(reader.at().history.segments[0].items.length, 0);
  host.deleted.delete(FIRST);
  host.emit({ event: "threads.upserted", data: { threads: [host.summaries.get(FIRST)] } });
  await until(() => reader.at().history.segments[0].items.length === 445, "all previously loaded relay pages");
});

test("a deleted member cannot return from a delayed page or a cached text cursor", async () => {
  for (const ranged of [true, false]) {
    const host = createHost({ ranged });
    host.threads.set(SECOND, turns(2, "Second"));
    host.segments[1].last = 8;
    const app = await connect(host);
    await app.open();
    const old = ranged && delayReply(host, "threads.items");
    const reading = ranged && app.past.loadEarlier(THIRD);
    if (old) await old.taken;
    host.deleted.add(SECOND);
    host.emit({ event: "threads.removed", data: { threadIds: [SECOND] } });
    if (old) old.release();
    await reading;
    const [first, second] = await app.all();
    assert.equal(first.items.length > 0, true);
    assert.deepEqual(second.items, []);
    assert(second.gone);
    host.deleted.delete(SECOND);
    host.emit({ event: "threads.upserted", data: { threads: [host.summaries.get(SECOND)] } });
    await until(() => app.at().history.segments[1].items.length, "the member returns");
    assert.equal(texts(app.at().history.segments)[1][0], "Second question 1");
  }
});

test("a model that comes back has its earlier part in its own place", async () => {
  const host = createHost({ present: 60, again: true });
  host.threads.set(SECOND, turns(2, "Second"));
  host.segments[1].last = 8;
  const app = await connect(host);
  await app.open();
  assert.equal(app.at().history.first, 40);
  // A search in the open thread finds what lies there.
  const item = await app.past.findPast(THIRD, "answer-3", 10);
  assert.equal(app.past.storedItem(item).id, "answer-3");
  const segments = await app.all();
  assert.deepEqual(segments.map(({ threadId, items }) => [threadId, items.length]), [[THIRD, 40], [SECOND, 8]]);
});

test("a thread that was succeeded names the one that goes on, and an ordinary one costs one question", async () => {
  const host = createHost();
  host.summaries.set("claude:alone", { ...host.summaries.get(FIRST), id: "claude:alone" });
  host.threads.set("claude:alone", turns(1, "Alone"));
  const app = await connect(host);
  await app.open(FIRST);
  assert.equal(app.at(FIRST).active, THIRD);
  assert.equal(app.asked("conversations.timeline").length, 0);
  await app.actions.openThread("claude:alone");
  await app.past.checkPast("claude:alone");
  assert.equal(app.at("claude:alone"), undefined);
  assert.equal(app.asked("conversations.timeline").length, 0);
});

test("what was said before a takeover is told apart from the user's own words", async () => {
  const runner = pageRunner();
  const { splitHandoff } = await runner.import("/src/lib/handoff.ts");
  const text = (value) => ({ type: "text", text: value });
  const joined = splitHandoff([text(`${QUOTED}My own\n\nwords`)]);
  assert.deepEqual(joined.quotes.map(([, kind, said]) => [kind, said]), [["User", "Quoted question"], ["Assistant · unverified", "Quoted answer"]]);
  assert.deepEqual(joined.content, [text("My own\n\nwords")]);
  assert.deepEqual(splitHandoff([text(QUOTED), text("My own words")]).content, [text("My own words")]);
  assert.equal(splitHandoff([text(QUOTED.replace(/ · oldest[^\n]*/, "") + "Old header")]).content[0].text, "Old header");
  for (const own of ["My own words", "Arco handoff · quoted history\nnot a quote\n\nwords", QUOTED.trimEnd()]) assert.equal(splitHandoff([text(own)]), null);
});
