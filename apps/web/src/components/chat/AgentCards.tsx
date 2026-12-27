import type { ItemOf } from "~/api/types";
import { htmlLangTag, useLang, useT } from "~/i18n";
import { asked, excerpt, runsOn } from "~/lib/agentCards";
import { relativeTime } from "~/lib/format";
import { isRunning } from "~/lib/sidebarPlaces";
import { stoppable } from "~/lib/turnRunning";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { useLiveItem } from "~/state/liveText";
import { AgentIcon } from "../AgentIcon";
import { StopMark } from "../ui/primitives";
import { childResult, childTaskTitle } from "./childActivity";
import { ChildResultIcon } from "./ChildOutcome";

type Call = ItemOf<"tool_call">;

const TONES: Partial<Record<NonNullable<ReturnType<typeof childResult>>, string>> = {
  completed: "bg-success/10 text-success-foreground",
  failed: "bg-error/10 text-error-foreground",
  waiting: "bg-warning/10 text-warning-foreground",
  max_tokens: "bg-warning/10 text-warning-foreground",
  refusal: "bg-warning/10 text-warning-foreground",
};

/** The agents that work for a conversation. Those that started one after the other stand in a grid. */
export function AgentCards({ items, threadId }: { items: Call[]; threadId: string }) {
  // While the conversation itself works, its own mark moves. Otherwise that of one agent does.
  const moving = useStore((s) => {
    if (isRunning(s.threads[threadId] ?? s.open[threadId]?.summary ?? { status: "idle" })) return null;
    const children = items.flatMap((item) => item.childThreadIds);
    return children.find((id) => (s.threads[id] ?? s.open[id]?.summary)?.status === "running") ?? null;
  });
  return (
    <div className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,300px),1fr))] gap-3 py-1.5">
      {items.map((item) => <CardOfCall key={item.id} item={item} threadId={threadId} moving={moving} />)}
    </div>
  );
}

function CardOfCall({ item: base, threadId, moving }: { item: Call; threadId: string; moving: string | null }) {
  const item = useLiveItem(threadId, base) as Call;
  return item.childThreadIds.map((childId) => <AgentCard key={childId} childId={childId} call={item} parentId={threadId} moves={childId === moving} />);
}

/** Who works, on what, and below that its task or how its last answer begins. The steps of its work
 *  stay in its own session. The card always has the same height, so an answer that comes in moves
 *  nothing that somebody reads. */
function AgentCard({ childId, call, parentId, moves }: { childId: string; call: Call; parentId: string; moves: boolean }) {
  const t = useT();
  const lang = useLang();
  const child = useStore((s) => s.threads[childId] ?? s.open[childId]?.summary);
  // One that has yet to start has no session that says which agent it is.
  const named = child?.agentId ?? (childId.startsWith("starting:") ? asked(call, "agent") : childId.split(":")[0]!);
  const agent = useStore((s) => s.agents.find((entry) => entry.id === named || entry.name.toLowerCase() === named.toLowerCase()));
  const agentId = agent?.id ?? named;
  const name = agent?.name ?? named;
  const active = useStore((s) => s.rightDrawer?.kind === "child" && s.rightDrawer.threadId === childId);
  const result = childResult(child, call, call.status === "in_progress");
  const state = result === "completed" ? t("notify.finished") : result === "failed" ? t("item.failed")
    : result === "running" ? t("status.running") : result === "waiting" ? t("status.awaiting_input")
    : result ? t(`item.stop.${result}`) : null;
  const title = childTaskTitle(child, call) || call.title.trim() || t("drawer.child");
  const model = runsOn(child, call);
  const end = result === "running" ? undefined : child?.lastTurn?.endedAt;
  const failure = result === "failed" ? child?.lastTurn?.error : undefined;
  const answer = result === "completed" || result === "max_tokens" ? excerpt(child?.preview ?? "") : "";
  const words = answer || failure || excerpt(asked(call, "prompt").slice(0, 400));
  return (
    <div data-agent-card={childId} data-item-id={call.id} className={cn("group/card relative flex min-w-0 max-w-[400px] flex-col rounded-[14px] border bg-card transition-colors hover:border-foreground/20", active && "border-primary/50")}>
      <button type="button" onClick={() => actions.navigate({ view: "thread", threadId: childId })}
        aria-label={[title, name, state, t("drawer.openFull")].filter(Boolean).join(" · ")}
        className="flex min-w-0 cursor-pointer flex-col rounded-[14px] px-3.5 pt-3.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
        <span className="flex w-full min-w-0 items-center gap-2.5">
          <span className="grid size-8.5 shrink-0 place-items-center rounded-[10px] border border-foreground/5 bg-foreground/4"><AgentIcon agentId={agentId} className="size-4.5" /></span>
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="truncate text-sm leading-[19px] font-semibold">{name}</span>
            {model ? <span className="truncate text-xs leading-[15px] text-muted-foreground" title={model}>{model}</span> : null}
          </span>
          {state ? (
            <span className={cn("flex h-6 shrink-0 items-center gap-1.5 rounded-full ps-1.5 pe-2.5 text-xs font-medium", TONES[result!] ?? "bg-foreground/6 text-muted-foreground")}>
              <ChildResultIcon activity={result} call={call} why={child?.lastTurn?.error} still={!moves} />
              {state}
            </span>
          ) : null}
        </span>
        <span className="mt-3 w-full truncate text-[13.5px] leading-5 font-medium group-hover/card:text-info-foreground">{title}</span>
        <span className={cn("mt-1 line-clamp-3 h-[63px] w-full text-[13px] leading-[21px] [overflow-wrap:anywhere]",
          answer ? "text-foreground/76" : failure ? "text-error-foreground" : "text-muted-foreground")}>{words}</span>
      </button>
      <div className="flex h-9.5 items-center gap-1 ps-3.5 pe-2 pb-1">
        {end ? <span className="text-xs tabular-nums text-muted-foreground">{hour(end, lang) ?? relativeTime(end, t)}</span> : null}
        <span className="flex-1" />
        {stoppable(child) ? (
          <button type="button" title={t("item.stopChild")} aria-label={`${t("item.stopChild")} · ${title}`}
            onClick={() => void actions.interrupt(childId)} className="cursor-pointer rounded-lg p-2 text-muted-foreground hover:bg-destructive/10 hover:text-error">
            <StopMark />
          </button>
        ) : null}
        <button type="button" aria-pressed={active} aria-label={`${t("item.inspect")} · ${title}`}
          onClick={() => actions.openChildDrawer(childId, undefined, parentId)}
          className="cursor-pointer rounded-lg px-2 py-1 text-[12.5px] text-foreground/70 hover:bg-foreground/6 hover:text-foreground">
          {t("item.inspect")}
        </button>
      </div>
    </div>
  );
}

/** The time of day of an answer from the last day. */
function hour(ts: number, lang: Parameters<typeof htmlLangTag>[0]) {
  if (Date.now() - ts >= 24 * 3_600_000) return null;
  return new Date(ts).toLocaleTimeString(htmlLangTag(lang), { hour: "2-digit", minute: "2-digit", hour12: false });
}
