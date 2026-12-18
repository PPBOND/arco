import type { Item } from "~/api/types";

/** The last readable answer before each prompt must survive. A native turn
 * can contain several prompts, or end without a turn_end after interruption. */
export function foldedPreambleIds(items: readonly Item[], running: boolean): Set<string> {
  const folded = new Set<string>();
  let closed = !running;
  let laterAnswer = false;
  let laterWork = false;
  for (let index = items.length - 1; index >= 0; index--) {
    const item = items[index]!;
    if (item.type === "turn_end" || item.type === "user_message") {
      closed = true;
      laterAnswer = laterWork = false;
    } else if (closed && item.type === "agent_message" && !item.streaming && item.text.trim()) {
      if (laterWork && laterAnswer) folded.add(item.id);
      laterAnswer = true;
    } else if (item.type === "tool_call" || item.type === "reasoning") {
      laterWork = true;
    }
  }
  return folded;
}
