import { useMemo } from "react";
import { ArrowUpIcon, ChevronRightIcon, SearchIcon } from "~/components/icons";
import { type MessageKey, useT } from "~/i18n";
import { relativeTime } from "~/lib/format";
import { cn, isMac } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { AgentIcon } from "./AgentIcon";
import { ArcoMark } from "./ArcoMark";
import { useNow } from "./hooks";
import { MobileSidebarButton, useSidebarCollapsed } from "./Shell";

function greeting(hour: number): MessageKey {
  if (hour >= 5 && hour < 11) return "empty.morning";
  if (hour >= 11 && hour < 13) return "empty.noon";
  if (hour >= 13 && hour < 18) return "empty.afternoon";
  return "empty.evening";
}

/** The start page: a way into a new conversation, and the ones that moved last. */
export function EmptyState() {
  const t = useT();
  const collapsed = useSidebarCollapsed();
  const now = useNow(60_000);
  const threads = useStore((s) => s.threads);
  const loaded = useStore((s) => s.threadsLoaded);
  const recent = useMemo(() => Object.values(threads)
    .filter((thread) => !thread.archived && !thread.internal && !thread.parent)
    .sort((a, b) => b.updatedAt - a.updatedAt).slice(0, 3), [threads]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center px-(--workspace-gutter)", !collapsed && "md:hidden")}>
        <MobileSidebarButton />
      </header>
      <div className="mx-auto flex w-full max-w-xl flex-1 flex-col items-center justify-center gap-5 px-(--workspace-gutter) pb-16">
        <ArcoMark className="size-14 rounded-2xl shadow-[0_10px_28px_rgb(20_24_43/22%)]" />
        <h1 className="text-center text-2xl font-semibold tracking-tight">{t(loaded && !recent.length ? "empty.welcome" : greeting(new Date(now).getHours()))}</h1>
        <button type="button" aria-label={t("sidebar.newThread")} onClick={() => actions.navigate({ view: "new", projectPath: null, agentId: null })}
          className="composer-card flex h-15 w-full cursor-pointer items-center gap-3 ps-5 pe-3 text-start text-[15px] text-muted-foreground outline-none">
          <span className="min-w-0 flex-1 truncate">{t("empty.ask")}</span>
          <span className="grid size-9 shrink-0 place-items-center rounded-full bg-primary text-primary-foreground"><ArrowUpIcon className="size-4.5" /></span>
        </button>
        <button type="button" onClick={() => useStore.setState({ paletteOpen: true })}
          className="flex h-8.5 cursor-pointer items-center gap-2 rounded-full border border-foreground/7 bg-card/70 px-3.5 text-[13px] outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
          <SearchIcon className="size-4 text-muted-foreground" />
          {t("sidebar.search")}
          <span className="text-xs text-muted-foreground pointer-coarse:hidden">{isMac ? "⌘K" : "Ctrl K"}</span>
        </button>
        {recent.length ? (
          <section className="w-full">
            <h2 className="mb-1.5 px-1 text-xs font-medium text-muted-foreground">{t("empty.recent")}</h2>
            <div className="overflow-hidden rounded-2xl border border-foreground/7 bg-card/70 p-1">
              {recent.map((thread) => (
                <button key={thread.id} type="button" onClick={() => actions.navigate({ view: "thread", threadId: thread.id })}
                  className="flex h-10 w-full cursor-pointer items-center gap-2.5 rounded-xl px-3 text-start text-sm outline-none hover:bg-foreground/[0.045] focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset">
                  <AgentIcon agentId={thread.agentId} className="size-4 shrink-0" />
                  <span className="min-w-0 flex-1 truncate">{thread.title}</span>
                  <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{relativeTime(thread.updatedAt, t, now)}</span>
                  <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground/60" />
                </button>
              ))}
            </div>
          </section>
        ) : null}
      </div>
    </div>
  );
}
