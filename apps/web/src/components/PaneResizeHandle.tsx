import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";

type ResizePointer = React.PointerEvent<HTMLDivElement>;

/** Keep both panes at their current widths until the pointer releases the guide. */
export function PaneResizeHandle({ side, className, label, resolveWidth, onResize, onReset }: {
  side: "left" | "right";
  className?: string;
  label?: string;
  resolveWidth: (width: number, containerWidth: number) => number;
  onResize: (width: number, containerWidth: number) => void;
  onReset: () => void;
}) {
  const t = useT();
  const drag = useRef<{ pointerId: number; x: number; edge: number; width: number; containerWidth: number } | null>(null);
  const guide = useRef<HTMLDivElement>(null);
  const [initialEdge, setInitialEdge] = useState<number | null>(null);
  const direction = side === "left" ? 1 : -1;

  const onPointerDown = (event: ResizePointer) => {
    if (event.button !== 0 || drag.current) return;
    const pane = event.currentTarget.parentElement;
    if (!pane) return;
    const { left, right, width } = pane.getBoundingClientRect();
    const edge = side === "left" ? right : left;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = {
      pointerId: event.pointerId,
      x: event.clientX,
      edge,
      width,
      containerWidth: pane.parentElement?.clientWidth ?? width,
    };
    setInitialEdge(edge);
  };

  const onPointerMove = (event: ResizePointer) => {
    const start = drag.current;
    if (!start || start.pointerId !== event.pointerId || !guide.current) return;
    const width = resolveWidth(start.width + direction * (event.clientX - start.x), start.containerWidth);
    guide.current.style.transform = `translateX(${start.edge + direction * (width - start.width)}px)`;
  };

  const finish = (event: ResizePointer) => {
    const start = drag.current;
    if (!start || start.pointerId !== event.pointerId) return;
    drag.current = null;
    setInitialEdge(null);
    // A click on the handle is also the first half of its double-click reset.
    if (event.type === "pointerup" && event.clientX !== start.x) {
      onResize(resolveWidth(start.width + direction * (event.clientX - start.x), start.containerWidth), start.containerWidth);
    }
  };

  return (
    <>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label={label ?? t("drawer.resize")}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={finish}
        onPointerCancel={finish}
        onLostPointerCapture={finish}
        onDoubleClick={onReset}
        className={cn("absolute inset-y-0 hidden touch-none cursor-col-resize transition-colors hover:bg-ring/40 md:block", className)}
      />
      {initialEdge !== null ? createPortal(
        <div
          aria-hidden
          ref={guide}
          className="pointer-events-none fixed inset-y-0 left-0 z-[70] w-0.5 bg-ring will-change-transform"
          style={{ transform: `translateX(${initialEdge}px)` }}
        />,
        document.body,
      ) : null}
    </>
  );
}
