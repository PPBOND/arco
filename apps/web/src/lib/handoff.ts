import type { ContentBlock } from "~/api/types";

/** The agent and its model, what kind of thing it is, and the text. */
export type Quote = [source: string, kind: string, text: string];

const HEADER = /^Arco handoff · quoted history(?: · [^\n]*)?\n/;

function quote(line: string): Quote | null {
  try {
    const row: unknown = JSON.parse(line);
    return Array.isArray(row) && row.length === 3 && row.every((part) => typeof part === "string") ? (row as Quote) : null;
  } catch {
    return null;
  }
}

/**
 * The first message to a model that takes over begins with what was said before: a header, a line of
 * JSON for each quote and an empty line. This parts that from the user's own words, by the same rule
 * as `split_handoff` in arco-proto. Null if the message has nothing of the kind.
 */
export function splitHandoff(content: ContentBlock[]): { quotes: Quote[]; content: ContentBlock[] } | null {
  const [head, ...rest] = content;
  if (head?.type !== "text") return null;
  const header = HEADER.exec(head.text)?.[0];
  if (!header) return null;
  const end = head.text.indexOf("\n\n", header.length);
  if (end <= header.length) return null;
  const quotes: Quote[] = [];
  for (const line of head.text.slice(header.length, end).split("\n")) {
    const row = quote(line);
    if (!row) return null;
    quotes.push(row);
  }
  const text = head.text.slice(end + 2);
  return { quotes, content: text ? [{ type: "text", text }, ...rest] : rest };
}
