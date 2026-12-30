// What a reader sees who scrolls back past a takeover, in a real browser with a real wheel.
import assert from "node:assert/strict";
import test, { after, before, beforeEach } from "node:test";
import { ids } from "./takeover-host.mjs";
import { browserPath, openBrowser, servePage } from "./takeover-page.mjs";

const { FIRST, THIRD } = ids;
const options = { skip: browserPath ? false : "no browser: set CHROME_PATH", timeout: 90_000 };
let site;
let page;
before(async () => {
  if (!browserPath) return;
  site = await servePage(process.env.TAKEOVER_ROOT);
  page = await openBrowser();
});
after(async () => {
  await page?.close();
  await site?.close();
});
beforeEach(() => { page?.errors.splice(0); });

async function open({ threadId = THIRD, query = "", width = 1360, height = 860 } = {}) {
  await page.size(width, height, width < 600);
  await page.send("Page.navigate", { url: `${site.url}/t/${encodeURIComponent(threadId)}?lang=zh&theme=light${query}` });
  await page.until(`document.querySelector("[data-timeline] [data-row-id]")`, "the conversation");
  await page.settle();
}

const has = (text) => `document.querySelector("[data-timeline]").innerText.includes(${JSON.stringify(text)})`;

/** Turns the wheel until the page says so. */
async function up(condition, what = condition, step = -500) {
  for (let n = 0; n < 250; n++) {
    if (await page.evaluate(`!!(${condition})`)) return;
    await page.wheel(step);
    await page.evaluate("new Promise((done) => setTimeout(done, 40))");
  }
  assert.fail(`the reader never got to: ${what}\n${await page.evaluate(`document.querySelector("[data-timeline]").innerText.slice(0, 600)`)}`);
}

/** Where the texts are that the reader sees, by item. */
const places = () => page.evaluate(`(() => {
  const view = document.querySelector("[data-timeline]").getBoundingClientRect();
  return Object.fromEntries([...document.querySelectorAll("[data-timeline] [data-row-id] [data-find-text]")].flatMap((text) => {
    const { top, bottom } = text.getBoundingClientRect();
    return bottom > view.top && top < view.bottom ? [[text.innerText.slice(0, 40), Math.round(top * 10) / 10]] : [];
  }));
})()`);

function assertStill(earlier, later, count = Object.keys(earlier).length) {
  const kept = Object.entries(earlier).filter(([text]) => text in later);
  assert(kept.length >= Math.min(count, Object.keys(earlier).length) && kept.length > 0, `the reader lost ${JSON.stringify(earlier)} and sees ${JSON.stringify(later)}`);
  for (const [text, top] of kept) assert(Math.abs(later[text] - top) <= 1, `"${text}" moved from ${top} to ${later[text]}`);
}

test("streaming code waits for highlighting and a corrected answer measures its new picture", options, async () => {
  await open({ query: "&present=1" });
  const sendAnswer = (type, text, streaming) => page.evaluate(`(() => {
    const threadId = ${JSON.stringify(THIRD)};
    const item = { id: "code", ordinal: 4, turnId: "code", type: "agent_message", text: ${JSON.stringify(text)}, streaming: ${streaming} };
    host.threads.get(threadId)[4] = item;
    host.emit({ event: "thread.event", data: { threadId, seq: ++host.seq, event: { type: "${type}", item } } });
  })()`);
  const code = "```rust\nlet n = 42;\n```";
  const block = `document.querySelector("[data-item-id='code'] pre code")`;
  await sendAnswer("item_added", code, true);
  await page.until(`${block}?.textContent.includes('42')`, "plain code");
  assert.equal(await page.evaluate(`${block}.querySelectorAll('span').length`), 0);
  for (const name of ["before.png", "after.png"]) {
    await sendAnswer("item_updated", code + "\n\n![pic](./" + name + ")", false);
    await page.until(`host.calls.some(c => c.method === 'workspace.imageSizes' && c.params.paths.includes('${name}'))`, name);
  }
  await page.until(`${block}?.querySelector("span")`, "settled syntax colors");
  assert.deepEqual(page.errors, []);
});

