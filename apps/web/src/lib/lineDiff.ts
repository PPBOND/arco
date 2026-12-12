export type DiffLine = { kind: "add" | "del" | "ctx" | "hunk"; text: string };

// Keep equal edges, then align unique lines with a longest increasing subsequence.
function visitLineDiff(oldText: string, newText: string, emit: (kind: DiffLine["kind"], text: string) => void) {
  const old = oldText.split("\n");
  const next = newText.split("\n");
  let start = 0;
  let oldEnd = old.length;
  let nextEnd = next.length;
  while (start < oldEnd && start < nextEnd && old[start] === next[start]) {
    emit("ctx", old[start++]!);
  }
  while (oldEnd > start && nextEnd > start && old[oldEnd - 1] === next[nextEnd - 1]) {
    oldEnd--;
    nextEnd--;
  }

  const unique = (lines: string[], end: number) => {
    const positions = new Map<string, number>();
    for (let index = start; index < end; index++) {
      const text = lines[index]!;
      positions.set(text, positions.has(text) ? -1 : index);
    }
    return positions;
  };
  const left = unique(old, oldEnd);
  const right = unique(next, nextEnd);
  const pairs: [number, number][] = [];
  const tails: number[] = [];
  const previous: number[] = [];
  for (const [line, a] of left) {
    const b = right.get(line) ?? -1;
    if (a === -1 || b === -1) continue;
    let low = 0;
    let high = tails.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (pairs[tails[mid]!]![1] < b) low = mid + 1;
      else high = mid;
    }
    previous.push(low ? tails[low - 1]! : -1);
    tails[low] = pairs.length;
    pairs.push([a, b]);
  }
  const anchors: [number, number][] = [];
  for (let index = tails.at(-1) ?? -1; index >= 0; index = previous[index]!) anchors.push(pairs[index]!);
  anchors.reverse();

  let i = start;
  let j = start;
  const emitGap = (a: number, b: number) => {
    while (i < a && j < b && old[i] === next[j]) {
      emit("ctx", old[i++]!);
      j++;
    }
    let commonTail = 0;
    while (a - commonTail > i && b - commonTail > j &&
      old[a - commonTail - 1] === next[b - commonTail - 1]) commonTail++;
    while (i < a - commonTail) emit("del", old[i++]!);
    while (j < b - commonTail) emit("add", next[j++]!);
    while (i < a) emit("ctx", old[i++]!);
    j = b;
  };
  for (const [a, b] of anchors) {
    emitGap(a, b);
    emit("ctx", old[i++]!);
    j++;
  }
  emitGap(oldEnd, nextEnd);
  while (i < old.length) emit("ctx", old[i++]!);
}

export function lineDiff(oldText: string, newText: string): DiffLine[] {
  const rows: DiffLine[] = [];
  visitLineDiff(oldText, newText, (kind, text) => rows.push({ kind, text }));
  return rows;
}

function headerAt(text: string, start: number) {
  return text.startsWith("--- ", start) || text.startsWith("+++ ", start)
    || text.startsWith("diff --git", start) || text.startsWith("index ", start);
}

export function parseUnified(unified: string): DiffLine[] {
  const lines = unified.split("\n");
  if (!lines.some((line) => line.startsWith("@@"))) return lines.map((text) => ({ kind: "add", text }));
  return lines.filter((line) => !headerAt(line, 0)).map((line) => {
    if (line.startsWith("@@")) return { kind: "hunk", text: line };
    if (line.startsWith("+")) return { kind: "add", text: line.slice(1) };
    if (line.startsWith("-")) return { kind: "del", text: line.slice(1) };
    return { kind: "ctx", text: line.startsWith(" ") ? line.slice(1) : line };
  });
}

interface DiffText {
  unified: string | null;
  oldText: string | null;
  newText: string | null;
}

interface DiffSummary {
  additions: number;
  deletions: number;
}

const diffSummaries = new WeakMap<DiffText, DiffSummary>();

/** Counts for timeline summaries need no retained array of parsed rows. */
export function summarizeDiff(block: DiffText): DiffSummary {
  const cached = diffSummaries.get(block);
  if (cached) return cached;
  let additions = 0;
  let deletions = 0;
  if (block.unified || block.oldText === null) {
    const text = block.unified || block.newText || "";
    let hasHunk = false;
    let lines = 0;
    let start = 0;
    for (;;) {
      lines++;
      if (text.startsWith("@@", start)) hasHunk = true;
      else if ((text[start] === "+" || text[start] === "-") && !headerAt(text, start)) {
        if (text[start] === "+") additions++;
        else deletions++;
      }
      const newline = text.indexOf("\n", start);
      if (newline < 0) break;
      start = newline + 1;
    }
    if (!block.unified || !hasHunk) [additions, deletions] = [lines, 0];
  } else {
    visitLineDiff(block.oldText, block.newText ?? "", (kind) => {
      if (kind === "add") additions++;
      else if (kind === "del") deletions++;
    });
  }
  const summary = { additions, deletions };
  diffSummaries.set(block, summary);
  return summary;
}
