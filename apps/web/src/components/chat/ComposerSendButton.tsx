import { ArrowUpIcon, ChevronDownIcon, ClockIcon } from "~/components/icons";
import { type RefObject, useEffect, useRef, useState } from "react";
import type { ThreadSendMode } from "~/api/types";
import { useT } from "~/i18n";
import { cn, isMac } from "~/lib/utils";
import { Menu, MenuItem, MenuPopup, MenuTrigger, Tip } from "../ui/overlay";
import { Spinner } from "../ui/primitives";

const HOLD_MS = 450;

export function ComposerSendButton({ running, defaultMode, alternateMode, disabled, sending, blocked, textarea, onSend }: {
  running?: boolean;
  defaultMode: ThreadSendMode;
  alternateMode: ThreadSendMode | null;
  disabled: boolean;
  sending: boolean;
  blocked?: string | null;
  textarea: RefObject<HTMLTextAreaElement | null>;
  onSend: (mode: ThreadSendMode) => void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const hold = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const held = useRef(false);
  const clearHold = () => clearTimeout(hold.current);
  const label = t(running ? `composer.${defaultMode}` : "composer.send");
  const showOptions = alternateMode !== null;

  useEffect(() => () => clearTimeout(hold.current), [showOptions, disabled]);

  return (
    <Menu open={showOptions && !disabled && open} onOpenChange={setOpen}>
      <div className="flex items-center gap-0.5">
        <Tip label={blocked ?? label}>
          <button
            type="button"
            aria-label={label}
            disabled={disabled}
            onPointerDown={(event) => {
              held.current = false;
              if (!showOptions || event.button !== 0) return;
              hold.current = setTimeout(() => {
                held.current = true;
                setOpen(true);
              }, HOLD_MS);
            }}
            onPointerUp={clearHold}
            onPointerLeave={clearHold}
            onPointerCancel={clearHold}
            onClick={(event) => {
              if (held.current && event.detail > 0) {
                held.current = false;
                return;
              }
              onSend(defaultMode);
            }}
            className="relative flex size-9 shrink-0 items-center justify-center rounded-full transition-transform duration-150 enabled:cursor-pointer enabled:bg-primary enabled:text-primary-foreground enabled:shadow-[0_3px_9px_color-mix(in_srgb,var(--primary)_30%,transparent)] enabled:hover:scale-105 disabled:bg-foreground/8 disabled:text-muted-foreground sm:size-8"
          >
            {sending ? <Spinner className="size-3.5" /> : <ArrowUpIcon className="size-4" />}
          </button>
        </Tip>
        {alternateMode ? (
          <>
            <Tip label={t("composer.sendOptions")}>
              <MenuTrigger
                disabled={disabled}
                aria-label={t("composer.sendOptions")}
                className={cn("flex h-9 w-6 items-center justify-center rounded-full text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 sm:h-8", open && "bg-accent")}
              >
                <ChevronDownIcon className="size-3.5" />
              </MenuTrigger>
            </Tip>
            <MenuPopup side="top" align="end" className="w-48" finalFocus={textarea}>
              {[defaultMode, alternateMode].map((mode) => {
                const Icon = mode === "queue" ? ClockIcon : ArrowUpIcon;
                return (
                  <MenuItem key={mode} onClick={() => onSend(mode)}>
                    <Icon />
                    <span className="flex-1">{t(`composer.${mode}`)}</span>
                    <kbd className="text-xs text-muted-foreground">
                      {mode !== defaultMode ? (isMac ? "⌘" : "Ctrl+") : ""}Enter
                    </kbd>
                  </MenuItem>
                );
              })}
            </MenuPopup>
          </>
        ) : null}
      </div>
    </Menu>
  );
}
