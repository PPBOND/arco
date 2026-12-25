import dark from "~/assets/galaxy-dark.webp";
import light from "~/assets/galaxy-light.webp";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";

/**
 * An agent works: a galaxy turns. A conversation that runs has one that moves in the sidebar and
 * one at its end. Anywhere else it rests, with `still`.
 *
 * The pictures have no sky of their own, so that the page is their sky: pigment for a light page
 * and light for a dark one.
 */
export function WorkingMark({ still = false, className }: { still?: boolean; className?: string }) {
  const name = useT()("status.running");
  // The browser turns a picture without painting it again.
  const picture = (src: string, theme: string) => (
    <img src={src} alt="" draggable={false} className={cn("size-full", theme, !still && "working-mark-turn")} />
  );
  return (
    <span role={still ? "img" : "status"} aria-label={name} className={cn("inline-block size-5 shrink-0", className)}>
      {picture(light, "block dark:hidden")}
      {picture(dark, "hidden dark:block")}
    </span>
  );
}
