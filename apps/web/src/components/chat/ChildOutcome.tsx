import { BanIcon, CircleAlertIcon, CircleCheckIcon, HandIcon, TriangleAlertIcon } from "~/components/icons";
import type { Item, ItemOf, ThreadSummary } from "~/api/types";
import { type Translate, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { WorkingMark } from "../ui/Activity";
import { childActivity, childResult, exitCodeOf } from "./childActivity";
import { unobservedBefore } from "./threadContext";
import { useStore } from "~/state/store";

type Call = ItemOf<"tool_call">;

export function callOfChild(items: Item[], childId: string): Call | undefined {
  return items.findLast((item): item is Call => item.type === "tool_call" && item.childThreadIds.includes(childId));
}

function failureLabel(call: Call, t: Translate) {
  const code = exitCodeOf(call);
  return code === null ? t("item.launchFailed") : `${t("item.launchFailed")} · ${t("item.exitCode", { code })}`;
}

/** A run outside Arco that ended at a tool nobody could approve. Its history shows the refused
 *  tool, but not that the session can go on from there. */
export function RefusedNote({ thread, className }: { thread: ThreadSummary | undefined; className?: string }) {
  const t = useT();
  if (!thread || thread.source !== "exec" || thread.status !== "error" || thread.live || thread.unseenFailureId || thread.lastTurn) return null;
  return (
    <div role="note" className={cn("flex items-start gap-2 rounded-xl border border-warning/40 bg-warning-surface/60 px-3 py-2 text-sm", className)}>
      <HandIcon className="mt-0.5 size-4 shrink-0 text-warning-foreground" />
      <span className="flex min-w-0 flex-col">
        <span>{t("thread.refused")}</span>
        {thread.resumable && <span className="text-muted-foreground">{t("thread.refusedContinue")}</span>}
      </span>
    </div>
  );
}

/** An idle session and a successful launch do not establish a child outcome. */
export function ChildOutcome({ parentId, childId, child, call, callRunning }: {
  parentId: string; childId: string; child: ThreadSummary | undefined; call: Call | undefined; callRunning: boolean
}) {
  const latest = useStore((s) => childActivity(s.open[parentId]?.items, childId, call, parentId));
  const settled = useStore((s) => {
    const parent = s.threads[parentId] ?? s.open[parentId]?.summary;
    const observed = !!parent && (parent.live || parent.status === "running" || parent.status === "awaiting_input");
    return !!call && call.ordinal <= unobservedBefore(observed, s.open[parentId]?.items);
  });
  return <ChildResultIcon activity={childResult(child, call, callRunning, latest, settled)} call={call} why={child?.lastTurn?.error} />;
}

/** `why` is what went wrong in the child itself. `still` where the parent's own mark moves beside it. */
export function ChildResultIcon({ activity, call, why, still }: { activity: ReturnType<typeof childResult>; call?: Call; why?: string; still?: boolean }) {
  const t = useT();
  if (activity === "failed") {
    const label = why ? `${t("item.failed")} · ${why}` : call?.status === "failed" ? failureLabel(call, t) : t("item.failed");
    return (
      <span role="img" aria-label={label} title={label} className="inline-flex shrink-0">
        <CircleAlertIcon className="size-3.5 text-error" />
      </span>
    );
  }
  if (activity === "running") {
    return <WorkingMark still={still} className="-m-0.5 size-4.5" />;
  }
  if (activity === "waiting") return <HandIcon aria-label={t("status.awaiting_input")} className="size-3.5 shrink-0 text-warning-foreground" />;
  if (activity === "completed") return <CircleCheckIcon aria-label={t("notify.finished")} className="size-3.5 shrink-0 text-success" />;
  if (activity === "cancelled") return <BanIcon aria-label={t("item.stop.cancelled")} className="size-3.5 shrink-0 text-muted-foreground" />;
  if (activity === "max_tokens") return <TriangleAlertIcon aria-label={t("item.stop.max_tokens")} className="size-3.5 shrink-0 text-warning-foreground" />;
  if (activity === "refusal") return <BanIcon aria-label={t("item.stop.refusal")} className="size-3.5 shrink-0 text-warning-foreground" />;
  return null;
}
