use cpui::{Bitmap, Color, FontKind, FontSet, FontSpec, FontStack, Theme, Ui};
use serde_json::Value;
use std::rc::Rc;
use std::{cell::RefCell, collections::HashMap, sync::OnceLock};
// Give startup and the asset cache a single copy across codegen units.
pub(crate) static INTER_REGULAR: &[u8] =
    include_bytes!("../../../.orchestra/cpui-sdk/assets/fonts/Inter-Regular.ttf");
pub(crate) static APP_MARK: &[u8] = include_bytes!("../../desktop/icons/128x128.png");

#[derive(Clone)]
pub enum Palette {
    BuiltIn(&'static Value),
    Custom(Rc<Value>),
}
impl std::ops::Deref for Palette {
    type Target = Value;
    fn deref(&self) -> &Value {
        match self {
            Self::BuiltIn(value) => value,
            Self::Custom(value) => value,
        }
    }
}
type CustomPalette = (Value, Rc<Value>, Rc<Value>);

thread_local! {
    static CURRENT: std::cell::Cell<(f32,FontKind)> = const {std::cell::Cell::new((14.,FontKind::Ui))};
    static PALETTE:RefCell<Option<Palette>>=const{RefCell::new(None)};
    static CUSTOM:RefCell<Option<CustomPalette>>=const{RefCell::new(None)};
    static LANGUAGE:std::cell::Cell<&'static str>=const{std::cell::Cell::new("en")};
    // Only static UI keys are cached. Dynamic labels still go through localized().
    static LABELS: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
}
/// The renderer and the settings control must agree even before a device
/// has saved a zoom preference. OS display scaling is applied separately.
pub(crate) fn ui_zoom(prefs: &Value) -> f64 {
    prefs["uiZoom"].as_f64().unwrap_or(1.10).clamp(0.8, 1.5)
}

pub fn chat_size(prefs: &Value) -> f32 {
    let size = prefs["chatFontSize"]
        .as_f64()
        .map(|n| n as f32)
        .unwrap_or_else(|| match prefs["fontScale"].as_str() {
            Some("compact") => 13.,
            Some("large") => 15.5,
            Some("xlarge") => 17.,
            _ => 14.,
        })
        .clamp(11., 24.);
    (size * 10.).round() / 10.
}
pub fn badge_text(count: u32) -> Option<&'static str> {
    const LABELS: [&str; 11] = ["", "1", "2", "3", "4", "5", "6", "7", "8", "9", "9+"];
    (count > 0).then_some(LABELS[count.min(10) as usize])
}
pub fn set_current(prefs: &Value, dark: bool) {
    let size = chat_size(prefs);
    let font = match prefs["fontStyle"].as_str() {
        Some("mono") => FontKind::Mono,
        Some("serif") => FontKind::Custom(0),
        _ => FontKind::Ui,
    };
    CURRENT.set((size, font));
    let language = language(prefs);
    if LANGUAGE.replace(language) != language {
        LABELS.with_borrow_mut(HashMap::clear);
    }
    PALETTE.with_borrow_mut(|value| *value = Some(palette_mode(prefs, Mode::Current(dark))));
}
pub fn current_palette() -> Palette {
    PALETTE.with_borrow(|p| {
        p.clone()
            .unwrap_or_else(|| palette_mode(&Value::Null, Mode::Fixed(false)))
    })
}
pub fn chat_style() -> (f32, FontKind) {
    CURRENT.get()
}
pub fn fonts(prefs: &Value) -> FontSet {
    let names = |key: &str| {
        prefs[key]
            .as_str()
            .unwrap_or("")
            .split(',')
            .map(|s| s.trim().trim_matches(['\'', '"']))
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && !s.chars().any(|c| c.is_control() || ";{}".contains(c))
            })
            .map(|s| FontSpec::Name(s.into()))
            .collect::<Vec<_>>()
    };
    let mut fonts = FontSet::default();
    fonts.ui = names("fontSans");
    fonts.mono = names("fontMono");
    load_fallback_fonts(&mut fonts);
    fonts.cjk_language = prefs["language"]
        .as_str()
        .filter(|s| *s != "system")
        .map(str::to_owned);
    fonts
}

