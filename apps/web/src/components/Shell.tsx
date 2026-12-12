import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import { CircleAlertIcon, CircleCheckIcon, InfoIcon, PanelLeftIcon, PanelLeftOpenIcon, WifiOffIcon, XIcon } from "~/components/icons";
import { lazy, Suspense, useEffect, useRef } from "react";
import { useT } from "~/i18n";
import { getDesktopChrome, hasWindowsDesktopBridge } from "~/lib/desktopChrome";
import { samePath } from "~/lib/format";
import { cn, isMac, overlayOpen } from "~/lib/utils";
import { clampSidebarWidth, SIDEBAR_DEFAULT, SIDEBAR_MIN, setSidebarCollapsed, setSidebarWidth, setUiZoom, usePrefs } from "~/state/prefs";
import { actions, useIsLocalDesktop, useStore } from "~/state/store";
import { dismiss, toast, useToasts } from "~/state/toast";
import { EmptyState } from "./EmptyState";
import { PaneResizeHandle } from "./PaneResizeHandle";
import { NewThread } from "./chat/NewThread";
import { ThreadView } from "./chat/ThreadView";
import { SettingsRoute } from "./settings/SettingsRoute";
import { SidebarContent, isQuickChatFolder, isScratchOrTempPath } from "./sidebar/Sidebar";
import { Button } from "./ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle, Tip } from "./ui/overlay";
import { WindowControls } from "./WindowChrome";

const CommandPalette = lazy(() => import("./CommandPalette").then((module) => ({ default: module.CommandPalette })));
const BottomSshTerminal = lazy(() => import("./terminal/BottomSshTerminal"));

function SearchOverlay() {
  const open = useStore((s) => s.paletteOpen);
  return open ? <Suspense fallback={null}><CommandPalette /></Suspense> : null;
}

/** Whether page headers need to show on desktop to hold the expand-sidebar button. */
export function useSidebarCollapsed() {
  return usePrefs((s) => s.sidebarCollapsed);
}

/** Opens the drawer sidebar on small screens and, when the desktop sidebar is collapsed, expands it. */
export function MobileSidebarButton({ className }: { className?: string }) {
  const t = useT();
  const collapsed = useSidebarCollapsed();
  return (
    <>
      <Button
        size="icon-sm"
        variant="ghost"
        className={cn("-ms-1.5 md:hidden", className)}
        aria-label={t("sidebar.toggle")}
        onClick={() => useStore.setState({ mobileSidebarOpen: true })}
      >
        <PanelLeftIcon />
      </Button>
      {collapsed ? (
        <Tip label={`${t("sidebar.expand")} · ${isMac ? "⌘B" : "Ctrl B"}`} side="bottom">
          <Button size="icon-sm" variant="ghost" className={cn("-ms-1.5 max-md:hidden", className)} aria-label={t("sidebar.expand")} onClick={actions.toggleSidebar}>
            <PanelLeftOpenIcon />
          </Button>
        </Tip>
      ) : null}
    </>
  );
}

