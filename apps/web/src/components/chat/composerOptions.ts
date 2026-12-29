import type { ConfigOption } from "~/api/types";
import type { Translate } from "~/i18n";
import { CHILD_SESSIONS_OPTION } from "../../lib/childSessions.ts";

/** What an agent that never asks by itself may do without asking. The core sees to it. */
const ACCESS_OPTION = "access";

const DANGER_TERMS = [
  "bypass",
  "yolo",
  "danger",
  "full-access",
  "full_access",
  "full access",
  "unrestricted",
  "autonomous",
  "dontask",
  "dont-ask",
  "skip-permissions",
  "skip_permissions",
  "trust-all",
  "allow-all",
  "turbo",
];

/** Arco adds this option itself, so its text follows the interface language. */
export function localizeOption(option: ConfigOption, t: Translate): ConfigOption {
  if (option.id === ACCESS_OPTION) {
    const texts = { ask: ["access.ask", "access.askHint"], "accept-edits": ["access.edits", "access.editsHint"], never: ["access.never", "access.neverHint"] } as const;
    const choices = option.choices.map((choice) => {
      const known = texts[choice.value as keyof typeof texts];
      return known ? { ...choice, name: t(known[0]), description: t(known[1]) } : choice;
    });
    return { ...option, name: t("access.title"), choices };
  }
  if (option.id !== CHILD_SESSIONS_OPTION) return option;
  const choices = option.choices.map((choice) => choice.value === "enabled"
    ? { ...choice, name: t("option.childSessionsOn"), description: t("option.childSessionsHint") }
    : { ...choice, name: t("option.childSessionsOff"), description: null });
  return { ...option, name: t("option.childSessions"), choices };
}

/** Mirrors the core's danger rules so a mode that relaxes safeguards is flagged even when an
 * agent (or an older core) did not mark it. */
export function isDangerChoice(option: Pick<ConfigOption, "id" | "name" | "category">, choice: ConfigOption["choices"][number]) {
  if (choice.danger) return true;
  const key = `${option.id} ${option.name}`.toLowerCase();
  const governs = option.category === "mode" || /mode|perm|approval|sandbox|autopilot|trust|safety|policy/.test(key);
  if (!governs) return false;
  const texts = [choice.value, choice.name].map((text) => text.trim().toLowerCase());
  if (key.includes("approval") && texts[0] === "never") return true;
  if (key.includes("autopilot") && texts.some((text) => ["on", "true", "enabled", "always"].includes(text))) return true;
  return texts.some((text) => DANGER_TERMS.some((term) => text.includes(term)));
}

export function isSpeedOption(option: ConfigOption) {
  return option.id === "serviceTier" || option.id === "speed";
}

/** Keep shared permission/plan modes, but leave standalone planning and child tools out. */
export function isAccessOption(option: ConfigOption) {
  if (!option.choices.length || option.id === CHILD_SESSIONS_OPTION ||
    (option.id === "mode" && option.name === "Collaboration mode")) return false;
  return option.category === "mode" || /sandbox|approval|permission|access|bypass/i.test(option.id) ||
    option.choices.some((choice) => choice.danger);
}

/** Keep model-dependent settings together and show active elevated access even if it would overflow. */
export function partitionOptions(reported: ConfigOption[]) {
  const options = reported.filter((option) => option.choices.length);
  const primary: ConfigOption[] = [];
  const seen = new Set<string>();
  const push = (option: ConfigOption | undefined) => {
    if (!option || seen.has(option.id)) return;
    seen.add(option.id);
    primary.push(option);
  };
  const modes = options.filter((option) => option.category === "mode");
  const primaryMode = modes.find((option) => /permission|sandbox/i.test(option.id)) ?? modes[0];
  const approvalMode = modes.find((option) => option.id === "approvalPolicy" && option.id !== primaryMode?.id);

  push(options.find((option) => option.category === "model"));
  push(options.find((option) => option.category === "thought_level"));
  push(options.find(isSpeedOption));
  push(options.find((option) => option.id === "ultracode"));
  push(modes.find((option) => option.id === "mode"));
  push(primaryMode);
  push(approvalMode);
  for (const option of options) {
    if (option.choices.some((choice) => choice.value === option.currentValue && isDangerChoice(option, choice))) {
      push(option);
    }
  }

  const remaining = options.filter((option) => !seen.has(option.id));
  return {
    primary,
    extra: [
      ...remaining.filter((option) => option.category === "mode"),
      ...remaining.filter((option) => option.category !== "mode"),
    ],
  };
}
