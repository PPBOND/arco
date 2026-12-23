import { TriangleAlertIcon } from "~/components/icons";
import { useT } from "~/i18n";

/** The agent left processes running that can end with it. The user decides whether to go on. */
export function LeftoverWarning() {
  const t = useT();
  return (
    <p role="alert" className="flex items-start gap-2 text-sm">
      <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-warning-foreground" />
      {t("history.leftoverBody")}
    </p>
  );
}
