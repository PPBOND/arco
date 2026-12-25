import { cn } from "~/lib/utils";

/** A project is a folder in the accent color. A conversation shows its agent's mark, so the two
 * never look alike. The desktop draws the same shape from project-folder.svg. */
export function ProjectIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" aria-hidden className={cn("text-primary", className)}>
      <path fill="currentColor" fillOpacity=".58" d="M2.5 6.7A2.7 2.7 0 0 1 5.2 4h3.7c.8 0 1.5.3 2 .9l1 1.1h6.9a2.7 2.7 0 0 1 2.7 2.7V13h-19z" />
      <path fill="currentColor" d="M2.5 11a2.2 2.2 0 0 1 2.2-2.2h14.6a2.2 2.2 0 0 1 2.2 2.2v6.3a2.7 2.7 0 0 1-2.7 2.7H5.2a2.7 2.7 0 0 1-2.7-2.7z" />
      <path fill="#fff" fillOpacity=".24" d="M2.5 11a2.2 2.2 0 0 1 2.2-2.2h14.6a2.2 2.2 0 0 1 2.2 2.2v.7H2.5z" />
    </svg>
  );
}
