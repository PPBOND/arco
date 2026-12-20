import type { WorkflowStep } from "~/api/bindings/WorkflowStep";

const ROW_GAP = 60;
export const TOP = 88;

export interface Box {
  x: number;
  y: number;
  cx: number;
  cy: number;
  w: number;
  h: number;
}

export interface Layout {
  boxes: Record<string, Box>;
  roots: string[];
  startX: number;
  width: number;
  height: number;
}

/** Rows by longest path along `next`, so a merge sits below all of its branches. */
export function layoutSteps(steps: WorkflowStep[], available: number, expanded?: Set<string>): Layout {
  const rank: Record<string, number> = {};
  for (const step of steps) rank[step.id] = 0;
  // `next` is acyclic (the core checks it), so steps.length passes settle every rank.
  for (let pass = 0; pass < steps.length; pass++) {
    let changed = false;
    for (const step of steps) {
      for (const next of step.next) {
        if (rank[next] !== undefined && rank[next]! < rank[step.id]! + 1) {
          rank[next] = rank[step.id]! + 1;
          changed = true;
        }
      }
    }
    if (!changed) break;
  }
  const rows: WorkflowStep[][] = [];
  for (const step of steps) (rows[rank[step.id]!] ??= []).push(step);
  const widest = Math.max(1, ...rows.map((row) => row?.length ?? 0));
  const gap = available < 790 ? 38 : 52;
  const w = Math.min(296, Math.max(248, (available - 112 - (widest - 1) * gap) / widest));
  const width = Math.max(available, widest * w + (widest - 1) * gap + 104);
  const boxes: Record<string, Box> = {};
  let right = width;
  let bottom = TOP;
  let y = TOP;
  rows.forEach((row) => {
    if (!row) return;
    const span = row.length * w + (row.length - 1) * gap;
    let tallest = 0;
    row.forEach((step, column) => {
      const x = step.y > 0 ? Math.max(40, Math.min(step.x, 12000)) : (width - span) / 2 + column * (w + gap);
      const top = step.y > 0 ? Math.max(TOP, Math.min(step.y, 16000)) : y;
      const h = expanded?.has(step.id) ? (step.sendBack.length ? 286 : 218) : expanded ? 174 : 184;
      tallest = Math.max(tallest, h);
      boxes[step.id] = { x, y: top, w, h, cx: x + w / 2, cy: top + h / 2 };
      right = Math.max(right, x + w + 50);
      bottom = Math.max(bottom, top + h + ROW_GAP);
    });
    y += tallest + ROW_GAP;
  });
  return { boxes, roots: (rows[0] ?? []).map((s) => s.id), startX: width / 2, width: right, height: Math.max(TOP + y, bottom) };
}

export function forwardPath(from: Box, to: Box) {
  const x1 = from.cx;
  const y1 = from.y + from.h;
  const x2 = to.cx;
  const y2 = to.y - 4;
  const bend = Math.max(28, (y2 - y1) * 0.55);
  return `M ${x1} ${y1} C ${x1} ${y1 + bend}, ${x2} ${y2 - bend}, ${x2} ${y2}`;
}

/** A send-back line around the outside of every card between the two steps. */
export function backPath(from: Box, to: Box, layout: Layout, lane: number) {
  const top = Math.min(from.y, to.y);
  const bottom = Math.max(from.y + from.h, to.y + to.h);
  const between = Object.values(layout.boxes).filter((b) => b.y + b.h >= top && b.y <= bottom);
  const left = (from.cx + to.cx) / 2 < layout.width / 2;
  const edge = left ? Math.min(...between.map((b) => b.x)) : Math.max(...between.map((b) => b.x + b.w));
  const control = left ? edge - 56 - lane * 16 : edge + 56 + lane * 16;
  const sx = left ? from.x : from.x + from.w;
  const tx = left ? to.x : to.x + to.w;
  const sy = from.cy + 12;
  const ty = to.cy - 12;
  const mid = 0.125 * sx + 0.75 * control + 0.125 * tx;
  const outside = left ? mid - 6 : mid + 6;
  const middle = (left ? outside < 136 : outside > layout.width - 136) && to.x > to.w && layout.width - to.x - to.w > to.w;
  const badgeX = middle ? to.cx + (left ? 60 : -60) : left ? Math.max(136, outside) : Math.min(layout.width - 136, outside);
  return {
    d: `M ${sx} ${sy} C ${control} ${sy}, ${control} ${ty}, ${tx} ${ty}`,
    badgeX,
    badgeY: badgeX === outside ? (sy + ty) / 2 : Math.max(...between.filter((b) => b.y === to.y).map((b) => b.y + b.h)) + ROW_GAP / 2,
    left,
  };
}
