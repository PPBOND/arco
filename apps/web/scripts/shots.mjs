// Builds the mock UI, serves it on loopback and captures screenshots with headless Edge.
// Edge is driven over the DevTools protocol so the viewport is exact (plain --window-size has a
// minimum width) and a shot can type or click first. Output: <repo>/.orchestra/shots/*.png.
// Usage: pnpm shots [name-filter]
import { execFileSync, spawn } from "node:child_process";
import { createReadStream, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const webDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const repoDir = resolve(webDir, "../..");
const outDir = join(repoDir, ".orchestra", "shots");
const distDir = join(webDir, "dist-mock");
const profileDir = join(repoDir, ".orchestra", "tmp", "edge-profile");
const edge = process.env.EDGE_PATH ?? "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe";
const filter = process.argv[2];

const id = (value) => encodeURIComponent(value);
const MAIN = id("codex:019a7f3e-raw-log");
const PENDING = id("devin:lovely-quartz-4821");
const QUESTION = id("claude:9a8b7c6d-rate-limit");
const PARENT = id("claude:6c1d2e4f-acp-review");
const LONG = id("codex:0199e0aa-index-hardening");
const READONLY = id("antigravity:conv-3f9e-landing");

const desktop = { width: 1440, height: 900, scale: 1, mobile: false };
const phone = { width: 390, height: 844, scale: 2, mobile: true };
const send = (text, waitMs) => [
  { type: "focus", selector: "textarea" },
  { type: "text", text },
  { type: "key", key: "Enter" },
  { type: "wait", ms: waitMs },
];

const policyRun = (route, review = null) => [
  { type: "click", selector: ".wf-play" }, { type: "wait", ms: 450 },
  { type: "focus", selector: ".team-start textarea" }, { type: "text", text: "修复网关超时后的重复扣款，补充回归测试。" },
  ...(review ? [{type:"click",selector:".team-start [role=radio]:last-child"}, { type: "wait", ms: 200 }] : []),
  { type: "select", selector: ".team-policy select", value: route },
  ...(review ? [{type:"select",selector:".team-policy label:nth-child(2) select", value:review}] : []),
  { type: "wait", ms: 850 }, {type:"click",selector:".team-confirm input"}, {type:"wait",ms:150},
];

const customLaunch = [
  { type: "click", text: "运行" }, { type: "wait", ms: 450 },
  { type: "focus", selector: ".team-start textarea" }, { type: "text", text: "核对异常订单并提交人工确认" },
  { type: "click", selector: ".team-start [role=radio]:last-child" }, { type: "wait", ms: 600 },
  { type: "expect", text: "Sign off" },
];

const shots = [
  ["custom-graph-launch", "/w/template/wf-custom?theme=light&lang=zh", desktop, customLaunch],
  ["custom-graph-run", "/w/template/wf-custom?theme=light&lang=zh", desktop, [
    ...customLaunch, { type: "click", selector: ".team-confirm input" }, { type: "wait", ms: 150 },
    { type: "click", selector: ".team-start-footer button:last-child" }, { type: "wait", ms: 2200 },
    { type: "expect", text: "Accept the findings?" },
  ]],
  ["team-choice-chat", `/t/${MAIN}?lang=zh&theme=light`, desktop, [{type:"click",selector:'[aria-label="协作方式"]'}, {type:"wait",ms:300}, {type:"expect",text:"自动分工"}]],
  ["team-choice-review", "/w/template/wf-team?theme=light&lang=zh", desktop, policyRun("direct","fixed")],
  ["team-choice-host", "/w/template/wf-team?theme=light&lang=zh", desktop, [...policyRun("direct","by_diff"),
    {type:"click",selector:".team-policy details summary"}, {type:"focus",selector:".team-policy details input"},
    {type:"text",text:"cargo test --locked"}, {type:"wait",ms:800}, {type:"expect",text:"允许每次验证时在宿主运行此命令"}]],
  ["team-choice-share", "/w/template/wf-team?theme=light&lang=zh", desktop,
    [{type:"click",text:"共享团队 JSON"}, {type:"expect",text:"模型、权限和命令不共享"}]],
  ["team-choice-dispatch", "/w/template/wf-team?theme=dark&lang=zh", desktop, [...policyRun("delegate"),
    {type:"click",selector:".team-start-footer button:last-child"}, {type:"wait",ms:2200}, {type:"expect",text:"确认并派发"}]],
  ["team-choice-assigned", "/w/template/wf-team?theme=light&lang=zh", desktop, [...policyRun("delegate"),
    {type:"click",selector:".team-start-footer button:last-child"}, {type:"wait",ms:2150},
    {type:"click",text:"确认并派发"}, {type:"wait",ms:950}, {type:"expect",text:"Test specialist · 2"},
    {type:"focus",selector:".team-status form input"}, {type:"text",text:"复核超时重试的幂等性"},
    {type:"click",selector:".team-status form button"}, {type:"wait",ms:260}, {type:"expect",text:"Transaction specialist · 3"}]],
  ["team-choice-rounds", "/w/template/wf-team?theme=light&lang=zh", desktop, [...policyRun("direct","fixed"),
    {type:"click",selector:".team-start-footer button:last-child"}, {type:"wait",ms:8400},
    {type:"click",selector:".team-checks summary"},{type:"expect",text:"通过轮数 3/3"}]],
  ["team-choice-topics", "/w/template/wf-team?theme=light&lang=zh", desktop, [...policyRun("direct","dimensions"),
    {type:"focus",selector:".team-policy textarea"}, {type:"text",text:"幂等性\n回归测试"}, {type:"wait",ms:850},
    {type:"click",selector:".team-confirm input"}, {type:"wait",ms:100},
    {type:"click",selector:".team-start-footer button:last-child"}, {type:"wait",ms:7200},
    {type:"click",selector:".team-checks summary"}, {type:"expect",text:"通过轮数 2/2"},
    {type:"expect",text:"Independent review · 1"}]],
  ["team-choice-phone", "/w/template/wf-team?theme=light&lang=zh", phone, policyRun("parallel_review")],
  ["thread-dark", `/t/${MAIN}?theme=dark`, desktop],
  ["thread-light", `/t/${MAIN}?theme=light`, desktop],
  ["streaming", `/t/${MAIN}?theme=dark`, desktop, send("Check the working tree, then build the web app.", 1100)],
  ["streaming-permission", `/t/${MAIN}?theme=light`, desktop, send("Check the working tree, then build the web app.", 9000)],
  ["stream-narration", `/t/${MAIN}?theme=dark`, desktop, [...send("Check the working tree, then build the web app.", 9000), { type: "click", text: "Allow once" }, { type: "wait", ms: 500 }]],
  ["stream-complete", `/t/${MAIN}?theme=dark`, desktop, [...send("Check the working tree, then build the web app.", 9000), { type: "click", text: "Allow once" }, { type: "wait", ms: 2500 }]],
  ["new-thread-started", `/new?theme=light`, desktop, send("Reply with one word.", 1500)],
  ["new-thread-dark", `/new?theme=dark`, desktop],
  ["new-thread-light", `/new?theme=light&agent=antigravity`, desktop],
  ["mention-popup", `/new?theme=dark`, desktop, [{ type: "focus", selector: "textarea" }, { type: "text", text: "Explain @comp" }, { type: "wait", ms: 600 }]],
  ["mention-popup-skills", `/t/${MAIN}?theme=dark`, desktop, [{ type: "focus", selector: "textarea" }, { type: "text", text: "Use @" }, { type: "wait", ms: 600 }]],
  ["mention-popup-skills-narrow", `/t/${MAIN}?theme=light&lang=zh`, { width: 360, height: 800, scale: 2, mobile: true }, [{ type: "focus", selector: "textarea" }, { type: "text", text: "@re" }, { type: "wait", ms: 600 }]],
  ["settings-agents", `/settings/agents?theme=dark`, desktop],
  ["settings-agents-narrow", `/settings/agents?theme=light`, { width: 320, height: 900, scale: 2, mobile: true }],
  ["composer-more-options", `/t/${MAIN}?theme=dark`, desktop, [{ type: "click", selector: 'button[aria-label="More options"]' }, { type: "wait", ms: 400 }]],
  ["usage-overview", `/t/${MAIN}?theme=dark`, desktop, [{ type: "click", selector: 'button[aria-label="Rate limits"]' }, { type: "wait", ms: 400 }]],
  ["settings-custom-agent", `/settings/agents?theme=light`, desktop, [{ type: "click", text: "Add agent" }, { type: "wait", ms: 400 }, { type: "focus", selector: "#custom-name" }, { type: "text", text: "Echo ACP" }, { type: "wait", ms: 300 }]],
  ["signin-device-code", `/new?theme=dark&agent=antigravity`, desktop, [{ type: "click", text: "Sign in with a code" }, { type: "wait", ms: 1500 }]],
  ["remote-client-settings", `/settings/remote?theme=dark&remote=1`, desktop],
  ["new-thread-load-options", `/new?theme=light&agent=devin`, desktop],
  ["new-thread-options-loaded", `/new?theme=light&agent=devin`, desktop, [{ type: "click", text: "Load options from Devin" }, { type: "wait", ms: 800 }]],
  ["remote-client-new-thread", `/new?theme=dark&remote=1&agent=antigravity`, desktop],
  ["settings-remote", `/settings/remote?theme=light&pairing=1`, desktop],
  ["settings-remote-setup-zh", `/settings/remote?theme=dark&setup=1&lang=zh`, desktop],
  ["settings-general-zh", `/settings/general?theme=light&lang=zh`, desktop],
  ["settings-remote-lan-zh", `/settings/remote?theme=light&setup=1&lang=zh`, desktop, [{ type: "click", text: "启动" }, { type: "wait", ms: 400 }]],
  ["settings-about-zh", `/settings/about?theme=dark&lang=zh`, desktop],
  ["settings-voice-zh", `/settings/voice?theme=light&lang=zh`, { ...desktop, height: 1500 }],
  ["settings-voice-narrow", `/settings/voice?theme=dark`, { width: 320, height: 1900, scale: 2, mobile: true }],
  ["permission-request", `/t/${PENDING}?theme=dark`, desktop],
  ["question-request", `/t/${QUESTION}?theme=light`, desktop],
  ["child-session-expanded", `/t/${PARENT}?theme=dark&expand=children`, desktop],
  ["raw-log-panel", `/t/${MAIN}?theme=dark&panel=raw`, desktop],
  ["changes-panel", `/t/${PARENT}?theme=light&panel=changes`, desktop, [{ type: "wait", ms: 300 }, { type: "focus", selector: "[data-right-drawer] [role=button]" }, { type: "key", key: "Enter" }, { type: "wait", ms: 500 }]],
  ["sidebar-arco-scope", `/t/${MAIN}?theme=dark`, desktop, [{ type: "click", text: "Arco" }, { type: "wait", ms: 300 }]],
  ["long-thread", `/t/${LONG}?theme=dark`, desktop],
  ["long-thread-narrow", `/t/${LONG}?theme=light&lang=zh`, { width: 420, height: 900, scale: 2, mobile: true }],
  ["read-only", `/t/${READONLY}?theme=light`, desktop],
  ["palette", `/t/${MAIN}?theme=dark&palette=1`, desktop, [{ type: "text", text: "raw" }, { type: "wait", ms: 600 }]],
  ["empty", `/?theme=light`, desktop],
  ["thread-zh", `/t/${PARENT}?theme=light&lang=zh`, desktop],
  ["pairing", `/?theme=dark&pair=1&code=K7M-4QX`, phone],
  ["phone-thread", `/t/${MAIN}?theme=dark`, phone],
  ["phone-light", `/t/${PENDING}?theme=light`, phone],
  ["phone-sidebar", `/t/${MAIN}?theme=dark&sidebar=1`, phone],
  ["phone-new-thread", `/new?theme=light`, phone],
  ["phone-raw-log", `/t/${MAIN}?theme=dark&panel=raw`, phone],
  ["phone-settings", `/settings/remote?theme=dark&pairing=1`, phone],
  ["phone-remote-setup", `/settings/remote?theme=light&setup=1`, phone],
  ["theme-appearance-paper", `/settings/appearance?theme=light&palette=paper&chrome=windows`, desktop],
  ["theme-appearance-zh-dark", `/settings/appearance?theme=dark&palette=parchment&chrome=windows&lang=zh`, desktop],
  ["theme-thread-parchment", `/t/${MAIN}?theme=light&palette=parchment&chrome=windows`, desktop],
  ["theme-thread-paper-dark-drawer", `/t/${MAIN}?theme=dark&palette=paper&chrome=windows&panel=raw`, desktop],
  ["theme-thread-solarized-dark", `/t/${MAIN}?theme=dark&palette=solarized&chrome=windows`, desktop],
  ["theme-thread-rose-pine", `/t/${MAIN}?theme=light&palette=rose-pine&chrome=windows`, desktop],
  ["theme-thread-t3chat-dark", `/t/${MAIN}?theme=dark&palette=t3-chat`, desktop],
  ["theme-thread-grove-macos", `/t/${MAIN}?theme=dark&palette=grove&chrome=macos`, desktop],
  ["theme-thread-ocean", `/t/${MAIN}?theme=light&palette=ocean&chrome=windows`, desktop],
  ["theme-thread-ember-dark", `/t/${MAIN}?theme=dark&palette=ember&chrome=windows`, desktop],
  ["theme-thread-iris", `/t/${MAIN}?theme=light&palette=iris&chrome=windows`, desktop],
  ["theme-new-thread-chrome", `/new?theme=light&palette=paper&chrome=windows`, desktop],
  ["theme-editor", `/settings/appearance?theme=light&palette=paper&chrome=windows`, desktop, [{ type: "click", text: "New theme" }, { type: "wait", ms: 500 }]],
  ["theme-import", `/settings/appearance?theme=dark&chrome=windows`, desktop, [{ type: "click", text: "Import JSON" }, { type: "wait", ms: 400 }]],
  ["theme-palette-search", `/t/${MAIN}?theme=light&palette=1`, desktop, [{ type: "text", text: "paper" }, { type: "wait", ms: 600 }]],
  // Teams: `pnpm shots team` captures only these. The mock seeds the runs with fixed IDs.
  ["team-list", `/w?theme=light`, desktop],
  ["team-editor-light", `/w/template/wf-team?theme=light`, desktop],
  ["team-editor-implementation-dark", `/w/template/wf-team?theme=dark`, desktop, [{ type: "click", selector: '.team-route [role=radio]:last-child' }, { type: "wait", ms: 400 }]],
  ["team-editor-narrow-zh", `/w/template/wf-team?theme=light&lang=zh`, { width: 390, height: 844, scale: 2, mobile: true }],
  ["team-launch-analysis", `/w/template/wf-team?theme=light`, desktop, [{ type: "click", text: "Run" }, { type: "wait", ms: 900 }]],
  ["team-launch-implementation-dark-zh", `/w/template/wf-team?theme=dark&lang=zh`, desktop, [{ type: "click", text: "运行" }, { type: "wait", ms: 700 }, { type: "click", selector: '.team-start [role=radio]:last-child' }, { type: "wait", ms: 900 }]],
  ["team-run-planning", `/w/run/1767225600000-team-plan?theme=light`, desktop],
  ["team-run-analysis-result", `/w/run/1767225600000-team-analysis?theme=light`, desktop, [{ type: "wait", ms: 600 }]],
  ["team-run-acceptance", `/w/run/1767225600000-team-accept?theme=light&lang=zh`, desktop, [{ type: "wait", ms: 600 }]],
  ["team-run-acceptance-dark-narrow", `/w/run/1767225600000-team-accept?theme=dark&lang=zh`, { width: 720, height: 900, scale: 1.25, mobile: false }, [{ type: "wait", ms: 600 }]],
  ["team-run-revision", `/w/run/1767225600000-team-revision?theme=light&lang=zh`, desktop],
  ["team-run-revision-dark-narrow", `/w/run/1767225600000-team-revision?theme=dark&lang=zh`, { width: 720, height: 900, scale: 1.25, mobile: false }],
  ["team-run-unknown-delivery", `/w/run/1767225600000-team-unknown?theme=light`, desktop],
  ["team-run-parallel-input", `/w/run/1767225600000-team-parallel?theme=light&lang=zh`, desktop],
  ["team-run-stopped-still-running", `/w/run/1767225600000-team-stopped?theme=light&lang=zh`, desktop],
  ["team-run-acceptance-phone", `/w/run/1767225600000-team-accept?theme=light&lang=zh`, phone, [{ type: "wait", ms: 600 }]],
  // A new team run at once: the first save must not close the launch it began.
  ["team-new-direct-run", `/w/template/%3Anew-team?theme=light`, desktop, [{ type: "click", text: "Run" }, { type: "wait", ms: 1400 }]],
  ["team-launch-phone", `/w/template/wf-team?theme=light&lang=zh`, phone, [{ type: "click", text: "运行" }, { type: "wait", ms: 900 }]],
].filter(([name]) => !filter || name.includes(filter));

if (!existsSync(edge)) {
  console.error(`Edge not found at ${edge}; set EDGE_PATH.`);
  process.exit(1);
}

console.log("building mock UI…");
execFileSync(process.execPath, [join(webDir, "node_modules", "vite", "bin", "vite.js"), "build", "--mode", "mock", "--outDir", "dist-mock", "--logLevel", "warn"], {
  cwd: webDir,
  stdio: "inherit",
});

const types = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".json": "application/json",
};

