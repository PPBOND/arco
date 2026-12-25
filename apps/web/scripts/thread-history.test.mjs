import assert from "node:assert/strict";
import test from "node:test";
import { scrollAnchorDelta } from "../src/components/chat/timelineScroll.ts";
import { lowerBound } from "../src/lib/lowerBound.ts";
import { atWork, turnRunning } from "../src/lib/turnRunning.ts";
import { prependHistory, readOlderBatch, THREAD_PAGE_SIZE } from "../src/state/threadHistory.ts";
import { emitLiveText, resetThreadEvents, subscribeThreadText, threadEvents } from "../src/state/liveText.ts";

test("an optional reply awaiting acknowledgement keeps the working indicator and Stop", () => {
  const pending = [{ type: "request", requestId: "arco:suggested-reply:1", resolution: null }];
  assert.equal(turnRunning("running", pending), true);
  assert.equal(turnRunning("idle", pending), false);
  assert.equal(turnRunning("awaiting_input", pending), false);
  assert.equal(turnRunning("running", [...pending, {type:"request",requestId:"permission"}]), false);
});

test("an agent that has answered is not at work while a hook of the user holds back the turn's end", () => {
  assert.equal(atWork({ status: "running" }), true);
  assert.equal(atWork({ status: "running", afterAnswer: "Stop hook" }), false);
  assert.equal(turnRunning("running", []), true);
  assert.equal(atWork({ status: "idle" }), false);
  assert.equal(atWork(undefined), false);
});

test("loading 30,000 messages copies a linear number of items and keeps their order", async () => {
  const total = 30_000;
  const history = Array.from({ length: total }, (_, index) => ({ id: String(index), ordinal: index }));
  let items = history.slice(-THREAD_PAGE_SIZE);
  const known = new Map(items.map((item) => [item.id, item]));
  let copied = 0;
  let batches = 0;
  let requests = 0;

  while (items.length < total) {
    const previous = items.length;
    const batch = await readOlderBatch({
      before: items[0].ordinal,
      loadedCount: items.length,
      isCurrent: () => true,
      isKnown: (id) => known.has(id),
      fetchPage: async (before, limit) => {
        requests += 1;
        assert(limit <= 1_000);
        const start = Math.max(0, before - limit);
        return { items: history.slice(start, before), hasMore: start > 0 };
      },
    });
    items = prependHistory(items, batch.pages, known);
    assert(items.length > previous);
    copied += items.length;
    batches += 1;
  }

  assert.deepEqual(items, history);
  assert(copied <= total * 4, `copied ${copied} entries`);
  assert(batches < 16, `committed ${batches} batches`);
  assert(requests < 45, `made ${requests} page requests`);
  assert.equal(lowerBound(items, (item) => item.ordinal >= 15_000), 15_000);
  assert.equal(lowerBound(items, (item) => item.ordinal >= total), total);
  console.log(`Batches: ${batches}; requests: ${requests}; copied entries: ${copied}`);
});

test("a jump handles sparse ordinals and overlaps, and discards an abandoned response", async () => {
  const current = [{ id: "last", ordinal: 400 }];
  const known = new Map(current.map((item) => [item.id, item]));
  const requests = [];
  const batch = await readOlderBatch({
    before: 400,
    loadedCount: 1,
    through: 6,
    isCurrent: () => true,
    isKnown: (id) => known.has(id),
    fetchPage: async (before) => {
      requests.push(before);
      return before === 400
        ? { items: [{ id: "a", ordinal: 55 }, { id: "last", ordinal: 400 }], hasMore: true }
        : { items: [{ id: "old", ordinal: 6 }, { id: "a", ordinal: 55 }], hasMore: false };
    },
  });
  assert.deepEqual(requests, [400, 55]);
  assert.deepEqual(prependHistory(current, batch.pages, known).map((item) => item.ordinal), [6, 55, 400]);
  assert.equal(prependHistory(current, [[{ id: "old", ordinal: 6 }]], known), current);

  let currentGeneration = true;
  const abandoned = await readOlderBatch({
    before: 6,
    loadedCount: 3,
    isCurrent: () => currentGeneration,
    isKnown: () => false,
    fetchPage: async () => {
      currentGeneration = false;
      return { items: [{ id: "stale", ordinal: 3 }], hasMore: false };
    },
  });
  assert.equal(abandoned, null);
  assert(!known.has("stale"));
});

