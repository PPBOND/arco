import assert from "node:assert/strict";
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
  server: { middlewareMode: true, hmr: false },
  appType: "custom",
});
const wait = () => new Promise((resolve) => setTimeout(resolve, 120));
function click(s) {
  const x = document.querySelector(s);
  assert.ok(x, "Missing " + s);
  x.click();
}
try {
  await vite.ssrLoadModule("/src/relay/main.tsx");
  const { demoInstance } = await vite.ssrLoadModule("/src/relay/demo.ts");
  for (let i = 0; i < 50 && !document.querySelector(".decision"); i++) await wait();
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
  console.log(
    "Pass: approval cancel/confirm, thread-scoped drafts, send, preview, host switch/rename/reopen",
  );
} finally {
  await vite.close();
  dom.window.close();
}
