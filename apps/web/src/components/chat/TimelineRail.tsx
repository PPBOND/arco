import { useMemo, useRef, useState } from "react";
import type { Item } from "~/api/types";
import { useT } from "~/i18n";
import { splitHandoff } from "~/lib/handoff";
import { cn } from "~/lib/utils";

export type TimelineMarker = { id: string; ordinal: number; approval: boolean; label: string };

export function timelineMarkers(items: readonly Item[]): TimelineMarker[] {
  const turns = new Set<string>();
  const markers: TimelineMarker[] = [];
  for (const item of items) {
    if (item.type === "request" && item.body.type === "permission") {
      markers.push({ id: item.id, ordinal: item.ordinal, approval: true, label: item.title });
    } else if (item.type === "user_message" && item.from?.type !== "arco") {
      if (item.turnId && turns.has(item.turnId)) continue;
      if (item.turnId) turns.add(item.turnId);
      const label = (splitHandoff(item.content)?.content ?? item.content).find((block) => block.type === "text")?.text.trim().replace(/\s+/g, " ").slice(0, 110) ?? "";
      markers.push({ id: item.id, ordinal: item.ordinal, approval: false, label });
    }
  }
  return markers;
}

const markerY = (index: number, total: number) => 3 + (94 * index) / Math.max(1, total - 1);

export function TimelineRail({ markers, onJump }: { markers: TimelineMarker[]; onJump: (marker: TimelineMarker) => void }) {
  const t = useT();
  const [selected, setSelected] = useState<string | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  const dragging = useRef(false);
  const last = markers.length - 1;
  const paths = useMemo(() => {
    const turns: string[] = [];
    const approvals: string[] = [];
    const positions = new Map<string, number>();
    markers.forEach((marker, index) => {
      positions.set(marker.id, index);
      const y = markerY(index, markers.length);
      (marker.approval ? approvals : turns).push(`M${marker.approval ? 1 : 3} ${y}H9`);
    });
    return { turns: turns.join(""), approvals: approvals.join(""), positions };
  }, [markers]);
  const index = preview ?? (selected === null ? last : paths.positions.get(selected) ?? last);
  const current = markers[index];

  if (!current || last < 1) return null;
  const label = current.label || t(current.approval ? "thread.railApproval" : "thread.railTurn");

  function pick(next: number) {
    const marker = markers[Math.max(0, Math.min(last, next))];
    if (!marker) return;
    setSelected(marker.id);
    onJump(marker);
  }

  function position(element: HTMLElement, y: number) {
    const rect = element.getBoundingClientRect();
    const ratio = ((y - rect.top) / Math.max(1, rect.height) - 0.03) / 0.94;
    return Math.max(0, Math.min(last, Math.round(ratio * last)));
  }

  return (
    <div
      role="slider"
      tabIndex={0}
      aria-label={t("thread.rail")}
      aria-orientation="vertical"
      aria-valuemin={1}
      aria-valuemax={last + 1}
      aria-valuenow={index + 1}
      aria-valuetext={label}
      className="group/rail absolute inset-y-5 end-[var(--thread-rail-end,12px)] z-10 w-[var(--thread-rail-width,20px)] touch-none cursor-ns-resize rounded-md outline-none hover:bg-muted/80 focus-visible:bg-muted focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        dragging.current = true;
        event.currentTarget.setPointerCapture(event.pointerId);
        setPreview(position(event.currentTarget, event.clientY));
      }}
      onPointerMove={(event) => {
        if (dragging.current || event.pointerType === "mouse") setPreview(position(event.currentTarget, event.clientY));
      }}
      onPointerLeave={() => { if (!dragging.current) setPreview(null); }}
      onPointerUp={(event) => {
        if (!dragging.current) return;
        dragging.current = false;
        pick(position(event.currentTarget, event.clientY));
        setPreview(null);
      }}
      onLostPointerCapture={() => { dragging.current = false; setPreview(null); }}
      onKeyDown={(event) => {
        const next = { ArrowUp: index - 1, ArrowDown: index + 1, PageUp: index - 10, PageDown: index + 10, Home: 0, End: last }[event.key];
        if (next === undefined) return;
        event.preventDefault();
        event.stopPropagation();
        setPreview(null);
        pick(next);
      }}
    >
      <svg aria-hidden className="pointer-events-none mx-auto h-full w-2" viewBox="0 0 10 100" preserveAspectRatio="none" fill="none">
        <path d="M9 3V97" className="stroke-border" vectorEffect="non-scaling-stroke" />
        <path d={paths.turns} className="stroke-muted-foreground/55" vectorEffect="non-scaling-stroke" />
        <path d={paths.approvals} className="stroke-warning-foreground" vectorEffect="non-scaling-stroke" />
        <path
          d={`M0 ${markerY(index, markers.length)}H10`}
          className={cn("stroke-ring stroke-2 opacity-0 group-hover/rail:opacity-100 group-focus-visible/rail:opacity-100", preview !== null && "opacity-100")}
          vectorEffect="non-scaling-stroke"
        />
      </svg>
      {preview !== null ? (
        <span aria-hidden style={{ top: `${markerY(index, markers.length)}%` }}
          className="pointer-events-none absolute end-full me-1 w-max max-w-56 -translate-y-1/2 truncate rounded-md border bg-popover px-2 py-1 text-xs text-popover-foreground shadow-sm">
          {label}
        </span>
      ) : null}
    </div>
  );
}
