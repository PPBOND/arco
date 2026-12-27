import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useT } from "~/i18n";
import { type Callee, type FoundCall, matchingCallees } from "~/lib/agentCalls";
import { cn } from "~/lib/utils";
import { Pieces } from "./CalledText";

const TAG = "h-5.5 shrink-0 cursor-pointer rounded-md border px-2 text-xs leading-5 whitespace-nowrap outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring pointer-coarse:h-7";
const LIT = "border-primary/40 bg-primary/12 text-primary";
const QUIET = "bg-foreground/[0.025] text-muted-foreground hover:border-foreground/25 hover:bg-foreground/6 hover:text-foreground";

/** The agents that a message can call, as tags below its text. A click calls one. Behind an agent that
 *  the message calls already it opens the panel with its models and efforts. */
export function AgentTags({ callees, own, calls, onCall }: {
  callees: Callee[]; own: string | null; calls: FoundCall[]; onCall: (name: string, end: number | null) => void;
}) {
  const t = useT();
  const rowRef = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState(callees.length);
  const tags = matchingCallees(callees, own, "");
  const names = tags.map(({ name }) => name).join("\n");
  useLayoutEffect(() => {
    const row = rowRef.current;
    if (!row) return;
    const fit = () => {
      const all = [...row.querySelectorAll<HTMLElement>("[data-tag]")];
      const edge = row.clientWidth;
      const more = 44;
      const count = all.findIndex((tag, index) => tag.offsetLeft + tag.offsetWidth + (index + 1 < all.length ? more : 0) > edge);
      setShown(count < 0 ? all.length : count);
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(row);
    return () => observer.disconnect();
  }, [names]);
  if (!tags.some(({ agent }) => agent.id !== own)) return null;
  const end = (id: string) => calls.find((call) => call.agentId === id)?.end ?? null;
  const hidden = tags.slice(shown);
  return (
    <div ref={rowRef} data-agent-tags className="relative mx-4 mt-0.5 mb-0.5 flex h-6 items-center gap-1.5 overflow-hidden pointer-coarse:h-8"
      onMouseDown={(event) => event.preventDefault()}>
      {tags.map(({ agent, name }, index) => {
        const at = end(agent.id);
        return (
          <button key={agent.id} type="button" data-tag aria-pressed={at !== null} onClick={() => onCall(`${name} `, at)}
            title={at !== null ? t("composer.callOptions") : [agent.auth.account, t("composer.agentsHint")].filter(Boolean).join(" · ")}
            tabIndex={index < shown ? undefined : -1} aria-hidden={index >= shown || undefined}
            className={cn(TAG, at !== null ? LIT : QUIET, index >= shown && "invisible")}>
            @{name}
          </button>
        );
      })}
      {hidden.length > 0 ? <More at={rowRef} shown={shown} count={hidden.length} lit={hidden.some(({ agent }) => end(agent.id) !== null)}
        label={t("composer.mention")} onClick={() => onCall("", null)} /> : null}
    </div>
  );
}

/** Stands where the first tag without room would. */
function More({ at, shown, count, lit, label, onClick }: {
  at: RefObject<HTMLDivElement | null>; shown: number; count: number; lit: boolean; label: string; onClick: () => void;
}) {
  const [left, setLeft] = useState(0);
  useLayoutEffect(() => setLeft(at.current?.querySelectorAll<HTMLElement>("[data-tag]")[shown]?.offsetLeft ?? 0), [at, shown, count]);
  return <button type="button" aria-label={label} title={label} onClick={onClick} style={{ left }} className={cn(TAG, "absolute", lit ? LIT : QUIET)}>+{count}</button>;
}

/** The wash behind the calls in a draft. It lies below the text area, which shows the words. */
export function CallWashes({ text, calls, area }: { text: string; calls: FoundCall[]; area: RefObject<HTMLTextAreaElement | null> }) {
  const layer = useRef<HTMLDivElement>(null);
  const any = calls.length > 0;
  useEffect(() => {
    const input = area.current;
    const below = layer.current;
    if (!any || !input || !below) return;
    const follow = () => {
      // A scroll bar takes some of the width.
      below.style.width = `${input.clientWidth}px`;
      below.scrollTop = input.scrollTop;
    };
    follow();
    input.addEventListener("scroll", follow);
    const observer = new ResizeObserver(follow);
    observer.observe(input);
    return () => {
      input.removeEventListener("scroll", follow);
      observer.disconnect();
    };
  }, [any, text, area]);
  if (!any) return null;
  return (
    <div ref={layer} aria-hidden data-call-washes
      className="pointer-events-none absolute inset-y-0 left-0 w-full overflow-hidden px-4 pt-3.5 pb-1 text-base leading-relaxed break-words whitespace-pre-wrap text-transparent sm:text-sm">
      <Pieces text={`${text}\u200b`} calls={calls} className="rounded-[4px] bg-primary/14 box-decoration-clone" />
    </div>
  );
}