test("a long work group opens at its tail and keeps earlier steps available", options, async () => {
  await open({ query: "&present=1" });
  await page.evaluate(`(() => {
    const threadId = ${JSON.stringify(THIRD)};
    const items = host.threads.get(threadId);
    for (let n = 0; n < 96; n++) {
      const step = n === 8 ? { type: "notice", level: "info", text: "Needle step" } : { ...items[1], callId: "step-" + n };
      const item = { ...step, id: "step-" + n, turnId: "many", ordinal: items.length };
      items.push(item);
      host.emit({ event: "thread.event", data: { threadId, seq: ++host.seq, event: { type: "item_added", item } } });
    }
  })()`);
  const group = `document.querySelector("[data-row-id='group:step-0']")`;
  await page.until(`${group}?.querySelector("[role=button]")`, "the work group");
  await page.evaluate(`${group}.querySelector("[role=button]").click()`);
  await page.until(`${group}?.querySelector("[data-item-id='step-95']")`, "the last step");
  const count = `${group}.querySelectorAll(".work-steps > [data-item-id]").length`;
  assert.equal(await page.evaluate(count), 32);
  for (const expected of [64, 96]) {
    await page.evaluate(`[...${group}.querySelectorAll("button")].find(b => b.innerText.includes("加载更早")).click()`);
    await page.until(`${count} === ${expected}`, "another page of steps");
  }
  assert(await page.evaluate(`!!${group}.querySelector("[data-item-id='step-0']")`));
  await page.evaluate(`${group}.querySelector("[role=button]").click()`);
  await page.until(`!${group}.querySelector(".work-steps")`, "the collapsed group");
  await page.evaluate("dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, bubbles: true }))");
  await page.until("document.querySelector('[role=search] input')", "the search");
  await page.send("Input.insertText", { text: "Needle step" });
  await page.until(has("Needle step"), "a search result outside the last page");
  assert.deepEqual(page.errors, []);
});

test("scrolling up goes past both takeovers to the first message of the first model", options, async () => {
  await open();
  await up(has("Pi 已接手"));
  const seen = await page.evaluate(`document.querySelector("[data-timeline]").innerText`);
  await up(has("First question 1\n"), "the first message");
  const lines = [];
  for (let n = 0; n < 400; n++) {
    lines.push(...await page.evaluate(`[...document.querySelectorAll("[data-takeover]")].map((line) => line.innerText.trim())`));
    if (new Set(lines).size >= 2) break;
    await page.wheel(900);
    await page.evaluate("new Promise((done) => setTimeout(done, 30))");
  }
  assert.deepEqual([...new Set(lines)].sort(), ["Codex 已接手 · Codex Sample", "这一段没有消息\n\nPi 已接手 · Pi Sample"].sort());
  assert(!/past:|opus-sample|codex-sample|claude:|pi:third/.test(seen + await page.evaluate("document.querySelector('[data-timeline]').innerText")), "internal names show");
  await up("!document.querySelector('[data-older]')", "the end of what can be loaded");
  assert.deepEqual(page.errors, []);
});

test("a new message moves nothing for a reader in an earlier segment", options, async () => {
  await open();
  await up(has("First question 100\n"));
  await page.settle();
  const earlier = await places();
  assert(Object.keys(earlier).some((text) => text.startsWith("First")), JSON.stringify(earlier));
  for (let n = 0; n < 3; n++) await page.evaluate(`host.say(${JSON.stringify(THIRD)}, "Something new ${n}. ".repeat(40))`);
  await page.settle();
  assertStill(earlier, await places());
});

test("a new message moves nothing for a reader at the loading line on top", options, async () => {
  await open();
  await up(has("First rich question"));
  await page.evaluate(`window.release = host.hold("threads.items")`);
  await up(`document.querySelector("[data-timeline]").scrollTop === 0 && document.querySelector("[data-older] button").disabled`, "the loading line");
  await page.settle();
  const earlier = await places();
  assert(Object.keys(earlier).length > 0);
  for (let n = 0; n < 3; n++) await page.evaluate(`host.say(${JSON.stringify(THIRD)}, "Something new ${n}. ".repeat(40))`);
  await page.settle();
  assertStill(earlier, await places());
  await page.evaluate("release()");
});