fn load_fallback_fonts(fonts: &mut cpui::FontSet) {
    fonts.ui.push(FontSpec::Bytes(INTER_REGULAR));
    #[cfg(windows)]
    let (mono, serif) = {
        let windows = std::env::var_os("WINDIR")
            .or_else(|| std::env::var_os("SystemRoot"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("C:/Windows"));
        let directory = windows.join("Fonts");
        (
            vec![FontSpec::Path(directory.join("consola.ttf"))],
            vec![
                FontSpec::Path(directory.join("georgia.ttf")),
                FontSpec::Path(directory.join("simsun.ttc")),
            ],
        )
    };
    #[cfg(not(windows))]
    let (mono, serif) = (
        vec![
            FontSpec::Name("SF Mono".into()),
            FontSpec::Name("Consolas".into()),
            FontSpec::Name("Cascadia Mono".into()),
        ],
        [
            "Iowan Old Style",
            "Georgia",
            "Noto Serif SC",
            "Songti SC",
            "STSong",
            "SimSun",
        ]
        .into_iter()
        .map(|s| FontSpec::Name(s.into()))
        .collect(),
    );
    fonts.mono.extend(mono);
    fonts.add(FontStack::proportional(serif));
}

pub fn product() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/product.json")).expect("product assets")
    })
}

pub fn text(prefs: &Value, key: &str) -> String {
    let language = language(prefs);
    product()["locales"][language][key]
        .as_str()
        .or_else(|| product()["locales"]["en"][key].as_str())
        .unwrap_or(key)
        .to_owned()
}
pub fn t(key: &'static str) -> &'static str {
    LABELS.with_borrow_mut(|labels| *labels.entry(key).or_insert_with(|| localized(key)))
}
pub(crate) fn current_language() -> &'static str {
    LANGUAGE.get()
}
/// Borrow a label using the language already resolved at the start of this frame.
pub(crate) fn localized(key: &str) -> &str {
    LANGUAGE.with(|language| {
        product()["locales"][language.get()][key]
            .as_str()
            .or_else(|| product()["locales"]["en"][key].as_str())
            .unwrap_or(key)
    })
}
pub(crate) fn language(prefs: &Value) -> &'static str {
    if let Some(value) = prefs["language"].as_str().filter(|s| *s != "system") {
        return crate::desktop_state::normalize_desktop_lang(value).unwrap_or("en");
    }
    static SYSTEM: OnceLock<&'static str> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        #[cfg(windows)]
        {
            let mut value = [0u16; 85];
            let count =
                unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut value) };
            if count > 1 {
                return crate::desktop_state::normalize_desktop_lang(&String::from_utf16_lossy(
                    &value[..count as usize - 1],
                ))
                .unwrap_or("en");
            }
        }
        preferred_language(&cpui::preferred_languages())
    })
}

fn preferred_language(tags: &[String]) -> &'static str {
    tags.iter()
        .find_map(|tag| crate::desktop_state::normalize_desktop_lang(tag))
        .unwrap_or("en")
}

pub fn color(value: &Value) -> Color {
    let channel = |i| value[i].as_u64().unwrap_or(if i == 3 { 255 } else { 0 }) as u8;
    Color {
        r: channel(0) as f32 / 255.,
        g: channel(1) as f32 / 255.,
        b: channel(2) as f32 / 255.,
        a: channel(3) as f32 / 255.,
    }
}

enum Mode {
    Fixed(bool),
    Current(bool),
}

