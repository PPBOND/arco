use crate::assets;
use cpui::Ui;
use serde_json::Value;
use tokio::sync::oneshot;

type Choices = [Vec<(String, String)>; 2];

fn menu(names: Vec<String>) -> Vec<(String, String)> {
    // Reserve the custom and default rows so typing never shifts the installed list.
    std::iter::repeat_n((String::new(), String::new()), 2)
        .chain(names.into_iter().map(|name| (name.clone(), name)))
        .collect()
}

#[derive(Default)]
struct FontField {
    value: String,
    query: String,
    unavailable: bool,
    rejected: bool,
}

#[derive(Default)]
pub struct FontPicker {
    choices: Choices,
    pending: Option<oneshot::Receiver<Result<Choices, String>>>,
    requested: bool,
    last_poll: Option<std::time::Duration>,
    error: Option<String>,
    normalized: [std::sync::OnceLock<std::collections::HashSet<String>>; 2],
    fields: [FontField; 2],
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
            self.requested = true;
            if let Err(error) = std::thread::Builder::new().spawn(move || {
                let result =
                    crate::fonts::native_families().map(|(all, mono)| [all, mono].map(menu));
                if tx.send(result).is_ok() {
                    wake.wake();
                }
            }) {
                self.error = Some(error.to_string());
                return;
            }
            self.pending = Some(rx);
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
        let i = usize::from(mono);
        let available =
            |name: &str| name.is_empty() || crate::fonts::native_family_available(name, mono);
        let field = &mut self.fields[i];
        if field.value != before {
            before.clone_into(&mut field.value);
            field.unavailable = !available(before);
            field.rejected = false;
        }
        self.font_choices(ui, prefs, mono, width);
        let field = &mut self.fields[i];
        let mut change = None;
        if field.value != before {
            field.rejected = !available(&field.value);
            if field.rejected {
                field.value = before.to_owned();
            } else {
                field.unavailable = false;
                change = Some(field.value.clone());
            }
        }
        let invalid = field.unavailable || field.rejected;
        self.font_status(ui, prefs, mono, width, invalid);
        change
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
                self.fields = Default::default();
                ui.request_repaint();
            }
        }
    }

    fn font_choices(&mut self, ui: &mut Ui<'_>, prefs: &Value, mono: bool, width: f32) {
        let i = usize::from(mono);
        let field = &mut self.fields[i];
        let choices = &mut self.choices[i];
        if choices.is_empty() {
            *choices = menu(Vec::new());
        }
        choices[1].1 = assets::text(prefs, "settings.fontScale.default");
        let query = field.query.trim();
        let installed = &choices[2..];
        let custom = !query.is_empty()
            && Self::custom_family(&self.normalized[i], installed, query, &field.value);
        let extra = !field.value.is_empty()
            && installed
                .binary_search_by(|(name, _)| name.cmp(&field.value))
                .is_err();
        if extra {
            choices.push((field.value.clone(), field.value.clone()));
        }
        if custom {
            choices[0] = (
                query.into(),
                assets::text(prefs, "settings.fontSaveFamily").replace("{family}", query),
            );
        }
        let options = if custom { &choices[..] } else { &choices[1..] };
        // The reset button goes before the field, so that the field keeps the row's right edge.
        ui.row().gap(6).items_center().children(|ui| {
            if !field.value.is_empty()
                && assets::button(ui, "rotate-ccw", assets::t("composer.resetDefault"))
            {
                field.value.clear();
                field.query.clear();
            }
            let released = ui
                .combobox(&mut field.value, options)
                .trimmed_query(&mut field.query)
                .small()
                .aria_label(assets::text(
                    prefs,
                    if mono {
                        "settings.codeFont"
                    } else {
                        "settings.interfaceFont"
                    },
                ))
                .w(width)
                .released();
            if released || !field.query.is_empty() {
                field.rejected = false;
            }
        });
        if custom {
            choices[0] = Default::default();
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
            self.fonts.poll(ui);
            ui.column().w(260).children(|ui| {
                if let Some(value) = self.fonts.control(ui, &self.prefs, "fontSans", false) {
                    self.prefs["fontSans"] = json!(value);
                }
            });
        }
    }
    fn picker(value: &str, failed: bool) -> Driver<Picker> {
        let fonts = FontPicker {
            choices: if failed {
                Default::default()
            } else {
                [menu(vec!["Consolas".into()]), vec![]]
            },
            requested: true,
            // Dropping the sender simulates a worker that stopped without a result.
            pending: failed.then(|| oneshot::channel().1),
            ..Default::default()
        };
        Driver::new(Picker {
            fonts,
            prefs: json!({"fontSans":value,"language":"en"}),
        })
    }
    fn shows_invalid(d: &Driver<Picker>) -> bool {
        d.nodes().iter().any(|(_, n)| {
            n.role() == Role::Label && n.value() == Some(assets::t("settings.fontInvalid"))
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
            if failed {
                d.node(Role::Button, assets::t("common.retry"));
            } else {
                d.app.fonts.pending = Some(rx);
            }
            d.frame();
            assert!(!shows_invalid(&d));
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
        d.frame();
        assert!(shows_invalid(&d));

        d.app.prefs["fontSans"] = json!("");
        d.frame();
        assert!(!shows_invalid(&d));
    }

    #[test]
    fn a_loaded_family_replaces_the_custom_row_during_search() {
        let mut d = picker("", false);
        let (tx, rx) = oneshot::channel();
        d.app.fonts.pending = Some(rx);
        let field = d.first(Role::ComboBox);
        d.click_node(&field);
        d.type_text("Arial");
        d.frame();
        d.node(Role::ListBoxOption, "Save “Arial”");

        tx.send(Ok([menu(vec!["Arial".into(), "Consolas".into()]), vec![]]))
            .unwrap();
        d.frame();
        d.node(Role::ListBoxOption, "Arial");
        assert!(
            !d.nodes()
                .iter()
                .any(|(_, n)| n.label() == Some("Save “Arial”"))
        );
        d.key(Key::Enter);
        assert_eq!(d.app.prefs["fontSans"], "Arial");
    }
}
