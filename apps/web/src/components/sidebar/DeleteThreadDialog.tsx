import { useState } from "react";
import type { ThreadSummary } from "~/api/types";
import { useT } from "~/i18n";
import { actions, useIsLocalDesktop, useStore } from "~/state/store";
import { toast } from "~/state/toast";
import { Button } from "../ui/button";
import { LeftoverWarning } from "../LeftoverWarning";
import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "../ui/overlay";

export function DeleteThreadDialog({ thread, onClose }: { thread: ThreadSummary; onClose: () => void }) {
  const t = useT();
  const local = useIsLocalDesktop();
  const canPurge = useStore((s) => s.agents.some((agent) =>
    agent.id === thread.agentId && agent.installed && agent.capabilities.historyEdit?.deleteConversation,
  )) && local;
  const [purge, setPurge] = useState(false);
  const [pending, setPending] = useState(false);
  const [leftover, setLeftover] = useState(false);
  const present = useStore((s) => !!s.threads[thread.id]);

  async function confirm() {
    setPending(true);
    const wasUnread = !!useStore.getState().unreadCompleted[thread.id];
    const deleted = await actions.setThreadDeleted(thread.id, true, purge || undefined, leftover || undefined);
    setPending(false);
    if (deleted === "leftover") {
      setLeftover(true);
      return;
    }
    if (!deleted) {
      if (!useStore.getState().threads[thread.id]) onClose();
      return;
    }
    onClose();
    if (purge) {
      toast.info(t("thread.deletedToast"));
    } else {
      toast.info(t("thread.deletedToast"), {
        label: t("common.undo"),
        onClick: () => void actions.setThreadDeleted(thread.id, false).then((restored) => {
          if (restored && wasUnread) actions.restoreUnread(thread.id);
        }),
      });
    }
  }

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !pending) onClose(); }}>
      <DialogPopup className="max-w-md">
        <div className="flex min-h-0 flex-col gap-4 overflow-y-auto p-5">
          <div className="flex flex-col gap-1 pe-8">
            <DialogTitle>{t("thread.delete")}</DialogTitle>
            <DialogDescription className="wrap-anywhere">{thread.title}</DialogDescription>
          </div>
          <div className="flex flex-col gap-3 text-sm" role="radiogroup" aria-label={t("thread.delete")}>
            <label className="flex items-center gap-2">
              <input type="radio" name="thread-delete-mode" checked={!purge} disabled={pending} onChange={() => { setPurge(false); setLeftover(false); }} />
              {t("thread.deleteKeepFiles")}
            </label>
            <label className="flex items-center gap-2 has-disabled:opacity-50" title={canPurge ? undefined : t("thread.deleteAllUnavailable")}>
              <input type="radio" name="thread-delete-mode" checked={purge} disabled={!canPurge || pending} onChange={() => setPurge(true)} />
              {t("thread.deleteAll")}
            </label>
          </div>
          {purge ? <p className="text-sm text-muted-foreground">{t("thread.deleteAllDescription")}</p> : null}
          {leftover ? <LeftoverWarning /> : null}
          <div className="flex flex-wrap justify-end gap-2">
            <Button variant="ghost" disabled={pending} onClick={onClose}>{t("common.cancel")}</Button>
            <Button
              variant="destructive"
              disabled={pending || !present || (purge && !canPurge)}
              onClick={() => void confirm()}
            >
              {t(leftover ? "thread.leftoverConfirm" : "thread.confirmDelete")}
            </Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
