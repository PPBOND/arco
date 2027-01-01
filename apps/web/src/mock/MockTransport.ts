import type { HarnessInfo } from "~/api/bindings/HarnessInfo";
import type { SignIn } from "~/api/bindings/SignIn";
import { MockWorkflows } from "./workflows";
import type {
  AgentInfo,
  ContentBlock,
  GitReviewResult,
  Item,
  ItemOf,
  Project,
  QueuedMessage,
  RawEntry,
  ReviewNote,
  ServerEvent,
  ThreadEvent,
  ThreadSummary,
  VoiceModelInfo,
  VoiceStatus,
} from "~/api/types";
import {
  type AuthApi,
  type ConnectionStatus,
  type Method,
  type Params,
  type Result,
  RpcFailure,
  type StatusListener,
  THREAD_LOOKUP_LIMIT,
  type Transport,
} from "~/api/protocol";
import {
  HOME,
  type MockThread,
  agentOptions,
  agents as agentFixtures, harnesses as harnessFixtures,
  buildThreads,
  fileTree,
  projectFiles,
  projects as projectFixtures,
  remote as remoteFixture,
  settings as settingsFixture,
} from "./fixtures";
import { mockGitBlame, mockGitCommit, mockGitCommitDiff, mockGitLog } from "./git";
import { hasUnseenFailure, tellsUser } from "~/lib/sidebarPlaces";

const MOCK_GIT_FILES = [
  { path: "apps/web/src/components/RawLogPanel.tsx", status: "modified", additions: 14, deletions: 3 },
  { path: "apps/web/src/components/drawer/ChangesPanel.tsx", status: "untracked", additions: null, deletions: null },
  { path: "docs/screenshot.png", status: "added", additions: null, deletions: null },
].map((file) => ({ ...file, oldPath: null }));

const MOCK_DIFF = `diff --git a/apps/web/src/components/RawLogPanel.tsx b/apps/web/src/components/RawLogPanel.tsx
--- a/apps/web/src/components/RawLogPanel.tsx
+++ b/apps/web/src/components/RawLogPanel.tsx
@@ -1,5 +1,7 @@
 import { CopyIcon, RefreshCwIcon, XIcon } from "lucide-react";
-import { memo, useEffect, useState } from "react";
+import { memo, useCallback, useEffect, useRef, useState } from "react";
 import { client } from "~/api/client";
+import type { RawEntry } from "~/api/types";
+import { useT } from "~/i18n";
 import { clockTime } from "~/lib/format";
`;

const MOCK_NEW_FILE = `export function ChangesPanel() {
  return null;
}
`;

type Run = { turnId: string; cancelled: boolean; resolveRequest?: (optionId: string) => void };

const MOCK_VOICE_MODELS: Omit<VoiceModelInfo, "installed" | "installedBytes" | "active">[] = [
  { id: "sense-voice", name: "SenseVoice-Small + Punctuation", description: "", downloadBytes: 227_720_639, nativePunctuation: false },
  { id: "qwen3-asr", name: "Qwen3-ASR 0.6B (int8)", description: "", downloadBytes: 878_702_423, nativePunctuation: true },
  { id: "funasr-nano", name: "Fun-ASR-Nano (int8)", description: "", downloadBytes: 841_730_611, nativePunctuation: true },
];

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function mergePatch(target: unknown, patch: unknown): unknown {
  if (patch === null || typeof patch !== "object" || Array.isArray(patch)) return patch;
  const out: Record<string, unknown> =
    target && typeof target === "object" && !Array.isArray(target) ? { ...(target as Record<string, unknown>) } : {};
  for (const [key, value] of Object.entries(patch as Record<string, unknown>)) {
    if (value === null) delete out[key];
    else out[key] = mergePatch(out[key], value);
  }
  return out;
}

function textOf(item: Item): string {
  switch (item.type) {
    case "user_message":
      return item.content.map((block) => (block.type === "text" ? block.text : "")).join(" ");
    case "agent_message":
    case "reasoning":
      return item.text;
    default:
      return "";
  }
}

/** Pages leave out what an MCP tool returned at length. `threads.items` with a limit of 1 reads it. */
function withoutLongResult(item: Item): Item {
  if (item.type !== "tool_call" || item.kind !== "mcp") return item;
  const length = item.content.reduce((sum, block) => sum + (block.type === "text" ? block.text.length : 0), 0);
  if (length <= 4096) return item;
  return { ...item, output: null, content: [{ type: "terminal", command: null, cwd: null, output: "", outputDeferred: true, exitCode: null }] };
}

const remoteClient = new URLSearchParams(location.search).has("remote");
/** With `?remote`, a host whose Arco keeps its settings and programs to its own desktop. */
const older = remoteClient && new URLSearchParams(location.search).has("older");
/** `?setup` starts with remote access off, on a tailnet without HTTPS certificates. */
const tailscaleSetup = new URLSearchParams(location.search).has("setup");
/** Every agent leaves a process running, so deleting or editing a conversation asks first. */
const leftover = new URLSearchParams(location.search).has("leftover");

/** A drawing for any image path, no larger than the size it is asked for. */
async function mockImage(path: string, edge?: number): Promise<{ base64: string; fullSize?: [number, number] }> {
  const wide = /wide/.test(path);
  const [width, height] = wide ? [2048, 420] : [1536, 1024];
  const scale = Math.min(1, (edge ?? Infinity) / width);
  const canvas = new OffscreenCanvas(Math.round(width * scale), Math.round(height * scale));
  const ink = canvas.getContext("2d")!;
  ink.scale(scale, scale);
  const hue = [...path].reduce((sum, letter) => (sum * 31 + letter.charCodeAt(0)) % 360, 7);
  const sky = ink.createLinearGradient(0, 0, width, height);
  sky.addColorStop(0, `hsl(${hue} 70% 72%)`);
  sky.addColorStop(1, `hsl(${(hue + 70) % 360} 60% 40%)`);
  ink.fillStyle = sky;
  ink.fillRect(0, 0, width, height);
  ink.fillStyle = `hsl(${(hue + 180) % 360} 80% 88%)`;
  ink.beginPath();
  ink.arc(width * 0.68, height * 0.36, height * 0.17, 0, Math.PI * 2);
  ink.fill();
  ink.fillStyle = `hsl(${hue} 45% 22%)`;
  ink.beginPath();
  ink.moveTo(0, height);
  ink.lineTo(width * 0.3, height * 0.42);
  ink.lineTo(width * 0.52, height * 0.76);
  ink.lineTo(width * 0.7, height * 0.55);
  ink.lineTo(width, height);
  ink.fill();
  const bytes = new Uint8Array(await (await canvas.convertToBlob({ type: "image/png" })).arrayBuffer());
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return { base64: btoa(binary), ...(scale < 1 ? { fullSize: [width, height] } : {}) };
}
/** Agents that report options only from a live session, like ACP agents without a cache. */
const SESSION_OPTIONS = new Set(["devin"]);

