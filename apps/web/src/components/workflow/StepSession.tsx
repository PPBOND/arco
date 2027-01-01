import { guidedChild, steerableThread } from "~/lib/turnRunning";
import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useRef, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowStepState } from "~/api/bindings/WorkflowStepState";
import type { ConfigOption, ThreadSummary } from "~/api/types";
import { client } from "~/api/client";
import { MAX_SEND_BACK_LIMIT } from "~/api/protocol";
import { Timeline } from "~/components/chat/Timeline";
import { DockedRequests } from "~/components/chat/ThreadView";
import { isAccessOption } from "~/components/chat/composerOptions";
import { hasStepAccess } from "~/components/chat/historyOptions";
import { OptionPicker } from "~/components/chat/OptionPicker";
import { useHistoryOptions } from "~/components/chat/useHistoryOptions";
import { ArrowLeftIcon, ArrowUpIcon, ExternalLinkIcon, InfoIcon, MinusIcon, SquareFillIcon, XIcon } from "~/components/icons";
import { Button } from "~/components/ui/button";
import { Spinner, Textarea } from "~/components/ui/primitives";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useFullAccess, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { effectiveStep, sendBackUsed } from "./team";
import { UnknownDelivery } from "./TeamRun";
import { optionLabels, WorkflowMark } from "./WorkflowCanvas";

interface Props {
  run: WorkflowRun;
  step: WorkflowStep;
  state: WorkflowStepState;
  results: ReadonlyMap<string, string>;
  onOpen: (id: string) => void;
  onClose: () => void;
}