fn palette_mode(prefs: &Value, requested: Mode) -> Palette {
    let id = prefs["themeId"].as_str().unwrap_or("default");
    let (Mode::Fixed(dark) | Mode::Current(dark)) = requested;
    let mode = if dark { "dark" } else { "light" };
    if let Some(theme) = product()["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
    {
        return Palette::BuiltIn(&theme[mode]);
    }
    let fallback = product()["themes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "default")
        .unwrap();
    if let Some(custom) = prefs["customThemes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|theme| theme["id"] == id)
    {
        // CPUI's is_dark() reports brightness, which a custom background edit can invert.
        let dark = match requested {
            Mode::Fixed(dark) => dark,
            Mode::Current(dark) => match theme_appearance(prefs, custom) {
                cpui::Appearance::Light => false,
                cpui::Appearance::Dark => true,
                cpui::Appearance::System => dark,
            },
        };
        return CUSTOM.with_borrow_mut(|cache| {
            if cache.as_ref().is_none_or(|(source, _, _)| source != custom) {
                let light = crate::colors::tokens(custom, false)
                    .unwrap_or_else(|| fallback["light"].clone());
                let dark =
                    crate::colors::tokens(custom, true).unwrap_or_else(|| fallback["dark"].clone());
                *cache = Some((custom.clone(), Rc::new(light), Rc::new(dark)));
            }
            let (_, light, dark_value) = cache.as_ref().unwrap();
            Palette::Custom(if dark {
                dark_value.clone()
            } else {
                light.clone()
            })
        });
    }
    Palette::BuiltIn(&fallback[mode])
}

/// The framework's own words, such as dialog buttons, the edit menu and empty searches, in the
/// app's language. Languages the framework lacks take the app's words where it has them.
pub fn locale(prefs: &Value) -> cpui::Locale {
    thread_local! {static LOCALE: std::cell::Cell<Option<(&'static str, cpui::Locale)>> = const { std::cell::Cell::new(None) };}
    let language = language(prefs);
    if let Some((cached, locale)) = LOCALE.get()
        && cached == language
    {
        return locale;
    }
    let locale = cpui::Locale::for_language(language).unwrap_or_else(|| {
        let word = |key: &str| product()["locales"][language][key].as_str();
        let mut locale = cpui::Locale::en();
        for (field, key) in [
            (&mut locale.ok, "common.confirm"),
            (&mut locale.cancel, "common.cancel"),
            (&mut locale.copy, "common.copy"),
            (&mut locale.paste, "common.paste"),
            (&mut locale.close, "common.close"),
            (&mut locale.clear, "side.clear"),
            (&mut locale.search, "sidebar.search"),
            (&mut locale.no_results, "find.noResults"),
        ] {
            if let Some(text) = word(key) {
                *field = text;
            }
        }
        locale
    });
    LOCALE.set(Some((language, locale)));
    locale
}
/// The appearance the UI takes: a custom theme made for one appearance always takes that one;
/// otherwise the light, dark or system choice, which stays for when another theme is chosen.
pub fn appearance(prefs: &Value) -> cpui::Appearance {
    let custom = prefs["themeId"].as_str().and_then(|id| {
        prefs["customThemes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|theme| theme["id"] == id)
    });
    theme_appearance(prefs, custom.unwrap_or(&Value::Null))
}

fn theme_appearance(prefs: &Value, custom: &Value) -> cpui::Appearance {
    let single = custom["appearance"]
        .as_str()
        .filter(|mode| matches!(*mode, "light" | "dark"));
    match single.or(prefs["theme"].as_str()) {
        Some("dark") => cpui::Appearance::Dark,
        Some("light") => cpui::Appearance::Light,
        _ => cpui::Appearance::System,
    }
}
pub fn theme(prefs: &Value, dark: bool) -> Theme {
    // A preview edit replaces the Rc. Hold the old palette until its theme is replaced too.
    thread_local! {
        static THEMES: RefCell<[Option<(Palette, Theme)>; 2]> = const { RefCell::new([None, None]) };
    }
    let tokens = palette_mode(prefs, Mode::Fixed(dark));
    THEMES.with_borrow_mut(|themes| {
        let slot = &mut themes[dark as usize];
        if let Some((key, theme)) = slot
            && std::ptr::eq(&**key, &*tokens)
        {
            return *theme;
        }
        let theme = palette_theme(&tokens, dark);
        *slot = Some((tokens, theme));
        theme
    })
}

fn palette_theme(p: &Value, dark: bool) -> Theme {
    let mut theme = if dark { Theme::dark() } else { Theme::light() };
    theme.background = color(&p["background"]);
    theme.foreground = color(&p["foreground"]);
    theme.surface = color(&p["card"]);
    theme.muted = color(&p["muted"]);
    theme.muted_foreground = color(&p["mutedForeground"]);
    theme.border = color(&p["border"]);
    theme.border_strong = color(&p["input"]);
    theme.accent = color(&p["primary"]);
    theme.accent_hover = theme.accent;
    theme.accent_active = theme.accent;
    theme.accent_foreground = color(&p["primaryForeground"]);
    theme.secondary = color(&p["secondary"]);
    theme.secondary_foreground = color(&p["secondaryForeground"]);
    theme.ring = color(&p["ring"]);
    theme.tooltip = color(&p["popover"]);
    theme.tooltip_foreground = theme.foreground;
    theme.tooltip_border = theme.border;
    theme.selection = theme.accent.alpha(0.28);
    theme.scrim = theme.background.alpha(0.6);
    theme.radius = 8.;
    theme.radius_sm = 6.;
    theme.radius_lg = 12.;
    theme.control_height = 32.;
    theme.control_height_sm = 28.;
    theme.font_size = 14.;
    theme.row_height = 32.;
    theme.motion = 0.;
    theme
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum IconKind {
    Ui,
    Agent,
    SidebarAgent,
    Settings,
}

// Keep a separate last bitmap for each footer icon. Streaming frames with both
// visible should never alternate cache keys or allocate icon names.
type FooterIcon = RefCell<Option<([u32; 5], Bitmap)>>;

type IconVariant = (u32, bool, IconKind, [u8; 4]);
type IconKey = (String, IconVariant);
const ICON_CAPACITY: usize = 128;
#[derive(Default)]
struct IconCache {
    // A borrowed name on hits avoids allocating a String for each visible row.
    names: HashMap<String, Vec<(IconVariant, Bitmap, u64)>>,
    clock: u64,
    len: usize,
}

thread_local! {static ICONS: RefCell<IconCache> = RefCell::new(IconCache::default());}

/// Only the open menu materializes these icons. Keep the row target and the native
/// keyboard, focus, dismissal and disabled semantics of a CPUI menu item.
pub(crate) fn context_action(
    ui: &mut Ui<'_>,
    icon: &str,
    label: impl AsRef<str>,
    enabled: bool,
    danger: bool,
) -> bool {
    let mut theme = ui.theme();
    theme.font_size = 13.;
    theme.row_height = 30.;
    theme.radius_sm = 6.;
    theme.spacing = 9.;
    let color = if danger {
        theme.danger
    } else {
        theme.muted_foreground
    };
    let image = icon_color_at(ui, icon, false, color, 15.);
    ui.with_theme(theme, |ui| {
        let item = ui.menu_item(label.as_ref()).icon(&image).disabled(!enabled);
        if danger {
            item.danger().clicked()
        } else {
            item.clicked()
        }
    })
}

pub fn button(ui: &mut Ui<'_>, name: &str, label: impl AsRef<str>) -> bool {
    let label = label.as_ref();
    let icon = icon(ui, name, false);
    let mut theme = ui.theme();
    theme.font_size_sm = 14.;
    // CPUI hovers ghost buttons with `muted`; the original UI uses the `accent` token.
    theme.muted = color(&current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    })
}

/// Shows `text` as the tooltip of `response` only when it is wider than `room` at `font`, so cut
/// short where the widget shows it. A label that fits is only described to assistive technology:
/// a tooltip that repeats what is already on screen is noise.
pub fn tooltip_if_clipped(
    ui: &mut Ui<'_>,
    response: &cpui::Response,
    text: &str,
    font: cpui::Font,
    room: f32,
) {
    if ui.font_system().measure(font, text) > room + 0.5 {
        ui.tooltip(response, text);
    } else {
        ui.aria_description(response, text);
    }
}

#[cfg(all(test, windows))]
#[path = "font_probe_tests.rs"]
mod font_probe_tests;

#[path = "assets/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "assets/icons.rs"]
mod icons;
pub(crate) use icons::arco_mark;
pub use icons::icon;
pub(crate) use icons::straight_rgba;
pub use icons::svg_bitmap;
pub(crate) use icons::{open_project_folder, project_folder};

pub use icons::icon_color_at;
pub(crate) use icons::settings_icon;
pub use icons::sidebar_agent_icon;
pub(crate) use icons::speed_icon;
pub(crate) use icons::usage_icon;
pub(crate) use icons::warm_settings_icons;

pub use icons::file_icon;
#[cfg(test)]
pub use icons::file_icon_name;
