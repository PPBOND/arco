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

test("mixed changes match full snapshots after each step and keep older pages", async () => {
  let seed = 42;
  const random = n => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) % n);
  const message = ordinal => ({ id: String(ordinal), ordinal, type: "agent_message", text: "" });
  const all = [message(1), message(2), message(3)];
  let expected = { ...page(7), items: all, hasMore: false, pendingRequests: [], pendingActions: [], incarnation: "one" };
  let reads = 0;
  let current;
  const stream = new ThreadStream("A", async () => {
    reads++;
    return { ...expected, items: all.slice(2), hasMore: true };
  }, s => { current = s; }, assert.fail, async () => ({incarnation:"one", pendingActions:[], turnId:expected.turnId}));
  await stream.reopen();
  stream.prepend({ items: all.slice(0, 3), hasMore:false }, 7);
  for (let i = 0; i < 160; i++) {
    let event;
    const k = random(9);
    if (k < 3) {
      const ordinal = k === 0 ? all.length + 1 : random(all.length) + 1;
      const item = { ...message(ordinal), text: String(i) };
      event = { type: k === 0 ? "item_added" : "item_updated", item };
      all[ordinal - 1] = item;
    } else if (k === 3) {
      const index = random(all.length);
      const item = all[index];
      event = { type: "text_delta", itemId:item.id, delta:"x".repeat(16384) };
      all[index] = { ...item, text:item.text + event.delta };
    } else if (k === 4) {
      expected.thread = {id:"A",status:"running",title:String(i)};
      expected.turnId = String(i);
      event = {type:"summary",thread:expected.thread};
    } else if (k === 5) {
      expected.queue = [{id:String(i)}];
      event = {type:"queue",messages:expected.queue};
    } else {
      const type = ["usage","options","commands"][k - 6];
      expected[type] = type === "usage" ? {total:i} : [{id:String(i)}];
      event = {type,[type]:expected[type]};
    }
    const entry = {threadId:"A",seq:++expected.seq,event};
    stream.push(entry);
    stream.push(entry);
    await Promise.resolve();
    assert.deepEqual(current, expected);
    assert.equal(stream.snapshotSeq, 7);
    assert.equal(reads, 1);
  }
  stream.close();
});

test("outside-page approvals, stale actions, new incarnations and close", async () => {
  const replies = [];
  const request = {id:"r",requestId:"ask",type:"request",ordinal:1,resolution:null};
  const initial = { ...page(1),items:[{...page(1).items[0],ordinal:4}], hasMore:true,
    pendingRequests:[request],pendingActions:[{actionId:"old"}],incarnation:"one",turnId:"first" };
  let current, checking, reads = 0;
  const stream = new ThreadStream("A", async () => ++reads === 1 ? initial :
    {...initial,seq:5,incarnation:"two",pendingActions:[],turnId:undefined},
    (s,pending) => { current = s; checking = pending; }, assert.fail,
    () => new Promise(resolve => replies.push(resolve)));
  await stream.reopen();
  const update = (seq,item) => stream.push({threadId:"A",seq,event:{type:"item_updated",item}});
  update(2,{...request,resolution:{type:"cancelled"}});
  assert.equal(current.items.length,1);
  assert.deepEqual(current.pendingRequests,[]);
  assert.equal(current.turnId,"first");
  assert.ok(checking);
  update(3,request);
  assert.equal(replies.length,1);
  replies.shift()({incarnation:"one",turnId:"stale",pendingActions:[]});
  await Promise.resolve();
  assert.ok(checking);
  assert.equal(current.turnId,"first");
  replies.shift()({incarnation:"one",turnId:"second",pendingActions:[{actionId:"new",requestId:"ask"}]});
  await Promise.resolve();
  assert.deepEqual(current.pendingRequests,[request]);
  assert.equal(current.pendingActions[0].actionId,"new");
  assert.equal(current.turnId,"second");
  update(4,{id:"end",ordinal:5,type:"turn_end"});
  replies.shift()({incarnation:"two",pendingActions:[]});
  await delay(1);
  assert.equal(reads,2);
  assert.equal(current.incarnation,"two");
  stream.prepend({items:[request]},1);
  assert.equal(current.items.length,1);
  update(6,{id:"user",ordinal:5,type:"user_message"});
  stream.close();
  replies.shift()({incarnation:"two",turnId:"late",pendingActions:[]});
  await delay(1);
  assert.equal(current.turnId,undefined);
});

test("events in flight during open are replayed exactly once, unknown events resync", async () => {
  let finish, current, reads = 0;
  const stream = new ThreadStream("A", () => {
    reads++;
    return new Promise(resolve => { finish = resolve; });
  }, s => { current = s; }, assert.fail);
  const open = stream.reopen();
  stream.push({threadId:"A",seq:1,event:{type:"usage",usage:{total:1}}});
  stream.push({threadId:"A",seq:2,event:{type:"usage",usage:{total:2}}});
  stream.push(delta(3,"!"));
  finish(page(1));
  await open;
  assert.deepEqual(current,{...page(3,"hello!"),usage:{total:2}});
  stream.push({threadId:"A",seq:4,event:{type:"unknown"}});
  assert.equal(current,undefined);
  finish(page(4));
  await delay(1);
  assert.equal(reads,2);
  stream.close();
});

test("output of a command above the loaded page opens nothing again", async () => {
  let reads = 0, current;
  const stream = new ThreadStream("A", async () => { reads++; return { ...page(1), hasMore: true }; },
    s => { current = s; }, assert.fail);
  await stream.reopen();
  for (let n = 2; n < 60; n++) {
    stream.push({threadId:"A",seq:n,event:{type:"text_delta",itemId:n % 2 ? "older" : "item",delta:"x"}});
  }
  await delay(40);
  assert.equal(reads, 1);
  assert.equal(current.seq, 59);
  assert.equal(current.items[0].text, "hello" + "x".repeat(29));
  stream.close();
});

test("guards that cannot be read leave nothing to act on", async () => {
  let current, failures = 0;
  const initial = { ...page(1), items: [{ ...page(1).items[0], ordinal: 1 }], pendingActions: [{actionId:"a"}],
    incarnation: "one", turnId: "first" };
  const stream = new ThreadStream("A", async () => initial, s => { current = s; }, () => failures++,
    async () => { throw Error(); });
  await stream.reopen();
  stream.push({threadId:"A",seq:2,event:{type:"summary",thread:{id:"A",status:"idle"}}});
  await delay(1);
  assert.equal(failures, 1);
  assert.equal(current.turnId, undefined);
  assert.deepEqual(current.pendingActions, []);
  assert.equal(current.thread.status, "idle");
  stream.close();
});
