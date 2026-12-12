import { useSyncExternalStore } from "react";

type Highlight = (code: string, lang: string | undefined) => string | null;

let loaded: Highlight | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();

function load() {
  loading ??= import("./highlighter").then((module) => {
    loaded = module.highlightCode;
    for (const listener of listeners) listener();
  });
  return loading;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  void load();
  return () => {
    listeners.delete(listener);
  };
}

/** highlight.js is loaded on first use, so the first paint does not wait for it. */
export function useHighlighter(): Highlight | null {
  return useSyncExternalStore(subscribe, () => loaded);
}

/** Closes and reopens highlight spans that cross a source line break. */
export function splitHighlighted(html: string) {
  const lines: string[] = [];
  const open: string[] = [];
  let current = "";
  let last = 0;
  for (const match of html.matchAll(/<span[^>]*>|<\/span>|\n/g)) {
    const index = match.index ?? 0;
    current += html.slice(last, index);
    last = index + match[0].length;
    if (match[0] === "\n") {
      lines.push(current + "</span>".repeat(open.length));
      current = open.join("");
    } else if (match[0] === "</span>") {
      open.pop();
      current += match[0];
    } else {
      open.push(match[0]);
      current += match[0];
    }
  }
  lines.push(current + html.slice(last));
  return lines;
}
