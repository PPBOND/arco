import type { Item, ThreadSummary } from "~/api/types";

export function turnRunning(status: ThreadSummary["status"] | undefined, requests: Item[] = []) {
  if (status !== "running" && status !== "awaiting_input") return false;
  let asyncQuestion = false;
  for (const item of requests) {
    if (item.type !== "request" || item.resolution) continue;
    if (item.requestId.startsWith("arco:suggested-reply:")) continue;
    if (!item.requestId.startsWith("codex:async:")) return false;
    asyncQuestion = true;
  }
  return status === "running" || asyncQuestion;
}