function MobileSidebar() {
  const open = useStore((s) => s.mobileSidebarOpen);
  return (
    <DialogPrimitive.Root open={open} onOpenChange={(next) => useStore.setState({ mobileSidebarOpen: next })}>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Backdrop className="fixed inset-0 z-50 bg-black/40 transition-opacity duration-200 data-ending-style:opacity-0 data-starting-style:opacity-0 md:hidden" />
        <DialogPrimitive.Popup className="fixed inset-y-0 left-0 z-50 w-[min(20rem,calc(100vw-3rem))] border-r bg-sidebar pt-[env(safe-area-inset-top)] text-sidebar-foreground shadow-xl outline-none transition-transform duration-250 ease-(--ease-drawer) data-ending-style:-translate-x-full data-starting-style:-translate-x-full md:hidden">
          <SidebarContent />
        </DialogPrimitive.Popup>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

function ConnectionBanner() {
  const t = useT();
  const connection = useStore((s) => s.connection);
  const loaded = useStore((s) => s.threadsLoaded);
  if (connection === "open") return null;
  return (
    <div className="pointer-events-none fixed inset-x-0 top-[calc(env(safe-area-inset-top)+0.75rem)] z-[60] flex justify-center">
      <div className="dropdown-glass flex items-center gap-2 rounded-full px-3 py-1.5 text-xs font-medium shadow-lg">
        <WifiOffIcon className="size-3.5 text-warning-foreground" />
        {loaded ? t("conn.lost") : t("conn.connecting")}
      </div>
    </div>
  );
}

function DetachConfirm() {
  const t = useT();
  const prompt = useStore((s) => s.detachPrompt);
  if (!prompt) return null;
  const release = () => {
    actions.dismissDetachPrompt();
    void actions.detach(prompt.threadId, true).then((done) => done && toast.info(t("thread.detached")));
  };
  return (
    <Dialog open onOpenChange={(open) => !open && actions.dismissDetachPrompt()}>
      <DialogPopup className="max-w-md">
        <div className="flex flex-col gap-4 p-5">
          <div className="flex flex-col gap-1.5 pe-8">
            <DialogTitle>{t("thread.detachBackgroundTitle")}</DialogTitle>
            <DialogDescription>{t("thread.detachBackgroundBody")}</DialogDescription>
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => actions.dismissDetachPrompt()}>
              {t("common.cancel")}
            </Button>
            <Button variant="destructive" onClick={release}>
              {t("thread.detachBackgroundConfirm")}
            </Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

function Toasts() {
  const toasts = useToasts((s) => s.toasts);
  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-[calc(env(safe-area-inset-bottom)+1rem)] z-[150] flex flex-col items-center gap-2 px-4 sm:right-4 sm:left-auto sm:items-end">
      {toasts.map((toast) => {
        const Icon = toast.kind === "error" ? CircleAlertIcon : toast.kind === "success" ? CircleCheckIcon : InfoIcon;
        return (
          <div key={toast.id} className="dropdown-glass pointer-events-auto flex max-w-sm items-center gap-2 rounded-xl px-3 py-2.5 text-sm shadow-lg">
            <Icon className={cn("size-4 shrink-0", toast.kind === "error" ? "text-error" : toast.kind === "success" ? "text-success" : "text-info")} />
            <span className="min-w-0 flex-1">{toast.text}</span>
            {toast.action ? (
              <button
                type="button"
                onClick={() => {
                  toast.action?.onClick();
                  dismiss(toast.id);
                }}
                className="shrink-0 rounded-md px-2 py-0.5 text-xs font-medium text-primary hover:bg-accent"
              >
                {toast.action.label}
              </button>
            ) : null}
            <button type="button" onClick={() => dismiss(toast.id)} className="shrink-0 text-muted-foreground hover:text-foreground">
              <XIcon className="size-3.5" />
            </button>
          </div>
        );
      })}
    </div>
  );
}

function MainRoute() {
  const route = useStore((s) => s.route);
  switch (route.view) {
    case "thread": return <ThreadView key={route.threadId} threadId={route.threadId} />;
    case "new": return <NewThread projectPath={route.projectPath} agentId={route.agentId} />;
    case "settings": return <SettingsRoute section={route.section} />;
    default: return <EmptyState />;
  }
}

export function Shell() {
  const collapsed = useSidebarCollapsed();
  const localDesktop = useIsLocalDesktop();
  const showSsh = localDesktop && hasWindowsDesktopBridge();
  const savedWidth = usePrefs((s) => s.sidebarWidth);
  const shellRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const viewport = window.visualViewport;
    const shell = shellRef.current;
    if (!viewport || !shell) return;

    let fittedHeight: number | null = null;
    let fittedTop = 0;
    const fitViewport = () => {
      if (document.hidden || viewport.height <= 0 || viewport.width <= 0) return;
      const height = viewport.scale === 1 && viewport.height < window.innerHeight - 1 ? viewport.height : null;
      const top = height === null ? 0 : viewport.offsetTop;
      if (height === fittedHeight && top === fittedTop) return;
      fittedHeight = height;
      fittedTop = top;
      if (height !== null) {
        shell.style.setProperty("--arco-viewport-height", `${height}px`);
        shell.style.setProperty("--arco-viewport-top", `${top}px`);
      } else {
        shell.style.removeProperty("--arco-viewport-height");
        shell.style.removeProperty("--arco-viewport-top");
      }
    };
    fitViewport();
    viewport.addEventListener("resize", fitViewport);
    viewport.addEventListener("scroll", fitViewport);
    document.addEventListener("visibilitychange", fitViewport);
    return () => {
      viewport.removeEventListener("resize", fitViewport);
      viewport.removeEventListener("scroll", fitViewport);
      document.removeEventListener("visibilitychange", fitViewport);
    };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.target instanceof Element && event.target.closest("[data-ssh-terminal-surface]")) return;
      const state = useStore.getState();
      if ((event.metaKey || event.ctrlKey) && !event.altKey) {
        const key = event.key.toLowerCase();
        if (key === "k") {
          event.preventDefault();
          useStore.setState((current) => ({ paletteOpen: !current.paletteOpen }));
          return;
        }
        if (!event.shiftKey && key === "f" && state.route.view === "thread" && !state.paletteOpen) {
          event.preventDefault();
          const selected = window.getSelection()?.toString().trim();
          actions.openFind(state.route.threadId, selected && selected.length <= 200 && !/[\r\n]/.test(selected) ? selected : undefined);
          return;
        }
        if (!event.shiftKey && key === "p" && state.route.view === "thread" && !state.paletteOpen && !overlayOpen()) {
          const cwd = (state.threads[state.route.threadId] ?? state.open[state.route.threadId]?.summary)?.cwd?.trim();
          if (cwd) {
            event.preventDefault();
            actions.openFilesDrawer(cwd);
            return;
          }
        }
        if (!event.shiftKey && key === "b") {
          event.preventDefault();
          actions.toggleSidebar();
          return;
        }
        if (!event.shiftKey && key === "n") {
          event.preventDefault();
          const summary = state.route.view === "thread" ? (state.threads[state.route.threadId] ?? state.open[state.route.threadId]?.summary) : undefined;
          const rawCwd = summary?.cwd?.trim() ? summary.cwd : null;
          const known = rawCwd ? state.projects.find((project) => samePath(project.path, rawCwd)) : undefined;
          const cwd =
            rawCwd && (!known || known.exists) && !isQuickChatFolder(rawCwd, state.projects, state.app) && !isScratchOrTempPath(rawCwd)
              ? (known?.path ?? rawCwd)
              : null;
          actions.navigate({ view: "new", projectPath: cwd, agentId: null });
          return;
        }
        if (event.shiftKey && state.route.view === "thread" && (key === "d" || key === "l")) {
          event.preventDefault();
          if (key === "d") actions.toggleChangesDrawer();
          else actions.toggleRawDrawer();
          return;
        }
        if (getDesktopChrome().chrome !== "web") {
          if (event.key === "=" || event.key === "+") {
            event.preventDefault();
            setUiZoom(usePrefs.getState().uiZoom + 0.1);
            return;
          }
          if (event.key === "-" || event.key === "_") {
            event.preventDefault();
            setUiZoom(usePrefs.getState().uiZoom - 0.1);
            return;
          }
          if (!event.shiftKey && event.key === "0") {
            event.preventDefault();
            setUiZoom(1);
            return;
          }
        }
        return;
      }
      if (event.altKey && !event.metaKey && !event.ctrlKey && !event.shiftKey && !overlayOpen() && !(event.target instanceof HTMLSelectElement)) {
        if (event.key === "ArrowUp" || event.key === "ArrowDown") {
          event.preventDefault();
          actions.cycleThread(event.key === "ArrowDown" ? 1 : -1);
          return;
        }
        const digit = /^Digit([1-9])$/.exec(event.code)?.[1];
        if (digit) {
          event.preventDefault();
          actions.jumpToActive(Number(digit) - 1);
          return;
        }
      }
      if (event.key === "Escape" && !event.defaultPrevented && state.rightDrawer && !state.paletteOpen && !state.mobileSidebarOpen && !overlayOpen()) {
        actions.closeDrawer();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div
      ref={shellRef}
      className="relative top-[var(--arco-viewport-top,0px)] flex h-[calc(var(--arco-viewport-height,100dvh)-env(safe-area-inset-top))] min-h-0 w-full"
    >
      <aside
        data-app-sidebar
        data-collapsed={collapsed || undefined}
        inert={collapsed}
        style={collapsed ? undefined : { width: savedWidth }}
        className={cn(
          "relative hidden h-full shrink-0 overflow-hidden border-sidebar-border bg-sidebar text-sidebar-foreground md:block",
          "transition-[width,border-color] duration-200 ease-out",
          collapsed ? "w-0 border-r-0" : "border-r",
        )}
      >
        <div className="h-full" style={{ width: savedWidth }}>
          <SidebarContent />
        </div>
        {!collapsed ? (
          <PaneResizeHandle
            side="left"
            className="-right-0.5 z-20 w-1.5"
            resolveWidth={(width) => width < SIDEBAR_MIN - 48 ? 0 : clampSidebarWidth(width)}
            onResize={(width) => width === 0 ? setSidebarCollapsed(true) : setSidebarWidth(width)}
            onReset={() => setSidebarWidth(SIDEBAR_DEFAULT)}
          />
        ) : null}
      </aside>
      <MobileSidebar />
      <main className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        <div className="flex min-h-0 flex-1 flex-col">
          <MainRoute />
        </div>
        {showSsh && <Suspense fallback={null}><BottomSshTerminal /></Suspense>}
      </main>
      <SearchOverlay />
      <WindowControls />
      <ConnectionBanner />
      <Toasts />
      <DetachConfirm />
    </div>
  );
}
