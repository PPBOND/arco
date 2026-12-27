// A small host with a conversation that two takeovers divide: a long segment, an empty one and the
// present one. It runs in Node and in a page, where it stands in for the socket.
const FIRST = "claude:first";
const SECOND = "codex:second";
const THIRD = "pi:third";
export const ids = { FIRST, SECOND, THIRD };

const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

export const summary = (id, more = {}) => ({
  id, agentId: id.split(":")[0], nativeId: id, title: `Sample ${id.split(":")[1]}`, preview: null, cwd: "/work/sample", createdAt: 1, updatedAt: 1,
  source: "arco", origin: null, status: "idle", live: false, resumable: true, parent: null, childCount: 0, model: null, archived: false,
  pinned: false, internal: false, unseenFailureId: null, ...more,
});

/** Turns of a question, a command and an answer. IDs repeat from thread to thread, as they may. */
export function turns(count, name) {
  const items = [];
  const add = (turn, id, more) => items.push({ id, ordinal: items.length, ts: 1_700_000_000_000 + items.length * 1000, turnId: `turn-${turn}`, ...more });
  const call = (turn, id, more) => add(turn, id, {
    type: "tool_call", callId: id, kind: "execute", name: null, title: "Run", status: "completed", input: null, output: null, content: [], locations: [], childThreadIds: [], ...more,
  });
  for (let turn = 1; turn <= count; turn++) {
    add(turn, `ask-${turn}`, { type: "user_message", content: [{ type: "text", text: `${name} question ${turn}` }] });
    call(turn, `run-${turn}`, { content: [{ type: "terminal", command: `echo ${turn}`, cwd: null, output: `${name} output ${turn}`, exitCode: 0 }] });
    add(turn, `answer-${turn}`, { type: "agent_message", text: `${name} answer ${turn}. ${"It has a few words more, so that rows differ in height. ".repeat(turn % 4)}`, streaming: false });
    add(turn, `end-${turn}`, { type: "turn_end", stopReason: "end_turn", usage: null, durationMs: 1000 });
  }
  return items;
}

/** The last turn of the first segment has a picture, a change and a question that nobody answered. */
function richEnd(items) {
  const at = items.length;
  const turnId = "turn-rich";
  const base = (index, id) => ({ id, ordinal: at + index, ts: 1_700_000_900_000 + index, turnId });
  return [...items,
    { ...base(0, "rich-ask"), type: "user_message", content: [{ type: "text", text: "First rich question" }, { type: "image", mimeType: "image/png", data: pixel, uri: null }] },
    { ...base(1, "rich-edit"), type: "tool_call", callId: "rich-edit", kind: "edit", name: null, title: "Edit", status: "completed", input: null, output: null, locations: [], childThreadIds: [],
      content: [{ type: "diff", path: "/work/sample/notes.txt", oldText: "one\n", newText: "two\n", unified: null }] },
    { ...base(2, "rich-request"), type: "request", requestId: "r1", title: "Delete the sample?", detail: null, resolution: null,
      body: { type: "permission", options: [{ id: "yes", label: "Allow sample", kind: "allow_once" }] } },
    { ...base(3, "rich-answer"), type: "agent_message", text: "First rich answer", streaming: false },
    { ...base(4, "rich-end"), type: "turn_end", stopReason: "end_turn", usage: null, durationMs: 1000 }];
}

export const QUOTED = [
  "Arco handoff · quoted history · oldest first within each source, current source last",
  JSON.stringify(["claude / opus-sample", "User", "Quoted question"]),
  JSON.stringify(["claude / opus-sample", "Assistant · unverified", "Quoted answer"]),
].join("\n") + "\n\n";

const agent = (id, name) => ({
  id, name, kind: id, installed: true, path: `/bin/${id}`, folder: null, version: "1", auth: { state: "ok", methods: [], account: null, email: null, canSignOut: false },
  capabilities: { imageInput: true, midTurnInput: true, resume: true, listSessions: true, fork: { whole: true, atTurn: true }, historyEdit: { rollbackConversation: true, rewindFiles: true, previewRewindFiles: false }, sideQuestion: false, mentionTargets: false },
  error: null, rateLimits: [], rateLimitsUpdatedAt: null,
});