test("restoring an anchor keeps a collapsed message within the viewport", () => {
  const scroller = { getBoundingClientRect: () => ({ top: 100 }) };
  const row = { getBoundingClientRect: () => ({ top: 120, height: 180 }) };
  assert.equal(scrollAnchorDelta(scroller, row, -3760), 20);
  assert.equal(scrollAnchorDelta(scroller, row, -20), 40);
  assert.equal(scrollAnchorDelta(scroller, row, 10), 10);
});

test("streaming keeps the latest text synchronously and notifies once per frame", () => {
  const frames = [];
  const previous = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = (callback) => frames.push(callback);
  const threadId = "fixture:live";
  const initial = { id: "answer", type: "agent_message", text: "", streaming: true, ordinal: 1 };
  resetThreadEvents(threadId, [initial], 0);
  let notified = 0;
  const unsubscribe = subscribeThreadText(threadId, () => { notified += 1; });
  try {
    emitLiveText(threadId, { ...initial, text: "First" });
    emitLiveText(threadId, { ...initial, text: "First second" });
    assert.equal(threadEvents.get(threadId).changed.get(initial.id).text, "First second");
    assert.equal(notified, 0);
    assert.equal(frames.length, 1);
    frames.shift()();
    assert.equal(notified, 1);

    emitLiveText(threadId, { ...initial, text: "Previous snapshot" });
    resetThreadEvents(threadId, [initial], 3);
    frames.shift()();
    assert.equal(notified, 1);
  } finally {
    unsubscribe();
    threadEvents.delete(threadId);
    if (previous === undefined) delete globalThis.requestAnimationFrame;
    else globalThis.requestAnimationFrame = previous;
  }
});

import { foldedPreambleIds } from "../src/components/chat/foldedPreambles.ts";
import { ProjectPages, readThreadPages } from "../src/state/projectPages.ts";
import { backgroundReceipt, childActivity, childDuration, childResult, childTaskTitle, isChildEnd, isChildWait, isStart } from "../src/components/chat/childActivity.ts";

test("child outcomes use confirmed exits, execution time and qualified agent ids", () => {
  const call = { type:"tool_call", ts:1000, kind:"execute", status:"completed", childThreadIds:["codex:a"], content:[],
    input:{startedAtMs:31000,completedAtMs:41000} };
  assert.equal(childDuration(call), 10000);
  assert.equal(childDuration({...call,childThreadIds:["codex:a","custom:a"]}),0);
  for (const code of [0,1]) {
    const expected = code ? "failed" : "completed";
    assert.equal(childResult(undefined,{...call,content:[{type:"terminal",exitCode:code}]},false),expected);
    assert.equal(childResult(undefined,{...call,output:{rawOutput:{exit_code:code}}},false),expected);
  }
  const text = "Command running in background with ID: job-1";
  assert.equal(childResult(undefined,{...call,output:text},false),undefined);
  assert.equal(childResult(undefined,{...call,content:[{type:"text",text}]},false),undefined);
  const step = {...call,kind:"agent",title:"completed",output:{agentThreadId:"a"}};
  assert.equal(childActivity([step],"codex:a",undefined,"custom:parent"),"completed");
  assert.equal(childActivity([step],"custom:a",undefined,"custom:parent"),undefined);
  assert.equal(childActivity([{...step,childThreadIds:["custom:a","codex:a"]}],"custom:a",undefined,"custom:parent"),undefined);
  const spawn = {...step,title:"spawnAgent",input:"\n核对章节。更多要求"};
  assert.equal(childTaskTitle({title:"Codex thread"},spawn),"核对章节。");
  assert.equal(childTaskTitle({title:"图".repeat(80)},spawn),"图".repeat(80));
  assert.equal(childDuration({...spawn,input:{durationMs:5}}),0);
});

