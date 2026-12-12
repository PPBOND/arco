import type { Token, Tokens } from "marked";
import { lexMarkdown } from "./markdownLexer";

export type ReviewBlock = { token: Token; start: number; end: number };
export type ReviewPage = { page: number; total: number; blocks: ReviewBlock[] };
export type SourceRange = [start: number, end: number];
export type ReviewSource = {
  reviewRange?: SourceRange;
  reviewCodeLines?: number[];
  reviewTableLines?: number[];
};
const MAX_NODES = 180;
const MAX_CHARS = 16_384;
const CHUNK_CHARS = 8192;
const CHUNK_LINES = 48;

function nodes(token: Token) {
  const pending: unknown[] = [token];
  let count = 0;
  while (pending.length && count <= MAX_NODES) {
    const node = pending.pop();
    if (!node || typeof node !== "object") continue;
    count++;
    if (Array.isArray(node)) {
      for (let index = 0; index < Math.min(node.length, MAX_NODES + 1); index++) pending.push(node[index]);
    } else {
      const record = node as Record<string, unknown>;
      pending.push(record.tokens, record.items, record.header, record.rows);
    }
  }
  return pending.length ? MAX_NODES + 1 : count;
}

function offsets(text: string) {
  const starts = [0];
  for (let index = text.indexOf("\n"); index !== -1; index = text.indexOf("\n", index + 1)) starts.push(index + 1);
  return starts;
}

function listOffsets(list: Tokens.List) {
  let offset = 0;
  return list.items.map((item) => {
    while (!list.raw.startsWith(item.raw, offset) && offset < list.raw.length && /\s/.test(list.raw[offset]!)) offset++;
    const start = offset;
    const body = item.raw.trimEnd();
    const matches = list.raw.startsWith(body, offset);
    if (matches) offset += list.raw.startsWith(item.raw, offset) ? item.raw.length : body.length;
    return { start, end: start + body.length, matches };
  });
}

