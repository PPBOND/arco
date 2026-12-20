import type { Item, ItemOf } from "~/api/types";

type Activity = "running" | "completed" | "failed" | "cancelled";
const byTimeline = new WeakMap<Item[], Map<string, Activity>>();

function activity(kind: unknown): Activity | undefined {
  switch (kind) {
    case "spawnAgent": case "spawn_agent": case "started": case "interacted": case "running": return "running";
    case "completed": return "completed";
    case "failed": case "errored": return "failed";
    case "cancelled": case "interrupted": return "cancelled";
  }
}

/** A later activity may have no childThreadIds of its own. Index it once per item snapshot. */
export function childActivity(items: Item[] | undefined, id: string, call?: ItemOf<"tool_call">) {
  let states = items && byTimeline.get(items);
  if (items && !states) {
    states = new Map();
    for (const item of items) {
      if (item.type !== "tool_call" || item.kind !== "agent") continue;
      if (item.status === "failed" || item.status === "cancelled") {
        for (const child of item.childThreadIds) states.set(child.slice(child.indexOf(":") + 1), item.status);
        continue;
      }
      const output = item.output;
      if (!output || typeof output !== "object" || Array.isArray(output)) continue;
      if (typeof output.agentThreadId === "string") {
        const status = activity(item.title);
        if (status) states.set(output.agentThreadId, status);
      } else {
        for (const [key, value] of Object.entries(output)) {
          if (!value || typeof value !== "object" || !("status" in value)) continue;
          const status = activity(value.status);
          if (status) states.set(key, status);
        }
      }
    }
    byTimeline.set(items, states);
  }
  return states?.get(id.slice(id.indexOf(":") + 1)) ??
    (call?.kind === "agent" ? activity(call.title) ?? activity(call.name) : undefined);
}
