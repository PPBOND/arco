use crate::assets;
use cpui::Ui;
use serde_json::Value;
use std::collections::HashMap;
use tokio::sync::oneshot;

type Choices = [Vec<(String, String)>; 2];

#[derive(Default)]
pub struct FontPicker {
    choices: Choices,
    pending: Option<oneshot::Receiver<Result<Choices, String>>>,
    requested: bool,
    last_poll: Option<std::time::Duration>,
    error: Option<String>,
    normalized: [std::sync::OnceLock<std::collections::HashSet<String>>; 2],
    query: [String; 2],
    invalid: [bool; 2],
    checked: HashMap<(String, bool), bool>,
}

impl FontPicker {
    pub fn poll(&mut self, ui: &Ui<'_>) {
        // Keep the font list and loading row stable throughout one CPUI frame.
        // A worker finishing between layout passes already wakes the next frame.
        if self.requested && self.pending.is_none() {
            return;
        }
        let frame = ui.elapsed();
        if self.last_poll.replace(frame) == Some(frame) {
            return;
        }
        if !self.requested {
            let (tx, rx) = oneshot::channel();
            let wake = ui.waker();
            self.pending = Some(rx);
            self.requested = true;
            std::thread::spawn(move || {
                let result = crate::fonts::native_families().map(|(all, mono)| {
                    [all, mono].map(|names| {
                        std::iter::once((String::new(), String::new()))
                            .chain(names.into_iter().map(|name| (name.clone(), name)))
                            .collect()
                    })
                });
                let _ = tx.send(result);
                wake.wake();
            });
        }
        if let Some(receiver) = self.pending.as_mut() {
            let result = match receiver.try_recv() {
                Ok(value) => value,
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(oneshot::error::TryRecvError::Closed) => Err("Font worker stopped".into()),
            };
            self.pending = None;
            match result {
                Ok(choices) => {
                    self.choices = choices;
                    self.normalized = Default::default();
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn available(&mut self, name: &str, mono: bool) -> bool {
        name.is_empty()
            || *self
                .checked
                .entry((name.to_owned(), mono))
                .or_insert_with(|| crate::fonts::native_family_available(name, mono))
    }

    pub fn control(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &Value,
        key: &str,
        mono: bool,
    ) -> Option<String> {
        let width = if ui.window_size().0 < 640. {
            176.
        } else {
            192.
        };
        let before = prefs[key].as_str().unwrap_or_default();
        let mut value = before.to_owned();
        let i = usize::from(mono);
        let valid = self.available(&value, mono);
        self.font_choices(ui, prefs, mono, width, &mut value);
        if value != before {
            let available = value.is_empty() || crate::fonts::native_family_available(&value, mono);
            self.checked.insert((value.clone(), mono), available);
            self.invalid[i] = !available;
            if self.invalid[i] {
                value.clear();
                value.push_str(before);
            }
        }
        self.font_status(ui, prefs, mono, width, !valid || self.invalid[i]);
        (value != before).then_some(value)
    }

    fn font_status(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &Value,
        mono: bool,
        width: f32,
        invalid: bool,
    ) {
        if invalid {
            ui.text(assets::text(
                prefs,
                if mono {
                    "settings.fontInvalidMono"
                } else {
                    "settings.fontInvalid"
                },
            ))
            .text_size(12.)
            .muted()
            .w(width);
        }
        if self.pending.is_some() {
            ui.text(assets::text(prefs, "settings.fontLoading"))
                .text_size(12.)
                .muted()
                .w(width);
        }
        if self.error.is_some() {
            ui.text(assets::text(prefs, "settings.fontListUnavailable"))
                .text_size(12.)
                .muted()
                .w(width);
            if ui
                .button(assets::text(prefs, "common.retry"))
                .ghost()
                .small()
                .clicked()
            {
                self.error = None;
                self.requested = false;
                self.checked.clear();
            }
        }
    }

    fn font_choices(
        &mut self,
        ui: &mut Ui<'_>,
        prefs: &Value,
        mono: bool,
        width: f32,
        value: &mut String,
    ) {
        let i = usize::from(mono);
        let choices = &mut self.choices[i];
        let default = assets::text(prefs, "settings.fontScale.default");
        if choices.is_empty() {
            choices.push((String::new(), default.clone()));
        }
        choices[0].1 = default;
        let query = self.query[i].trim();
        let custom =
            !query.is_empty() && Self::custom_family(&self.normalized[i], choices, query, value);
        let extra = !value.is_empty() && !choices.iter().any(|(name, _)| name == value);
        if extra {
            choices.push((value.clone(), value.clone()));
        }
        if custom {
            choices.insert(
                0,
                (
                    query.into(),
                    assets::text(prefs, "settings.fontSaveFamily").replace("{family}", query),
                ),
            );
        }
        // The reset button goes before the field, so that the field keeps the row's right edge.
        ui.row().gap(6).items_center().children(|ui| {
            if !value.is_empty()
                && assets::button(ui, "rotate-ccw", assets::t("composer.resetDefault"))
            {
                value.clear();
                self.query[i].clear();
            }
            ui.combobox(value, choices)
                .trimmed_query(&mut self.query[i])
                .small()
                .aria_label(assets::text(
                    prefs,
                    if mono {
                        "settings.codeFont"
                    } else {
                        "settings.interfaceFont"
                    },
                ))
                .w(width);
        });
        if custom {
            choices.remove(0);
        }
        if extra {
            choices.pop();
        }
    }
    fn custom_family(
        cache: &std::sync::OnceLock<std::collections::HashSet<String>>,
        choices: &[(String, String)],
        query: &str,
        current: &str,
    ) -> bool {
        let needle = query.to_lowercase();
        if !current.is_empty() && current.to_lowercase() == needle {
            return false;
        }
        let names = cache.get_or_init(|| {
            choices
                .iter()
                .map(|(name, _)| name.to_lowercase())
                .collect()
        });
        !names.contains(&needle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::{App, Key, accesskit::Role};
    use serde_json::json;

    struct Picker {
        fonts: FontPicker,
        prefs: Value,
    }
    impl App for Picker {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&self.prefs, false);
            ui.column().w(260).children(|ui| {
                if let Some(value) = self.fonts.control(ui, &self.prefs, "fontSans", false) {
                    self.prefs["fontSans"] = json!(value);
                }
            });
        }
    }
    fn picker(value: &str, failed: bool) -> Driver<Picker> {
        let fonts = FontPicker {
            choices: [
                vec![
                    (String::new(), String::new()),
                    ("Consolas".into(), "Consolas".into()),
                ],
                vec![],
            ],
            error: failed.then(|| "Unavailable".into()),
            ..Default::default()
        };
        Driver::new(Picker {
            fonts,
            prefs: json!({"fontSans":value,"language":"en"}),
        })
    }
    #[test]
    fn a_font_missing_from_the_menu_can_be_entered_with_outer_whitespace() {
        assert!(crate::fonts::native_family_available("Arial", false));
        for failed in [false, true] {
            let mut d = picker("", failed);
            let field = d.first(Role::ComboBox);
            d.click_node(&field);
            d.type_text("  Arial  ");
            d.frame();
            assert!(
                d.nodes()
                    .iter()
                    .any(|(_, n)| n.role() == Role::ListBoxOption
                        && n.label() == Some("Save “Arial”"))
            );
            d.key(Key::Enter);
            assert_eq!(d.app.prefs["fontSans"], "Arial");
        }
    }
    #[test]
    fn reset_stays_available_while_font_listing_loads_or_fails() {
        for failed in [false, true] {
            let mut d = picker("cOnSoLaS", failed);
            let (_tx, rx) = oneshot::channel();
            if !failed {
                d.app.fonts.pending = Some(rx);
            }
            d.frame();
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.label() == Some(assets::t("settings.fontInvalid")))
            );
            d.click(Role::Button, assets::t("composer.resetDefault"));
            assert_eq!(d.app.prefs["fontSans"], "");
        }
    }
    #[test]
    fn an_unavailable_custom_font_cannot_replace_the_saved_family() {
        let mut d = picker("Consolas", false);
        let field = d.first(Role::ComboBox);
        d.click_node(&field);
        d.type_text("not-an-installed-arco-font");
        d.frame();
        d.key(Key::Enter);
        assert_eq!(d.app.prefs["fontSans"], "Consolas");
        assert!(d.app.fonts.invalid[0]);
    }
}
