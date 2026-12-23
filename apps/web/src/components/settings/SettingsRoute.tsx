import { useEffect, useState } from "react";
import { useT } from "~/i18n";
import type { SettingsSection } from "~/state/store";
import { Button } from "../ui/button";
import { Spinner } from "../ui/primitives";

type SettingsView = typeof import("./SettingsView").SettingsView;
let loaded: SettingsView | undefined;
let loading: Promise<SettingsView> | undefined;

function loadSettingsView() {
  return loading ??= import("./SettingsView")
    .then((module) => loaded = module.SettingsView)
    .catch((error) => {
      loading = undefined;
      throw error;
    });
}

export function preloadSettingsView() {
  void loadSettingsView().catch(() => undefined);
}

export function SettingsRoute({ section, item }: { section: SettingsSection; item?: string }) {
  const t = useT();
  const [View, setView] = useState(() => loaded);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (View || failed) return;
    let active = true;
    void loadSettingsView().then(
      (component) => { if (active) setView(() => component); },
      () => { if (active) setFailed(true); },
    );
    return () => { active = false; };
  }, [View, failed]);
  if (View) return <View section={section} item={item} />;
  if (failed) return <Button className="mx-auto my-8" onClick={() => setFailed(false)}>{t("common.retry")}</Button>;
  return <Spinner className="mx-auto my-8 text-muted-foreground" />;
}
