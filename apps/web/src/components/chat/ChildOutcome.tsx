import { BanIcon, CircleAlertIcon, CircleCheckIcon } from "~/components/icons";
import type { Item, ItemOf, ThreadSummary } from "~/api/types";
import { type Translate, useT } from "~/i18n";
import { Spinner } from "../ui/primitives";
import { childActivity, childResult, exitCodeOf } from "./childActivity";
import { useStore } from "~/state/store";

type Call = ItemOf<"tool_call">;

export function callOfChild(items: Item[], childId: string): Call | undefined {
  return items.findLast((item): item is Call => item.type === "tool_call" && item.childThreadIds.includes(childId));
}

function failureLabel(call: Call, t: Translate) {
  const code = exitCodeOf(call);
  return code === null ? t("item.launchFailed") : `${t("item.launchFailed")} · ${t("item.exitCode", { code })}`;
}

/** An idle session and a successful launch do not establish a child outcome. */
export function ChildOutcome({ parentId, childId, child, call, callRunning }: {
  parentId: string; childId: string; child: ThreadSummary | undefined; call: Call | undefined; callRunning: boolean
}) {
  const latest = useStore((s) => childActivity(s.open[parentId]?.items, childId, call, parentId));
  return <ChildResultIcon activity={childResult(child, call, callRunning, latest)} call={call} />;
}

export function ChildResultIcon({ activity, call }: { activity: ReturnType<typeof childResult>; call?: Call }) {
  const t = useT();
  if (call?.status === "failed") {
    const label = failureLabel(call, t);
    return (
      <span role="img" aria-label={label} title={label} className="inline-flex shrink-0">
        <CircleAlertIcon className="size-3.5 text-error" />
      </span>
    );
  }
  if (activity === "running") {
    return <Spinner aria-label={t("status.running")} className="size-3.5 shrink-0 text-info-foreground" />;
  }
  if (activity === "completed") return <CircleCheckIcon aria-label={t("notify.finished")} className="size-3.5 shrink-0 text-success" />;
  if (activity === "failed") return <CircleAlertIcon aria-label={t("item.failed")} className="size-3.5 shrink-0 text-error" />;
  if (activity === "cancelled") return <BanIcon aria-label={t("item.stop.cancelled")} className="size-3.5 shrink-0 text-muted-foreground" />;
  return null;
}
