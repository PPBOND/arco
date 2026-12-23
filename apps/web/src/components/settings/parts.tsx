import type { ReactNode } from "react";
import { client } from "~/api/client";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";

export function SectionTitle({ title, action }: { title: string; action?: ReactNode }) {
  return (
    <div className="mb-3 flex items-center justify-between gap-3">
      <h2 className="text-base font-semibold">{title}</h2>
      {action}
    </div>
  );
}

export function Group({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("divide-y divide-border/50 overflow-hidden rounded-xl border border-border/60 bg-card/40 shadow-xs/5", className)}>{children}</div>;
}

export function Row({ label, hint, labelId, children }: { label: ReactNode; hint?: ReactNode; labelId?: string; children?: ReactNode }) {
  return (
    <div className="@container">
      <div className="flex flex-col gap-3 px-4 py-3 @min-[32rem]:grid @min-[32rem]:grid-cols-[minmax(0,1fr)_auto] @min-[32rem]:items-center @min-[32rem]:gap-8">
        <div className="min-w-0">
          <div id={labelId} className="text-sm font-medium text-foreground">{label}</div>
          {hint ? <div className="mt-0.5 max-w-2xl text-pretty text-xs text-muted-foreground">{hint}</div> : null}
        </div>
        {children ? <div className="flex shrink-0 items-center gap-2 @max-[32rem]:self-end">{children}</div> : null}
      </div>
    </div>
  );
}

export function SubTitle({ children, first }: { children: ReactNode; first?: boolean }) {
  return <h3 className={cn("mb-2 text-sm font-medium text-muted-foreground", !first && "mt-6")}>{children}</h3>;
}

export function displayPath(path: string | null) {
  return path?.startsWith("\\\\?\\") ? path.slice(4) : (path ?? "");
}

export async function updateSettings(patch: unknown) {
  try {
    const next = await client().request("settings.update", { patch: patch as never });
    actions.setSettings(next);
    return next;
  } catch (error) {
    toast.error(errorMessage(error));
    return null;
  }
}

export function useSettings() {
  return { settings: useStore((s) => s.settings), update: updateSettings };
}