test("a page that arrives leaves the first message on screen where it was", options, async () => {
  await open();
  await up(has("First rich question"));
  await page.evaluate(`window.release = host.hold("threads.items")`);
  await up(`document.querySelector("[data-timeline]").scrollTop === 0 && document.querySelector("[data-older] button").disabled`, "the loading line");
  await page.settle();
  const earlier = await places();
  const height = await page.evaluate(`document.querySelector("[data-timeline]").scrollHeight`);
  await page.evaluate("release()");
  await page.until(`document.querySelector("[data-timeline]").scrollHeight > ${height} + 500`, "the page before");
  await page.settle();
  assertStill(earlier, await places());
});

test("the page with the first earlier segment leaves the present messages where they were", options, async () => {
  await open({ query: "&present=20" });
  await page.evaluate(`window.release = host.hold("threads.items")`);
  await up(`document.querySelector("[data-timeline]").scrollTop === 0 && document.querySelector("[data-older] button").disabled`, "the loading line");
  await page.settle();
  const earlier = await places();
  assert("Third question 1" in earlier, JSON.stringify(earlier));
  await page.evaluate("release()");
  await page.until(`document.querySelectorAll("[data-timeline] [data-row-id^='past:'], [data-timeline] [data-row-id^='group:past:']").length`, "the earlier segment");
  await page.settle();
  assertStill(earlier, await places());
});

test("a new connection leaves a reader in an earlier segment there, and fills in what it left out", options, async () => {
  await open({ query: "&present=70" });
  await up(has("First rich question"));
  await page.settle();
  const earlier = await places();
  await page.evaluate("host.socket.drop(); dispatchEvent(new Event('online'))");
  await page.until(`host.calls.filter(({ method }) => method === "threads.open").length > 1`, "the thread again");
  await page.settle();
  await page.settle();
  assertStill(earlier, await places());
  const { count, gap } = await page.evaluate(`({ gap: document.querySelectorAll("[data-takeover] button").length,
    count: host.calls.filter(({ method, params }) => method === "threads.items" && params.threadId === ${JSON.stringify(THIRD)}).length })`);
  assert(count >= 2 && gap === 0, "the messages between are loaded again");
});

test("leaving and coming back finds the same place in an earlier segment", options, async () => {
  await open();
  await up(has("First question 100\n"));
  await page.settle();
  const earlier = await places();
  await page.evaluate("history.pushState(null, '', '/new'); dispatchEvent(new PopStateEvent('popstate'))");
  await page.until("!document.querySelector('[data-timeline]')", "another page");
  await page.evaluate("history.back()");
  await page.until(has("First question 100\n"));
  await page.settle();
  assertStill(earlier, await places());
});

test("an earlier segment can be read, unfolded and copied, but not changed or answered", options, async () => {
  await open();
  await up(has("First rich question"));
  await page.settle();
  const labels = await page.evaluate(`[...document.querySelectorAll("[data-row-id^='past:'] button, [data-row-id^='group:past:'] button")].map((button) => button.getAttribute("aria-label") || button.innerText.trim())`);
  const changes = labels.filter((label) => /撤回|回到|编辑|分叉|撤销|Allow sample|回退/.test(label));
  assert.deepEqual(changes, []);
  assert(labels.includes("复制"), JSON.stringify(labels));
  assert(await page.evaluate(`!!document.querySelector("[data-row-id='past:41:rich-ask'] img")`), "the picture");
  assert(await page.evaluate(has("notes.txt")), "the changed file");
  await page.evaluate(`[...document.querySelectorAll("[data-row-id^='past:41:'] li button")].find((button) => button.title.endsWith("notes.txt")).click()`);
  await page.until(`document.querySelector("[data-right-drawer='changes']")?.innerText.includes("two")`, "the change");
  await page.evaluate(`document.querySelector("[data-row-id='group:past:41:run-110'] [role=button]").click()`);
  await page.until(has("First output 110"), "the output of the command");
  assert.deepEqual(page.errors, []);
});

test("what was said before a takeover folds into one line above the user's words", options, async () => {
  await open();
  await up(has("Third question 1\n"));
  assert(await page.evaluate(has("已带上之前的对话")));
  assert(!await page.evaluate(has("Arco handoff")) && !await page.evaluate(has("Quoted question")));
  await page.evaluate(`[...document.querySelectorAll("[data-timeline] button")].find((button) => button.innerText.includes("已带上之前的对话")).click()`);
  await page.until("document.querySelector('[data-quoted-history]')");
  assert.deepEqual(await page.evaluate(`[...document.querySelectorAll("[data-quoted-history] p")].map((line) => line.innerText)`), ["你：Quoted question", "Claude Code：Quoted answer"]);
});

