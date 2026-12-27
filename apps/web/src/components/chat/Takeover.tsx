import { useEffect, useMemo, useState } from "react";
import type { ConfigOption } from "~/api/types";
import { ChevronRightIcon, HistoryIcon } from "~/components/icons";
import { useT } from "~/i18n";
import { harnessName } from "~/lib/agents";
import type { Quote } from "~/lib/handoff";
import { cn } from "~/lib/utils";
import { loadModelNames, useModelTargets, usePast } from "~/state/pastHistory";
import { actions, useStore } from "~/state/store";
import { AgentIcon } from "../AgentIcon";
import { Button } from "../ui/button";
import { Spinner } from "../ui/primitives";
import { prepare } from "./OptionPicker";

function useAgentName(agentId: string) {
  return useStore((s) => s.agents.find((agent) => agent.id === agentId)?.name) ?? harnessName(agentId) ?? agentId;
}

/** What the agent calls the model, or the model as it was recorded if no list names it. */
function useModelName(threadId: string, agentId: string, recorded: string | null) {
  const open = useStore((s) => s.open[threadId]);
  const cwd = open?.summary.cwd ?? null;
  const own = open?.summary.agentId === agentId ? open.options.find((option) => option.category === "model") : undefined;
  const targets = useModelTargets((s) => (cwd ? s[cwd] : undefined));
  useEffect(() => { if (cwd && recorded) loadModelNames(cwd); }, [cwd, recorded]);
  return useMemo(() => {
    const listed: ConfigOption = {
      id: "model", name: "", description: null, category: "model", currentValue: "",
      choices: (targets ?? []).filter((target) => target.agentId === agentId)
        .map((target) => ({ value: target.model, name: target.label, description: null, group: null, danger: false })),
    };
    for (const option of [own, listed]) {
      const label = option && prepare(option).find((choice) => choice.value === recorded)?.label;
      if (label) return label;
    }
    return recorded;
  }, [own, targets, agentId, recorded]);
}

/** Messages of the open thread that a new snapshot left out, between here and the ones below. */
export interface Gap {
  loading: boolean;
  error: string | null;
  retry: () => void;
}

/** Who goes on from here. `next` is the segment that follows, or nothing for the open thread. */
export function TakeoverLine({ rowId, threadId, next, note, gap }: {
  rowId: string; threadId: string; next?: { threadId: string; model: string | null }; note: "empty" | "gone" | null; gap: Gap | null;
}) {
  const t = useT();
  const summary = useStore((s) => s.open[threadId]?.summary);
  const current = useStore((s) => s.open[threadId]?.options.find((option) => option.category === "model")?.currentValue);
  const agentId = next ? next.threadId.split(":")[0]! : summary?.agentId ?? threadId.split(":")[0]!;
  const agent = useAgentName(agentId);
  const model = useModelName(threadId, agentId, next ? next.model : current ?? summary?.model ?? null);
  return (
    <div data-row-id={rowId} data-takeover className="text-xs text-muted-foreground">
      {note ? <p className="pt-4 text-center">{t(note === "gone" ? "past.gone" : "past.empty")}</p> : null}
      <div role="separator" className="flex items-center gap-2.5 py-5">
        <span className="h-px min-w-4 flex-1 bg-border" />
        <AgentIcon agentId={agentId} className="size-3.5 shrink-0" />
        <span className="min-w-0 truncate">{t("past.tookOver", { agent })}{model ? ` · ${model}` : null}</span>
        <span className="h-px min-w-4 flex-1 bg-border" />
      </div>
      {gap ? (
        <div className="flex min-h-6 items-center justify-center gap-2 pb-4">
          {gap.loading ? <><Spinner className="size-3" />{t("thread.loadingOlder")}</> : (
            <>
              {gap.error ? <span className="min-w-0 truncate">{t("past.failed", { error: gap.error })}</span> : null}
              <Button size="xs" variant="outline" onClick={gap.retry}>{t(gap.error ? "common.retry" : "thread.loadOlder")}</Button>
            </>
          )}
        </div>
      ) : null}
    </div>
  );
}

function QuoteLine({ quote: [source, kind, text] }: { quote: Quote }) {
  const t = useT();
  const agent = useAgentName(source.split(" / ")[0]!);
  return (
    <p className="whitespace-pre-wrap [overflow-wrap:anywhere]">
      <span className="font-medium text-muted-foreground">{t("past.said", { who: kind === "User" ? t("past.you") : agent })}</span>
      {text}
    </p>
  );
}

/** What Arco told the model that took over about the conversation so far. The user did not write it. */
export function QuotedHistory({ quotes }: { quotes: Quote[] }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div className="flex w-full max-w-[80%] flex-col items-end gap-1.5">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}
        className="flex min-h-7 cursor-pointer items-center gap-1.5 rounded-md px-1 text-xs text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <HistoryIcon className="size-3.5" />
        {t("past.quoted")}
        <ChevronRightIcon className={cn("size-3", open && "rotate-90")} />
      </button>
      {open ? (
        <div data-quoted-history className="flex max-h-80 w-full flex-col gap-2 overflow-y-auto rounded-xl border px-3.5 py-2.5 text-[13px] leading-relaxed">
          {quotes.map((quote, index) => <QuoteLine key={index} quote={quote} />)}
        </div>
      ) : null}
    </div>
  );
}

/** The thread that the conversation went on in, if this one has been succeeded. */
export function useSuccessor(threadId: string) {
  return usePast((s) => s[threadId]?.active === threadId ? undefined : s[threadId]);
}

export function SucceededNote({ active }: { active?: string }) {
  const t = useT();
  return (
    <div data-succeeded className="mx-auto mb-2 flex w-full max-w-(--chat-content-max-width) items-center gap-2 rounded-xl bg-muted py-2 ps-3.5 pe-2 text-sm">
      <HistoryIcon className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate text-muted-foreground">{t("past.viewOnly")}</span>
      {active && <Button size="sm" variant="outline" onClick={() => actions.navigate({ view: "thread", threadId: active })}>{t("past.goCurrent")}</Button>}
    </div>
  );
}
