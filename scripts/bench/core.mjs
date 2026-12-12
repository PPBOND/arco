import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createReadStream, existsSync, mkdtempSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { arch, availableParallelism, cpus, platform, release, tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { catalogMatch, corpus, createFixture, earlyMatch, fullTerminalOutput, textMatch } from "./fixture.mjs";

const arguments_ = process.argv.slice(2);
const indexOnly = arguments_.includes("--index-only");
const [baseline, candidate, output, ...extra] = arguments_.filter((arg) => arg !== "--index-only");
if (!baseline || !candidate || extra.length || baseline === "--help") {
  console.error("Usage: node scripts/bench/core.mjs BASELINE_CLI CANDIDATE_CLI [REPORT.json] [--index-only]");
  process.exit(baseline === "--help" ? 0 : 2);
}
if (output && existsSync(output)) throw new Error("Report already exists: " + output);

const rounds = [["baseline", "candidate"], ["candidate", "baseline"]];
const repeats = 12;
const startedOn = new Date().toISOString();
const invoke = promisify(execFile);
const temporary = realpathSync(tmpdir());
const root = mkdtempSync(join(temporary, "arco-bench-"));
const executables = { baseline: resolve(baseline), candidate: resolve(candidate) };
const samples = [];
const builds = {};
const indexes = [];

async function hash(path) {
  const digest = createHash("sha256");
  for await (const bytes of createReadStream(path)) digest.update(bytes);
  return digest.digest("hex");
}

async function waitFor(check, label, timeout = 15_000) {
  const end = performance.now() + timeout;
  do {
    const value = await check();
    if (value) return value;
    await sleep(20);
  } while (performance.now() < end);
  throw new Error(label + " timed out");
}

async function withCore(executable, fixture, body) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
    !/^(ARCO_|CODEX_|CLAUDE_|ANTHROPIC_|OPENAI_|NODE_OPTIONS$)/i.test(key)));
  Object.assign(env, {
    HOME: fixture.profile, USERPROFILE: fixture.profile, CODEX_HOME: fixture.native,
    APPDATA: join(fixture.profile, "appdata"), LOCALAPPDATA: join(fixture.profile, "localappdata"),
    XDG_DATA_HOME: join(fixture.profile, "xdg-data"), XDG_CONFIG_HOME: join(fixture.profile, "xdg-config"),
    ARCO_HOME: fixture.data, PATH: dirname(process.execPath),
  });
  const started = performance.now();
  const child = spawn(executable, ["serve", "--port", "0"], {
    env, stdio: ["ignore", "pipe", "ignore"], windowsHide: true,
  });
  const lines = createInterface({ input: child.stdout });
  let launch;
  let launchError;
  let socket;
  lines.on("line", (line) => {
    if (line.startsWith("http://127.0.0.1:") && URL.canParse(line)) launch = new URL(line);
  });
  child.on("error", (error) => { launchError = error; });
  const exited = new Promise((done) => {
    child.once("exit", done);
    child.once("error", done);
  });
  try {
    const address = await waitFor(() => {
      if (launchError) throw launchError;
      assert(child.exitCode === null, "Fixture server stopped");
      return launch;
    }, "Core listener");
    const origin = address.origin;
    const health = await waitFor(async () => {
      const response = await fetch(origin + "/api/health", { signal: AbortSignal.timeout(750) }).catch(() => null);
      return response?.ok && response.json();
    }, "Core health check");
    const healthMs = performance.now() - started;
    const token = new URLSearchParams(address.hash.slice(1)).get("token");
    assert(token, "Fixture did not supply a loopback token");
    const authentication = await fetch(origin + "/api/auth/local", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ token }), signal: AbortSignal.timeout(8000),
    });
    assert.equal(authentication.status, 200);
    const { session } = await authentication.json();
    socket = new WebSocket(origin.replace("http:", "ws:") + "/api/ws");
    const pending = new Map();
    const events = [];
    let requestId = 0;
    let protocolError;
    socket.addEventListener("message", ({ data }) => {
      const arrived = performance.now();
      let message;
      try {
        message = JSON.parse(data);
        assert(message && typeof message === "object" && !Array.isArray(message));
      } catch {
        protocolError = new Error("Core sent an invalid WebSocket response");
        for (const request of pending.values()) request.fail(protocolError);
        return;
      }
      const completed = performance.now();
      const request = pending.get(message.id);
      if (request) {
        request.finish({
          result: message.result, error: message.error,
          ms: completed - request.started, parseMs: completed - arrived, bytes: Buffer.byteLength(data),
        });
      } else if (message.event === "index.progress" || message.event === "thread.event") {
        events.push({ at: arrived, event: message.event, data: message.data });
      }
    });
    await once(socket, "open", { signal: AbortSignal.timeout(8000) });

    async function rpc(method, params = {}) {
      if (protocolError) throw protocolError;
      const id = ++requestId;
      const frame = JSON.stringify({ id, method, params });
      const response = await new Promise((finish, fail) => {
        const timer = setTimeout(() => fail(new Error(method + " timed out")), 10_000);
        pending.set(id, {
          started: performance.now(),
          finish: (value) => { clearTimeout(timer); finish(value); },
          fail: (error) => { clearTimeout(timer); fail(error); },
        });
        try {
          socket.send(frame);
        } catch (error) {
          clearTimeout(timer);
          fail(error);
        }
      }).finally(() => pending.delete(id));
      assert(!response.error, method + " returned " + (response.error?.code ?? "an error"));
      return response;
    }
    await rpc("app.hello", { session, clientName: "arco-benchmark", protocolVersion: 1 });
    return await body({ rpc, events, started, healthMs, version: health.version, pid: child.pid });
  } finally {
    socket?.close();
    lines.close();
    if (child.pid && child.exitCode === null && child.signalCode === null) child.kill();
    await exited;
  }
}

