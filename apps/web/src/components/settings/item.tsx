import { ArrowLeftIcon, ChevronRightIcon, CopyIcon, CheckIcon } from "~/components/icons";
import { type ReactNode, useState } from "react";
import { useT } from "~/i18n";
import { cn, copyText } from "~/lib/utils";
import { AgentIcon } from "../AgentIcon";
import { displayPath } from "./parts";

/** A row that opens a page of its own. A button at its end stays a button of its own. */
export function ItemRow({ icon, name, pill, lead, line, failed, quiet, end, button, onOpen }: {
  icon: string;
  name: string;
  pill?: ReactNode;
  /** What `end` says, for a window too narrow to show it there. */
  lead?: ReactNode;
  line: string;
  failed?: boolean;
  /** Switched off, so it steps back. */
  quiet?: boolean;
  end?: ReactNode;
  button?: ReactNode;
  onOpen: () => void;
}) {
  return (
    <div className="flex items-center p-1">
      <button type="button" onClick={onOpen} className="flex min-h-13 min-w-0 flex-1 cursor-pointer items-center gap-3 rounded-lg px-3 py-2 text-left hover:bg-accent/60">
        <span className="flex size-8.5 shrink-0 items-center justify-center rounded-[27%] bg-muted">
          <AgentIcon agentId={icon} className="size-5 text-foreground" />
        </span>
        <span className={cn("min-w-0 flex-1", quiet && "opacity-60")}>
          <span className="flex items-center gap-2">
            <span className="truncate text-sm font-medium">{name}</span>
            {pill}
          </span>
          {line ? <span className={cn("block truncate text-xs", failed ? "text-destructive-foreground" : "text-muted-foreground")} title={line}>{lead}{line}</span> : null}
        </span>
        {end}
        {button ? null : <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground/70" />}
      </button>
      {button ? <span className="shrink-0 pe-3">{button}</span> : null}
    </div>
  );
}

/** The way back, the item's mark and name, and what can be done with it at the end. */
export function ItemHeader({ back, onBack, icon, name, line, action }: { back: string; onBack: () => void; icon: string; name: string; line: string; action?: ReactNode }) {
  return (
    <header className="mb-4">
      <button type="button" onClick={onBack} className="mb-2 inline-flex h-6 cursor-pointer items-center gap-1.5 text-xs text-muted-foreground hover:text-foreground">
        <ArrowLeftIcon className="size-3.5" />
        {back}
      </button>
      <div className="flex items-center gap-3.5">
        <span className="flex size-11 shrink-0 items-center justify-center rounded-[27%] border border-border/60 bg-card">
          <AgentIcon agentId={icon} className="size-6.5 text-foreground" />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-lg leading-6 font-semibold" title={name}>{name}</h2>
          {line ? <div className="truncate text-xs text-muted-foreground" title={line}>{line}</div> : null}
        </div>
        {action}
      </div>
    </header>
  );
}

/** A line of text that is there to be copied, such as a path or a command. */
export function CopyRow({ label, text, hint, path }: { label?: string; text: string; hint?: string; path?: boolean }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  const shown = path ? displayPath(text) : text;
  return (
    <div className="flex items-center gap-3 px-4 py-3">
      <div className="min-w-0 flex-1">
        {label ? <div className="text-sm font-medium">{label}</div> : null}
        <div className={cn("font-mono text-xs", path ? "truncate" : "break-all", label && "text-muted-foreground")} title={shown}>{shown}</div>
        {hint ? <div className="mt-0.5 text-xs text-muted-foreground">{hint}</div> : null}
      </div>
      <button
        type="button"
        aria-label={t(path ? "open.copyFilePath" : "common.copy")}
        onClick={() => void copyText(shown).then(() => {
          setCopied(true);
          setTimeout(() => setCopied(false), 1200);
        })}
        className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        {copied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
      </button>
    </div>
  );
}
