import { PencilIcon, XIcon } from "~/components/icons";
import { useState } from "react";
import { useT } from "~/i18n";
import { type DraftReply, actions } from "~/state/store";
import { Button } from "../ui/button";

function ReplyDraftCard({ draftKey, reply }: { draftKey: string; reply: DraftReply }) {
  const t = useT();
  const [edit, setEdit] = useState<string | null>(null);
  const change = (next?: DraftReply) => actions.updateDraft(draftKey, (draft) => ({
    ...draft,
    replies: draft.replies.flatMap((entry) => entry.id === reply.id ? (next ? [next] : []) : [entry]),
  }));
  const save = () => {
    const text = edit?.trim();
    if (text) change({ ...reply, text });
    setEdit(null);
  };
  return (
    <li className="flex items-start gap-2 rounded-md border bg-muted/40 px-2 py-1.5 text-xs">
      <div className="min-w-0 flex-1">
        <blockquote className="mb-1 line-clamp-2 border-s-2 border-info/50 ps-2 whitespace-pre-wrap break-words text-muted-foreground">
          {reply.quote}
        </blockquote>
        {edit === null ? <div className="whitespace-pre-wrap break-words">{reply.text}</div> : (
          <div className="space-y-1">
            <textarea autoFocus rows={2} value={edit} aria-label={t("selection.replyText")}
              onChange={(event) => setEdit(event.target.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  setEdit(null);
                } else if (event.key === "Enter" && !event.shiftKey) {
                  event.preventDefault();
                  save();
                }
              }}
              className="block w-full rounded-md border bg-background px-2 py-1 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring" />
            <div className="flex justify-end gap-1">
              <Button size="xs" variant="ghost" onClick={() => setEdit(null)}>{t("common.cancel")}</Button>
              <Button size="xs" disabled={!edit.trim()} onClick={save}>{t("common.save")}</Button>
            </div>
          </div>
        )}
      </div>
      {edit === null ? (
        <Button type="button" size="icon-xs" variant="ghost" aria-label={t("selection.editReply")} onClick={() => setEdit(reply.text)}><PencilIcon /></Button>
      ) : null}
      <Button type="button" size="icon-xs" variant="ghost" aria-label={t("composer.removeAttachment")} onClick={() => change()}><XIcon /></Button>
    </li>
  );
}

export function ComposerReplies({ draftKey, replies }: { draftKey: string; replies: DraftReply[] }) {
  if (!replies.length) return null;
  return (
    <ul data-composer-replies className="mx-3 mt-2 max-h-40 space-y-1 overflow-auto">
      {replies.map((reply) => <ReplyDraftCard key={reply.id} draftKey={draftKey} reply={reply} />)}
    </ul>
  );
}
