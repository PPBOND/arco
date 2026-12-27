// The relay page past a takeover: the real client on a stand-in for its worker, in a real browser.
import assert from "node:assert/strict";
import test, { after, before, beforeEach } from "node:test";
import { ids } from "./takeover-host.mjs";
import { browserPath, openBrowser, servePage } from "./takeover-page.mjs";

const { THIRD } = ids;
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

const click = (text, within = "document") => page.evaluate(`(() => {
  const found = [...${within}.querySelectorAll("button")].find((button) => button.innerText.includes(${JSON.stringify(text)}));
  if (!found) throw new Error("no button: " + ${JSON.stringify(text)} + "\\n" + document.body.innerText.slice(0, 800));
  found.click();
})()`);
const scroll = `document.querySelector(".scroll")`;
const has = (text) => `${scroll}?.innerText.includes(${JSON.stringify(text)})`;

async function open({ title = "Sample third", query = "", width = 390, height = 844 } = {}) {
  await page.size(width, height, width < 600);
  await page.send("Page.navigate", { url: `${site.url}/relay.html?lang=zh-CN${query}` });
  await page.until("document.querySelector('.computer .row')", "the computer");
  await page.evaluate("document.querySelector('.computer .row').click()");
  await page.until("[...document.querySelectorAll('button')].some((button) => button.innerText.includes('sample'))", "the project");
  await click("sample");
  await page.until(`[...document.querySelectorAll('button')].some((button) => button.innerText.includes(${JSON.stringify(title)}))`, "the thread");
  await click(title);
  await page.until("document.querySelector('.scroll article')", "its messages");
  await page.settle();
}

/** Presses the button on top until the page says so. */
async function back(condition, what = condition) {
  for (let n = 0; n < 60; n++) {
    if (await page.evaluate(`!!(${condition})`)) return;
    await page.evaluate(`${scroll}.scrollTop = 0`);
    await page.until(`[...${scroll}.querySelectorAll("button.ghost")].some((button) => !button.disabled)`, "a button for more");
    await page.evaluate(`[...${scroll}.querySelectorAll("button.ghost")].find((button) => !button.disabled).click()`);
    await page.settle();
  }
  assert.fail(`the reader never got to: ${what}`);
}

/** Where the messages are that the reader sees. */
const places = () => page.evaluate(`(() => {
  const view = ${scroll}.getBoundingClientRect();
  return Object.fromEntries([...${scroll}.querySelectorAll("article")].flatMap((text) => {
    const { top, bottom } = text.getBoundingClientRect();
    return bottom > view.top && top < view.bottom ? [[text.innerText.slice(0, 40), Math.round(top * 10) / 10]] : [];
  }));
})()`);

function assertStill(earlier, later) {
  assert(Object.keys(earlier).length > 0);
  for (const [text, top] of Object.entries(earlier)) assert(Math.abs(later[text] - top) <= 1, `"${text}" moved from ${top} to ${later[text]}`);
}

test("relay: the button on top goes past both takeovers to the first message", options, async () => {
  await open();
  await back(has("First question 1\n"), "the first message");
  const text = await page.evaluate(`${scroll}.innerText`);
  const at = ["First question 1\n", "First rich answer", "Codex 已接手 · Codex Sample", "这一段没有消息", "Pi 已接手 · Pi Sample", "Third question 1\n"].map((part) => text.indexOf(part));
  assert(at.every((place, index) => place >= 0 && (!index || at[index - 1] < place)), JSON.stringify(at));
  assert(!/past:|opus-sample|codex-sample|claude:|pi:third|Allow sample/.test(text), "internal names or an answer show");
  assert.equal(await page.evaluate(`${scroll}.querySelectorAll("button.ghost").length`), 0, "nothing more to load");
  assert(await page.evaluate(`[...${scroll}.querySelectorAll(".trace")].find((line) => line.innerText.includes("Delete the sample?")).querySelector("[aria-label='已取消']") !== null`), "nobody allowed that");
  const asked = await page.evaluate(`host.calls.filter(({ method }) => method === "threads.items").map(({ params }) => params)`);
  assert(asked.length > 5 && asked.every(({ limit, deferImages }) => limit === 40 && deferImages), "small pages without pictures");
  assert.deepEqual(page.errors, []);
});

