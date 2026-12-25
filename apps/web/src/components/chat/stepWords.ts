// What a step does, in words: a phrase for one that is done, and the line at the end of the
// conversation for the one under way. The desktop's `work_log/words.rs` says the same.
import type { Item, ItemOf } from "~/api/types";
import type { MessageKey, Translate } from "~/i18n";
import { isChildWait } from "./childActivity";

type ToolCall = ItemOf<"tool_call">;

const DONE: Partial<Record<ToolCall["kind"], MessageKey>> = {
  read: "group.readName",
  search: "group.searchedName",
  edit: "group.editedName",
  execute: "group.ranName",
};
const NOW: Partial<Record<ToolCall["kind"], MessageKey>> = {
  read: "now.read",
  search: "now.search",
  edit: "now.edit",
  execute: "now.run",
};

/** A file goes by its own name, everything else by the title it has in its row. */
function objectOf(item: ToolCall, title: string) {
  if (item.kind !== "read" && item.kind !== "edit" && item.kind !== "delete" && item.kind !== "move") return title;
  const diff = item.content.find((block) => block.type === "diff");
  const path = item.locations[0]?.path ?? diff?.path ?? (/\s/.test(title.trim()) ? undefined : title.trim());
  return path?.split(/[\\/]/).at(-1) || title;
}

/** The step, done. `null` for a kind that its own title describes best. */
export function doneWords(item: ToolCall, title: string, t: Translate): string | null {
  const key = DONE[item.kind];
  const name = objectOf(item, title);
  return key && name ? t(key, { name }) : null;
}

/** The step, under way. */
export function nowWords(item: ToolCall, title: string, t: Translate): string {
  const name = objectOf(item, title);
  if (item.name === "imageGeneration") return t("item.generatingImage");
  if (!name) return t("now.work");
  if (isChildWait(item)) return title;
  if (item.childThreadIds.length > 0) return t("now.child", { name });
  if (item.kind === "fetch") return t("now.web");
  return t(NOW[item.kind] ?? "now.tool", { name });
}

/** Whether the line at the end shows this step, so that a row of its own would repeat it. */
export function isCarried(item: Item | undefined): boolean {
  if (item?.type === "reasoning") return item.streaming;
  return item?.type === "tool_call" && item.status === "in_progress" && item.childThreadIds.length === 0;
}
