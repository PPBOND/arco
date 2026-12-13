import { cn } from "~/lib/utils";

export function ArcoMark({ className }: { className?: string }) {
  return (
    <img
      src="/favicon.png"
      alt=""
      draggable={false}
      className={cn("shrink-0 object-contain", className)}
    />
  );
}
