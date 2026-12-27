import assert from "node:assert/strict";
import test, { after, before } from "node:test";
import { createRequire } from "node:module";
const { JSDOM } = createRequire(import.meta.url)("jsdom");
import { createServer } from "vite";
const dom = new JSDOM("<!doctype html><div id='root'></div>", {
  url: "http://localhost/relay.html?lang=zh-CN&demo=chat",
  pretendToBeVisual: true,
});
for (const name of [
  "window",
  "document",
  "location",
  "navigator",
  "HTMLElement",
  "HTMLInputElement",
  "Node",
  "MutationObserver",
  "Event",
  "MouseEvent",
  "HTMLDialogElement",
  "FormData",
  "HTMLTextAreaElement",
])
  Object.defineProperty(globalThis, name, { value: dom.window[name], configurable: true });
globalThis.confirm = () => false;
globalThis.matchMedia = () => ({ matches: true });
HTMLDialogElement.prototype.showModal = function () {
  this.open = true;
};
const vite = await createServer({
  root: "apps/web",
  mode: "relay",
  optimizeDeps: { noDiscovery: true, include: [] },
  server: { middlewareMode: true, hmr: false, ws: false },
  appType: "custom",
});
const wait = () => new Promise((resolve) => setTimeout(resolve, 120));
function click(s) {
  const x = document.querySelector(s);
  assert.ok(x, "Missing " + s);
  x.click();
}
let demoInstance;
before(async () => {
  await vite.ssrLoadModule("/src/relay/main.tsx");
  ({ demoInstance } = await vite.ssrLoadModule("/src/relay/demo.ts"));
  for (let i = 0; i < 50 && !document.querySelector(".decision"); i++) await wait();
});
after(async () => {
  await vite.close();
  dom.window.close();
});

test("relay interactions with approvals, drafts and failures", async () => {
  const html = () => document.body.textContent;
  assert.match(html(), /为搜索添加快捷键/);
  assert.equal(document.querySelectorAll(".decision").length, 1);
  click(".allow_once");
  await wait();
  assert.equal(document.querySelectorAll(".decision").length, 1);
  globalThis.confirm = () => true;
  click(".allow_once");
  await wait();
  assert.equal(document.querySelectorAll(".decision").length, 0);
  const textarea = document.querySelector("textarea");
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(textarea, "草稿 1");
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
  await wait();
  for (const event of ["projects.updated", "app.resync"]) {
    demoInstance.notify("event", { event, data: { projects: [{path:"projects/arco", name:"Arco", exists:true}] } });
    await wait();
    assert.equal(document.querySelector("textarea").value, "草稿 1");
    assert.equal(document.querySelector("textarea"), textarea);
  }
  click(".child .session:nth-of-type(3)");
  await wait();
  assert.equal(document.querySelector("textarea").value, "");
  click(".child .session:nth-of-type(2)");
  await wait();
  assert.equal(document.querySelector("textarea").value, "草稿 1");
  click('[aria-label="发送"]');
  await wait();
  assert.equal(document.querySelector("textarea").value, "");
  assert.match(html(), /草稿 1/);
  click('[aria-label="文件和差异"]');
  await wait();
  assert.ok(document.querySelector("dialog[open]"));
  click('[aria-label="关闭"]');
  await wait();
  click(".switchHost");
  await wait();
  assert.match(html(), /我的电脑/);
  click(".computer .more>button");
  await wait();
  click(".menu>button");
  await wait();
  const name = document.querySelector("input[name=name]");
  name.value = "移动工作台";
  name.form.requestSubmit();
  await wait();
  assert.match(html(), /移动工作台/);
  click(".computer .row");
  await wait();
  assert.match(html(), /为搜索添加快捷键/);
  let { seq } = await demoInstance.rpc("threads.open", { threadId: "first" });
  const happens = async (event) => {
    demoInstance.notify("event", { event: "thread.event", data: { threadId: "first", seq: ++seq, event } });
    await wait();
  };
  await happens({ type: "item_added", item: { id: "news", ordinal: 99, type: "user_message",
    from: { type: "arco", children: [{ threadId: "codex:a", turn: 2, result: "failed" }] },
    content: [{ type: "text", text: "Arco：子会话「核对文案」（codex:a）第 2 轮失败了。用 arco_read_child 读取它的回复。" }] } });
  assert.match(html(), /核对文案第 2 轮/);
  assert.doesNotMatch(html(), /arco_read_child/);
  assert.ok(document.querySelector('[aria-label="失败"]'));
  await happens({ type: "item_added", item: { id: "task", ordinal: 100, type: "user_message",
    from: { type: "parent", threadId: "second" }, content: [{ type: "text", text: "只报告差异。" }] } });
  assert.match(document.querySelector(".scroll").textContent, /整理项目导航只报告差异。/);
  const told = [];
  const { rpc } = demoInstance;
  demoInstance.rpc = (method, params) => {
    if (method === "threads.acknowledgeFailure") told.push(params.failureId);
    return rpc.call(demoInstance, method, params);
  };
  const hide = (hidden) => {
    Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  };
  hide(true);
  await happens({ type: "summary", thread: { id: "first", status: "error", unseenFailureId: "f" } });
  assert.deepEqual(told, []);
  hide(false);
  assert.deepEqual(told, ["f"]);
  console.log(
    "Pass: approval cancel/confirm, thread-scoped drafts, send, preview, host switch/rename/reopen, message sources, failures seen",
  );
});

