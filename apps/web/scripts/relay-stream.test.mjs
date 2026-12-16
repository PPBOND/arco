import test from "node:test";
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { ThreadStream } from "../src/relay/stream.ts";

const page = (seq, text = "hello") => ({
  thread: { id: "A" }, seq, items: [{ id: "item", type: "agent_message", text }],
});
const delta = (seq, text, threadId = "A") => ({
  threadId, seq, event: { type: "text_delta", itemId: "item", delta: text },
});

test("contiguous deltas render once without reopening or changing the paging sequence", async () => {
  const snapshots = [];
  let reads = 0;
  const stream = new ThreadStream("A", async () => { reads++; return page(5); },
    s => snapshots.push(s), assert.fail);
  await stream.reopen();
  stream.push(delta(6, "other", "B"));
  stream.push(delta(6, " "));
  stream.push(delta(7, "Arco"));
  stream.push(delta(7, "duplicate"));
  await delay(40);
  assert.equal(snapshots.length, 2);
  assert.equal(snapshots[1].items[0].text, "hello Arco");
  assert.equal(stream.snapshotSeq, 5);
  assert.equal(reads, 1);
});

test("gap starts one read, buffers deltas, ignores a late reply after closing", async () => {
  let pending;
  let reads = 0;
  let current;
  const stream = new ThreadStream("A", () => {
    if (++reads === 1) return Promise.resolve(page(1));
    return new Promise(resolve => { pending = resolve; });
  }, s => { current = s; }, assert.fail);
  await stream.reopen();
  stream.push(delta(3, "gap"));
  await delay(40);
  assert.equal(current, undefined);
  stream.push(delta(4, "covered"));
  stream.push(delta(5, " after"));
  pending(page(4, "before"));
  await delay(1);
  assert.equal(current.items[0].text, "before after");
  assert.equal(reads, 2);
  const late = stream.reopen();
  stream.close();
  pending(page(6, "late"));
  await late;
  assert.equal(current.items[0].text, "before after");
});

test("tool output consumes sequence numbers without a full refresh", async () => {
  let reads = 0;
  const snapshots = [];
  const stream = new ThreadStream("A", async () => {
    reads++;
    return { ...page(0), items: [{ id: "item", type: "tool_call", title: "summary" },
      { id: "answer", type: "agent_message", text: "" }] };
  }, s => snapshots.push(s), assert.fail);
  await stream.reopen();
  for (let n = 1; n <= 300; n++) stream.push(delta(n, "private output"));
  await delay(60);
  assert.equal(reads, 1);
  assert.equal(snapshots.length, 1);
  stream.push({threadId: "A", seq: 301, event: { type: "text_delta", itemId: "answer", delta: "ok" }});
  await delay(60);
  assert.equal(reads, 1);
  assert.equal(snapshots.at(-1).seq, 301);
  assert.equal(snapshots.at(-1).items[0].text, undefined);
  assert.equal(snapshots.at(-1).items[1].text, "ok");
  stream.close();
});
