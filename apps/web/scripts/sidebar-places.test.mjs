import assert from "node:assert/strict";
import test from "node:test";
import { settle } from "../src/components/sidebar/steadyClicks.ts";
import { alwaysListed, busyParents, childInHand, liftThreads, needsUser, shortList } from "../src/lib/sidebarPlaces.ts";

let at = 0;
const thread = (id, status = "idle", more = {}) => ({ id, status, updatedAt: ++at, parent: null, archived: false, internal: false, live: false, ...more });
const child = (id, parent, status) => thread(id, status, { parent: { threadId: parent }, internal: true });
const index = (threads) => Object.fromEntries(threads.map((entry) => [entry.id, entry]));
const places = (more = {}) => ({ unreadCompleted: {}, showArchived: false, showInternal: false, opened: null, ...more });
const ids = (lists) => [lists.waiting, lists.finished].map((list) => list.map(({ id }) => id));

test("what needs the user stands above the projects, questions before failures", () => {
  const threads = index([
    thread("quiet"),
    thread("runs", "running"),
    thread("asks", "awaiting_input"),
    thread("failed", "error", { unseenFailureId: "1" }),
    thread("seen", "error"),
    thread("read later"),
    thread("put away", "idle", { archived: true }),
  ]);
  const unreadCompleted = { runs: true, "read later": true, "put away": true };
  assert.deepEqual(ids(liftThreads(threads, places({ unreadCompleted }))), [["asks", "failed"], ["read later"]]);
});

test("a child asks for itself, and its parent is not done while it works", () => {
  const threads = index([thread("parent"), child("asks", "parent", "awaiting_input"), child("works", "asks", "running")]);
  const state = places({ unreadCompleted: { parent: true } });
  assert.deepEqual([...busyParents(threads)].sort(), ["asks", "parent"]);
  assert.deepEqual(ids(liftThreads(threads, state)), [["asks"], []]);
  threads.works = { ...threads.works, status: "idle" };
  assert.deepEqual(ids(liftThreads(threads, state)), [["asks"], ["parent"]]);
  threads.works = { ...threads.works, status: "error", unseenFailureId: "1" };
  assert.deepEqual(ids(liftThreads(threads, state)), [["asks"], ["parent"]], "a child tells its parent how it ended");
});

test("a child that the user started stands above the projects when it is over, and an agent tells its own", () => {
  const started = (id, callId, status, more) =>
    thread(id, status, { parent: { threadId: "parent", delegated: true, callId }, ...more });
  const threads = index([
    thread("parent"),
    started("done", null, "idle"),
    started("failed", null, "error", { unseenFailureId: "1" }),
    started("agent's done", "a", "idle"),
    started("agent's failed", "b", "error", { unseenFailureId: "2" }),
    // The user went on with these two.
    started("asked", "c", "error", { unseenFailureId: "3", lastTurn: { stopReason: "error", endedAt: 1, forUser: true } }),
    started("answered", "d", "idle", { lastTurn: { stopReason: "end_turn", endedAt: 1, forUser: true } }),
    // An agent runs this one inside of its own session.
    { ...child("inside", "parent", "idle"), internal: false },
  ]);
  const unreadCompleted = { done: true, answered: true, inside: true };
  const lifted = () => ids(liftThreads(threads, places({ unreadCompleted })));
  assert.deepEqual(lifted(), [["asked", "failed"], ["answered", "done"]]);
  // Its parent goes on with it. The reply to the user waits until they have looked.
  threads.answered = { ...threads.answered, status: "running", lastTurn: undefined };
  assert.deepEqual(lifted(), [["asked", "failed"], ["done"]]);
  for (const ended of [
    { status: "idle", lastTurn: { stopReason: "end_turn", endedAt: 2 } },
    { status: "error", lastTurn: { stopReason: "error", endedAt: 2 }, unseenFailureId: "4" },
  ]) {
    threads.answered = { ...threads.answered, ...ended };
    assert.deepEqual(lifted(), [["asked", "failed"], ["answered", "done"]]);
  }
});

test("what works has a row of its own, except for a sub-agent that its parent stands for", () => {
  assert.equal(alwaysListed(thread("a", "running", { archived: true })), true);
  assert.equal(alwaysListed(thread("b", "running", { internal: true, live: true })), true);
  assert.equal(alwaysListed(child("c", "a", "running")), false);
  assert.equal(alwaysListed(thread("d")), false);
});