test("script child labels describe one task and background receipts are not completions", () => {
  const task = { childThreadIds: ["custom:a"], input: { toolSummary: "Generate diagram 3.2" }, output: { backgroundTaskId: "job" } };
  assert.equal(childTaskTitle({ title: "Codex thread" }, task), "Generate diagram 3.2");
  assert.equal(childTaskTitle({ title: "User name" }, task), "User name");
  assert.equal(childTaskTitle(undefined, { ...task, childThreadIds: ["a", "b"] }), "");
  assert.equal(backgroundReceipt(task), true);
  assert.equal(backgroundReceipt({output: {exit_code: 0}}), false);
  const finished = { ...task, status: "completed", content: [] };
  assert.equal(childResult(undefined, finished, false), undefined);
  finished.content.push({ type: "terminal", exitCode: 0 });
  assert.equal(childResult(undefined, finished, false), "completed");
  assert.equal(childResult({status: "running"}, finished, false), "running");
});

test("a child that Codex runs itself is one line, and its end needs none", () => {
  const step = (title, extra) => ({ type: "tool_call", kind: "agent", name: null, title, status: "completed", input: null, output: { agentThreadId: "a" }, content: [], childThreadIds: [], ...extra });
  const started = step("started", { childThreadIds: ["codex:a"] });
  assert.equal(isStart(started), true);
  assert.equal(isStart(step("interacted", { childThreadIds: ["codex:a"] })), false);
  assert.equal(childTaskTitle({ title: "Client io" }, started), "Client io");
  assert.deepEqual(["started", "interacted", "completed", "interrupted"].map((title) => isChildEnd(step(title))), [false, false, true, true]);
  assert.equal(isChildEnd(step("completed", { output: {} })), false, "a step of its own");
  assert.deepEqual([step("wait", { name: "wait" }), step("wait", { name: "wait", kind: "mcp" })].map(isChildWait), [true, false]);
  // Nobody saw how it ended after its parent's session was gone, so it does not run for ever.
  const stored = { status: "idle", live: false };
  assert.equal(childResult(stored, started, false, "running"), "running");
  assert.equal(childResult(stored, started, false, "running", true), undefined);
  assert.equal(childResult(stored, started, false, "completed", true), "completed");
  assert.equal(childResult({ status: "running" }, started, false, "running", true), "running");
});

test("a child that Arco runs is done only if it ended well", () => {
  const step = (status) => ({ type: "tool_call", kind: "other", name: "arco_start_child", title: "Tool", status, input: null, output: null, content: [], childThreadIds: ["codex:a"] });
  const child = (status, stopReason, preview = null) => ({ status, live: true, preview, parent: { threadId: "p", delegated: true, callId: "c" },
    ...(stopReason ? { lastTurn: { stopReason, endedAt: 1 } } : {}) });
  const started = step("completed");
  for (const [status, stopReason, expected] of [
    ["idle", "end_turn", "completed"], ["idle", "cancelled", "cancelled"], ["error", "error", "failed"],
    ["idle", "max_tokens", "max_tokens"], ["idle", "refusal", "refusal"], ["error", undefined, "failed"],
    ["running", undefined, "running"], ["awaiting_input", undefined, "waiting"], ["idle", undefined, undefined],
  ]) {
    // An earlier turn can have left a reply, and one that the user started has no step.
    const thread = child(status, stopReason, stopReason ? "### Done" : null);
    assert.equal(childResult(thread, started, false), expected, `${status} ${stopReason}`);
    assert.equal(childResult(thread, undefined, false), expected, `${status} ${stopReason}`);
  }
  assert.equal(childResult(undefined, started, false), undefined, "nobody knows yet");
  assert.equal(childResult(undefined, step("in_progress"), true), "running");
  const unreachable = child("error", "end_turn", "### Done");
  unreachable.lastTurn.error = "The agent is gone";
  assert.equal(childResult(unreachable, started, false), "failed", "the agent did not get the next message");
  assert.equal(childResult(child("idle", undefined, "### Done"), started, false), "completed", "from before Arco kept how a turn ended");
  // Whoever stopped the parent or its step did not stop the child.
  for (const status of ["cancelled", "failed"]) {
    assert.equal(childResult(child("idle", "end_turn"), step(status), false), "completed");
    assert.equal(childResult(child("running"), step(status), false), "running");
    assert.equal(childResult(child("idle"), step(status), false), status);
  }
});

