import type { Item, ItemOf, ThreadSummary } from "~/api/types";
import { START_CHILD_TOOL } from "../../lib/childSessions.ts";

export function childTaskTitle(child?: ThreadSummary, call?: ItemOf<"tool_call">) {
  const title = child?.title.trim() ?? "";
  if (title && title.length <= 360 && Array.from(title).length <= 180 && !/[\r\n]/.test(title) && title.toLowerCase() !== "codex thread"
      && title !== child?.id && title !== child?.nativeId) return title;
  return childTaskDescription(call) ?? title.split(/[\n\r]/, 1)[0] ?? "";
}

export function childTaskDescription(call?: ItemOf<"tool_call">) {
  const input = call?.input;
  if (call?.childThreadIds.length === 1 && input && typeof input === "object" && !Array.isArray(input)) {
    for (const key of ["toolSummary", "description", "taskName", "task_name", "summary"]) {
      const text = input[key];
      if (typeof text === "string" && text.trim() && text.trim().length <= 600 && Array.from(text.trim()).length <= 300 && !/[\r\n]/.test(text.trim())) return text.trim();
    }
  }
  if (call?.childThreadIds.length === 1 && isSpawn(call)) {
    const prompt = typeof input === "object" && input && !Array.isArray(input) ? input.prompt : input;
    if (typeof prompt === "string") {
      const line = prompt.trimStart().match(/^[^\r\n。！？!?]{1,180}(?:[。！？!?]|(?=[\r\n]|$))/u)?.[0]?.trim();
      if (line && Array.from(line).length <= 180) return line;
    }
  }
}

/** What Codex reports about a child that it runs itself, such as "started" or "completed". */
export function childReport(call: ItemOf<"tool_call">) {
  const output = call.kind === "agent" ? call.output : null;
  return output && typeof output === "object" && !Array.isArray(output) && typeof output.agentThreadId === "string" ? call.title : null;
}

/** The line of a child says how it ended, so the report of that needs no row. */
export function isChildEnd(item: Item) {
  const report = item.type === "tool_call" ? childReport(item) : null;
  return report === "completed" || report === "interrupted";
}

/** Codex waits for the children that it runs itself. */
export function isChildWait(call: ItemOf<"tool_call">) {
  return call.kind === "agent" && (call.name === "wait" || call.name === "waitAgent");
}

function isSpawn(call: ItemOf<"tool_call">) {
  return childReport(call) === "started"
    || call.kind === "agent" && [call.name, call.title].some((name) => name === "spawnAgent" || name === "spawn_agent");
}

/** A call that only starts a session. One that failed keeps its own row, which holds the reason. */
export function isStart(call: ItemOf<"tool_call">) {
  return call.childThreadIds.length > 0 && call.status !== "failed" && (isSpawn(call) || call.name === START_CHILD_TOOL);
}

export function childDuration(call: ItemOf<"tool_call">) {
  if (call.childThreadIds.length !== 1 || isSpawn(call)) return 0;
  const meta = call.input;
  if (!meta || typeof meta !== "object" || Array.isArray(meta)) return 0;
  const start = typeof meta.startedAtMs === "number" && meta.startedAtMs > 0 ? meta.startedAtMs : call.ts;
  if (typeof meta.durationMs === "number") return meta.durationMs;
  return typeof meta.completedAtMs === "number" && start && start > 0 ? meta.completedAtMs - start : 0;
}

export function exitCodeOf(call: ItemOf<"tool_call">): number | null {
  for (const part of call.content) if (part.type === "terminal" && part.exitCode != null) return part.exitCode;
  const output = call.output;
  if (output && typeof output === "object" && !Array.isArray(output)) {
    for (const raw of [output, output.rawOutput]) {
      if (!raw || typeof raw !== "object" || Array.isArray(raw)) continue;
      const code = raw.exit_code ?? raw.exitCode;
      if (typeof code === "number" && Number.isInteger(code)) return code;
    }
  }
  return null;
}

export function backgroundReceipt(call?: ItemOf<"tool_call">) {
  const output = call?.output;
  const receipt = (value: unknown) => typeof value === "string" && value.trimStart().startsWith("Command running in background with ID: ");
  return receipt(output) || !!call?.content?.some((part) => receipt(part.type === "text" ? part.text : part.type === "terminal" ? part.output : null))
    || !!output && typeof output === "object" && !Array.isArray(output)
    && ["backgroundTaskId", "shellId", "shell_id"].some((key) => typeof output[key] === "string" && !!output[key]);
}

