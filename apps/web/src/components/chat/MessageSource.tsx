import type { ChildTurn, ItemOf } from "~/api/types";
import { CornerDownRightIcon } from "~/components/icons";
import { useT } from "~/i18n";
import { calledInNews } from "~/lib/childSessions";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { AgentIcon } from "../AgentIcon";
import { childTaskTitle } from "./childActivity";
import { ChildResultIcon } from "./ChildOutcome";

/** How turns of child sessions ended, in place of the words in which the agent reads of them. */
export function ChildNews({ item, news }: { item: ItemOf<"user_message">; news: ChildTurn[] }) {
  const text = item.content.map((block) => (block.type === "text" ? block.text : "")).join("\n");
  return (
    <div data-child-news className="flex w-fit max-w-full flex-col rounded-xl border p-[3px]">
      {news.map((turn, index) => (
        <NewsLine key={index} turn={turn} called={calledInNews(text, turn.threadId)} />
      ))}
    </div>
  );
}

const OUTCOMES = { ended: "completed", stopped: "cancelled", failed: "failed" } as const;
const LINE = "flex min-h-7.5 min-w-0 items-center gap-2 rounded-[9px] px-2 text-left text-[13px] leading-5";

function NewsLine({ turn, called }: { turn: ChildTurn; called?: string }) {
  const t = useT();
  const child = useStore((s) => s.threads[turn.threadId] ?? s.open[turn.threadId]?.summary);
  const title = childTaskTitle(child) || called || t("drawer.child");
  const body = (
    <>
      {child ? <AgentIcon agentId={child.agentId} className="size-4 shrink-0" /> : <CornerDownRightIcon className="size-4 shrink-0 text-muted-foreground" />}
      <span className={cn("min-w-0 truncate font-medium", child && "group-hover/news:text-info-foreground")} title={title}>{title}</span>
      <ChildResultIcon activity={OUTCOMES[turn.result]} />
      {turn.turn && turn.turn > 1 ? <span className="shrink-0 text-xs text-muted-foreground">{t("item.childTurn", { n: turn.turn })}</span> : null}
    </>
  );
  // There is no session behind one that never started.
  if (!child) return <div className={LINE}>{body}</div>;
  return (
    <button type="button" onClick={() => actions.navigate({ view: "thread", threadId: turn.threadId })}
      className={cn(LINE, "group/news cursor-pointer outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring")}>
      {body}
    </button>
  );
}

/** The conversation whose agent wrote the message below. */
export function ParentName({ threadId }: { threadId: string }) {
  const t = useT();
  const parent = useStore((s) => s.threads[threadId] ?? s.open[threadId]?.summary);
  return (
    <button type="button" title={t("thread.openParent")} onClick={() => actions.navigate({ view: "thread", threadId })}
      className="flex max-w-[80%] min-w-0 cursor-pointer items-center gap-1.5 rounded-md text-[13px] leading-5 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring">
      <AgentIcon agentId={parent?.agentId ?? threadId.split(":")[0]!} className="size-4 shrink-0" />
      <span className="min-w-0 truncate font-medium text-info-foreground">{parent?.title || t("thread.parent")}</span>
    </button>
  );
}