test("a parent names a child that needs the user or works, and none that ended", () => {
  const started = (id, status, createdAt, more) =>
    thread(id, status, { parent: { threadId: "parent", delegated: true }, createdAt, ...more });
  const named = (...threads) => childInHand(threads, "parent")?.id ?? null;
  const runs = started("runs", "running", 2);
  const older = started("older", "running", 1);
  assert.equal(named(runs), "runs");
  assert.equal(named(started("asks", "awaiting_input", 1)), "asks");
  assert.equal(named(started("done", "idle", 3, { preview: "### Done" })), null);
  assert.equal(named(started("answered", "running", 3, { afterAnswer: "Stop hook" })), null);
  assert.equal(named(started("away", "running", 3, { archived: true })), null);
  assert.equal(named(started("done", "idle", 3), older), "older", "the newest is done, and another goes on");
  assert.equal(named({ ...older, updatedAt: 99 }, { ...runs, updatedAt: 1 }), "runs", "a word in between changes nothing");
  // Until somebody has seen it, a failure stands before what works, and a question before both.
  const failed = started("failed", "error", 1, { unseenFailureId: "1" });
  assert.equal(named(runs, failed), "failed");
  assert.equal(named(runs, failed, started("asks", "awaiting_input", 0)), "asks");
  assert.equal(named(runs, { ...failed, unseenFailureId: null }), "runs");
  // Those of others, and those that the agent of the parent runs itself.
  assert.equal(named(thread("other", "running", { parent: { threadId: "elsewhere", delegated: true } })), null);
  assert.equal(named(child("own", "parent", "running")), null);
});

test("links that form a loop end", () => {
  const threads = index([child("a", "b", "running"), child("b", "a", "running")]);
  assert.deepEqual([...busyParents(threads)].sort(), ["a", "b"]);
});

test("the open conversation keeps its place until it works again or is put away", () => {
  const threads = index([thread("done"), thread("here", "awaiting_input")]);
  const above = needsUser(threads.done, places({ unreadCompleted: { done: true } }), false);
  assert.equal(above, "finished");
  const list = (opened) => ids(liftThreads(threads, places({ opened })));
  assert.deepEqual(list({ threadId: "done", above }), [["here"], ["done"]]);
  assert.deepEqual(list({ threadId: "here", above: null }), [[], []], "it asks where the user already looks");
  threads.done = { ...threads.done, status: "running" };
  assert.deepEqual(list({ threadId: "done", above }), [["here"], []]);
  threads.done = { ...threads.done, afterAnswer: "Stop hook" };
  assert.deepEqual(list({ threadId: "done", above }), [["here"], ["done"]]);
  threads.done = { ...threads.done, status: "idle", archived: true };
  assert.deepEqual(list({ threadId: "done", above }), [["here"], []]);
});

test("a short list has room for all that works", () => {
  const list = [1, 2, 3, 4, 5, 6, 7, 8, 9];
  assert.deepEqual(shortList(list, 5, () => false), [1, 2, 3, 4, 5]);
  assert.deepEqual(shortList(list, 5, (entry) => entry === 4 || entry === 8), [1, 2, 3, 4, 8]);
  assert.deepEqual(shortList(list, 5, (entry) => entry > 2), [3, 4, 5, 6, 7, 8, 9]);
  assert.deepEqual(shortList([1, 2], 5, () => true), [1, 2]);
});

test("a row slides when something else than the user moves it", () => {
  const slid = (places) => [...places].filter(([, place]) => place.slid === 1000).map(([key]) => key);
  const first = settle(new Map(), [["a", 0], ["b", 37]], 1000, false);
  assert.deepEqual(slid(first), [], "the first rows have not come from anywhere");
  const moved = settle(first, [["a", 0], ["new", 37], ["b", 74]], 1000, false);
  assert.deepEqual(slid(moved), ["new", "b"]);
  assert.deepEqual(slid(settle(moved, [["a", 0], ["new", 37], ["b", 74]], 1200, false)), ["new", "b"], "nothing moves here");
  assert.deepEqual(slid(settle(first, [["b", 0]], 1000, true)), [], "the user did it");
});