const server = createServer((req, res) => {
  const url = new URL(req.url ?? "/", "http://127.0.0.1");
  let file = normalize(join(distDir, decodeURIComponent(url.pathname)));
  if (!file.startsWith(distDir) || !existsSync(file) || statSync(file).isDirectory()) file = join(distDir, "index.html");
  res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream", "cache-control": "no-store" });
  createReadStream(file).pipe(res);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const { port } = server.address();

rmSync(profileDir, { recursive: true, force: true });
mkdirSync(profileDir, { recursive: true });
mkdirSync(outDir, { recursive: true });

const browser = spawn(
  edge,
  [
    "--headless=new",
    "--disable-gpu",
    "--hide-scrollbars",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-extensions",
    "--disable-sync",
    "--remote-debugging-port=0",
    `--user-data-dir=${profileDir}`,
    "about:blank",
  ],
  { stdio: "ignore" },
);

const portFile = join(profileDir, "DevToolsActivePort");
const deadline = Date.now() + 30_000;
while (!existsSync(portFile) || readFileSync(portFile, "utf8").split("\n").length < 2) {
  if (Date.now() > deadline) throw new Error("Edge did not open a DevTools port");
  await new Promise((r) => setTimeout(r, 100));
}
const [debugPort, browserPath] = readFileSync(portFile, "utf8").trim().split("\n");

const socket = new WebSocket(`ws://127.0.0.1:${debugPort}${browserPath}`);
await new Promise((done, fail) => {
  socket.onopen = done;
  socket.onerror = fail;
});
let nextId = 1;
const pending = new Map();
const listeners = new Set();
socket.onmessage = (message) => {
  const data = JSON.parse(message.data);
  if (data.id && pending.has(data.id)) {
    const { done, fail } = pending.get(data.id);
    pending.delete(data.id);
    if (data.error) fail(new Error(data.error.message));
    else done(data.result);
  } else for (const listener of listeners) listener(data);
};
const cdp = (method, params = {}, sessionId) =>
  new Promise((done, fail) => {
    const callId = nextId++;
    pending.set(callId, { done, fail });
    socket.send(JSON.stringify({ id: callId, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
const once = (method, sessionId) =>
  new Promise((done) => {
    const listener = (event) => {
      if (event.method === method && event.sessionId === sessionId) {
        listeners.delete(listener);
        done(event.params);
      }
    };
    listeners.add(listener);
  });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function capture(name, path, view, actions = []) {
  const lang = path.includes("lang=") ? "" : "&lang=en";
  const url = `http://127.0.0.1:${port}${path}${path.includes("?") ? "&" : "?"}mock=1${lang}`;
  const { targetId } = await cdp("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp("Target.attachToTarget", { targetId, flatten: true });
  try {
    await cdp("Page.enable", {}, sessionId);
    await cdp("Emulation.setDeviceMetricsOverride", { width: view.width, height: view.height, deviceScaleFactor: view.scale, mobile: view.mobile }, sessionId);
    if (view.mobile) await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 }, sessionId);
    const loaded = once("Page.loadEventFired", sessionId);
    await cdp("Page.navigate", { url }, sessionId);
    await loaded;
    await sleep(1200);
    for (const action of actions) {
      if (action.type === "expect") {
        const result = await cdp("Runtime.evaluate", {expression: `document.body.innerText.includes(${JSON.stringify(action.text)})`}, sessionId);
        if (!result.result.value) throw new Error("Missing " + action.text);
      }
      if (action.type === "select") {
        const result = await cdp("Runtime.evaluate", {expression: `(() => {
          const el = document.querySelector(${JSON.stringify(action.selector)});
          el.value = ${JSON.stringify(action.value)};
          el.dispatchEvent(new Event("change", {bubbles:true}));
          return el.value;
        })()`}, sessionId);
        if (result.result.value !== action.value) throw new Error("Could not select " + action.value);
      }
      if (action.type === "wait") await sleep(action.ms);
      if (action.type === "focus")
        await cdp("Runtime.evaluate", { expression: `document.querySelector(${JSON.stringify(action.selector)})?.focus()` }, sessionId);
      if (action.type === "click" && action.selector) await cdp("Runtime.evaluate", { expression: `document.querySelector(${JSON.stringify(action.selector)})?.click()` }, sessionId);
      else if (action.type === "click")
        await cdp("Runtime.evaluate", { expression: `[...document.querySelectorAll("button")].find((b) => [...b.childNodes].filter((n) => n.nodeName !== "KBD").map((n) => n.textContent).join("").trim() === ${JSON.stringify(action.text)})?.click()` }, sessionId);
      if (action.type === "text") await cdp("Input.insertText", { text: action.text }, sessionId);
      if (action.type === "key") {
        const key = { key: action.key, code: action.key, windowsVirtualKeyCode: action.key === "Enter" ? 13 : 0 };
        await cdp("Input.dispatchKeyEvent", { type: "keyDown", ...key }, sessionId);
        await cdp("Input.dispatchKeyEvent", { type: "keyUp", ...key }, sessionId);
      }
    }
    await sleep(300);
    const { data } = await cdp("Page.captureScreenshot", { format: "png" }, sessionId);
    const file = join(outDir, `${name}.png`);
    writeFileSync(file, Buffer.from(data, "base64"));
    console.log(`✓ ${name} (${view.width}x${view.height}@${view.scale}x) ${file}`);
  } catch (error) {
    console.log(`✗ ${name}: ${error.message}`);
  } finally {
    await cdp("Target.closeTarget", { targetId }).catch(() => undefined);
  }
}

try {
  for (const [name, path, view, actions] of shots) await capture(name, path, view, actions);
} finally {
  await cdp("Browser.close").catch(() => undefined);
  socket.close();
  browser.kill();
  server.close();
}
