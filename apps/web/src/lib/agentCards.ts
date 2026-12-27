import type { ItemOf, ThreadSummary } from "~/api/types";

const plain = (name: string) => name.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

type Task = Pick<ItemOf<"tool_call">, "input">;

/** What the task of a child says under this key. Some agents wrap what they pass to a tool. */
export function asked({ input }: Task, key: string): string {
  const parts = input && typeof input === "object" && !Array.isArray(input) ? [input, input.arguments, input.args, input.input] : [];
  for (const part of parts) {
    const said = part && typeof part === "object" && !Array.isArray(part) ? part[key] : null;
    if (typeof said === "string" && said.trim()) return said.trim();
  }
  return "";
}

/** The model and the effort of a child. The task has them as people call them, and the session has the
 *  ID of the model that it really runs on. */
export function runsOn(child: Pick<ThreadSummary, "model"> | undefined, call: Task) {
  const used = child?.model ?? "";
  const model = asked(call, "model");
  const effort = asked(call, "effort");
  return [model && (!used || plain(used).includes(plain(model))) ? model : used, effort.charAt(0).toUpperCase() + effort.slice(1)]
    .filter(Boolean).join(" · ");
}

/** The words of a Markdown text, for the beginning of an answer. It can end in the middle of a mark. */
export function excerpt(text: string) {
  return text
    .replace(/^\s*(?:```|~~~).*$/gm, " ")
    .replace(/^\s*\|?\s*:?-{2,}[-:|\s]*$/gm, " ")
    .replace(/^[ \t]*(?:#{1,6}[ \t]+|>[ \t]?|[-*+][ \t]+|\d+[.)][ \t]+)+/gm, "")
    .replace(/!?\[([^\]]*)\]\([^)]*\)?/g, "$1")
    .replace(/\*\*|__|~~|`/g, "")
    .replace(/(^|[\s(（])\*(?=\S)|(\S)\*(?=[\s，。,.)）]|$)/gm, "$1$2")
    .replace(/^\s*\||\|\s*$|\s\|\s/gm, " ")
    .replace(/\s+/g, " ")
    // Chinese and Japanese have no space behind the end of a sentence.
    .replace(/([。，：；！？」、]) /g, "$1")
    .trim();
}