test("relay keeps an unsent draft read-only until the destination returns", async (t) => {
  const rpc = demoInstance.rpc.bind(demoInstance);
  t.after(() => { demoInstance.rpc = rpc; });
  const draft = document.querySelector("textarea");
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(draft, "Keep me");
  draft.dispatchEvent(new Event("input", { bubbles: true }));
  let destination = "second";
  demoInstance.rpc = async (method, params) => method === "conversations.activeMember" ? destination : rpc(method, params);
  const notify = (event, data) => demoInstance.notify("event", { event, data });
  notify("app.resync", {});
  await wait();
  assert(document.querySelector(".succeeded button"));
  destination = null;
  notify("threads.removed", { threadIds: ["second"] });
  await wait();
  assert(document.querySelector(".succeeded"));
  assert(!document.querySelector(".succeeded button"));
  assert.equal(document.querySelector("textarea").value, "Keep me");
  assert(document.querySelector(".composer .primary").disabled);
  destination = "second";
  notify("threads.upserted", { threads: [{ id: "second" }] });
  for (let i = 0; i < 20 && !document.querySelector(".succeeded button"); i++) await wait();
  assert(document.querySelector(".succeeded button"));
  assert.equal(document.querySelector("textarea").value, "Keep me");
  assert(document.querySelector(".composer .primary").disabled);
  destination = "first";
  notify("app.resync", {});
  await wait();
  assert(!document.querySelector(".succeeded"));
  assert(!document.querySelector(".composer .primary").disabled);
});

test("relay closes a removed conversation before its late snapshot arrives", async (t) => {
  const remove = (id) => demoInstance.notify("event", { event: "threads.removed", data: { threadIds: [id] } });
  remove("third");
  await wait();
  assert(document.querySelector(".scroll article"));
  const rpc = demoInstance.rpc.bind(demoInstance);
  t.after(() => { demoInstance.rpc = rpc; });
  const opened = Promise.withResolvers();
  const pending = Promise.withResolvers();
  const closed = [];
  demoInstance.rpc = async (method, params) => {
    if (method === "threads.close") closed.push(params.threadId);
    if (method === "threads.open") {
      const old = await rpc(method, params);
      opened.resolve();
      await pending.promise;
      return old;
    }
    return rpc(method, params);
  };
  demoInstance.notify("event", { event: "app.resync", data: {} });
  await opened.promise;
  remove("first");
  assert.deepEqual(closed, ["first"]);
  pending.resolve();
  await wait();
  assert(document.querySelector(".workspace.listView"));
  assert(!document.querySelector(".scroll, textarea, .session.selected"));
  assert.doesNotMatch(document.body.textContent, /为搜索添加快捷键/);
  assert.match(document.body.textContent, /整理项目导航/);
  demoInstance.rpc = rpc;
  click(".child .session");
  await wait();
  assert(document.querySelector(".workspace.chatView textarea"));
  assert(!document.querySelector(".scroll article"));
});

test("relay filters removals during pagination and restores only the affected project list", async (t) => {
  const rpc = demoInstance.rpc.bind(demoInstance);
  t.after(() => { demoInstance.rpc = rpc; });
  const { threads } = await rpc("threads.list", {});
  const [first, second, third] = threads;
  const reads = [];
  const more = Promise.withResolvers();
  demoInstance.rpc = async (method, params) => {
    if (method !== "threads.list") return rpc(method, params);
    reads.push(params);
    if (params.cursor) return more.promise;
    return reads.length === 1 ? { threads: [first, second], nextCursor: "more" } : { threads, nextCursor: null };
  };
  document.querySelectorAll(".row.project")[1].click();
  await wait();
  const titles = () => [...document.querySelectorAll(".child .session span")].map((node) => node.textContent);
  assert.deepEqual(titles(), [first.title, second.title]);
  click(".child .ghost");
  assert.equal(reads[1].cursor, "more");
  demoInstance.notify("event", { event: "threads.removed", data: { threadIds: [first.id, third.id] } });
  more.resolve({ threads: [third], nextCursor: null });
  await wait();
  assert.deepEqual(titles(), [second.title]);
  const upsert = (rows) => demoInstance.notify("event", { event: "threads.upserted", data: { threads: rows } });
  for (let i = 0; i < 10; i++) upsert([second, { id: "other" }]);
  await wait();
  assert.equal(reads.length, 2);
  upsert([first, third]);
  await wait();
  assert.deepEqual(titles(), threads.map((row) => row.title));
  assert.equal(reads.length, 3);
  assert.equal(reads[2].projectPath, "projects/notes");
  assert(!reads[2].cursor);
});

test("relay ignores a late restore list after selecting a different project", async (t) => {
  const rpc = demoInstance.rpc.bind(demoInstance);
  t.after(() => { demoInstance.rpc = rpc; });
  const { threads: [first, second] } = await rpc("threads.list", {});
  const old = Promise.withResolvers();
  let reads = 0;
  demoInstance.rpc = async (method, params) => {
    if (method !== "threads.list") return rpc(method, params);
    return ++reads === 1 ? old.promise : { threads: [second], nextCursor: null };
  };
  demoInstance.notify("event", { event: "threads.removed", data: { threadIds: [first.id] } });
  demoInstance.notify("event", { event: "threads.upserted", data: { threads: [first] } });
  assert.equal(reads, 1);
  document.querySelectorAll(".row.project")[2].click();
  await wait();
  old.resolve({ threads: [first], nextCursor: null });
  await wait();
  assert.equal(reads, 2);
  assert.equal(document.querySelector(".child .session span").textContent, second.title);
});