export function reviewPages(text: string): ReviewBlock[][] {
  const source = text.replace(/\r\n/g, "\n");
  const normalized = source.replace(/\r/g, "\n");
  const starts = offsets(source);
  function lineAt(offset: number) {
    let low = 0;
    let high = starts.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (starts[mid]! <= offset) low = mid + 1;
      else high = mid;
    }
    return low;
  }
  const sourceRange = (from: number, to: number): SourceRange => [lineAt(from), lineAt(Math.max(from, to - 1))];
  const codeLines = (text: string, base: number) => offsets(text).map((offset) => lineAt(base + offset));

  function markInline(tokens: Token[], raw: string, base: number) {
    let cursor = 0;
    for (const token of tokens) {
      if (!raw.startsWith(token.raw, cursor)) break;
      const from = base + cursor;
      (token as Token & ReviewSource).reviewRange = sourceRange(from, from + token.raw.trimEnd().length);
      markChildren(token, from);
      cursor += token.raw.length;
    }
  }

  function markChildren(token: Token, base: number) {
    if (!("tokens" in token) || !Array.isArray(token.tokens) || !token.tokens.length) return;
    const children = token.tokens as Token[];
    const rendered = children.map((child) => child.raw).join("");
    const offset = token.raw.indexOf(rendered);
    if (offset >= 0) markInline(children, rendered, base + offset);
  }

  function markSource(token: Token & ReviewSource, base: number) {
    if (token.type === "code" && !token.reviewCodeLines) {
      const opener = /^ {0,3}(\x60{3,}|~{3,})[^\n]*\n/.exec(token.raw);
      const lines = offsets(token.raw.slice(opener?.[0].length ?? 0));
      token.reviewCodeLines = lines.map((offset) => lineAt(base + (opener?.[0].length ?? 0) + offset));
    } else if (token.type === "list") {
      const list = token as Tokens.List;
      const ranges = listOffsets(list);
      if (ranges.every((range) => range.matches)) {
        list.items.forEach((item, index) => {
          const { start, end } = ranges[index]!;
          (item as Tokens.ListItem & ReviewSource).reviewRange = sourceRange(base + start, base + end);
          markChildren(item, base + start);
        });
      }
    } else if (token.type === "table" && !token.reviewTableLines) {
      const lines = codeLines(token.raw, base);
      token.reviewTableLines = [lines[0]!, ...lines.slice(2)];
    } else if (token.type === "paragraph" || token.type === "heading") {
      markChildren(token, base);
    }
  }

  const pages: ReviewBlock[][] = [];
  let page: ReviewBlock[] = [];
  let weight = 0;
  let chars = 0;
  const append = (token: Token, from: number, to: number, cost: number) => {
    if (page.length && (weight + cost > MAX_NODES || chars + token.raw.length > MAX_CHARS)) {
      pages.push(page);
      page = [];
      weight = chars = 0;
    }
    if (from >= 0) markSource(token, from);
    const [start, end] = from < 0 ? [0, 0] : sourceRange(from, to);
    page.push({ token, start, end });
    weight += cost;
    chars += token.raw.length;
  };

  function literal(raw: string, base: number, lang?: string, prefix = 0, suffix = raw.length) {
    for (let start = prefix; start < suffix;) {
      let end = start;
      for (let count = 0; count < CHUNK_LINES && end < suffix; count++) {
        const newline = raw.indexOf("\n", end);
        const next = newline < 0 ? suffix : Math.min(suffix, newline + 1);
        if (next - start > CHUNK_CHARS) {
          if (start === end) end = Math.min(suffix, start + CHUNK_CHARS);
          break;
        }
        end = next;
      }
      // Keep paired UTF-16 code units together when a single line exceeds the chunk limit.
      if (end < suffix && /[\uD800-\uDBFF]/.test(raw[end - 1] ?? "")) end--;
      const body = raw.slice(start, end);
      const token: Tokens.Code & ReviewSource & { reviewPlain?: true } = {
        type: "code", raw: body, text: body.replace(/\n$/, ""), lang,
        ...(base >= 0 ? { reviewCodeLines: codeLines(body, base + start) } : {}),
        ...(body.length > 2048 ? { reviewPlain: true } : {}),
      };
      const from = start === prefix ? 0 : start;
      const to = end === suffix ? raw.trimEnd().length : end - Number(body.endsWith("\n"));
      append(token, base < 0 ? -1 : base + from, base < 0 ? -1 : base + to, MAX_NODES);
      start = end;
    }
  }

  function emit(token: Token, base: number) {
    const raw = token.raw;
    const end = raw.trimEnd().length;
    const cost = nodes(token);
    const codeLines = token.type === "code" && raw.length <= 2048 ? offsets(raw).length : 0;
    if (cost <= MAX_NODES && raw.length <= MAX_CHARS && (token.type !== "code" || codeLines > 0 && codeLines <= CHUNK_LINES)) {
      const weight = token.type === "code" ? Math.min(MAX_NODES, 6 + codeLines * 2 + Math.ceil(raw.length / 16)) : cost;
      append(token, base, base < 0 ? -1 : base + end, weight);
      return;
    }
    if (token.type === "list") {
      const list = token as Tokens.List;
      const ranges = listOffsets(list);
      if (ranges.every((range) => range.matches)) {
        for (let index = 0; index < list.items.length;) {
          let count = 0;
          let weight = 2;
          const start = ranges[index]!.start;
          while (count < 24 && index + count < list.items.length) {
            const item = list.items[index + count]!;
            const itemWeight = nodes(item);
            if (weight + itemWeight > MAX_NODES || ranges[index + count]!.end - start > MAX_CHARS) break;
            count++;
            weight += itemWeight;
          }
          const stop = ranges[index + Math.max(1, count) - 1]!.end;
          if (count) {
            append({ ...list, raw: raw.slice(start, stop), items: list.items.slice(index, index + count),
              start: list.ordered ? Number(list.start) + index : "" }, base < 0 ? -1 : base + start, base < 0 ? -1 : base + stop, weight);
          } else {
            literal(raw.slice(start, stop), base < 0 ? -1 : base + start);
          }
          index += Math.max(count, 1);
        }
        return;
      }
    }
    if (token.type === "table") {
      const table = token as Tokens.Table;
      const lines = offsets(raw);
      if (lines.length >= table.rows.length + 2) {
        let index = 0;
        while (index < table.rows.length) {
          const start = index === 0 ? 0 : lines[index + 2]!;
          let count = Math.min(12, table.rows.length - index);
          let part: Tokens.Table & ReviewSource;
          let cost: number;
          let stop: number;
          do {
            stop = Math.min(end, (lines[index + count + 2] ?? (end + 1)) - 1);
            part = { ...table, raw: raw.slice(start, stop), rows: table.rows.slice(index, index + count) };
            cost = nodes(part);
            if (cost <= MAX_NODES && part.raw.length <= MAX_CHARS) break;
            if (count === 1) break;
            count = Math.max(1, Math.floor(count / 2));
          } while (count > 0);
          if (cost! <= MAX_NODES && part!.raw.length <= MAX_CHARS) {
            if (base >= 0) part!.reviewTableLines = [lineAt(base), ...lines.slice(index + 2, index + count + 2).map((offset) => lineAt(base + offset))];
            append(part!, base < 0 ? -1 : base + start, base < 0 ? -1 : base + stop!, cost!);
          } else {
            literal(raw.slice(start, stop!), base < 0 ? -1 : base + start);
          }
          index += count;
        }
        if (table.rows.length) return;
      }
    }
    if (token.type === "code") {
      const opener = /^ {0,3}(\x60{3,}|~{3,})[^\n]*\n/.exec(raw);
      const closer = /\n {0,3}(\x60{3,}|~{3,})[ \t]*$/.exec(raw.trimEnd());
      const closed = opener && closer && opener[1]![0] === closer[1]![0] && opener[1]!.length <= closer[1]!.length;
      literal(raw, base, (token as Tokens.Code).lang, opener?.[0].length, closed ? closer.index + 1 : raw.length);
    } else {
      literal(raw, base);
    }
  }

  let cursor = 0;
  let mapped = true;
  let tokens: Token[];
  try {
    tokens = lexMarkdown(text);
  } catch {
    literal(normalized, 0);
    if (page.length) pages.push(page);
    return pages;
  }
  for (const token of tokens) {
    mapped &&= normalized.startsWith(token.raw, cursor);
    if (token.type !== "space" && token.type !== "def") emit(token, mapped ? cursor : -1);
    cursor += token.raw.length;
  }
  if (page.length) pages.push(page);
  return pages;
}
