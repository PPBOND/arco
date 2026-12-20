import { Combobox } from "@base-ui/react/combobox";
import { CheckIcon, ChevronDownIcon, RotateCcwIcon } from "~/components/icons";
import { useId, useState } from "react";
import { useT } from "~/i18n";
import { isFontFamilyAvailable, isMonospaceFamily } from "~/lib/fonts";
import { Button } from "../ui/button";
import { Input } from "../ui/primitives";

type FontOption =
  | { kind: "default"; label: string }
  | { kind: "family"; label: string; family: string; custom?: boolean };

function cleanFamilyInput(raw: string): string | null {
  const trimmed = raw.trim().slice(0, 200);
  if (!trimmed || /[\u0000-\u001f\u007f;{}]/.test(trimmed)) return null;
  return trimmed;
}

function optionKey(option: FontOption): string {
  return option.kind === "default" ? "default" : `${option.custom ? "custom" : "family"}:${option.family}`;
}

export function FontPicker({
  labelId,
  value,
  defaultLabel,
  requireMonospace,
  onChange,
  onInvalidChange,
}: {
  labelId: string;
  value: string;
  defaultLabel: string;
  requireMonospace?: boolean;
  onChange: (next: string) => void;
  onInvalidChange?: (invalid: boolean) => void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const valueId = useId();

  const typed = cleanFamilyInput(query);

  const defaultOption: FontOption = { kind: "default", label: defaultLabel };
  const options: FontOption[] = [defaultOption];
  if (typed) {
    options.unshift({
      kind: "family",
      label: t("settings.fontSaveFamily", { family: typed }),
      family: typed,
      custom: true,
    });
  }

  const selected: FontOption = value ? { kind: "family", label: value, family: value } : defaultOption;
  const inputLabel = t("settings.fontEnterFamily");

  return (
    <div className="flex items-center gap-1.5">
      <Combobox.Root<FontOption>
        open={open}
        onOpenChange={(next) => {
          if (next) setQuery("");
          setOpen(next);
        }}
        inputValue={query}
        onInputValueChange={(next) => {
          setQuery(next);
          if (open && next.trim().length > 0) onInvalidChange?.(false);
        }}
        items={options}
        filter={(option, search) => {
          if (option.kind === "family" && option.custom) return true;
          const needle = search.trim().toLowerCase();
          return !needle || option.label.toLowerCase().includes(needle);
        }}
        autoHighlight
        value={selected}
        itemToStringLabel={(option) => (option.kind === "default" ? option.label : option.family)}
        isItemEqualToValue={(a, b) =>
          a.kind === b.kind && (a.kind === "default" || (b.kind === "family" && a.family.toLowerCase() === b.family.toLowerCase()))
        }
        onValueChange={(option) => {
          if (!option) return;
          if (option.kind === "default") {
            onInvalidChange?.(false);
            onChange("");
            return;
          }
          const ok = isFontFamilyAvailable(option.family) && (!requireMonospace || isMonospaceFamily(option.family));
          onInvalidChange?.(!ok);
          if (ok) onChange(option.family);
        }}
      >
        <Combobox.Trigger
          aria-labelledby={`${labelId} ${valueId}`}
          render={<Button variant="outline" size="sm" className="w-44 max-w-[calc(100vw-5rem)] justify-between font-normal sm:w-48" />}
        >
          <span id={valueId} className="truncate">{selected.label}</span>
          <Combobox.Icon><ChevronDownIcon className="size-3.5 shrink-0 text-muted-foreground" /></Combobox.Icon>
        </Combobox.Trigger>
        <Combobox.Portal>
          <Combobox.Positioner align="end" sideOffset={4} collisionPadding={8} className="z-[130]">
            <Combobox.Popup
              aria-labelledby={labelId}
              className="dropdown-glass flex max-h-[min(22rem,var(--available-height))] w-72 max-w-[calc(100vw-1rem)] flex-col rounded-lg p-1 shadow-lg outline-none"
            >
              <div className="p-1">
                <Combobox.Input aria-label={inputLabel} placeholder={inputLabel} render={<Input spellCheck={false} />} />
              </div>
              <Combobox.Empty className="px-2 py-1.5 text-xs text-muted-foreground empty:hidden">
                {t("settings.fontNoMatches")}
              </Combobox.Empty>
              <Combobox.List className="min-h-0 overflow-y-auto overscroll-contain">
                {(option: FontOption) => (
                  <Combobox.Item
                    key={optionKey(option)}
                    value={option}
                    className="flex min-h-7 cursor-pointer items-center justify-between gap-2 rounded-sm px-2 py-1 text-sm outline-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"
                  >
                    <span
                      className="truncate"
                      title={option.label}
                      style={option.kind === "family" && !option.custom ? { fontFamily: `"${option.family.replaceAll('"', "")}"` } : undefined}
                    >
                      {option.label}
                    </span>
                    <Combobox.ItemIndicator className="shrink-0">
                      <CheckIcon className="size-3.5" />
                    </Combobox.ItemIndicator>
                  </Combobox.Item>
                )}
              </Combobox.List>
            </Combobox.Popup>
          </Combobox.Positioner>
        </Combobox.Portal>
      </Combobox.Root>
      {value ? (
        <Button
          size="icon-xs"
          variant="ghost-muted"
          aria-label={t("composer.resetDefault")}
          title={t("composer.resetDefault")}
          onClick={() => {
            onInvalidChange?.(false);
            onChange("");
          }}
        >
          <RotateCcwIcon className="size-3.5" />
        </Button>
      ) : null}
    </div>
  );
}