test("child launch completion spins until the child reports its own outcome", () => {
  const step = (title, agentThreadId) => ({ type: "tool_call", kind: "agent", title, status: "completed", output: { agentThreadId } });
  const started = step("started", "a");
  assert.equal(childActivity([started], "codex:a", started), "running");
  const items = [started, step("started", "b"), step("completed", "a")];
  assert.equal(childActivity(items, "codex:a", started), "completed");
  assert.equal(childActivity(items, "codex:b"), "running");
  assert.equal(childActivity([...items, step("failed", "b")], "codex:b"), "failed");
  const resume = { ...started, name: "resumeAgent", output: { a: { status: "running" } } };
  assert.equal(childActivity([...items, resume], "codex:a"), "running");
  assert.equal(childActivity([{ ...started, status: "failed", output: null, childThreadIds: ["codex:a"] }], "codex:a"), "failed");
  const failed = [{ ...started, status: "failed", output: null, childThreadIds: ["codex:a"] }];
  assert.equal(childActivity(failed, "custom:a", undefined, "custom:parent"), undefined);
  assert.equal(childActivity(items, "custom:a", undefined, "codex:parent"), undefined);
});

test("resync follows the new cursor to the previous depth and children reach the last page", async () => {
  const rows = Array.from({ length: 1001 }, (_, id) => ({ id }));
  const read = async (cursor = "0") => {
    const end = Number(cursor) + 500;
    return { threads: rows.slice(Number(cursor), end), nextCursor: end < rows.length ? String(end) : null };
  };
  const window = await readThreadPages(read, 2, () => true);
  assert.equal(window.threads.length, 1000);
  assert.equal(window.nextCursor, "1000");
  const children = await readThreadPages(read, Infinity, () => true);
  assert.deepEqual(children.threads, rows);
  assert.equal(children.nextCursor, null);
  assert.equal(await readThreadPages(read, 2, () => false), undefined);
  await assert.rejects(readThreadPages(() => read(), Infinity, () => true), /Repeated/);
});

test("shared turn IDs and empty stream fragments cannot bury replies across prompts", () => {
  const user = { type: "user_message", turnId: "same" };
  const tool = { type: "tool_call" };
  const text = (id) => ({ id, type: "agent_message", text: id, streaming: false });
  const items = [user, text("first"), tool, user, text("intro"), tool, text("second"),
    user, text("third"), tool, { ...text("empty"), streaming: true, text: "" }];
  assert.deepEqual([...foldedPreambleIds(items, false)], ["intro"]);
  assert.deepEqual([...foldedPreambleIds([user, text("progress"), tool, text("latest")], true)], []);
});

test("child pages survive a timeout and a repeated filter gets a fresh generation", async () => {
  const rows = [];
  const first = Array.from({ length: 200 }, (_, id) => ({ id }));
  await assert.rejects(readThreadPages(async (cursor) => {
    if (cursor) throw Error("timeout");
    return { threads: first, nextCursor: "next" };
  }, Infinity, () => true, rows), /timeout/);
  assert.deepEqual(rows, first);
  const pages = new ProjectPages();
  const original = pages.version;
  pages.reset();
  pages.reset();
  assert.notEqual(pages.version, original);
});

test("project requests deduplicate, drain after failures and drop obsolete filters", async () => {
  const pages = new ProjectPages();
  let release;
  const wait = new Promise((resolve) => { release = resolve; });
  const calls = [];
  const read = (key) => pages.request(key, async (current) => {
    calls.push(key);
    await wait;
    if (current()) calls.push(key + "-merged");
  });
  const tasks = ["a", "b", "c", "d", "e", "e"].map(read);
  await Promise.resolve();
  assert.deepEqual(calls, ["a", "b", "c", "d"]);
  pages.reset();
  tasks.push(read("fresh"));
  release();
  await Promise.all(tasks);
  assert.deepEqual(calls, ["a", "b", "c", "d", "fresh", "fresh-merged"]);
  await assert.rejects(pages.request("retry", async () => { throw Error("offline"); }));
  await read("retry");
  assert.equal(calls.at(-1), "retry-merged");
});

test("an idle child supersedes an earlier running activity", async () => {
  const {childResult} = await import("../src/components/chat/childActivity.ts");
  assert.equal(childResult({status:"idle",canAcceptDirectInput:false},undefined,true,"running"),undefined);
  assert.equal(childResult(undefined,undefined,false,"running"),"running");
  assert.equal(childResult({status:"idle"},undefined,false,"failed"),"failed");
});
