import type { Client } from "./client";
import { t } from "./ui";

// Loaded only by Vite's development server. Never touches the network or the card vault.
export let demoInstance: Client;
export function demoClient(mode: string): Client {
  const project = { name: "Arco", path: "projects/arco", exists: true };
  const threads = [
    {
      id: "first",
      title: t("为搜索添加快捷键", "Search keyboard shortcuts"),
      agentId: "codex",
      resumable: true,
      status: "awaiting_input",
    },
    {
      id: "second",
      title: t("整理项目导航", "Organize project navigation"),
      agentId: "codex",
      status: "idle",
    },
    {
      id: "third",
      title: t("排查消息同步延迟", "Investigate slow sync"),
      agentId: "codex",
      status: "running",
    },
  ];
  const title = t("采用哪种搜索范围？", "Which search scope?");
  const actions = mode === "suggestion" ? [{
    actionId: "suggestion",
    requestId: "arco:suggested-reply:demo",
    uncertain: false,
    request: { title, body: { type: "questions", questions: [
      { id: "reply", text: title, choices: [{ label: "1. src/**" }, { label: "2. *.rs" }], multiSelect: false, allowFreeText: true, optional: false },
    ] } },
  }] : mode === "questions" ? [{
    actionId: "choose",
    requestId: "questions",
    uncertain: false,
    request: {
      title: t("选择搜索范围", "Choose the search scope"),
      body: {
        type: "questions",
        questions: [
          { id: "scope", text: t("搜索范围", "Scope"), choices: [{ label: "src" }], multiSelect: false, allowFreeText: true, optional: false },
          { id: "note", text: t("备注", "Note"), choices: [], multiSelect: false, allowFreeText: true, optional: true },
        ],
      },
    },
  }] : [
    {
      actionId: "example",
      requestId: "approval",
      uncertain: false,
      request: {
        title: t("允许更新搜索快捷键？", "Allow updating the search shortcut?"),
        detail: "src/commands/search.ts",
        body: {
          type: "permission",
          options: [
            { id: "no", label: "Deny", kind: "reject_once" },
            { id: "yes", label: "Allow once", kind: "allow_once" },
          ],
        },
      },
    },
  ];
  const messages: object[] = [
    {
      id: "a",
      type: "user_message",
      content: [
        {
          type: "text",
          text: t("能不能按一下快捷键就打开项目搜索？", "Can I open project search with one shortcut?"),
        },
      ],
    },
    {
      id: "b",
      type: "agent_message",
      text: t(
        "可以。搜索面板已经支持键盘操作，只需要给它绑定一个快捷键。",
        "Yes. The search panel already supports keyboard navigation. All it needs is a shortcut.",
      ),
    },
    { id: "c", type: "tool_call", title: t("查看了 2 个文件", "Read 2 files") },
    {
      id: "d",
      type: "agent_message",
      text: t(
        "我会沿用现有的快捷键设置。按 Ctrl + K 打开搜索，按 Esc 回到刚才的会话。在 Mac 上用 ⌘ + K。",
        "I’ll keep the existing keyboard conventions. Press Ctrl + K to search and Esc to return to this conversation. On Mac, use ⌘ + K.",
      ),
    },
  ];
  let seq = 1;
  const cards = [{ id: "demo", name: "Studio Mac", origin: "https://relay.example.org" }];
  const client = {
    notify: (_: string, _v: unknown) => {},
    epoch: 0,
    device: "demo",
    connected: false,
    card: () => "demo",
    journal: () => new Map(),
    start() {
      this.notify("ready", null);
      this.notify("hosts", cards);
      if (mode === "chat" || mode === "questions" || mode === "suggestion") this.switch("open");
    },
    rename(_: string, name: string) {
      cards[0]!.name = name;
      this.notify("hosts", [...cards]);
    },
    switch(type: string) {
      this.epoch++;
      if (type === "open") {
        this.connected = true;
        this.notify("online", "Studio Mac");
      }
      if (type === "forget") {
        cards.length = 0;
        this.notify("hosts", []);
      }
      if (type === "inspect") this.notify("failure", "Invalid or expired invitation");
    },
    async deliver(a: { params: { content: unknown } }) {
      this.notify("event", {event:"projects.updated", data:{projects:[project]}});
      const item = { id: crypto.randomUUID(), type: "user_message", content: a.params.content, ordinal: messages.length + 1 };
      messages.push(item);
      this.notify("event", {event:"thread.event", data:{threadId:"first", seq:++seq, event:{type:"item_added",item}}});
      return "first";
    },
    async rpc(method: string, p: { threadId?: string }) {
      switch (method) {
        case "projects.list":
          return {
            projects: [
              project,
              { ...project, name: "Note Garden", path: "projects/notes" },
              { ...project, name: "Sketchbook", path: "projects/sketch" },
            ],
          };
        case "agents.list":
          return { agents: [{ id: "codex", name: "Codex", installed: true, capabilities: {} }] };
        case "threads.list":
          return { threads };
        case "threads.open":
          return {
            thread: threads.find((s) => s.id === p.threadId),
            seq,
            items: p.threadId === "first" ? messages.map((item, i) => ({ ...item, ordinal: i + 1 })) : [],
            pendingRequests: [],
            pendingActions: p.threadId === "first" ? actions : [],
            incarnation: "demo",
            queue: [],
          };
        case "threads.relayActions":
          return { incarnation: "demo", pendingActions: p.threadId === "first" ? actions.slice() : [] };
        case "threads.respond":
          actions.length = 0;
          threads[0]!.status = "idle";
          this.notify("event", {event:"thread.event", data:{threadId:"first", seq:++seq, event:{type:"summary",thread:threads[0]}}});
          return {};
        case "workspace.readFile":
          return { content: { kind: "text", text: "export const shortcut = 'Ctrl+K'" } };
        case "workspace.gitDiff":
          return { diff: "+ export const shortcut = 'Ctrl+K'" };
        default:
          return {};
      }
    },
  };
  demoInstance = client as unknown as Client;
  return demoInstance;
}
