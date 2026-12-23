import { useId } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";

const STAR = "M12 0Q13.7 10.3 24 12Q13.7 13.7 12 24Q10.3 13.7 0 12Q10.3 10.3 12 0Z";

/**
 * An agent works: a star turns a quarter, then rests while a small one beside it twinkles. A
 * conversation that runs has one that moves in the sidebar and one at its end. Anywhere else it
 * rests, with `still`.
 */
export function WorkingMark({ still = false, className }: { still?: boolean; className?: string }) {
  const t = useT();
  const id = useId();
  const [name, moves] = [t("status.running"), !still];
  // The spans move, not the drawings in them: the browser can turn a box without painting it again.
  return (
    <span role={still ? "img" : "status"} aria-label={name} className={cn("working-mark relative inline-block size-4 shrink-0", className)}>
      <span className={cn("absolute bottom-0 left-0 size-[90%]", moves && "working-mark-turn")}>
        <svg viewBox="0 0 24 24" aria-hidden className="block size-full">
          <linearGradient id={id} x1="0" y1="1" x2="1" y2="0">
            <stop offset="0.1" stopColor="var(--mark-warm)" />
            <stop offset="0.6" stopColor="var(--mark)" />
            <stop offset="0.95" stopColor="var(--mark-cool)" />
          </linearGradient>
          <path d={STAR} fill={`url(#${id})`} />
        </svg>
      </span>
      {moves ? (
        <span className="working-mark-twinkle absolute top-0 right-0 size-[36%]">
          <svg viewBox="0 0 24 24" aria-hidden className="block size-full">
            <path d={STAR} fill="var(--mark-cool)" />
          </svg>
        </span>
      ) : null}
    </span>
  );
}
