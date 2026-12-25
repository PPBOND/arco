import type { Item, ThreadSummary } from "~/api/types";

/** A child at work in its parent's session, which passes on what the user says and a Stop. */
export function guidedChild(thread: ThreadSummary | undefined) {
  return !!thread?.parentLed && (thread.status === "running" || thread.status === "awaiting_input");
}

/** Whether the agent itself is at work. Once it has answered, its turn can go on without it, for a
 *  hook of the user. */
export function atWork(thread: Pick<ThreadSummary, "status" | "afterAnswer"> | undefined) {
  return !!thread && !thread.afterAnswer && (thread.status === "running" || thread.status === "awaiting_input");
}

/** Whether a session is at work where Arco can stop it. */
export function stoppable(thread: ThreadSummary | undefined) {
  return !!thread && (thread.live || !!thread.parentLed) && (thread.status === "running" || thread.status === "awaiting_input");
}

/** A detached native worker becomes writable only when its owning Codex runtime confirms it. */
export function steerableThread(thread: ThreadSummary | undefined) {
  return guidedChild(thread) || (!!thread?.resumable && (thread.canAcceptDirectInput ?? thread.live));
}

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