export function StepSession({ run, step, state, results, onOpen, onClose }: Props) {
  const t = useT();
  const [full, setFull] = useState(false);
  const popup = useRef<HTMLDivElement>(null);
  // A model chosen in the session during the run is the one shown.
  const { model, effort } = optionLabels(effectiveStep(run, step));
  const details = [model || step.agentId, effort, state.rounds ? t("workflow.round", { n: state.rounds }) : null];
  const tone = state.status === "done" ? "bg-success/12 text-success-foreground"
    : state.status === "needs_attention" ? "bg-destructive/10 text-destructive-foreground" : "bg-primary/10 text-primary";

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-[#11182d]/25 dark:bg-black/50" />
        <Dialog.Popup ref={popup}
          initialFocus={(interaction) => interaction === "touch" ? popup.current : popup.current?.querySelector("textarea") ?? popup.current}
          finalFocus={() => document.querySelector<HTMLElement>(`[data-workflow-step="${CSS.escape(step.id)}"]`)}
          className={cn(
          "fixed inset-0 z-50 m-auto flex min-h-0 flex-col overflow-hidden bg-popover text-popover-foreground outline-none",
          full ? "h-dvh w-full" : "h-[min(560px,calc(100dvh-2rem))] w-[min(574px,calc(100%-1.25rem))] rounded-[23px] border border-foreground/5 shadow-[0_22px_72px_-12px_rgba(12,19,41,0.28)] max-sm:h-[min(680px,calc(100dvh-1.5rem))]",
        )}>
          <div className="mx-auto flex min-h-0 w-full max-w-[830px] flex-1 flex-col [--workspace-gutter:1.25rem] [--thread-rail-width:1.25rem]">
            <div className="shrink-0 border-b border-foreground/8 px-3.5 py-3 sm:px-5 sm:py-4">
              {full && (
                <div className="mb-2 flex items-center gap-2 text-xs text-muted-foreground">
                  <Button size="xs" variant="ghost" className="text-primary" onClick={onClose}><ArrowLeftIcon />{t("workflow.backToCanvas")}</Button>
                  <span className="truncate">{run.template.name}</span>
                </div>
              )}
              <div className="flex items-center gap-2.5">
                <div className="[&>span]:size-9 [&>span]:rounded-xl [&_svg]:size-[23px]">
                  <WorkflowMark agent={step.agentId || "bot"} />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <Dialog.Title className={cn("truncate text-[15px] font-semibold", full && "sm:text-[17px]")} title={step.title}>{step.title}</Dialog.Title>
                    {results.has(step.id) ? (
                      <span className="shrink-0 rounded-full bg-primary/10 px-2 py-0.5 text-[11px] font-semibold text-primary">{t("team.result")}</span>
                    ) : null}
                    <span className={cn("flex shrink-0 items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium", tone)}>
                      <span className="size-1.5 rounded-full bg-current" />
                      {t(`workflow.status.${state.status}` as MessageKey)}
                    </span>
                  </div>
                  <Dialog.Description className="mt-0.5 truncate text-xs text-muted-foreground">
                    {details.filter(Boolean).join(" · ")}
                  </Dialog.Description>
                </div>
                <div className="ms-auto flex items-center gap-1">
                  {state.threadId && (
                    <Button variant="ghost" className="rounded-xl bg-primary/8 text-xs text-primary max-[520px]:size-8 sm:h-8 sm:text-xs"
                      aria-label={t(full ? "workflow.restorePopup" : "workflow.openFull")} size="sm" onClick={() => setFull((v) => !v)}>
                      {full ? <MinusIcon className="size-4 text-primary" /> : <ExternalLinkIcon className="size-4 text-primary" />}
                      <span className="max-[520px]:hidden">{t(full ? "workflow.restorePopup" : "workflow.openFull")}</span>
                    </Button>
                  )}
                  <Button variant="ghost-muted" size="icon-sm" aria-label={t("common.close")} onClick={onClose}><XIcon /></Button>
                </div>
              </div>
              {results.size > 1 && <label className="mt-2 flex items-center gap-2 text-xs">
                {t("team.delivery")}
                <select className="min-w-0 flex-1 truncate rounded-lg border bg-popover p-1"
                  value={results.has(step.id) ? step.id : ""} onChange={e => onOpen(e.target.value)}>
                  <option value="" disabled>{t("team.openResult")}</option>
                  {[...results].map(([id, title], i) => <option key={id} value={id}>{i + 1} · {title}</option>)}
                </select>
              </label>}
            </div>
            {state.threadId ? (
              <SessionBody key={state.threadId} run={run} state={state} threadId={state.threadId} />
            ) : (
              <div className="m-auto max-h-full overflow-y-auto p-6 text-sm">
                {state.result ? (
                  // A result saved without a linked session, as after a restart: show what it said.
                  <>
                    <p className="mb-2 text-xs font-medium text-muted-foreground">{t("team.result")}</p>
                    <p className="whitespace-pre-wrap">{state.result}</p>
                  </>
                ) : state.status === "done" ? <p>{t("team.noReport")}</p> : (
                  <>
                    <p className="whitespace-pre-wrap">{step.prompt}</p>
                    <p className="mt-3 text-muted-foreground">{t("workflow.notStarted")}</p>
                  </>
                )}
              </div>
            )}
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function StepAccess({ summary, confirmed, disabled }: { summary: ThreadSummary; confirmed: ConfigOption[]; disabled: boolean }) {
  const agent = useStore((s) => s.agents.find((a) => a.id === summary.agentId));
  const load = useFullAccess() && !summary.live && summary.resumable && agent?.installed &&
    !agent.error && agent.auth.state !== "required" && !hasStepAccess(agent, confirmed);
  const { options, leading } = useHistoryOptions(summary, load ? agent : undefined, confirmed, true);
  return <>
    {leading}
    {options.filter(isAccessOption).map((option) => (
      <OptionPicker key={option.id} option={option} disabled={disabled}
        onChange={(value) => void actions.setOption(summary.id, option.id, value)} />
    ))}
  </>;
}

function SessionBody({ run, state, threadId }: Pick<Props, "run" | "state"> & { threadId: string }) {
  const t = useT();
  const [attempt, setAttempt] = useState(0);
  const [failure, setFailure] = useState("");
  const connected = useStore((s) => s.connection === "open");
  const thread = useStore((s) => s.open[threadId]);
  const draft = useStore((s) => s.drafts[threadId]?.text ?? "");
  const unconfirmed = useStore((s) => !!s.unconfirmedDrafts[threadId]);
  const sending = useWorkflows((s) => s.sending.has(threadId));
  const changing = useStore((s) => !!s.changingOptions[threadId]);
  const summary = thread?.summary;
  const supportsSteer = useStore((s) => s.agents.some((a) => steerableThread(summary) && a.id === summary?.agentId && a.capabilities.midTurnInput));
  const busy = summary?.status === "running" || summary?.status === "awaiting_input";
  const active = ["queued", "running", "awaiting_input"].includes(state.status);
  const readOnly = !!summary && !summary.resumable && !summary.live && !guidedChild(summary);
  const ready = connected && !!thread && !readOnly && !sending && !changing && !!draft.trim();
  const attention = run.attention.find((a) => a.stepId === state.stepId);
  const ended = run.status === "done" || run.status === "stopped";
  // Unknown delivery needs the check of the agent's history first, never a plain Continue.
  const unknown = !ended && !!run.team?.unknownDelivery.includes(state.stepId);
  const used = sendBackUsed(run, state.stepId);
  const canResume = !ended && !unknown && (attention?.remedy === "continue" || (attention?.remedy === "raise_limit" && used < MAX_SEND_BACK_LIMIT));
  // A stopped run whose step session goes on: that session's own stop ends it.
  const stopSession = ended && !!attention && busy;

  useEffect(() => {
    let live = true;
    actions.retain(threadId);
    void actions.openThread(threadId).catch((error) => { if (live) setFailure(errorMessage(error)); });
    return () => {
      live = false;
      actions.release(threadId, true);
    };
  }, [threadId, attempt]);

  const send = (interrupt: boolean, resend = false) => {
    if (!ready || (unconfirmed && !resend) || (interrupt && thread.queue.length)) return;
    if (resend) actions.confirmVerbatimResend(threadId);
    setFailure("");
    void workflowActions.whileSending(threadId, async () => {
      try {
        if (busy && interrupt) await client().request("threads.interrupt", { threadId });
        const mode = busy && !interrupt && supportsSteer ? "steer" : "queue";
        await actions.send(threadId, [{ type: "text", text: draft }], mode);
        actions.updateDraft(threadId, (current) => current.text === draft ? { ...current, text: "" } : current);
      } catch (error) {
        const message = errorMessage(error);
        setFailure(message);
        toast.error(message);
      }
    });
  };

  if (!thread && failure) return (
    <div className="m-auto flex flex-col gap-3 p-5 text-sm" role="alert">
      {failure}
      <Button disabled={!connected} onClick={() => { setFailure(""); setAttempt((n) => n + 1); }}>{t("common.retry")}</Button>
    </div>
  );

  return (
    <>
      <Timeline threadId={threadId} dockRequests />
      <div className="flex min-h-0 max-h-[48%] flex-col px-3.5 pt-2 sm:px-5 [&_[data-docked-request]_pre]:max-h-[min(7rem,14dvh)]">
        {thread && <DockedRequests thread={thread} shortcuts={false} />}
      </div>
      <div className="max-h-[48dvh] shrink-0 space-y-2 overflow-y-auto px-3.5 pb-4 sm:px-5">
        {attention && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-destructive-foreground">
            <span className="min-w-0 flex-1">{attention.reason}</span>
            {canResume && <Button size="xs" disabled={sending || changing || !connected} onClick={() => run.team && attention.remedy === "raise_limit" ? void workflowActions.setLimit(run, state.stepId, used + 1) : void workflowActions.resume(run, state.stepId)}>
              {t(attention.remedy === "raise_limit" ? "workflow.oneMore" : "workflow.continue")}
            </Button>}
            {stopSession && <Button size="xs" variant="destructive-outline" disabled={!connected}
              onClick={() => void client().request("threads.interrupt", { threadId }).catch((error) => toast.error(errorMessage(error)))}>
              <SquareFillIcon className="size-3 text-current" />{t("team.stopSession")}
            </Button>}
          </div>
        )}
        {unknown && <div className="rounded-lg bg-destructive/6 p-2">
          <UnknownDelivery run={run} stepId={state.stepId} onOpen={() => undefined} checking />
        </div>}
        {!active && <p className="flex items-center gap-1.5 px-1 text-xs text-muted-foreground">
          <InfoIcon className="size-3.5 shrink-0" />
          {t(state.status === "done" ? "workflow.followUp" : "workflow.sessionOnly")}
        </p>}
        {failure && <p role="alert" className="text-xs text-destructive-foreground">{failure}</p>}
        {unconfirmed && <div className="flex items-center gap-2 text-xs">
          {t("composer.deliveryUnknown")}
          <Button size="xs" disabled={!ready} onClick={() => send(false, true)}>{t("composer.resendAnyway")}</Button>
        </div>}
        {!!thread?.queue.length && <p className="text-xs text-muted-foreground">{t("composer.queued")} · {thread.queue.length}</p>}
        {readOnly ? <p>{t("thread.readOnly")}</p> : (
          <div className="@container rounded-[18px] border bg-card p-2.5 shadow-[0_3px_12px_rgb(0_0_0/0.05)] focus-within:border-primary/50 focus-within:ring-3 focus-within:ring-primary/7">
            <Textarea
              data-composer={threadId} rows={2} className="field-sizing-content min-h-11 max-h-36 resize-none border-0 bg-transparent px-1 py-0.5 font-sans text-sm shadow-none focus-visible:ring-0 sm:text-sm dark:bg-transparent"
              value={draft} readOnly={sending} aria-label={t("composer.send")}
              placeholder={busy && supportsSteer ? t("workflow.steerPlaceholder") : t("composer.placeholder", { agent: summary?.agentId ?? "" })}
              onChange={(e) => actions.updateDraft(threadId, (current) => ({ ...current, text: e.target.value }))}
              onKeyDown={(event) => {
                if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing || event.keyCode === 229) return;
                event.preventDefault();
                send(busy && (event.ctrlKey || event.metaKey));
              }}
            />
            <div className="wf-step-controls mt-1 flex flex-wrap items-center gap-1">
              <div className="wf-step-access flex min-w-0 max-w-full items-center gap-1 empty:hidden">
                {thread && <StepAccess summary={thread.summary} confirmed={thread.options} disabled={!connected || sending || changing} />}
              </div>
              <div className="flex grow items-center gap-1.5">
                {active && <Button size="sm" variant="ghost" className="gap-1 rounded-full px-1.5 text-destructive-foreground @max-[18.5rem]:size-8 @max-[18.5rem]:bg-destructive/8"
                  aria-label={t("workflow.stopStep")} disabled={sending || !connected} onClick={() => void workflowActions.stopStep(run, state.stepId)}>
                  <SquareFillIcon className="size-3.5 text-current" />
                  <span className="@max-[18.5rem]:hidden">{t("workflow.stopStep")}</span>
                </Button>}
                {busy && <Button size="sm" className="ms-auto rounded-full" variant="secondary" disabled={!ready || unconfirmed || !!thread?.queue.length} onClick={() => send(true)}>
                  {t("workflow.interruptSend")}
                </Button>}
                <Button size={busy ? "sm" : "icon"} className={cn("gap-1 rounded-full @max-[30rem]:size-8 @max-[30rem]:p-0", !busy && "ms-auto")} disabled={!ready || unconfirmed}
                  aria-label={t(busy ? (supportsSteer ? "composer.steer" : "composer.queue") : "composer.send")} onClick={() => send(false)}>
                  {busy && <span className="@max-[30rem]:hidden">{t(supportsSteer ? "composer.steer" : "composer.queue")}</span>}
                  {sending ? <Spinner className="size-3.5" /> : <ArrowUpIcon className="size-4" />}
                </Button>
              </div>
            </div>
          </div>
        )}
        {!readOnly && <p className={cn("text-center text-[11px] text-muted-foreground", connected && "max-sm:hidden")}>
          {t(!connected ? "native.reconnecting" : busy && supportsSteer ? "workflow.steerHint" : "workflow.sendHint")}
        </p>}
      </div>
    </>
  );
}