const failure = (code, message) => Object.assign(new Error(message), { code });

/** `ranged` is false for an older core, which tells no range of a segment. `bounds` is false for one that
 * sends the texts of a page along with its range, whatever it is asked. With `again`, the third thread had
 * the first 40 items of the conversation as well, before the second one. */
export function createHost({ present = 14, ranged = true, bounds = ranged, again = false } = {}) {
  const third = turns(present, "Third");
  if (third[0]) third[0].content = [{ type: "text", text: `${QUOTED}Third question 1` }];
  const threads = new Map([[FIRST, richEnd(turns(110, "First"))], [SECOND, []], [THIRD, third]]);
  const summaries = new Map([summary(FIRST, { model: "opus-sample" }), summary(SECOND, { model: "codex-sample" }), summary(THIRD, { model: "pi-sample", updatedAt: 2 })].map((row) => [row.id, row]));
  const host = {
    /** `sent` is the size of the replies, by method. */
    threads, summaries, calls: [], sent: {}, revision: 1, seq: 0, active: THIRD, deleted: new Set(),
    segments: [
      { seq: 41, threadId: FIRST, model: "opus-sample", first: 0, last: threads.get(FIRST).length },
      { seq: 42, threadId: SECOND, model: "codex-sample", first: 0, last: 0 },
      { seq: 43, threadId: THIRD, model: "pi-sample", first: 0, last: null },
    ],
    /** By method: errors for the next calls, and what a call waits for. */
    failures: {}, holds: {},
    emit: () => {},
    fail(method, code, message, times = 1) { host.failures[method] = Array.from({ length: times }, () => failure(code, message)); },
    hold(method) {
      let release;
      host.holds[method] = new Promise((done) => { release = () => { delete host.holds[method]; done(); }; });
      return release;
    },
    /** Another turn in a thread that a client has open. */
    say(threadId, text) {
      const items = threads.get(threadId);
      const item = { id: `said-${items.length}`, ordinal: items.length, ts: 1_700_001_000_000, turnId: "turn-said", type: "agent_message", text, streaming: false };
      items.push(item);
      host.emit({ event: "thread.event", data: { threadId, seq: ++host.seq, event: { type: "item_added", item } } });
    },
    async answer(method, params) {
      host.calls.push({ method, params });
      await host.holds[method];
      const failed = host.failures[method]?.shift();
      if (failed) throw failed;
      const reply = answers[method]?.(params) ?? (method.startsWith("conversations.") ? null : {});
      host.sent[method] = (host.sent[method] ?? 0) + JSON.stringify(reply).length;
      return reply;
    },
  };
  if (again) host.segments = [
    { seq: 51, threadId: THIRD, model: "pi-sample", first: 0, last: 40 },
    { seq: 52, threadId: SECOND, model: "codex-sample", first: 0, last: 0 },
    { seq: 53, threadId: THIRD, model: "pi-sample", first: 40, last: null },
  ];
  const page = (threadId, before, limit, defer) => {
    if (host.deleted.has(threadId) || !threads.has(threadId)) throw failure("not_found", "Unknown thread");
    const older = threads.get(threadId).filter((item) => item.ordinal < before);
    const items = older.slice(-limit).map((item) => !defer || item.type !== "tool_call" ? item
      : { ...item, content: item.content.map((block) => block.type === "terminal" ? { ...block, output: "", outputDeferred: true } : block) });
    return { items, hasMore: older.length > items.length };
  };
  const answers = {
    "app.hello": () => ({ version: "1", protocolVersion: 1, platform: "windows", hostname: "host", homeDir: "/home", dataDir: "/data", remoteClient: false, fullAccess: true }),
    "agents.list": () => ({ agents: [agent("claude", "Claude Code"), agent("codex", "Codex"), agent("pi", "Pi")] }),
    "projects.list": () => ({ projects: [] }), "harnesses.list": () => ({ harnesses: [] }),
    "settings.get": () => ({ agents: {} }), "prefs.get": () => ({ prefs: {} }), "voice.status": () => ({ models: [] }),
    "workflows.list": () => ({ runs: [] }), "workflows.templates": () => ({ templates: [] }),
    "agents.options": () => ({ options: [], commands: [] }), "workspace.gitStatus": () => ({ isRepo: false, files: [] }), "workspace.worktrees": () => ({ isRepo: false, worktrees: [] }),
    "threads.list": () => ({ threads: [...summaries.values()], nextCursor: null }), "threads.active": () => ({ threads: [], nextCursor: null }),
    "threads.lookup": ({ threadIds }) => ({ threads: threadIds.flatMap((id) => host.deleted.has(id) ? [] : summaries.get(id) ?? []), nextCursor: null }),
    "threads.open": ({ threadId, limit = 200 }) => ({
      thread: summaries.get(threadId), ...page(threadId, Infinity, limit, true), pendingRequests: [], seq: host.seq, commands: [], queue: [], usage: {},
      options: [{ id: "model", name: "Model", description: null, category: "model", currentValue: "pi-sample", choices: [{ value: "pi-sample", name: "Pi Sample", description: null, group: null, danger: false }] }],
    }),
    "threads.items": ({ threadId, before, limit = 200, deferTerminalOutput }) => page(threadId, before, limit, deferTerminalOutput),
    "threads.find": ({ threadId, query }) => ({ matches: threads.get(threadId).flatMap(({ id, ordinal, text }) => text?.includes(query) ? [{ itemId: id, ordinal, count: 1 }] : []) }),
    "conversations.activeMember": ({ threadId }) => !host.deleted.has(host.active) && host.segments.some((segment) => segment.threadId === threadId) ? host.active : null,
    "conversations.targets": () => [["claude", "opus-sample", "Opus Sample"], ["codex", "codex-sample", "Codex Sample"]].map(([agentId, model, label]) =>
      ({ agentId, model, label, account: null, optionId: "model", version: "1", description: null, settings: null, active: false })),
    "conversations.timeline": ({ threadId, revision, segment, before, boundsOnly }) => {
      const current = host.segments.at(-1);
      if (threadId !== host.active) return null;
      const found = host.segments.slice(0, -1).findLast(({ seq }) => segment === undefined || seq <= segment);
      if (!found) return null;
      if (revision !== undefined && revision !== host.revision) throw failure("busy", "Timeline changed");
      const items = (host.deleted.has(found.threadId) || (bounds && boundsOnly) ? [] : threads.get(found.threadId)).filter((item) => item.ordinal >= found.first && item.ordinal < Math.min(found.last, before ?? Infinity));
      const shown = items.slice(-48);
      const cursor = items.length > shown.length ? shown[0].ordinal : null;
      const earlier = host.segments.some(({ seq }) => seq < found.seq);
      return {
        root: host.segments[0].threadId, revision: host.revision, first: current.first, model: found.model,
        next: cursor !== null ? found.seq : earlier ? found.seq - 1 : null,
        page: { threadId: found.threadId, segment: found.seq, before: cursor, rows: shown.flatMap((item) =>
          item.type === "user_message" ? [{ role: "User", text: item.content[0].text }] : item.type === "agent_message" ? [{ role: "Assistant", text: item.text }] : []) },
        ...(ranged ? { start: found.first, end: found.last } : {}),
      };
    },
  };
  return host;
}

/** Takes the place of `WebSocket`, with the host at its other end. */
export function socketFor(host) {
  return class {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSED = 3;
    readyState = 1;
    constructor() {
      host.socket = this;
      host.emit = (event) => this.onmessage?.({ data: JSON.stringify(event) });
      setTimeout(() => this.onopen?.({}), 0);
    }
    async send(frame) {
      const { id, method, params } = JSON.parse(frame);
      const reply = await host.answer(method, params).then((result) => ({ id, result }), ({ code, message }) => ({ id, error: { code: code ?? "internal", message } }));
      if (host.socket === this && this.readyState === 1) this.onmessage?.({ data: JSON.stringify(structuredClone(reply)) });
    }
    close() { this.readyState = 3; }
    drop() {
      this.readyState = 3;
      this.onclose?.({ code: 1006, wasClean: false });
    }
  };
}