type Activity = "running" | "waiting" | "completed" | "failed" | "cancelled" | "max_tokens" | "refusal";
const byTimeline = new WeakMap<Item[], Map<string, { status: Activity; at: number }>>();

function activity(kind: unknown): Activity | undefined {
  switch (kind) {
    case "spawnAgent": case "spawn_agent": case "started": case "interacted": case "running": return "running";
    case "completed": return "completed";
    case "failed": case "errored": return "failed";
    case "cancelled": case "interrupted": return "cancelled";
  }
}

/** A later activity may have no childThreadIds of its own. Index it once per item snapshot. */
export function childActivity(items: Item[] | undefined, id: string, call?: ItemOf<"tool_call">, parentId = "codex:") {
  let states = items && byTimeline.get(items);
  if (items && !states) {
    states = new Map();
    for (const [at,item] of items.entries()) {
      if (item.type !== "tool_call" || item.kind !== "agent") continue;
      if (item.status === "failed" || item.status === "cancelled") {
        for (const child of item.childThreadIds) states.set(child, { status: item.status, at });
        continue;
      }
      const output = item.output;
      if (!output || typeof output !== "object" || Array.isArray(output)) continue;
      const keyFor = (native: string) => {
        if (!item.childThreadIds?.length) return native;
        const ids = item.childThreadIds.filter((id) => id === native || id.slice(id.indexOf(":") + 1) === native);
        return ids.length === 1 ? ids[0] : undefined;
      };
      if (typeof output.agentThreadId === "string") {
        const status = activity(item.title);
        const id = keyFor(output.agentThreadId);
        if (status && id) states.set(id, {status, at});
      } else {
        for (const [key, value] of Object.entries(output)) {
          if (!value || typeof value !== "object" || !("status" in value)) continue;
          const status = activity(value.status);
          const id = keyFor(key);
          if (status && id) states.set(id, {status, at});
        }
      }
    }
    byTimeline.set(items, states);
  }
  const exact = states?.get(id);
  const local = id.split(":", 1)[0] === parentId.split(":", 1)[0] ? states?.get(id.slice(id.indexOf(":") + 1)) : undefined;
  return (local && (!exact || local.at > exact.at) ? local : exact)?.status ??
    (call?.kind === "agent" && (!call.childThreadIds?.length || (call.childThreadIds.length === 1 && call.childThreadIds[0] === id))
      ? activity(call.title) ?? activity(call.name) : undefined);
}

/** How a child fares that Arco runs, as the child itself says. */
function ownResult(child: ThreadSummary): Activity | undefined {
  if (child.status === "awaiting_input") return "waiting";
  if (child.status === "running") return "running";
  const { stopReason: reason, error } = child.lastTurn ?? {};
  // The last turn can have gone well before the agent could not be reached.
  if (error) return "failed";
  if (reason) return reason === "end_turn" ? "completed" : reason === "error" ? "failed" : reason;
  // Arco did not always keep that, but it only ever kept a reply that was complete.
  return child.status === "error" ? "failed" : child.preview ? "completed" : undefined;
}

/** `settled` for a step of a turn that ended in a conversation that nobody runs here. */
export function childResult(child: ThreadSummary | undefined, call: ItemOf<"tool_call"> | undefined, running: boolean, latest?: Activity, settled = false): Activity | undefined {
  // The step that started a child of Arco only says that it did, and neither its end nor that of
  // the parent is that of the child.
  if (call?.name === START_CHILD_TOOL || child?.parent?.delegated) {
    const result = child && ownResult(child);
    if (result) return result;
    if (call?.status === "failed" || call?.status === "cancelled") return call.status;
    return running && !child ? "running" : undefined;
  }
  const confirmedIdle = child?.status === "idle" && (settled || child.live || child.canAcceptDirectInput !== undefined);
  const own = child?.status === "awaiting_input" ? "waiting" : child?.status === "running" ? "running" : undefined;
  if (call?.status === "failed" || child?.status === "error") return "failed";
  if (call?.status === "cancelled") return "cancelled";
  if (own) return own;
  if (running && !confirmedIdle) return "running";
  const exit = call?.status === "completed" ? exitCodeOf(call) : null;
  if (exit !== null && exit !== 0) return "failed";
  if (latest && (latest !== "running" || !confirmedIdle)) return latest;
  if (call?.status !== "completed") return;
  if (isSpawn(call)) return confirmedIdle ? undefined : "running";
  if (backgroundReceipt(call) && exit === null) return;
  if (call.kind === "agent" && call.output && typeof call.output === "object" && "agentThreadId" in call.output) return;
  return "completed";
}
