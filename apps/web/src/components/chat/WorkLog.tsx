// Row layout adapted from T3 Code's components/chat/WorkLog.tsx (MIT).
import { ChevronRightIcon } from "~/components/icons";
import { type ComponentProps, createContext, type ReactNode, use, useId, useLayoutEffect } from "react";
import { cn } from "~/lib/utils";

/** Whether rows are the steps of an open group. Those have icons, joined by a line. A row between
 *  messages is plain text, as they are. */
export const StepsContext = createContext(false);

/** The step that the line at the end of the conversation was asked to open. */
export const StepRevealContext = createContext<{ id: string; nonce: number } | null>(null);

export function useStepReveal(contains: (id: string) => boolean, open: () => void) {
  const reveal = use(StepRevealContext);
  const target = reveal && contains(reveal.id) ? reveal.nonce : null;
  useLayoutEffect(() => {
    if (target !== null) open();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- opens once for each request
  }, [target]);
}

export function WorkLogRow({
  icon,
  label,
  trailing,
  aside,
  expanded,
  onToggle,
  children,
  className,
}: {
  /** Shows in an open group. `always` keeps it elsewhere too, as for a warning. */
  icon?: ReactNode | { always: ReactNode };
  label: ReactNode;
  /** What came of it, right behind the label and its arrow. */
  trailing?: ReactNode;
  /** Controls of their own beside the toggle, since a button cannot hold buttons. */
  aside?: ReactNode;
  expanded?: boolean;
  onToggle?: () => void;
  children?: ReactNode;
  className?: string;
}) {
  const detailsId = useId();
  const step = use(StepsContext);
  const interactive = onToggle !== undefined;
  const always = icon && typeof icon === "object" && "always" in icon ? icon.always : null;
  const mark = always ?? (step ? (icon as ReactNode) : null);
  return (
    <div className={cn("group/timeline-row relative w-full min-w-0 px-0.5 text-left", step && "work-step", className)}>
      <div className="flex min-w-0 items-center gap-2">
        <div
          role={interactive ? "button" : undefined}
          tabIndex={interactive ? 0 : undefined}
          aria-expanded={interactive ? expanded : undefined}
          aria-controls={interactive ? detailsId : undefined}
          onClick={onToggle}
          onKeyDown={(event) => {
            if (interactive && event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
              onToggle();
            }
          }}
          className={cn(
            "flex min-h-7 min-w-0 select-none items-center gap-1.5 text-[13px] leading-5",
            aside ? "shrink" : "flex-1",
            mark || step ? "text-foreground/80" : "text-secondary-label",
            interactive && "cursor-pointer rounded-md transition-colors hover:text-foreground focus-visible:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70",
          )}
        >
          {mark ? <span className="me-px flex size-4 shrink-0 items-center justify-center text-icon-muted [&>svg]:size-[15px]">{mark}</span> : null}
          <div className="min-w-0 truncate [&_*]:whitespace-nowrap">{label}</div>
          {interactive ? (
            <ChevronRightIcon
              aria-hidden
              className={cn("size-3 shrink-0 text-icon-muted opacity-70 transition-transform duration-200", expanded && "rotate-90")}
            />
          ) : null}
          {trailing}
        </div>
        {aside}
      </div>
      {children ? <div id={detailsId}>{children}</div> : null}
    </div>
  );
}

export function WorkLogDetails({ className, ...props }: ComponentProps<"div">) {
  const step = use(StepsContext);
  return (
    <div
      {...props}
      className={cn(
        "mt-0.5 mb-2 flex min-w-0 flex-col gap-2 cursor-auto select-text",
        step ? "ms-6" : "ms-[7.5px] border-l border-border ps-4",
        className,
      )}
    />
  );
}