test("a failure on top says why in one line, and trying again loads the page", options, async () => {
  await open();
  await page.evaluate(`host.fail("threads.items", "internal", "The disk is busy")`);
  await up(`document.querySelector("[data-older]")?.innerText.includes("The disk is busy")`, "the reason");
  assert.equal(await page.evaluate(`document.querySelector("[data-older] button").innerText.trim()`), "重试");
  await page.evaluate(`document.querySelector("[data-older] button").click()`);
  await up(has("First rich question"), "the earlier segment");
  assert(!await page.evaluate(has("The disk is busy")));
});

test("a short conversation whose first question failed offers to ask again", options, async () => {
  await open({ query: "&present=1&unsure=1", width: 390, height: 844 });
  await page.until(`document.querySelector("[data-older]")?.innerText.includes("The ledger broke")`, "the reason");
  assert.equal(await page.evaluate(`document.querySelector("[data-older] button").innerText.trim()`), "重试");
  await page.evaluate("host.failures = {}");
  await page.evaluate(`document.querySelector("[data-older] button").click()`);
  await page.until(has("First rich answer"), "the earlier segment");
  assert(!await page.evaluate(has("The ledger broke")));
  await up(has("First question 1\n"), "the first message");
});

test("a rollback takes its removed messages away from a reader in that segment", options, async () => {
  await open();
  await up(has("First question 90\n"), "an earlier turn");
  await page.evaluate(`(() => {
    host.threads.set("${FIRST}", host.threads.get("${FIRST}").slice(0, 4));
    host.revision++;
    host.emit({ event: "app.resync", data: {} });
  })()`);
  await page.until(`!${has("First question 90\n")}`, "the removed turn gone");
  await up(has("First question 1\n"), "the turn that is left");
  assert(!await page.evaluate(has("First question 2")));
  assert(!await page.evaluate(has("First rich answer")));
});

test("a succeeded thread is there to read and leads to the one that goes on", options, async () => {
  await open({ threadId: FIRST });
  await page.until("document.querySelector('[data-succeeded]')");
  assert.equal(await page.evaluate("document.querySelector('[data-succeeded]').innerText.replace(/\\s+/g, ' ').trim()"), "仅查看历史 前往当前会话");
  assert(!await page.evaluate("!!document.querySelector('textarea')"), "nothing can be sent there");
  await page.evaluate("document.querySelector('[data-succeeded] button').click()");
  await page.until(`location.pathname.includes(${JSON.stringify(encodeURIComponent(THIRD))}) && document.querySelector('textarea')`, "the present thread");
});

test("a model that comes back shows each message once, and a search leads into its earlier part", options, async () => {
  await open({ query: "&present=60&again=1" });
  await page.evaluate("dispatchEvent(new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, metaKey: false, bubbles: true }))");
  await page.until("document.querySelector('[role=search] input')", "the search");
  await page.send("Input.insertText", { text: "Third answer 3." });
  await page.until(has("Third answer 3."), "the match in the earlier part");
  const once = `[...document.querySelectorAll("[data-timeline] [data-find-text]")].filter((text) => text.innerText.startsWith("Third answer 3.")).length`;
  assert.equal(await page.evaluate(once), 1);
  await page.evaluate("document.querySelector('[role=search] input').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
  for (let n = 0; n < 60 && !await page.evaluate(has("Third question 11\n")); n++) {
    await page.wheel(400);
    await page.evaluate("new Promise((done) => setTimeout(done, 40))");
  }
  const order = await page.evaluate(`document.querySelector("[data-timeline]").innerText`);
  assert(order.indexOf("Third question 10\n") < order.indexOf("Pi 已接手") && order.indexOf("Pi 已接手") < order.indexOf("Third question 11\n"), order);
  assert.deepEqual(page.errors, []);
});

test("a short present segment shows what came before without a scroll", options, async () => {
  await open({ query: "&present=1", width: 390, height: 844 });
  await page.until(has("First rich answer"), "the earlier segment");
  assert(await page.evaluate(has("Third answer 1")));
});