function escapeHtml(text: string) {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** Codex-like dependency: the small model has fewer reasoning levels. */
function withSelection(options: { options: Result<"agents.options">["options"]; commands: Result<"agents.options">["commands"] }, selected: Record<string, string>) {
  const model = selected.model;
  const result = structuredClone(options);
  for (const option of result.options) {
    if (selected[option.id]) option.currentValue = selected[option.id]!;
    if (option.category === "thought_level" && model?.includes("mini")) {
      option.choices = option.choices.filter((choice) => choice.value === "low" || choice.value === "medium");
      if (!option.choices.some((choice) => choice.value === option.currentValue)) option.currentValue = "medium";
    }
  }
  return result;
}

const LIVE_USAGE = { input: 14_200, cachedInput: 9_800, output: 420, reasoning: 120, contextUsed: 14_620, contextWindow: 272_000 };

/** What a turn that fails says. */
const LIMIT = "The usage limit is reached. It resets at 20:00.";

/** The whole Arco protocol, in the browser, over fixtures. */
export class MockTransport implements Transport {
  private eventListeners = new Set<(event: ServerEvent) => void>();
  private statusListeners = new Set<StatusListener>();
  private current: ConnectionStatus = "closed";
  private threads = new Map<string, MockThread>();
  private deletedThreads = new Map<string, MockThread>();
  private seq = new Map<string, number>();
  private opened = new Set<string>();
  private agents: AgentInfo[] = structuredClone(agentFixtures);
  private harnesses = structuredClone(harnessFixtures);
  private signIns = new Map<string, SignIn>();
  private projects: Project[] = structuredClone(projectFixtures);
  private settings = structuredClone(settingsFixture);
  private remote = structuredClone(
    tailscaleSetup
      ? { ...remoteFixture, enabled: false, tailscale: { ...remoteFixture.tailscale, httpsReady: false, serveUrl: null } }
      : remoteFixture,
  );
  private nextOrdinal = new Map<string, number>();
  private runs = new Map<string, Run>();
  private queues = new Map<string, QueuedMessage[]>();
  /** Conversations that were stopped. What the user queued there follows their next message. */
  private rests = new Set<string>();
  private counter = 0;
  private voiceInstalled = new Set<string>();
  private prepared = new Set<string>();
  private prefs: unknown = null;
  private reviews = new Map<string, ReviewNote[]>();

  private reviewKey(cwd: string, path: string, git: boolean) {
    return JSON.stringify([cwd, path, git]);
  }

  constructor() {
    for (const thread of buildThreads()) this.threads.set(thread.summary.id, thread);
    this.refreshProjectCounts();
  }

  start() {
    this.current = "connecting";
    for (const listener of this.statusListeners) listener("connecting", { info: null, reconnected: false });
    setTimeout(() => {
      this.current = "open";
      const info = this.handlers["app.hello"]({ clientName: "arco-web", protocolVersion: 1 }) as Result<"app.hello">;
      for (const listener of this.statusListeners) listener("open", { info, reconnected: false });
    }, 20);
  }

  status() {
    return this.current;
  }

  onEvent(listener: (event: ServerEvent) => void) {
    this.eventListeners.add(listener);
    return () => {
      this.eventListeners.delete(listener);
    };
  }

  onStatus(listener: StatusListener) {
    this.statusListeners.add(listener);
    return () => {
      this.statusListeners.delete(listener);
    };
  }

  async request<M extends Method>(method: M, params: Params<M>): Promise<Result<M>> {
    await sleep(10 + Math.random() * 40);
    const handler = this.handlers[method] as unknown as ((params: Params<M>) => Result<M> | Promise<Result<M>>) | undefined;
    if (!handler) throw new RpcFailure("bad_request", `Unknown method ${method}`);
    return structuredClone(await handler(structuredClone(params)));
  }

  private emit(event: ServerEvent) {
    const copy = structuredClone(event);
    for (const listener of this.eventListeners) listener(copy);
  }

  private threadEvent(threadId: string, event: ThreadEvent) {
    const seq = (this.seq.get(threadId) ?? 0) + 1;
    this.seq.set(threadId, seq);
    if (this.opened.has(threadId)) this.emit({ event: "thread.event", data: { threadId, seq, event } });
  }

  private thread(threadId: string) {
    const thread = this.threads.get(threadId);
    if (!thread) throw new RpcFailure("not_found", `No thread ${threadId}`);
    return thread;
  }

  private refreshProjectCounts() {
    for (const project of this.projects) {
      const threads = [...this.threads.values()].filter((t) => t.summary.cwd === project.path && !t.summary.parent);
      project.threadCount = threads.length;
      project.lastActivityAt = threads.reduce<number | null>((max, t) => Math.max(max ?? 0, t.summary.updatedAt), null);
      const roots = threads.filter((t) => !t.summary.internal);
      project.rootThreadCount = roots.length;
      project.lastRootActivityAt = roots.reduce<number | null>((max, t) => Math.max(max ?? 0, t.summary.updatedAt), null);
    }
  }

  private updateSummary(thread: MockThread, patch: Partial<ThreadSummary>) {
    Object.assign(thread.summary, patch, { updatedAt: Date.now() });
    this.threadEvent(thread.summary.id, { type: "summary", thread: thread.summary });
    this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
  }

  private ordinal(thread: MockThread) {
    const next = (this.nextOrdinal.get(thread.summary.id) ?? thread.items.at(-1)?.ordinal ?? 0) + 1;
    this.nextOrdinal.set(thread.summary.id, next);
    return next;
  }

  private addItem<T extends Item>(thread: MockThread, item: T) {
    thread.items.push(item);
    this.threadEvent(thread.summary.id, { type: "item_added", item });
    return item;
  }

  private updateItem(thread: MockThread, item: Item) {
    const index = thread.items.findIndex((existing) => existing.id === item.id);
    if (index >= 0) thread.items[index] = item;
    this.threadEvent(thread.summary.id, { type: "item_updated", item });
  }

  private raw(thread: MockThread, direction: RawEntry["direction"], text: string) {
    thread.raw.push({ ts: Date.now(), direction, text });
  }

  private base(thread: MockThread, turnId: string) {
    return { id: `live-${++this.counter}`, ordinal: this.ordinal(thread), ts: Date.now(), turnId };
  }

  private async stream(thread: MockThread, item: ItemOf<"agent_message"> | ItemOf<"reasoning">, text: string, run: Run) {
    for (const word of text.split(/(?<=\s)/)) {
      if (run.cancelled) break;
      await sleep(18 + Math.random() * 30);
      item.text += word;
      this.threadEvent(thread.summary.id, { type: "text_delta", itemId: item.id, delta: word });
    }
    item.streaming = false;
    this.updateItem(thread, { ...item });
    this.raw(thread, "received", JSON.stringify({ method: "item/completed", params: { item: { type: item.type, text: item.text } } }));
  }

  private setQueue(threadId: string, messages: QueuedMessage[]) {
    if (messages.length) this.queues.set(threadId, messages);
    else {
      this.queues.delete(threadId);
      this.rests.delete(threadId);
    }
    this.threadEvent(threadId, { type: "queue", messages });
  }

  private drainQueue(thread: MockThread) {
    const [next, ...rest] = this.queues.get(thread.summary.id) ?? [];
    if (!next || this.rests.has(thread.summary.id)) return;
    this.setQueue(thread.summary.id, rest);
    void this.runTurn(thread, next.content);
  }

  private canSteer(thread: MockThread) {
    return thread.summary.status === "running" && this.agents.some((agent) =>
      agent.id === thread.summary.agentId && agent.capabilities.midTurnInput);
  }

  private async runTurn(thread: MockThread, content: ContentBlock[]) {
    const turnId = `turn-${++this.counter}`;
    const run: Run = { turnId, cancelled: false };
    this.runs.set(thread.summary.id, run);
    const started = Date.now();
    const prompt = content
      .map((block) => (block.type === "text" ? block.text : block.type === "file" ? `@${block.path}` : "[image]"))
      .join(" ");
    this.raw(thread, "sent", JSON.stringify({ method: "turn/start", params: { threadId: thread.summary.nativeId, input: content } }));
    this.addItem(thread, { ...this.base(thread, turnId), type: "user_message", content });
    this.updateSummary(thread, { status: "running", live: true, preview: prompt.slice(0, 80), lastTurn: undefined, unseenFailureId: null });

    const finish = (stopReason: ItemOf<"turn_end">["stopReason"]) => {
      this.addItem(thread, { ...this.base(thread, turnId), type: "turn_end", stopReason, durationMs: Date.now() - started, usage: LIVE_USAGE });
      thread.usage = { ...thread.usage, lastTurn: LIVE_USAGE };
      this.threadEvent(thread.summary.id, { type: "usage", usage: thread.usage });
      const last = thread.summary.parent?.delegated && stopReason === "end_turn"
        ? thread.items.findLast((item) => item.type === "agent_message" && item.turnId === turnId) : null;
      const failed = stopReason === "error" ? { error: LIMIT } : null;
      this.updateSummary(thread, { status: failed ? "error" : "idle", unseenFailureId: failed && turnId,
        ...(failed || stopReason === "cancelled" || thread.summary.parent?.delegated ? { lastTurn: { stopReason, endedAt: Date.now(), ...failed } } : {}),
        ...(thread.summary.parent?.delegated ? { preview: last?.type === "agent_message" ? last.text.slice(0, 240) : null } : {}) });
      if (stopReason === "end_turn") this.emit({ event: "thread.completed", data: { thread: thread.summary } });
      this.runs.delete(thread.summary.id);
      this.drainQueue(thread);
    };

    if (prompt === "mock:fail") {
      await sleep(2500);
      this.addItem(thread, { ...this.base(thread, turnId), type: "notice", level: "error", text: LIMIT, detail: null });
      return finish(run.cancelled ? "cancelled" : "error");
    }
    if (prompt === "mock:reply-choices") {
      const text = "你希望采用哪种方式？";
      const choices = [{ label: "1. 一次完成（推荐）", description: null }, { label: "2. 保留分期开发", description: null }];
      this.addItem(thread, { ...this.base(thread, turnId), type: "agent_message", text: [text, ...choices.map(c => c.label)].join("\n"), streaming: false });
      finish("end_turn");
      this.addItem(thread, {
        ...this.base(thread, turnId), type: "request", requestId: `arco:suggested-reply:${turnId}`, callId: null, title: text,
        detail: null, resolution: null, body: {type: "questions", questions: [
          {id: "reply", header: null, text, choices, multiSelect: false, allowFreeText: true, optional: false},
        ]},
      });
      return;
    }
    await sleep(300);
    const reasoning = this.addItem(thread, { ...this.base(thread, turnId), type: "reasoning", text: "", streaming: true });
    await this.stream(thread, reasoning, "The user wants a quick check. I'll look at the working tree first, then answer briefly.", run);
    if (run.cancelled) return finish("cancelled");

    const terminal = { type: "terminal" as const, command: "git status --short", cwd: thread.summary.cwd };
    const call = this.addItem(thread, {
      ...this.base(thread, turnId),
      type: "tool_call",
      callId: `call-live-${this.counter}`,
      kind: "execute",
      name: "shell",
      title: "git status --short",
      status: "in_progress",
      input: { command: ["git", "status", "--short"] },
      output: null,
      content: [{ ...terminal, output: "", exitCode: null }],
      locations: [],
      childThreadIds: [],
    } satisfies ItemOf<"tool_call">);
    await sleep(900);
    if (run.cancelled) return finish("cancelled");
    this.updateItem(thread, {
      ...call,
      status: "completed",
      content: [{ ...terminal, output: " M apps/web/src/App.tsx\n?? apps/web/src/components/RawLogPanel.tsx", exitCode: 0 }],
    });

    await sleep(600);
    if (run.cancelled) return finish("cancelled");
    const diffTerminal = { type: "terminal" as const, command: "git diff --stat", cwd: thread.summary.cwd };
    const diffCall = this.addItem(thread, {
      ...this.base(thread, turnId),
      type: "tool_call",
      callId: `call-diff-${this.counter}`,
      kind: "execute",
      name: "shell",
      title: "git diff --stat",
      status: "in_progress",
      input: { command: ["git", "diff", "--stat"] },
      output: null,
      content: [{ ...diffTerminal, output: "", exitCode: null }],
      locations: [],
      childThreadIds: [],
    } satisfies ItemOf<"tool_call">);
    await sleep(700);
    if (run.cancelled) return finish("cancelled");
    this.updateItem(thread, {
      ...diffCall,
      status: "completed",
      content: [{ ...diffTerminal, output: " apps/web/src/App.tsx | 12 ++++++++----\n 1 file changed, 8 insertions(+), 4 deletions(-)", exitCode: 0 }],
    });
    await sleep(500);
    if (run.cancelled) return finish("cancelled");

    const message = this.addItem(thread, { ...this.base(thread, turnId), type: "agent_message", text: "", streaming: true });
    await this.stream(
      thread,
      message,
      "Two files changed: `App.tsx` is modified and `RawLogPanel.tsx` is new. To finish I need to run the build, which writes to `apps/web/dist`.",
      run,
    );
    if (run.cancelled) return finish("cancelled");

    await sleep(250);
    const request = this.addItem(thread, {
      ...this.base(thread, turnId),
      type: "request",
      requestId: `req-live-${this.counter}`,
      callId: null,
      title: "Run pnpm --dir apps/web build?",
      detail: "pnpm --dir apps/web build",
      body: {
        type: "permission",
        options: [
          { id: "allow", label: "Allow once", kind: "allow_once" },
          { id: "always", label: "Always allow pnpm", kind: "allow_always" },
          { id: "reject", label: "Reject", kind: "reject_once" },
        ],
      },
      resolution: null,
    } satisfies ItemOf<"request">);
    this.updateSummary(thread, { status: "awaiting_input" });
    const optionId = await new Promise<string>((resolve) => {
      run.resolveRequest = resolve;
    });
    run.resolveRequest = undefined;
    this.updateItem(thread, { ...request, resolution: run.cancelled ? { type: "cancelled" } : { type: "selected", optionId } });
    if (run.cancelled) return finish("cancelled");
    this.updateSummary(thread, { status: "running" });

    if (optionId !== "reject") {
      const build = { type: "terminal" as const, command: "pnpm --dir apps/web build", cwd: thread.summary.cwd };
      const buildCall = this.addItem(thread, {
        ...this.base(thread, turnId),
        type: "tool_call",
        callId: `call-build-${this.counter}`,
        kind: "execute",
        name: "shell",
        title: "pnpm --dir apps/web build",
        status: "in_progress",
        input: { command: ["pnpm", "--dir", "apps/web", "build"] },
        output: null,
        content: [{ ...build, output: "", exitCode: null }],
        locations: [],
        childThreadIds: [],
      } satisfies ItemOf<"tool_call">);
      await sleep(1200);
      if (run.cancelled) return finish("cancelled");
      this.updateItem(thread, { ...buildCall, status: "completed", content: [{ ...build, output: "✓ built in 1.84s", exitCode: 0 }] });
    }

    const reply = this.addItem(thread, { ...this.base(thread, turnId), type: "agent_message", text: "", streaming: true });
    await this.stream(
      thread,
      reply,
      optionId === "reject"
        ? "Understood, I won't run the build. The changes are ready for you to review."
        : "The build finished without warnings. Everything is ready.",
      run,
    );
    finish(run.cancelled ? "cancelled" : "end_turn");
  }

  private voiceStatus(): VoiceStatus {
    const activeModelId = this.settings.voice.modelId ?? "sense-voice";
    const models = MOCK_VOICE_MODELS.map((model) => ({
      ...model,
      installed: this.voiceInstalled.has(model.id),
      installedBytes: this.voiceInstalled.has(model.id) ? model.downloadBytes : 0,
      active: model.id === activeModelId,
    }));
    const active = models.find((model) => model.active) ?? models[0]!;
    const endpoint = !!this.settings.voice.endpointUrl;
    return {
      supported: true,
      installed: active.installed,
      installing: false,
      ready: endpoint || active.installed,
      mode: endpoint ? "endpoint" : active.installed ? "local" : "uninstalled",
      modelName: active.name,
      downloadBytes: active.downloadBytes,
      installedBytes: models.reduce((sum, model) => sum + model.installedBytes, 0),
      error: null,
      activeModelId,
      models,
      languageHint: !!this.settings.voice.endpointUrl || activeModelId !== "qwen3-asr",
      cleanup: !!this.settings.voice.cleanupUrl,
    };
  }

  private desktopOnly() {
    if (older) throw new RpcFailure("unauthorized", "Local authentication required");
  }

  private startThread(params: Params<"threads.start">): Result<"threads.start"> {
    const trimmed = params.cwd.trim();
    if (older && trimmed && !this.projects.some((p) => p.path === trimmed))
      throw new RpcFailure("unauthorized", "Remote devices can only start threads in known project folders");
    const agent = this.agents.find((a) => a.id === params.agentId);
    if (!agent?.installed) throw new RpcFailure("agent_unavailable", agent?.error ?? "Agent not available");
    if (agent.auth.state === "required") throw new RpcFailure("auth_required", `${agent.name} needs you to sign in first`);
    const nativeId = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
    const id = `${params.agentId}:${nativeId}`;
    const cwd = trimmed || `${HOME}\\.arco\\scratch\\${new Date().toISOString().slice(0, 10)}-${nativeId.slice(-6)}`;
    const parent = params.parentId ? this.thread(params.parentId) : null;
    if (parent && parent.summary.cwd !== cwd) throw new RpcFailure("bad_request", "Parent project mismatch");
    const base = agentOptions[params.agentId] ?? { options: [], commands: [] };
    const options = structuredClone(base.options).map((option) => {
      const value = params.options[option.id];
      return value ? { ...option, currentValue: value } : option;
    });
    const text = params.content.find((block) => block.type === "text");
    const title = text?.type === "text" ? text.text.split("\n")[0]!.slice(0, 60) : "New thread";
    const model = options.find((o) => o.category === "model");
    const launch = agent.kind === "acp" ? "acp" : agent.kind === "codex" ? "app-server" : "-p --input-format stream-json --output-format stream-json --verbose";
    const thread: MockThread = {
      summary: {
        id,
        agentId: params.agentId,
        nativeId,
        title,
        preview: null,
        cwd,
        createdAt: Date.now(),
        updatedAt: Date.now(),
        source: "arco",
        origin: "arco",
        status: "running",
        unseenFailureId: null,
        live: true,
        resumable: true,
        parent: parent ? { threadId: parent.summary.id, delegated: true, callId: null, confidence: "exact" } : null,
        childCount: 0,
        model: model?.currentValue ?? null,
        archived: false,
        internal: false,
        pinned: false,
      },
      items: [],
      options,
      commands: base.commands,
      usage: { lastTurn: null, total: null, rateLimits: [] },
      raw: [{ ts: Date.now(), direction: "spawn", text: `"${agent.path}" ${launch}   (cwd ${params.cwd}; env overrides: none)` }],
    };
    this.threads.set(id, thread);
    if (parent) this.updateSummary(parent, { childCount: parent.summary.childCount + 1 });
    else this.opened.add(id);
    if (!this.projects.some((p) => p.path === params.cwd)) this.handlers["projects.add"]({ path: params.cwd });
    this.refreshProjectCounts();
    this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
    this.emit({ event: "projects.updated", data: { projects: this.projects } });
    setTimeout(() => void this.runTurn(thread, params.content), 50);
    return { thread: thread.summary };
  }

  private respond(params: Params<"threads.respond">): Result<"threads.respond"> {
    const thread = this.thread(params.threadId);
    const run = this.runs.get(params.threadId);
    const request = thread.items.find(
      (item): item is ItemOf<"request"> => item.type === "request" && item.requestId === params.requestId,
    );
    if (!request) throw new RpcFailure("not_found", "No such request");
    this.raw(thread, "sent", JSON.stringify({ requestId: params.requestId, result: params.resolution }));
    if (run?.resolveRequest && params.resolution.type === "selected") {
      run.resolveRequest(params.resolution.optionId);
      return {};
    }
    this.updateItem(thread, { ...request, resolution: params.resolution });
    if (request.requestId.startsWith("arco:suggested-reply:")) {
      if (params.resolution.type === "answered") {
        const text = params.resolution.answers.reply?.[0];
        if (text) this.addItem(thread, { ...this.base(thread, `turn-${++this.counter}`), type: "user_message", content: [{ type: "text", text }] });
      }
      return {};
    }
    const turnId = request.turnId ?? "t";
    const resolution = params.resolution;
    const rejected = resolution.type === "cancelled" || (resolution.type === "selected" && resolution.optionId.startsWith("reject"));
    const reply = rejected
      ? "Understood, I left everything as it was."
      : resolution.type === "answered"
        ? `Thanks. Going with ${Object.values(resolution.answers).flat().join(", ") || "your answers"}.`
        : "Done. The folders are gone and the release build finished in 1m 42s.";
    if (!rejected && request.callId) {
      const call = thread.items.find((item): item is ItemOf<"tool_call"> => item.type === "tool_call" && item.callId === request.callId);
      if (call) this.updateItem(thread, { ...call, status: "completed" });
    }
    this.addItem(thread, { ...this.base(thread, turnId), type: "agent_message", text: reply, streaming: false });
    this.addItem(thread, { ...this.base(thread, turnId), type: "turn_end", stopReason: "end_turn", usage: null, durationMs: 4200 });
    this.updateSummary(thread, { status: "idle", ...(thread.summary.parent?.delegated
      ? { preview: reply.slice(0, 240), lastTurn: { stopReason: "end_turn", endedAt: Date.now() } } : {}) });
    this.emit({ event: "thread.completed", data: { thread: thread.summary } });
    this.drainQueue(thread);
    return {};
  }

  private search(params: Params<"search.threads">): Result<"search.threads"> {
    const query = params.query.trim().toLowerCase();
    if (!query) return { hits: [] };
    const hits: Result<"search.threads">["hits"] = [];
    const hidden = new Set(this.projects.filter((p) => p.hidden).map((p) => p.path));
    for (const thread of this.threads.values()) {
      if (!params.includeHidden && thread.summary.cwd && hidden.has(thread.summary.cwd)) continue;
      if (!params.includeInternal && thread.summary.internal) continue;
      const sources = [
        { text: thread.summary.title, itemId: undefined as string | undefined },
        ...thread.items.filter((item) => item.type === "user_message" || item.type === "agent_message").map((item) => ({ text: textOf(item), itemId: item.id })),
      ];
      for (const { text: source, itemId } of sources) {
        if (params.titlesOnly && itemId !== undefined) continue;
        const index = source.toLowerCase().indexOf(query);
        if (index < 0) continue;
        const from = Math.max(0, index - 40);
        const snippet = `${from > 0 ? "…" : ""}${escapeHtml(source.slice(from, index))}<mark>${escapeHtml(source.slice(index, index + query.length))}</mark>${escapeHtml(source.slice(index + query.length, index + query.length + 60))}`;
        hits.push({ thread: thread.summary, snippet, ...(itemId ? { itemId } : {}) });
        break;
      }
    }
    hits.sort((a, b) => Number(a.thread.archived) - Number(b.thread.archived) || b.thread.updatedAt - a.thread.updatedAt);
    return { hits: hits.slice(0, params.limit ?? 20) };
  }

  private list(params: Params<"fs.list">): Result<"fs.list"> {
    const path = params.path ?? HOME;
    const key = Object.keys(fileTree).find((k) => k.toLowerCase() === path.toLowerCase()) ?? path;
    const names =
      fileTree[key] ?? (this.projects.some((p) => p.path === key) ? ["src", "docs", "README.md", "package.json"] : []);
    const join = (name: string) => (key === "" ? name : key.endsWith("\\") ? `${key}${name}` : `${key}\\${name}`);
    const entries = names
      .map((name) => ({ name: name.replace(/\\$/, ""), path: join(name), isDir: !/\.\w+$/.test(name) }))
      .sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
    const parts = key.replace(/\\$/, "").split("\\");
    const parent = key === "" ? null : parts.length <= 1 ? "" : parts.length === 2 ? `${parts[0]}\\` : parts.slice(0, -1).join("\\");
    return { path: key, parent, entries: params.folders ? entries.filter((entry) => entry.isDir) : entries };
  }

  private find(params: Params<"fs.find">): Result<"fs.find"> {
    const query = params.query.toLowerCase();
    const scored = projectFiles
      .map((path) => {
        const lower = path.toLowerCase();
        let position = 0;
        for (const char of query) {
          position = lower.indexOf(char, position);
          if (position < 0) return null;
          position += 1;
        }
        const name = lower.split("/").at(-1)!;
        return { path, score: (name.includes(query) ? 0 : 10) + path.length / 100 };
      })
      .filter((entry): entry is { path: string; score: number } => entry !== null)
      .sort((a, b) => a.score - b.score);
    return { paths: scored.slice(0, params.limit ?? 20).map((entry) => entry.path) };
  }

  private workflows = new MockWorkflows({
    specialist: params => this.startThread(params),
    submit: params => { void this.handlers["threads.send"](params); },
    emit: (event) => this.emit(event),
    startThread: (agentId, cwd, text, options, link) => {
      const { id } = this.startThread({ agentId, cwd, content: [{ type: "text", text }], options }).thread;
      const parent = { threadId: `workflow:${link.runId}`, delegated: false, callId: link.stepId, confidence: "exact" as const };
      this.updateSummary(this.thread(id), { parent, title: link.title });
      return id;
    },
  });

  private signIn(agentId: string, signIn: SignIn | null) {
    if (signIn) this.signIns.set(agentId, signIn);
    else this.signIns.delete(agentId);
    this.emit({ event: "agents.signIn", data: { agentId, signIn } });
  }

  private signedIn(agentId: string, methodId: string) {
    const agent = this.agents.find((a) => a.id === agentId);
    if (!agent) return;
    const methods = agent.auth.methods.map((m) => (m.id === methodId && m.signedIn !== undefined ? { ...m, signedIn: true } : m));
    agent.auth = { ...agent.auth, methods, state: "ok", account: "Pro", email: "work@example.com", canSignOut: !methods.some((m) => m.signedIn !== undefined) };
    this.emit({ event: "agents.updated", data: { agents: structuredClone(this.agents) } });
    this.signIn(agentId, null);
  }

  /** Pi has models from the providers it is signed in to and from its connected services. */
  private piChanged(pi: AgentInfo) {
    const { methods, services = [] } = pi.auth;
    const names = [...methods.filter((m) => m.signedIn), ...services.filter((s) => s.ready)].map(({ name }) => name);
    pi.auth = { ...pi.auth, state: names.length > 0 ? "ok" : "required", account: names.join(" · ") || null };
    this.emit({ event: "agents.updated", data: { agents: structuredClone(this.agents) } });
  }

  private handlers: { [M in Method]: (params: Params<M>) => Result<M> | Promise<Result<M>> } = {
    ...this.workflows.handlers(),
    "app.hello": () => ({
      relayActionsV1: false,
      version: "0.1.0-mock",
      protocolVersion: 1,
      platform: "windows",
      hostname: "CHRIS-DESK",
      homeDir: HOME,
      dataDir: `${HOME}\\.arco`,
      remoteClient,
      fullAccess: !older,
      contentConnections: false,
    }),
    "agents.list": () => ({ agents: this.agents }),
    "agents.refresh": () => {
      this.emit({ event: "agents.updated", data: { agents: this.agents } });
      return { agents: this.agents };
    },
    "agents.authenticate": async ({ agentId, methodId }) => {
      this.desktopOnly();
      await sleep(700);
      const agent = this.agents.find((a) => a.id === agentId);
      const method = agent?.auth.methods.find((m) => m.id === methodId);
      if (!agent || !method) throw new RpcFailure("not_found", "Unknown agent or method");
      const device = methodId === "device-code" || methodId === "chatgptDeviceCode";
      const claude = agent.kind === "claude";
      this.signIn(agentId, {
        agentId, methodId, error: null, terminal: !!method.terminal,
        url: method.terminal ? null : "https://accounts.example.com/device", code: device ? "WDJB-MJHT" : null, takesCode: claude,
      });
      // Claude waits for a code. The others finish by themselves after a while.
      if (!claude) setTimeout(() => { if (this.signIns.has(agentId)) this.signedIn(agentId, methodId); }, 6000);
      return { message: null, url: null, code: device ? "WDJB-MJHT" : null };
    },
    "agents.sendSignInCode": async ({ agentId, code }) => {
      this.desktopOnly();
      const running = this.signIns.get(agentId);
      if (!running) throw new RpcFailure("bad_request", "No sign-in is waiting for a code");
      await sleep(600);
      if (code === "bad") this.signIn(agentId, { ...running, url: null, takesCode: false, error: "Couldn't log in: That code wasn't accepted." });
      else this.signedIn(agentId, running.methodId);
      return {};
    },
    "agents.cancelSignIn": ({ agentId }) => {
      this.desktopOnly();
      this.signIn(agentId, null);
      return {};
    },
    "agents.signOut": async ({ agentId, methodId }) => {
      this.desktopOnly();
      await sleep(400);
      const agent = this.agents.find((a) => a.id === agentId);
      if (!agent) throw new RpcFailure("not_found", "Unknown agent");
      const methods = agent.auth.methods.map((m) => (m.id === methodId ? { ...m, signedIn: false } : m));
      if (agent.auth.services) {
        agent.auth = { ...agent.auth, methods };
        this.piChanged(agent);
        return { message: null, url: null, code: null };
      }
      agent.auth = { state: methods.some((m) => m.signedIn) ? "ok" : "required", methods, account: null };
      agent.rateLimits = [];
      this.emit({ event: "agents.updated", data: { agents: this.agents } });
      return { message: null, url: null, code: null };
    },
    "agents.accountFolders": () => ({ folders: [{ harness: "codex", folder: `${HOME}\\.codex-team`, name: "Codex · .codex-team" }] }),
    "agents.add": async ({ harness, name, folder }) => {
      this.desktopOnly();
      await sleep(500);
      const base = this.agents.find((a) => a.id === harness);
      if (!base) throw new RpcFailure("bad_request", "This harness runs a single agent");
      const agentId = `${harness}-${(0x1000000000000 + this.agents.length).toString(16).padStart(16, "0")}`;
      const added: AgentInfo = { ...structuredClone(base), id: agentId, name: name ?? `${base.name} · account`, folder: folder ?? `${HOME}\\.arco\\agents\\${harness}-account`, rateLimits: [], auth: { state: "required", methods: base.auth.methods, account: null } };
      this.agents.push(added);
      this.emit({ event: "agents.updated", data: { agents: this.agents } });
      return { agentId };
    },
    "agents.remove": ({ agentId }) => {
      this.desktopOnly();
      this.agents = this.agents.filter((a) => a.id !== agentId);
      this.emit({ event: "agents.updated", data: { agents: this.agents } });
      return {};
    },
    // The key `bad`, and addresses with `down` or `unlisted`, show what can go wrong.
    "agents.connectService": async ({ agentId, id, name, baseUrl, api, key, models }) => {
      this.desktopOnly();
      await sleep(900);
      const pi = this.agents.find((a) => a.id === agentId);
      if (!pi?.auth.services) throw new RpcFailure("bad_request", "Only Pi takes model services");
      if (baseUrl.startsWith("http://") && !/^http:\/\/(localhost|127\.|10\.|192\.168\.)/.test(baseUrl)) throw new RpcFailure("bad_request", "Use https for a service on the internet. Others could read the key otherwise.");
      if (baseUrl.includes("down")) throw new RpcFailure("agent_unavailable", "The service did not answer: connection refused");
      if (key === "bad") throw new RpcFailure("auth_required", "The service did not accept the key");
      if (baseUrl.includes("unlisted") && !models) throw new RpcFailure("not_found", "The service does not list its models. Enter their names.");
      const old = pi.auth.services.find((service) => service.id === id);
      const service = { id: id ?? name.toLowerCase(), name, baseUrl: baseUrl.includes("://") ? baseUrl : `https://${baseUrl}`, api, models: models?.length ?? 18, ready: true, conversations: old?.conversations ?? 0 };
      pi.auth.services = [...pi.auth.services.filter((entry) => entry.id !== service.id), service].sort((a, b) => Number(!a.baseUrl) - Number(!b.baseUrl));
      this.piChanged(pi);
      return { id: service.id, models: service.models };
    },
    "agents.disconnectService": async ({ agentId, id }) => {
      this.desktopOnly();
      await sleep(400);
      const pi = this.agents.find((a) => a.id === agentId);
      const service = pi?.auth.services?.find((entry) => entry.id === id);
      if (!pi || !service) throw new RpcFailure("not_found", "This model service is not connected");
      const rest = pi.auth.services!.filter((entry) => entry !== service);
      // Conversations still name it.
      pi.auth.services = service.conversations > 0 ? [...rest, { ...service, baseUrl: null, models: 0, ready: false }] : rest;
      this.piChanged(pi);
      return {};
    },
    // Only the desktop client manages MCP servers.
    "agents.signInCallback": () => { throw new RpcFailure("bad_request", "No sign-in waits on this port"); },
    "agents.mcpKeys": () => ({ stored: {} }),
    // What only the native window asks for.
    "agents.mcpHost": () => ({ agents: [], runners: ["npx"], variables: [], connector: null }),
    "agents.checkMcp": () => ({ tools: [], tunnel: null, cleanupFailed: false, failure: null }),
    "agents.mcpAccount": () => ({ state: "unknown", tools: [] }),
    "agents.mcpSignIn": () => ({ id: "mock", page: null, opened: false }),
    "agents.mcpSignInEnd": () => ({ state: "signed_in", tools: [] }),
    "agents.cancelMcpSignIn": () => ({}),
    "agents.mcpSignOut": () => ({ state: "signed_out", tools: [] }),
    "harnesses.codex": () => ({
      current: null, version: null, installed: [], previous: null, follow: false, manual: "", catalog: null,
      catalogIssue: null, fingerprint: "", configured: null, automatic: null,
    }),
    "harnesses.codexLatest": () => ({ version: "0.180.0" }),
    "harnesses.changeCodex": () => { throw new RpcFailure("bad_request", "Not in the preview"); },
    "workspace.branch": () => ({
      branch: "main", changed: 0, conflicts: 0, upstream: null, published: false, counts: null, fetchedAt: null,
      forge: null, cliAvailable: false, outgoing: null,
    }),
    "workspace.branchCommits": () => ({ commits: [] }),
    "workspace.branchRequest": () => ({ request: null, failure: null }),
    "workspace.repository": ({ cwd }) => ({ cwd, branch: "main", github: null, head: "0".repeat(40) }),
    "workspace.applyTurnChanges": () => { throw new RpcFailure("bad_request", "Not in the preview"); },
    "app.launchAtLogin": ({ enabled }) => ({ enabled: enabled ?? false }),
    "agents.setMcpKeys": () => ({ stored: {} }),
    "harnesses.list": async ({ check }) => {
      if (check) {
        await sleep(900);
        for (const harness of this.harnesses) if (harness.installed) harness.checkedAt = Date.now();
      }
      return { harnesses: this.harnesses };
    },
    "harnesses.run": async ({ harness: id, action }) => {
      this.desktopOnly();
      const harness = this.harnesses.find((h) => h.id === id);
      if (!harness) throw new RpcFailure("not_found", "Unknown harness");
      const show = (change: Partial<HarnessInfo>) => {
        Object.assign(harness, change);
        this.emit({ event: "harnesses.updated", data: { harnesses: structuredClone(this.harnesses) } });
      };
      show({ task: { action, output: null, error: null } });
      if (action === "remove" || action === "restore" || action === "uninstall") {
        show({task:null,installed:action==="restore",removed:action==="remove",outdated:false});
        return {};
      }
      setTimeout(() => { if (harness.task) show({ task: { action, output: "added 214 packages in 31s", error: null } }); }, 1500);
      setTimeout(() => {
        if (!harness.task) return;
        if (action === "install") show({ task: { action, output: null, error: "The window closed before the installation was done" } });
        else show({ task: null, version: harness.latest, outdated: false });
      }, 4500);
      return {};
    },
    "harnesses.cancel": ({ harness: id }) => {
      this.desktopOnly();
      const harness = this.harnesses.find((h) => h.id === id);
      if (harness) harness.task = null;
      this.emit({ event: "harnesses.updated", data: { harnesses: structuredClone(this.harnesses) } });
      return {};
    },
    "agents.warmCodex": () => ({}),
    "agents.options": (params) => {
      const options = agentOptions[params.agentId];
      if (!options) throw new RpcFailure("agent_unavailable", "This agent is not available");
      if (SESSION_OPTIONS.has(params.agentId) && !this.prepared.has(params.agentId)) {
        if (!params.prepare) return { options: [], commands: [], needsSession: true };
        this.prepared.add(params.agentId);
      }
      return { ...withSelection(options, params.selected ?? {}), needsSession: false };
    },
    "agents.mentions": (params) => {
      const agent = this.agents.find((entry) => entry.id === params.agentId);
      if (!agent?.capabilities.mentionTargets) return { targets: [] };
      if (agent.id === "antigravity") {
        return { targets: [{ kind: "skill", name: "draw-diagram", description: null, insert: "/draw-diagram" }] };
      }
      return {
        targets: [
          { kind: "skill", name: "review-agent", description: "Find actionable bugs in code changes", insert: "$review-agent" },
          { kind: "skill", name: "pdf:pdf", description: "Read, create, render, and verify PDF files", insert: "$pdf:pdf" },
          { kind: "skill", name: "skill-creator", description: "Create or update a skill", insert: "$skill-creator" },
          { kind: "skill", name: "openai-docs", description: "Codex and ChatGPT Work Q&A", insert: "$openai-docs" },
        ],
      };
    },    "projects.list": () => ({ projects: this.projects }),
    "projects.add": (params) => {
      const existing = this.projects.find((p) => p.path.toLowerCase() === params.path.toLowerCase());
      if (existing) return existing;
      const name = params.path.split(/[\\/]/).filter(Boolean).at(-1) ?? params.path;
      const project: Project = { path: params.path, name, exists: true, pinned: false, hidden: false, added: true, threadCount: 0, lastActivityAt: Date.now(), rootThreadCount: 0, lastRootActivityAt: null };
      this.projects.push(project);
      this.emit({ event: "projects.updated", data: { projects: this.projects } });
      return project;
    },
    "projects.remove": (params) => {
      this.desktopOnly();
      const index = this.projects.findIndex((p) => p.path === params.path);
      if (index < 0) throw new RpcFailure("not_found", "Unknown project");
      if ([...this.threads.values()].some((t) => t.summary.cwd === params.path)) return {};
      this.projects.splice(index, 1);
      this.emit({ event: "projects.updated", data: { projects: this.projects } });
      return {};
    },
    "projects.update": (params) => {
      const project = this.projects.find((p) => p.path === params.path);
      if (!project) throw new RpcFailure("not_found", "Unknown project");
      if (params.name !== undefined) project.name = params.name;
      if (params.pinned !== undefined) project.pinned = params.pinned;
      if (params.hidden !== undefined) project.hidden = params.hidden;
      this.emit({ event: "projects.updated", data: { projects: this.projects } });
      return project;
    },
    "threads.active": () => ({
      threads: [...this.threads.values()].map((thread) => thread.summary).filter((thread) =>
        thread.status === "running" || thread.status === "awaiting_input" || (hasUnseenFailure(thread) && tellsUser(thread))),
      nextCursor: null,
    }),
    "threads.lookup": ({ threadIds }) => {
      if (threadIds.length > THREAD_LOOKUP_LIMIT) throw new RpcFailure("bad_request", "Too many thread IDs in one lookup");
      return { threads: threadIds.flatMap((id) => this.threads.get(id)?.summary ?? []), nextCursor: null };
    },
    "threads.list": (params) => {
      let list = [...this.threads.values()].map((t) => t.summary);
      if (params.projectPath) list = list.filter((t) => t.cwd === params.projectPath);
      if (params.agentIds?.length) list = list.filter((t) => params.agentIds!.includes(t.agentId));
      if (params.sources?.length) list = list.filter((t) => params.sources!.includes(t.source));
      if (params.parentId) list = list.filter((t) => t.parent?.threadId === params.parentId);
      else if (!params.includeChildren) list = list.filter((t) => !t.parent);
      if (!params.includeArchived) list = list.filter((t) => !t.archived);
      if (!params.includeInternal) list = list.filter((t) => !t.internal);
      list.sort((a, b) => b.updatedAt - a.updatedAt);
      const offset = params.cursor ? Number(params.cursor) : 0;
      const limit = params.limit ?? 200;
      return { threads: list.slice(offset, offset + limit), nextCursor: offset + limit < list.length ? String(offset + limit) : null };
    },
    "threads.open": (params) => {
      const thread = this.thread(params.threadId);
      this.opened.add(params.threadId);
      const items = thread.items.slice(-(params.limit ?? 200)).map(withoutLongResult);
      return {
        thread: thread.summary,
        items,
        hasMore: thread.items.length > items.length,
        pendingRequests: thread.items.filter((item) => item.type === "request" && !item.resolution),
        seq: this.seq.get(params.threadId) ?? 0,
        options: thread.options,
        commands: thread.commands,
        usage: thread.usage,
        queue: this.queues.get(params.threadId) ?? [],
      };
    },
    "threads.close": (params) => {
      this.opened.delete(params.threadId);
      return {};
    },
    "threads.items": (params) => {
      const older = this.thread(params.threadId).items.filter((item) => item.ordinal < params.before);
      const items = older.slice(-(params.limit ?? 200));
      return { items, hasMore: older.length > items.length };
    },
    "threads.find": (params) => {
      const query = params.query.toLowerCase();
      if (!query.trim()) return { matches: [] };
      const matches = this.thread(params.threadId).items.flatMap((item) => {
        if (item.type !== "user_message" && item.type !== "agent_message") return [];
        const count = textOf(item).toLowerCase().split(query).length - 1;
        return count > 0 ? [{ itemId: item.id, ordinal: item.ordinal, count }] : [];
      });
      return { matches };
    },
    "conversations.activeMember": () => null,
    "conversations.timeline": () => null,
    "conversations.targets": () => [],
    "threads.start": (params) => this.startThread(params),
    "threads.send": (params) => {
      const thread = this.thread(params.threadId);
      if (thread.summary.parentLed && thread.summary.status === "running") {
        this.addItem(thread, { ...this.base(thread, "led"), type: "user_message", content: params.content });
        return {};
      }
      if (!thread.summary.resumable) throw new RpcFailure("not_resumable", "This session is read-only history");
      const run = this.runs.get(params.threadId);
      const active = !!run || thread.summary.status === "awaiting_input" || thread.summary.status === "running";
      const queue = this.queues.get(params.threadId) ?? [];
      if (run && params.mode !== "queue" && this.canSteer(thread) && (params.mode === "steer" || !queue.length)) {
        this.addItem(thread, { ...this.base(thread, run.turnId), type: "user_message", content: params.content });
      } else if (active || (queue.length && !this.rests.has(params.threadId))) {
        if (queue.length >= 32) throw new RpcFailure("busy", "Thread input queue is full");
        const entry = { id: `q:${++this.counter}`, content: params.content };
        this.setQueue(params.threadId, this.rests.has(params.threadId) ? [entry, ...queue] : [...queue, entry]);
      } else {
        void this.runTurn(thread, params.content);
      }
      this.rests.delete(params.threadId);
      return {};
    },
    "threads.cancelQueued": (params) => {
      const messages = this.queues.get(params.threadId) ?? [];
      this.setQueue(params.threadId, messages.filter((item) => item.id !== params.queueId));
      return {};
    },
    "threads.editQueued": (params) => {
      const messages = this.queues.get(params.threadId) ?? [];
      if (!messages.some((entry) => entry.id === params.queueId)) {
        throw new RpcFailure("not_found", "The message is no longer queued.");
      }
      this.setQueue(params.threadId, messages.filter((entry) => entry.id !== params.queueId));
      return {};
    },
    "threads.steerQueued": (params) => {
      const messages = this.queues.get(params.threadId) ?? [];
      const item = messages.find((entry) => entry.id === params.queueId);
      if (!item) return {};
      const thread = this.thread(params.threadId);
      const run = this.runs.get(params.threadId);
      if (params.stopAndSend && run && !run.cancelled && thread.summary.status === "running") {
        this.setQueue(params.threadId, [item, ...messages.filter((entry) => entry !== item)]);
        run.cancelled = true;
        return {};
      }
      if (!run && (thread.summary.status === "idle" || thread.summary.status === "error")) {
        this.rests.delete(params.threadId);
        this.setQueue(params.threadId, messages.filter((entry) => entry !== item));
        void this.runTurn(thread, item.content);
        return {};
      }
      if (!run || !this.canSteer(thread)) throw new RpcFailure("busy", "The current turn cannot receive this message. It remains queued.");
      this.addItem(thread, { ...this.base(thread, run.turnId), type: "user_message", content: item.content });
      this.setQueue(params.threadId, messages.filter((entry) => entry !== item));
      return {};
    },
    "threads.fork": (params) => {
      const source = this.thread(params.threadId);
      return { thread: source.summary };
    },
    "threads.interrupt": (params) => {
      const run = this.runs.get(params.threadId);
      const stopped = this.thread(params.threadId);
      if (this.queues.has(params.threadId) && !this.rests.has(params.threadId)) {
        this.rests.add(params.threadId);
        this.addItem(stopped, { ...this.base(stopped, ""), turnId: null, type: "notice", level: "info", detail: null,
          text: "已停止，排队的消息会在你的下一条消息之后发出。" });
      }
      if (run) {
        run.cancelled = true;
        run.resolveRequest?.("reject");
      }
      const thread = this.thread(params.threadId);
      if (thread.summary.parentLed) {
        thread.summary = { ...thread.summary, status: "idle" };
        this.threadEvent(params.threadId, { type: "summary", thread: thread.summary });
        this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
      }
      return {};
    },
    "threads.setOption": (params) => {
      const thread = this.thread(params.threadId);
      thread.options = thread.options.map((o) => (o.id === params.optionId ? { ...o, currentValue: params.value } : o));
      this.threadEvent(params.threadId, { type: "options", options: thread.options });
      return { options: thread.options };
    },
    "threads.respond": (params) => this.respond(params),
    "threads.acknowledgeFailure": (params) => {
      const thread = this.thread(params.threadId);
      if (thread.summary.status === "error" && thread.summary.unseenFailureId === params.failureId) {
        thread.summary = { ...thread.summary, unseenFailureId: null };
        this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
      }
      return { thread: thread.summary };
    },
    "threads.update": (params) => {
      const thread = this.thread(params.threadId);
      if (params.title !== undefined) thread.summary.title = params.title;
      if (params.archived !== undefined) thread.summary.archived = params.archived;
      if (params.pinned !== undefined) thread.summary.pinned = params.pinned;
      this.threadEvent(params.threadId, { type: "summary", thread: thread.summary });
      this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
      return { thread: thread.summary };
    },
    "threads.setDeleted": ({ threadId, deleted, purge, force }) => {
      if (purge && (older || !deleted)) throw new RpcFailure("bad_request", "Permanent deletion requires a local delete request");
      if (purge && leftover && !force) throw new RpcFailure("background_work", "1 background process(es) are still running");
      if (deleted) {
        if (this.deletedThreads.has(threadId)) return {};
        const thread = this.thread(threadId);
        if (purge && !this.agents.some((agent) => agent.id === thread.summary.agentId && agent.capabilities.historyEdit?.deleteConversation))
          throw new RpcFailure("bad_request", "The agent cannot permanently delete conversations");
        if (thread.summary.status === "running" || thread.summary.status === "awaiting_input")
          throw new RpcFailure("busy", "Finish the active turn before deleting the conversation");
        this.threads.delete(threadId);
        if (!purge) this.deletedThreads.set(threadId, thread);
        this.emit({ event: "threads.removed", data: { threadIds: [threadId] } });
      } else {
        const thread = this.deletedThreads.get(threadId);
        if (thread) {
          this.deletedThreads.delete(threadId);
          this.threads.set(threadId, thread);
          this.emit({ event: "threads.upserted", data: { threads: [thread.summary] } });
        } else {
          this.thread(threadId);
        }
      }
      return {};
    },
    "projects.archiveThreads": (params) => {
      const threads = [...this.threads.values()].filter(({ summary }) =>
        summary.cwd === params.path && !summary.live &&
        (summary.status === "idle" || summary.status === "error") &&
        !summary.archived && !summary.pinned && !summary.parent && !summary.internal,
      );
      for (const thread of threads) this.updateSummary(thread, { archived: true });
      return { archivedCount: threads.length, archivedThreadIds: threads.map(({ summary }) => summary.id) };
    },
    "threads.detach": (params) => {
      this.updateSummary(this.thread(params.threadId), { live: false });
      return {};
    },
    "threads.raw": ({ threadId, limit = 2000, cursor }) => {
      const raw = this.thread(threadId).raw;
      const from = cursor === undefined ? NaN : Number(cursor);
      const append = Number.isSafeInteger(from) && from >= 0 && from <= raw.length && raw.length - from <= limit;
      return { entries: raw.slice(append ? from : -limit), cursor: String(raw.length), append };
    },
    "threads.rollback": (params) => {
      const thread = this.thread(params.threadId);
      if (this.runs.has(params.threadId)) throw new RpcFailure("busy", "A turn is already running");
      if (thread.items.findLast((item) => item.type === "user_message")?.id !== params.lastSeenUserMessageId)
        throw new RpcFailure("bad_request", "The conversation changed. Reopen the message and try again");
      const index = thread.items.findIndex((item) => item.turnId === params.beforeTurnId);
      if (index < 0) throw new RpcFailure("not_found", "No such turn");
      if (leftover && !params.force) throw new RpcFailure("background_work", "1 background process(es) are still running");
      thread.items = thread.items.slice(0, index);
      this.updateSummary(thread, {});
      return this.handlers["threads.open"]({ threadId: params.threadId, limit: 200 }) as Result<"threads.open">;
    },
    "threads.sideQuestion": (params) => ({ answer: `Side answer to **${params.question}**.` }),
    "threads.rewindFiles": (params) => {
      const thread = this.thread(params.threadId);
      if (!thread.items.some((item) => item.id === params.userMessageId && item.type === "user_message"))
        return { canRewind: false, dryRun: params.dryRun, error: "No file checkpoint for this message", filesChanged: [], insertions: null, deletions: null, skippedLinks: 0 };
      return {
        canRewind: true,
        dryRun: params.dryRun,
        error: null,
        filesChanged: MOCK_GIT_FILES.slice(0, 2).map((file) => file.path),
        insertions: 3,
        deletions: 14,
        skippedLinks: 0,
      };
    },
    "search.threads": (params) => this.search(params),
    "fs.list": (params) => this.list(params),
    "fs.find": (params) => this.find(params),
    "workspace.gitStatus": (params) => {
      if (!/[\\/]arco$/i.test(params.cwd)) return { isRepo: false, root: null, branch: null, dirty: false, files: [] };
      return { isRepo: true, root: params.cwd, branch: "main", dirty: true, files: MOCK_GIT_FILES };
    },
    "workspace.gitDiff": (params) => {
      const file = MOCK_GIT_FILES.find((f) => f.path === params.path);
      if (!file) throw new RpcFailure("not_found", "No such file in the working tree");
      if (file.path.endsWith(".png")) return { path: file.path, oldText: null, newText: null, diff: null, binary: true, truncated: false };
      if (file.status === "untracked") return { path: file.path, oldText: null, newText: MOCK_NEW_FILE, diff: null, binary: false, truncated: false };
      return { path: file.path, oldText: null, newText: null, diff: MOCK_DIFF, binary: false, truncated: false };
    },
    "workspace.listFiles": ({ cwd, path }) => {
      const folder = path ? `${cwd}\\${path.replace(/\//g, "\\")}` : cwd;
      const entries = new Map(this.list({ path: folder }).entries.map((entry) => [entry.name, entry.isDir]));
      const prefix = path ? `${path}/` : "";
      for (const candidate of projectFiles) {
        if (!candidate.startsWith(prefix)) continue;
        const [name, ...rest] = candidate.slice(prefix.length).split("/");
        if (name) entries.set(name, rest.length > 0);
      }
      return [...entries].map(([name, isDir]) => ({ name, isDir, path: prefix + name }))
        .sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
    },
    "workspace.gitReview": ({ cwd, path }) => {
      const file = MOCK_GIT_FILES.find((entry) => entry.path === path);
      if (!file) throw new RpcFailure("not_found", "No such file in the working tree");
      const binary = path.endsWith(".png");
      const untracked = file.status === "untracked";
      const rows: GitReviewResult["rows"] = [];
      if (untracked) {
        MOCK_NEW_FILE.trimEnd().split("\n").forEach((text, index) => rows.push({ kind: "added", text, oldLine: null, newLine: index + 1 }));
      } else if (!binary) {
        let oldLine = 0;
        let newLine = 0;
        for (const text of MOCK_DIFF.trimEnd().split("\n").slice(3)) {
          if (text.startsWith("@@")) rows.push({ kind: "hunk", text, oldLine: null, newLine: null });
          else if (text.startsWith("+")) rows.push({ kind: "added", text: text.slice(1), oldLine: null, newLine: ++newLine });
          else if (text.startsWith("-")) rows.push({ kind: "removed", text: text.slice(1), oldLine: ++oldLine, newLine: null });
          else rows.push({ kind: "context", text: text.slice(1), oldLine: ++oldLine, newLine: ++newLine });
        }
      }
      const snapshot = this.reviewKey(cwd, path, true);
      return { path, oldPath: untracked ? null : path, snapshot, rows, gaps: [], binary, truncated: false, notes: this.reviews.get(snapshot) ?? [] };
    },
    "workspace.gitReviewContext": () => [],
    "workspace.gitLog": (params) => mockGitLog(params),
    "workspace.gitCommit": (params) => mockGitCommit(params),
    "workspace.gitCommitDiff": (params) => ({
      ...mockGitCommitDiff(params), notes: this.reviews.get(`commit:${params.id}:${params.path}`) ?? [],
    }),
    "workspace.gitBlame": async (params) => {
      const file = await this.handlers["workspace.readFile"]({ cwd: params.cwd, path: params.path });
      if (file.content.kind !== "text") throw new RpcFailure("bad_request", "Binary files cannot be blamed");
      const { text } = file.content;
      return mockGitBlame(params, text.split("\n").length - (text.endsWith("\n") ? 1 : 0), file.review?.snapshot);
    },
    "workspace.saveReview": ({ cwd, path, id, side, oldPath, startLine, endLine, text, snapshot, commit }) => {
      const key = commit ? `commit:${commit}:${path}` : this.reviewKey(cwd, path, side !== "source");
      if ((commit ?? key) !== snapshot) throw new RpcFailure("bad_request", "The reviewed snapshot changed");
      const note = { id, side, path: side === "old" ? oldPath ?? path : path, startLine, endLine, text, snapshot };
      const notes = this.reviews.get(key) ?? [];
      this.reviews.set(key, [...notes.filter((existing) => existing.id !== id), note]);
      return note;
    },
    "workspace.inlineImage": async (params) => {
      this.desktopOnly();
      return (await this.handlers["workspace.readFile"](params)).content;
    },
    "workspace.imageSizes": async ({ cwd, paths }) => ({
      sizes: await Promise.all(paths.map(async (path) => {
        const file = await Promise.resolve(this.handlers["workspace.readFile"]({ cwd, path })).catch(() => null);
        if (file?.content.kind !== "image") return null;
        const picture = new Image();
        picture.src = `data:${file.content.mimeType};base64,${file.content.base64}`;
        await picture.decode();
        return [picture.naturalWidth, picture.naturalHeight] as [number, number];
      })),
    }),
    "workspace.readFile": async (params) => {
      const path = params.path.replace(/\\/g, "/");
      const resolvedPath = /^(?:[a-z]:|\/)/i.test(path) || !params.cwd ? path : `${params.cwd}\\${path.replace(/\//g, "\\")}`;
      if (/\.(?:png|jpe?g|gif|webp)$/i.test(path)) {
        if (/missing/.test(path)) throw new RpcFailure("bad_request", "File does not exist or cannot be opened");
        const image = await mockImage(path, params.edge);
        return { path, resolvedPath, sizeBytes: image.base64.length, content: { kind: "image", mimeType: "image/png", ...image }, review: null };
      }
      if (/\.(?:pdf|bin|woff2?)$/i.test(path)) {
        return { path, resolvedPath, sizeBytes: 4096, content: { kind: "unsupported", reason: "Binary file" }, review: null };
      }
      const markdown = /\.(?:md|markdown)$/i.test(path);
      const text = markdown
        ? "# Arco\n\nA thin client for the coding agents already on your machine.\n\n- Zero injection\n- Zero footprint\n\n```ts\nconst answer = 42;\n```\n"
        : MOCK_NEW_FILE + MOCK_DIFF.replace(/^[+-]/gm, "");
      const language = markdown ? "markdown" : (path.split(".").at(-1) ?? null);
      const snapshot = this.reviewKey(params.cwd, params.path, false);
      return {
        path, resolvedPath, sizeBytes: new TextEncoder().encode(text).length,
        content: { kind: "text", text, language, truncated: false },
        review: { snapshot, lastLine: text.replace(/\n$/, "").split("\n").length, notes: this.reviews.get(snapshot) ?? [] },
      };
    },
    "workspace.readAsset": () => {
      throw new RpcFailure("not_found", "Page assets are unavailable in the mock");
    },
    "workspace.downloadFile": () => {
      throw new RpcFailure("not_found", "Remote downloads are unavailable in the mock");
    },
    "workspace.worktrees": (params) => {
      if (!/[\\/]arco(?:-preview-drawer)?$/i.test(params.cwd)) return { isRepo: false, mainRoot: null, worktrees: [] };
      const main = params.cwd.replace(/-preview-drawer$/i, "");
      const linked = `${main}-preview-drawer`;
      return {
        isRepo: true,
        mainRoot: main,
        worktrees: [
          { path: main, branch: "main", head: "4f2c1a9", isMain: true, isCurrent: params.cwd === main, detached: false },
          { path: linked, branch: "feat/preview-drawer", head: "9b07e3d", isMain: false, isCurrent: params.cwd === linked, detached: false },
        ],
      };
    },
    "workspace.gitBranches": (params) => {
      if (!/[\\/]arco(?:-preview-drawer)?$/i.test(params.cwd)) return { isRepo: false, current: null, branches: [] };
      const current = /-preview-drawer$/i.test(params.cwd) ? "feat/preview-drawer" : "main";
      return { isRepo: true, current, branches: ["feat/preview-drawer", "main"] };
    },
    "workspace.createWorktree": (params) => {
      this.desktopOnly();
      const head = params.base === "feat/preview-drawer" ? "9b07e3d" : "4f2c1a9";
      return { path: `${HOME}\\.arco\\worktrees\\1a2b\\arco`, head };
    },
    "workspace.openExternal": (params) => {
      this.desktopOnly();
      console.info("[mock] workspace.openExternal", JSON.stringify(params));
      return {};
    },
    "app.ping": () => ({}),
    "app.notify": () => ({}),
    "app.setBadge": () => ({}),
    "app.presence": () => ({}),
    "app.checkUpdate": () =>
      new URLSearchParams(location.search).has("update")
        ? {
            currentVersion: "0.4.3",
            latestVersion: "0.4.4",
            available: true,
            canAutoInstall: true,
            releaseUrl: "https://github.com/PPBOND/arco/releases/tag/v0.4.4",
            notes:
              "- **Find in thread:** Ctrl+F opens a find bar that counts matches across the whole thread, including history not loaded yet, and opens folded tool groups to show them.\n- **Search:** Ctrl+K matches every word as you type it and jumps to the matching message.\n- **Links and files:** links open in your browser on click; file paths open a preview, Ctrl+click opens them in your editor.\n- Fixed the scroll bar jumping at the bottom of long agent runs.\n- The search index in `~/.arco/index.db` rebuilds in the background after this update.",
            publishedAt: new Date(Date.now() - 2 * 86_400_000).toISOString(),
          }
        : {
            currentVersion: "0.4.3",
            latestVersion: "0.4.3",
            available: false,
            canAutoInstall: false,
            releaseUrl: "https://github.com/PPBOND/arco/releases/latest",
            notes: null,
            publishedAt: null,
          },
    "app.installUpdate": () => ({ restarting: false, openedExternal: true }),
    "settings.get": () => this.settings,
    "settings.update": (params) => {
      this.desktopOnly();
      const before = JSON.stringify(this.settings);
      this.settings = mergePatch(this.settings, params.patch) as typeof this.settings;
      if (JSON.stringify(this.settings) !== before) this.emit({ event: "settings.changed", data: {} });
      return this.settings;
    },
    "prefs.get": () => ({ prefs: (this.prefs ?? null) as never }),
    "prefs.set": (params) => {
      this.prefs = params.prefs;
      return {};
    },
    "remote.status": () => this.remote,
    "remote.set": (params) => {
      this.desktopOnly();
      this.remote.enabled = params.enabled;
      const dns = this.remote.tailscale.dnsName;
      this.remote.tailscale.serveUrl = params.enabled && params.tailscaleServe && dns ? `https://${dns}:8443` : null;
      this.remote.externalUrl = params.enabled && params.externalUrl ? new URL(params.externalUrl).origin : null;
      this.remote.lanUrl = params.enabled && params.lan ? `http://192.168.1.23:${this.remote.port}` : null;
      this.remote.resumeError = null;
      this.remote.pairingExpiresAt = null;
      this.emit({ event: "remote.updated", data: { status: this.remote } });
      return this.remote;
    },
    "remote.createPairing": () => {
      this.desktopOnly();
      const code = "503bb401";
      const address = this.remote.externalUrl ?? this.remote.tailscale.serveUrl;
      this.remote.pairingExpiresAt = Date.now() + 10 * 60_000;
      this.emit({ event: "remote.updated", data: { status: this.remote } });
      return { code, url: address ? `${address}/#pair=${code}` : null, expiresAt: this.remote.pairingExpiresAt };
    },
    "remote.revokeDevice": (params) => {
      this.remote.devices = this.remote.devices.filter((d) => d.id !== params.deviceId);
      this.emit({ event: "remote.updated", data: { status: this.remote } });
      return this.remote;
    },
    "voice.status": () => this.voiceStatus(),
    "voice.install": (params) => {
      this.desktopOnly();
      this.voiceInstalled.add(params.modelId ?? this.settings.voice.modelId ?? "sense-voice");
      return this.voiceStatus();
    },
    "voice.uninstall": (params) => {
      this.desktopOnly();
      if (params.modelId) this.voiceInstalled.delete(params.modelId);
      else this.voiceInstalled.clear();
      return this.voiceStatus();
    },
    "voice.transcribe": () => ({ text: "Mock voice transcript", durationMs: 120 }),
    "voice.cleanup": (params) => ({ text: params.text }),
    "voice.warmup": () => ({}),
  };
}

export const mockAuth: AuthApi = {
  async session() {
    await sleep(10);
    if (new URLSearchParams(location.search).has("pair")) return null;
    return { authenticated: true, remoteClient: false };
  },
  async local() {
    return { ok: true };
  },
  async pair(code) {
    await sleep(500);
    return code.replace(/[^a-z0-9]/gi, "").toUpperCase() === "K7M4QX"
      ? { ok: true }
      : { ok: false, message: "That code is not valid or has expired." };
  },
};