const pwshAlias = join(process.env.LOCALAPPDATA ?? "", "Microsoft", "WindowsApps", "Microsoft.PowerShell_8wekyb3d8bbwe", "pwsh.exe");
const pwsh = existsSync(pwshAlias) ? pwshAlias : "pwsh.exe";

async function windowsUsage(pid) {
  const { stdout } = await invoke(pwsh, ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
    "$ErrorActionPreference='Stop'; if ($PSVersionTable.PSVersion.Major -ne 7) { throw 'PowerShell 7 required' }; " +
    "$p=Get-Process -Id " + pid + "; [pscustomobject]@{cpu=$p.CPU;working=$p.WorkingSet64} | ConvertTo-Json -Compress",
  ], { windowsHide: true, timeout: 5000 });
  return JSON.parse(stdout);
}

async function run(executable, mode, round) {
  const fixture = createFixture(join(root, mode + "-" + round));
  const { ids } = fixture;
  const measure = (scenario, sample, unit = "ms") => {
    const { ms: value, parseMs, bytes } = typeof sample === "number" ? { ms: sample } : sample;
    samples.push({ mode, round, scenario, unit, value, parseMs, bytes });
    return typeof sample === "number" ? sample : sample.result;
  };
  const listed = (rpc) => waitFor(async () => {
    const response = await rpc("threads.list", { limit: 25 });
    return response.result.threads.some((row) => row.id === ids.heavy) && response;
  }, "Initial session catalog");
  const open = (rpc, kind, defer = true) =>
    rpc("threads.open", { threadId: ids[kind], limit: 200, deferTerminalOutput: defer });
  const page = (rpc, snapshot, before, limit, defer = true) => rpc("threads.items", {
    threadId: ids.heavy, before, limit, snapshotSeq: snapshot.seq, deferTerminalOutput: defer,
  });

  await withCore(executable, fixture, async ({ rpc, events, started, healthMs, version }) => {
    builds[mode].version = version;
    measure("cold.startup", healthMs);
    await listed(rpc);
    measure("cold.catalog-ready", performance.now() - started);
    if (!indexOnly) {
      const first = measure("cold.open-heavy", await open(rpc, "heavy"));
      assert.equal(first.items.length, 200);
    }
    let cursor = 0;
    const indexed = await waitFor(() => {
      while (cursor < events.length) {
        const row = events[cursor++];
        if (row.event === "index.progress" && row.data.agentId === "codex" && row.data.done) return row.at;
      }
      return false;
    }, "Initial history index completion event", 35_000);
    measure("cold.index-ready", indexed - started);
    const paths = ["index-v7.db", "index-v6.db", "index.db"].map((name) => join(fixture.data, name)).filter(existsSync);
    assert.equal(paths.length, 1);
    const indexReader = new DatabaseSync(paths[0], { readOnly: true });
    try {
      assert.equal(indexReader.prepare("SELECT count(*) AS n FROM threads WHERE agent='codex' AND indexed IS NOT NULL AND indexed IS mark").get().n,
        corpus.sessions, "A completion event must leave every fixture transcript indexed");
    } finally {
      indexReader.close();
    }
  });

  await withCore(executable, fixture, async ({ rpc, events, started, healthMs, pid }) => {
    measure("restart.startup", healthMs);
    await listed(rpc);
    measure("restart.catalog-ready", performance.now() - started);

    if (indexOnly) {
      for (let index = 0; index < repeats; index++) {
        for (const [suffix, query, threadId] of [["title", catalogMatch, ids.catalog], ["body", textMatch, ids.text]]) {
          const result = measure("global-search." + suffix, await rpc("search.threads", { query, limit: 20 }));
          const hit = result.hits.find((hit) => hit.thread.id === threadId);
          assert(hit, "Index search must return the source thread");
          if (suffix === "body") assert(hit.itemId, "Body search must retain its message target");
        }
        assert.equal(measure("list.page", await rpc("threads.list", { limit: 100 })).threads.length, 100);
      }
      return;
    }

    for (const kind of ["small", "text", "heavy"]) await open(rpc, kind);
    for (let index = 0; index < repeats; index++) {
      for (const kind of ["small", "text", "heavy"]) {
        const result = measure("open." + kind, await open(rpc, kind));
        assert.equal(result.items.at(-1).text, "Tail " + kind);
      }
      const snapshot = measure("open.heavy-full", await open(rpc, "heavy", false));
      const before = snapshot.items[0].ordinal;
      for (const limit of [200, 1000]) {
        const result = measure("page." + limit, await page(rpc, snapshot, before, limit));
        assert.equal(result.items.length, limit);
        assert(result.items.at(-1).ordinal < before);
      }
      const found = measure("find.early", await rpc("threads.find", { threadId: ids.heavy, query: earlyMatch }));
      assert.equal(found.matches[0]?.ordinal, 80);
      const missed = measure("find.miss", await rpc("threads.find", { threadId: ids.heavy, query: "arcobenchneverexists" }));
      assert.equal(missed.matches.length, 0);
      for (const [suffix, query, threadId] of [["title", catalogMatch, ids.catalog], ["body", textMatch, ids.text]]) {
        const hits = measure("global-search." + suffix, await rpc("search.threads", { query, limit: 20 }));
        assert(hits.hits.some((hit) => hit.thread.id === threadId));
      }
      const list = measure("list.page", await rpc("threads.list", { limit: 100 }));
      assert.equal(list.threads.length, 100);
    }

    const snapshot = await open(rpc, "heavy").then((row) => row.result);
    const oldest = snapshot.items[0].ordinal;
    let before = oldest;
    let batchMs = 0;
    for (let step = 0; step < 8; step++) {
      const response = await page(rpc, snapshot, before, 200);
      batchMs += response.ms;
      const loaded = measure("page.sequential", response);
      assert(loaded.items.at(-1).ordinal < before);
      before = loaded.items[0].ordinal;
    }
    measure("page.sequential-total", batchMs);
    assert(before < oldest);
    const tool = snapshot.items.find((row) => row.type === "tool_call" && row.content.some((block) => block.type === "terminal"));
    assert(tool, "Fixture must contain a terminal item");
    const full = measure("tool.expand", await page(rpc, snapshot, tool.ordinal + 1, 1, false));
    assert.equal(full.items[0].id, tool.id);
    assert.equal(full.items[0].content.find((block) => block.type === "terminal").output, fullTerminalOutput(tool.ordinal));

    if (platform() === "win32") {
      const beforeIdle = await windowsUsage(pid);
      const idleStart = performance.now();
      await sleep(1000);
      const afterIdle = await windowsUsage(pid);
      measure("idle.core-cpu", (afterIdle.cpu - beforeIdle.cpu) * 1000 / (performance.now() - idleStart) * 100, "%");
      measure("idle.core-working-set", afterIdle.working / (1024 * 1024), "MiB");
    }

    const indexFiles = ["index-v7.db", "index-v6.db", "index.db"].map((name) => join(fixture.data, name)).filter(existsSync);
    assert.equal(indexFiles.length, 1, "Fresh fixture must have one active index generation");
    const blocker = new DatabaseSync(indexFiles[0]);
    try {
      blocker.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      const title = "Benchmark while indexing";
      const writer = rpc("threads.update", { threadId: ids.stream, title });
      await sleep(100);
      const reader = open(rpc, "small");
      await sleep(500);
      blocker.exec("ROLLBACK");
      const read = measure("contention.open-during-write", await reader);
      assert.equal(read.items.at(-1).text, "Tail small");
      assert.equal((await writer).result.thread.title, title);
    } finally {
      blocker.close();
    }

    await open(rpc, "stream");
    for (const burst of [false, true]) {
      const began = performance.now();
      let cursor = events.length;
      const streamName = burst ? "stream.with-history-traffic" : "stream.normal";
      measure(streamName + ".send", await rpc("threads.send", {
        threadId: ids.stream, content: [{ type: "text", text: burst ? "burst" : "normal" }],
      }));
      if (burst) {
        for (let count = 0; count < repeats; count++) {
          const [ping, loaded] = await Promise.all([rpc("app.ping"), open(rpc, "heavy")]);
          measure("mixed.ping", ping);
          measure("mixed.open-heavy", loaded);
          await sleep(15);
        }
      }
      const chunks = [];
      let complete = false;
      await waitFor(() => {
        while (cursor < events.length) {
          const row = events[cursor++];
          if (row.event !== "thread.event" || row.data.threadId !== ids.stream) continue;
          const event = row.data.event;
          if (event.type === "text_delta") chunks.push(row);
          if (event.type === "item_added" && event.item.type === "turn_end") complete = true;
        }
        return complete && chunks.at(-1)?.data.event.delta.includes("benchmark-stream-end");
      }, "Fake stream completion", 10_000);
      measure(streamName + ".first-text", chunks[0].at - began);
      measure(streamName + ".last-text", chunks.at(-1).at - began);
      for (let index = 1; index < chunks.length; index++) {
        measure(streamName + ".gap", chunks[index].at - chunks[index - 1].at);
      }
    }
  });
  const paths = ["index-v7.db", "index-v6.db", "index.db"].map((name) => join(fixture.data, name)).filter(existsSync);
  assert.equal(paths.length, 1, "Fixture must contain one active index generation");
  const database = new DatabaseSync(paths[0], { readOnly: true });
  try {
    const files = [paths[0], paths[0] + "-wal", paths[0] + "-shm"].filter(existsSync)
      .map((path) => ({ name: basename(path), bytes: statSync(path).size }));
    const markColumn = database.prepare("SELECT count(*) AS n FROM pragma_table_info('message_items') WHERE name='mark'").get().n;
    const stats = {
      mode, round, files, totalBytes: files.reduce((sum, file) => sum + file.bytes, 0),
      threads: database.prepare("SELECT count(*) AS n FROM threads").get().n,
      messages: database.prepare("SELECT count(*) AS n FROM message_items").get().n,
      threadMarks: database.prepare("SELECT sum(length(mark)) AS nativeCharacters, max(length(mark)) AS maxNativeCharacters, sum(length(indexed)) AS indexedCharacters FROM threads").get(),
      repeatedMessageMarkCharacters: markColumn ? database.prepare("SELECT coalesce(sum(length(mark)),0) AS n FROM message_items").get().n : 0,
      metadataEngine: process.versions.sqlite,
    };
    indexes.push(stats);
    measure("index.total-size", stats.totalBytes, "bytes");
    measure("index.repeated-message-marks", stats.repeatedMessageMarkCharacters, "characters");
  } finally {
    database.close();
  }
}