test("relay: neither a page that arrives nor a new message moves the reader", options, async () => {
  await open();
  await back(has("First rich question"));
  await page.evaluate(`${scroll}.scrollTop = 0`);
  await page.evaluate(`window.release = host.hold("threads.items")`);
  await click("更早的消息", scroll);
  await page.until(has("正在加载更早的消息"));
  await page.settle();
  let earlier = await places();
  for (let n = 0; n < 3; n++) await page.evaluate(`host.say(${JSON.stringify(THIRD)}, "Something new ${n}. ".repeat(40))`);
  await page.settle();
  assertStill(earlier, await places());
  const height = await page.evaluate(`${scroll}.scrollHeight`);
  await page.evaluate("release()");
  await page.until(`${scroll}.scrollHeight > ${height} + 500`, "the page before");
  await page.settle();
  assertStill(earlier, await places());
  // The host could not tell all that happened, so the page reads the open thread again.
  earlier = await places();
  await page.evaluate("host.emit({ event: 'app.resync', data: {} })");
  await page.until(`host.calls.filter(({ method }) => method === "threads.open").length > 1`);
  await page.settle();
  assertStill(earlier, await places());
});

test("relay: a failure stays beside the button until the reader tries again", options, async () => {
  await open();
  await back(`!${has("更早的消息")} || ${has("Third question 1\n")}`, "the start of the present segment");
  await page.evaluate(`host.fail("threads.items", "internal", "The disk is busy")`);
  await page.evaluate(`${scroll}.querySelector("button.ghost").click()`);
  await page.until(`${scroll}.querySelector(".earlier [role=alert]")`, "the reason");
  assert.equal(await page.evaluate(`${scroll}.querySelector(".earlier button").innerText`), "重试");
  await click("重试", scroll);
  await page.until(has("First rich answer"), "the earlier segment");
  assert(!await page.evaluate(`!!${scroll}.querySelector(".earlier [role=alert]")`));
});

test("relay: a short conversation whose first question failed offers to ask again", options, async () => {
  await open({ query: "&present=1&unsure=1" });
  await page.until(`${scroll}.querySelector(".earlier [role=alert]")`, "the reason");
  assert.equal(await page.evaluate(`${scroll}.querySelector(".earlier button").innerText`), "重试");
  await page.evaluate("host.failures = {}");
  await click("重试", scroll);
  await page.until(`!${scroll}.querySelector(".earlier [role=alert]")`, "the answer");
  await back(has("First question 1\n"), "the first message");
});

test("relay: what was said before a takeover is folded above the user's words", options, async () => {
  await open();
  await back(has("Third question 1\n"));
  assert(await page.evaluate(has("已带上之前的对话")));
  assert(!await page.evaluate(has("Arco handoff")) && !await page.evaluate(has("Quoted question")));
  await page.evaluate(`${scroll}.querySelector(".quoted summary").click()`);
  assert.deepEqual(await page.evaluate(`[...${scroll}.querySelectorAll(".quoted p")].map((line) => line.innerText)`), ["你：Quoted question", "Claude Code：Quoted answer"]);
});

test("relay: a succeeded thread leads to the one that goes on", options, async () => {
  await open({ title: "Sample first" });
  await page.until("document.querySelector('.succeeded')");
  assert.match(await page.evaluate("document.querySelector('.succeeded').innerText"), /仅查看历史\s*前往当前会话/);
  assert(!await page.evaluate("!!document.querySelector('textarea')"));
  await click("前往当前会话");
  await page.until(`document.querySelector('textarea') && ${has("Third answer 14")}`, "the present thread");
});

test("relay: a model that comes back shows each message once, and an older core sends texts", options, async () => {
  await open({ query: "&present=60&again=1" });
  await back(has("Third question 1\n"));
  const text = await page.evaluate(`${scroll}.innerText`);
  for (let turn = 1; turn <= 60; turn++) assert.equal(text.split(`Third question ${turn}\n`).length, 2, `question ${turn}`);
  assert(text.indexOf("Third question 10\n") < text.indexOf("Pi 已接手") && text.indexOf("Pi 已接手") < text.indexOf("Third question 11\n"));
  await open({ query: "&old=1" });
  await back(has("First question 1\n"));
});
