import { SquarePenIcon } from "~/components/icons";
import { useT } from "~/i18n";
import { actions } from "~/state/store";
import { cn, isMac } from "~/lib/utils";
import { MobileSidebarButton, useSidebarCollapsed } from "./Shell";
import { Button } from "./ui/button";
import { Kbd } from "./ui/primitives";
import { ArcoMark } from "./ArcoMark";

export function EmptyState() {
  const t = useT();
  const collapsed = useSidebarCollapsed();
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center px-(--workspace-gutter)", !collapsed && "md:hidden")}>
        <MobileSidebarButton />
      </header>
      <div className="flex flex-1 flex-col items-center justify-center gap-4 px-6 text-center">
        <ArcoMark className="size-9 opacity-90" />
        <div className="max-w-sm">
          <h1 className="text-base font-medium text-foreground">{t("empty.title")}</h1>
        </div>
        <div className="flex items-center gap-3">
          <Button size="sm" onClick={() => actions.navigate({ view: "new", projectPath: null, agentId: null })}>
            <SquarePenIcon />
            {t("sidebar.newThread")}
          </Button>
          <span className="hidden items-center gap-1.5 text-xs text-muted-foreground sm:inline-flex">
            {t("sidebar.search")} <Kbd>{isMac ? "⌘K" : "Ctrl K"}</Kbd>
          </span>
        </div>
      </div>
    </div>
  );
}