function summarize(records) {
  const sorted = records.map(({ value }) => value).sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  const median = (sorted[middle] + sorted[Math.floor((sorted.length - 1) / 2)]) / 2;
  return {
    count: sorted.length,
    p50: median,
    p95: sorted[Math.ceil(sorted.length * 0.95) - 1],
    max: sorted.at(-1),
    ...(records[0]?.bytes === undefined ? {} : {
      bytes: summarize(records.map((row) => ({ value: row.bytes }))).p50,
      decodeMs: summarize(records.map((row) => ({ value: row.parseMs }))).p50,
    }),
  };
}

try {
  for (const [mode, executable] of Object.entries(executables)) {
    builds[mode] = { path: executable, sha256: await hash(executable) };
  }
  for (const [index, order] of rounds.entries()) {
    for (const mode of order) {
      console.error("Round " + (index + 1) + " · " + mode);
      await run(executables[mode], mode, index + 1);
    }
  }

  const comparison = Map.groupBy(samples, (row) => row.scenario);
  const metrics = [...comparison].map(([scenario, rows]) => {
    const byMode = Map.groupBy(rows, (row) => row.mode);
    const perRound = rounds.map((_, index) => Object.fromEntries([...byMode].map(([mode, recorded]) => [
      mode, summarize(recorded.filter((row) => row.round === index + 1)),
    ])));
    const before = summarize(byMode.get("baseline"));
    const after = summarize(byMode.get("candidate"));
    return {
      scenario, unit: rows[0].unit, baseline: before, candidate: after, perRound,
      deltaP50Percent: before.p50 > 0 ? (after.p50 / before.p50 - 1) * 100 : null,
    };
  });
  const report = {
    format: 1, startedOn,
    platform: platform(), arch: arch(), os: release(), node: process.version,
    cpu: cpus()[0]?.model, availableParallelism: availableParallelism(),
    builds, corpus, rounds, repeats, indexOnly, indexes, metrics, samples,
  };
  console.table(metrics.map(({ scenario, unit, baseline, candidate, deltaP50Percent }) => ({
    scenario, unit, samples: baseline.count,
    p50Base: baseline.p50.toFixed(2), p50Candidate: candidate.p50.toFixed(2),
    p95Base: baseline.p95.toFixed(2), p95Candidate: candidate.p95.toFixed(2),
    p50Delta: deltaP50Percent === null ? "—" : deltaP50Percent.toFixed(1) + "%",
  })));
  if (output) writeFileSync(output, JSON.stringify(report, null, 2) + "\n", { flag: "wx" });
} finally {
  const actual = realpathSync(root);
  assert.equal(dirname(actual), temporary);
  assert(basename(actual).startsWith("arco-bench-"));
  rmSync(actual, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
}
