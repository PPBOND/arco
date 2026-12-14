import { QuoteIcon, ReplyIcon } from "~/components/icons";
import { type RefObject, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useT } from "~/i18n";
import { quoteBlock } from "~/lib/quote";
import { randomId } from "~/lib/utils";
import { actions } from "~/state/store";
import { Button } from "../ui/button";
import { Popover, PopoverPopup } from "../ui/overlay";

type Passage = { source: HTMLElement; text: string; range: Range; rect: DOMRect };
const HIGHLIGHT = "arco-reply-selection";

function passageFrom(node: Node | null) {
  return (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>("[data-agent-passage]");
}

function readPassage(viewport: HTMLElement): Passage | null {
  if (viewport.closest("[inert]")) return null;
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  const source = passageFrom(range.startContainer);
  if (!source || source !== passageFrom(range.endContainer) || !viewport.contains(source)) return null;
  const text = selection.toString().trim();
  const rect = range.getBoundingClientRect();
  return text && rect.width && rect.height ? { source, text, rect, range: range.cloneRange() } : null;
}

function samePassage(a: Passage | null, b: Passage | null) {
  return !!a && !!b && a.source === b.source && a.text === b.text && sameRange(a.range, b.range);
}

function sameRange(a: Range, b: Range) {
  return a.startContainer === b.startContainer && a.startOffset === b.startOffset
    && a.endContainer === b.endContainer && a.endOffset === b.endOffset;
}

function focusComposer(threadId: string) {
  requestAnimationFrame(() => {
    const composer = document.querySelector<HTMLTextAreaElement>(`textarea[data-composer="${CSS.escape(threadId)}"]`);
    composer?.focus({ preventScroll: true });
    if (composer) composer.setSelectionRange(composer.value.length, composer.value.length);
  });
}

export function AgentSelectionActions({ threadId, viewport }: { threadId: string; viewport: RefObject<HTMLDivElement | null> }) {
  const t = useT();
  const [passage, setPassage] = useState<Passage | null>(null);
  const [writing, setWriting] = useState(false);
  const [answer, setAnswer] = useState("");
  const [visible, setVisible] = useState(true);
  const dismissed = useRef<Passage | null>(null);
  const draftFor = useRef<Passage | null>(null);
  const popup = useRef<HTMLElement | null>(null);
  const attachPopup = useCallback((node: HTMLElement | null) => { popup.current = node; }, []);

  useEffect(() => {
    if (writing) return;
    let frame = 0;
    const settle = (event: Event) => {
      if (event.target instanceof Node && popup.current?.contains(event.target)) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const found = viewport.current ? readPassage(viewport.current) : null;
        if (samePassage(found, dismissed.current)) return;
        dismissed.current = null;
        setPassage(found);
      });
    };
    const changed = () => {
      const selection = window.getSelection();
      if (!selection?.rangeCount || selection.isCollapsed) {
        dismissed.current = null;
        setPassage(null);
      } else {
        const range = selection.getRangeAt(0);
        setPassage((current) => current && current.source.isConnected
          && sameRange(current.range, range) && current.text === selection.toString().trim() ? current : null);
      }
    };
    const dismiss = () => {
      cancelAnimationFrame(frame);
      const root = viewport.current;
      dismissed.current = root ? readPassage(root) : null;
      setPassage(null);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape") dismiss();
    };
    window.addEventListener("blur", dismiss);
    document.addEventListener("contextmenu", dismiss);
    document.addEventListener("pointerup", settle);
    document.addEventListener("keyup", settle);
    document.addEventListener("keydown", escape);
    document.addEventListener("selectionchange", changed);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("blur", dismiss);
      document.removeEventListener("contextmenu", dismiss);
      document.removeEventListener("pointerup", settle);
      document.removeEventListener("keyup", settle);
      document.removeEventListener("keydown", escape);
      document.removeEventListener("selectionchange", changed);
    };
  }, [viewport, writing]);

  useEffect(() => {
    if (!passage) return;
    const root = viewport.current;
    if (!root) return;
    const check = () => {
      if (!writing && (!root.contains(passage.source) || passage.range.collapsed)) {
        setPassage(null);
        return;
      }
      const rect = passage.range.collapsed ? passage.rect : passage.range.getBoundingClientRect();
      const bounds = root.getBoundingClientRect();
      setVisible(passage.source.isConnected && !root.closest("[inert]") && rect.bottom > bounds.top && rect.top < bounds.bottom);
    };
    check();
    const scroll = () => {
      if (writing) return;
      dismissed.current = passage;
      setPassage(null);
    };
    root.addEventListener("scroll", scroll, { capture: true, passive: true });
    window.addEventListener("resize", check);
    return () => {
      root.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", check);
    };
  }, [passage, viewport, writing]);

  useEffect(() => {
    if (!writing || !passage || typeof Highlight === "undefined" || !CSS.highlights) return;
    CSS.highlights.set(HIGHLIGHT, new Highlight(passage.range));
    return () => { CSS.highlights.delete(HIGHLIGHT); };
  }, [passage, writing]);

  const anchor = useMemo(() => passage ? {
    getBoundingClientRect: () => passage.range.collapsed ? passage.rect : passage.range.getBoundingClientRect(),
    contextElement: passage.source,
  } : undefined, [passage]);

  function close(keep = false) {
    dismissed.current = passage;
    setPassage(null);
    setWriting(false);
    if (!keep) setAnswer("");
  }

  function quote() {
    if (!passage) return;
    const text = quoteBlock(passage.text);
    actions.updateDraft(threadId, (draft) => {
      const gap = !draft.text || draft.text.endsWith("\n\n") ? "" : draft.text.endsWith("\n") ? "\n" : "\n\n";
      return { ...draft, text: draft.text + gap + text + "\n\n" };
    });
    window.getSelection()?.removeAllRanges();
    close();
    focusComposer(threadId);
  }

  function stage() {
    if (!passage || !answer.trim()) return;
    const reply = { id: randomId(), quote: passage.text, text: answer.trim() };
    actions.updateDraft(threadId, (draft) => ({ ...draft, replies: [...draft.replies, reply] }));
    window.getSelection()?.removeAllRanges();
    close();
    focusComposer(threadId);
  }

  if (!passage) return null;
  return (
    <Popover open={visible || writing} onOpenChange={(open, details) => {
      if (open) return;
      if (writing && answer.trim() && (details.reason === "outside-press" || details.reason === "focus-out")) {
        details.cancel();
        return;
      }
      close(writing && details.reason === "escape-key");
    }}>
      <PopoverPopup side="top" align="center" anchor={anchor} initialFocus={false}
        className={writing ? `w-[min(21rem,calc(100vw-1rem))] p-0 ${visible ? "" : "invisible"}` : "w-auto p-1"}>
        {writing ? (
          <form ref={attachPopup} data-agent-reply-form className="w-full space-y-2 p-3" onSubmit={(event) => { event.preventDefault(); stage(); }}>
            <blockquote className="line-clamp-3 border-s-2 border-info/50 ps-2 text-xs whitespace-pre-wrap break-words text-muted-foreground">{passage.text}</blockquote>
            <textarea
              autoFocus rows={2} value={answer} aria-label={t("selection.replyText")} placeholder={t("selection.replyText")}
              className="block w-full resize-y rounded-md border bg-background px-2 py-1.5 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onChange={(event) => setAnswer(event.target.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "Escape") {
                  event.preventDefault();
                  event.stopPropagation();
                  close(true);
                } else if (event.key === "Enter" && !event.shiftKey) {
                  event.preventDefault();
                  stage();
                }
              }}
            />
            <div className="flex justify-end gap-1.5">
              <Button type="button" size="xs" variant="ghost" onClick={() => close()}>{t("common.cancel")}</Button>
              <Button type="submit" size="xs" disabled={!answer.trim()}>{t("selection.addReply")}</Button>
            </div>
          </form>
        ) : (
          <div ref={attachPopup} data-agent-selection-actions className="flex items-center gap-0.5">
            <Button size="xs" variant="ghost" onMouseDown={(event) => event.preventDefault()} onClick={quote}><QuoteIcon />{t("selection.quote")}</Button>
            <Button size="xs" variant="ghost" onMouseDown={(event) => event.preventDefault()} onClick={() => {
              if (!samePassage(passage, draftFor.current)) setAnswer("");
              draftFor.current = passage;
              setWriting(true);
            }}><ReplyIcon />{t("selection.reply")}</Button>
          </div>
        )}
      </PopoverPopup>
    </Popover>
  );
}
