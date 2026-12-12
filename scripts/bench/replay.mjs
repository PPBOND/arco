import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";

const lines = createInterface({ input: process.stdin });
const send = (value) => process.stdout.write(JSON.stringify(value) + "\n");
const event = (method, params) => send({ method, params });
let counter = 0;
let active;

async function stream(threadId, turnId, input) {
  const context = { threadId, turnId };
  const item = { id: turnId + "-answer", type: "agentMessage", text: "" };
  event("item/started", { ...context, item });
  const start = performance.now();
  const burst = input === "burst";
  const chunks = burst ? 192 : 32;
  const interval = input === "selection replay" ? 180 : burst ? 6 : 12;
  for (let index = 0; index < chunks; index++) {
    await sleep(Math.max(0, start + index * interval - performance.now()));
    if (active !== turnId) return;
    const delta = index === chunks - 1 ? "benchmark-stream-end\n" :
      "Chunk " + index + " · Markdown **text** and 中文 output\n";
    item.text += delta;
    event("item/agentMessage/delta", { ...context, itemId: item.id, delta });
  }
  event("item/completed", { ...context, item });
  event("turn/completed", { threadId, turn: { id: turnId, status: "completed" } });
  active = undefined;
}

for await (const line of lines) {
  const request = JSON.parse(line);
  if (request.id == null) continue;
  const params = request.params ?? {};
  let result = {};
  switch (request.method) {
    case "initialize": result = { userAgent: "arco-benchmark/1.0" }; break;
    case "account/read": result = { account: { type: "chatgpt" } }; break;
    case "thread/list":
    case "thread/turns/list":
    case "model/list":
    case "collaborationMode/list":
    case "permissionProfile/list":
      result = { data: [] };
      break;
    case "thread/resume":
      result = { thread: { id: params.threadId, status: { type: "idle" } } };
      break;
    case "turn/start": {
      const threadId = params.threadId;
      const turnId = "bench-turn-" + ++counter;
      active = turnId;
      event("turn/started", { threadId, turn: { id: turnId } });
      event("item/completed", { threadId, turnId, item: { type: "userMessage", id: turnId + "-user", content: params.input } });
      result = { turn: { id: turnId, status: "inProgress" } };
      void stream(threadId, turnId, params.input[0].text);
      break;
    }
  }
  send({ id: request.id, result });
}
