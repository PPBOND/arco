// The real page on the host of takeover-host.mjs, and a headless browser to read it with.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

export const browserPath = [process.env.CHROME_PATH, "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "/usr/bin/google-chrome", "/usr/bin/chromium"]
  .find((path) => path && existsSync(path));

/** `window.host` is the host. `?present=60` gives the open thread that many turns, `&old=1` an older core and
 * `&again=1` a model that comes back. With `&unsure=1` the host cannot say whether anything came before, until
 * `host.failures` is emptied. */
const setUp = `
  import { createHost, socketFor } from "/scripts/takeover-host.mjs";
  const query = new URLSearchParams(location.search);
  window.host = createHost({ present: Number(query.get("present") ?? 14), ranged: !query.has("old"), again: query.has("again") });
  if (query.has("unsure")) window.host.fail("conversations.activeMember", "internal", "The ledger broke", 99);
  window.WebSocket = socketFor(window.host);
`;

/** The relay page on the same host. Its worker, which holds the connection, is a stand-in. */
const setUpRelay = `
  import { createHost, ids } from "/scripts/takeover-host.mjs";
  const query = new URLSearchParams(location.search);
  const host = window.host = createHost({ present: Number(query.get("present") ?? 14), ranged: !query.has("old"), again: query.has("again") });
  if (query.has("unsure")) host.fail("conversations.activeMember", "busy", "The ledger broke", 99);
  const { answer } = host;
  host.answer = async (method, params) => {
    if (method === "projects.list") return { projects: [{ name: "sample", path: "/work/sample", exists: true, hidden: false }] };
    const result = await answer(method, params);
    if (method === "app.hello") return { ...result, remoteClient: true, relayActionsV1: true };
    if (method === "threads.open") return { ...result, incarnation: "one", pendingActions: [] };
    if (method === "threads.relayActions") return { incarnation: "one", pendingActions: [] };
    return result;
  };
  window.Worker = class {
    postMessage({ type, id, request, epoch }) {
      const post = (type, value) => setTimeout(() => this.onmessage({ data: { type, value, epoch } }), 0);
      if (type === "init") { post("ready", null); post("hosts", [{ id: "one", origin: "https://relay.test", name: "Sample host" }]); }
      if (type === "open") {
        host.emit = (event) => post("rpc", structuredClone(event));
        post("verified", { id, device: "device" });
      }
      if (type === "rpc") host.answer(request.method, request.params).then((result) => post("rpc", structuredClone({ id: request.id, result })),
        ({ code }) => post("rpc", { id: request.id, error: { code: code ?? "internal" } }));
    }
  };
`;

export async function servePage(root = fileURLToPath(new URL("..", import.meta.url))) {
  const vite = await createServer({
    root, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, ws: false, proxy: {} },
    plugins: [{
      name: "takeover-host",
      transformIndexHtml: (_, { path }) => [{ tag: "script", attrs: { type: "module" }, children: path.includes("relay") ? setUpRelay : setUp, injectTo: "head-prepend" }],
      configureServer(server) {
        server.middlewares.use("/api/auth/session", (_, response) => {
          response.setHeader("content-type", "application/json");
          response.end(JSON.stringify({ authenticated: true, remoteClient: false }));
        });
      },
    }],
  });
  await vite.listen();
  return { url: `http://127.0.0.1:${vite.httpServer.address().port}`, close: () => vite.close() };
}

export async function openBrowser() {
  const profile = mkdtempSync(join(tmpdir(), "arco-takeover-"));
  const child = spawn(browserPath, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
    "--disable-extensions", "--disable-sync", ...(process.platform === "linux" ? ["--no-sandbox"] : []), "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  const port = await new Promise((done, fail) => {
    let said = "";
    child.stderr.on("data", (data) => {
      const found = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(said += data);
      if (found) done(found[1]);
    });
    child.once("exit", () => fail(new Error(`The browser ended: ${said}`)));
  });
  const target = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find(({ type }) => type === "page");
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((done) => socket.addEventListener("open", done, { once: true }));
  const pending = new Map();
  const errors = [];
  let calls = 0;
  socket.addEventListener("message", ({ data }) => {
    const message = JSON.parse(data);
    if (message.id) pending.get(message.id)?.(message);
    else if (message.method === "Runtime.exceptionThrown") errors.push(message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text);
  });
  const send = (method, params = {}) => new Promise((done, fail) => {
    const id = ++calls;
    pending.set(id, ({ error, result }) => { pending.delete(id); if (error) fail(new Error(`${method}: ${error.message}`)); else done(result); });
    socket.send(JSON.stringify({ id, method, params }));
  });
  await send("Page.enable");
  await send("Runtime.enable");
  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };
  const page = {
    send, evaluate, errors,
    async size(width, height, mobile = false) { await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile }); },
    async until(expression, what = expression) {
      for (let n = 0; n < 300; n++) {
        if (await evaluate(`!!(${expression})`)) return;
        await delay(50);
      }
      throw new Error(`never came: ${what}\n${await evaluate("document.body.innerText.slice(0, 1500)")}`);
    },
    /** Lets the page draw what it has. */
    settle: () => evaluate("new Promise((done) => setTimeout(() => requestAnimationFrame(() => requestAnimationFrame(done)), 150))"),
    /** Turns the wheel over the conversation. */
    async wheel(deltaY, over = "[data-timeline]") {
      const { x, y } = await evaluate(`(() => { const box = document.querySelector(${JSON.stringify(over)}).getBoundingClientRect(); return { x: box.x + box.width / 2, y: box.y + box.height / 2 }; })()`);
      await send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY });
    },
    async screenshot() { return Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"); },
    async close() {
      await send("Browser.close").catch(() => undefined);
      await Promise.race([new Promise((done) => child.once("exit", done)), delay(3000)]);
      child.kill();
      for (let n = 0; n < 20 && existsSync(profile); n++) {
        try { rmSync(profile, { recursive: true, force: true }); } catch { await delay(200); }
      }
    },
  };
  return page;
}
