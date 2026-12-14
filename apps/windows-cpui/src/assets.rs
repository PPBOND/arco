use cpui::{Bitmap, Color, FontKind, FontSet, FontSpec, FontStack, Theme, Ui};
use serde_json::Value;
use std::rc::Rc;
use std::{cell::RefCell, collections::HashMap, sync::OnceLock};
// Give startup and the asset cache a single copy across codegen units.
pub(crate) static INTER_REGULAR: &[u8] =
    include_bytes!("../../../.orchestra/cpui-sdk/assets/fonts/Inter-Regular.ttf");
pub(crate) static APP_MARK: &[u8] = include_bytes!("../../desktop/src-tauri/icons/128x128.png");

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
    LANGUAGE.set(language(prefs));
    PALETTE.with_borrow_mut(|value| *value = Some(palette_mode(prefs, dark)));
}
pub fn current_palette() -> Palette {
    PALETTE.with_borrow(|p| {
        p.clone()
            .unwrap_or_else(|| palette_mode(&Value::Null, false))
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
    fonts.cjk_language = prefs["language"]
        .as_str()
        .filter(|s| *s != "system")
        .map(str::to_owned);
    fonts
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
    localized(key)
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
        "en"
    })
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

fn palette_mode(prefs: &Value, dark: bool) -> Palette {
    let id = prefs["themeId"].as_str().unwrap_or("default");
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
    let single = prefs["themeId"].as_str().and_then(|id| {
        prefs["customThemes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|theme| theme["id"] == id)
            .and_then(|theme| theme["appearance"].as_str())
            .filter(|mode| matches!(*mode, "light" | "dark"))
    });
    match single.or(prefs["theme"].as_str()) {
        Some("dark") => cpui::Appearance::Dark,
        Some("light") => cpui::Appearance::Light,
        _ => cpui::Appearance::System,
    }
}
pub fn theme(prefs: &Value, dark: bool) -> Theme {
    let p = palette_mode(prefs, dark);
    // The product's built-in palettes are immutable. Keep one converted palette
    // per mode and thread. Custom previews are live, so always resolve those.
    if let Palette::BuiltIn(tokens) = p {
        thread_local! {
            static THEMES: std::cell::Cell<[Option<(&'static Value, Theme)>; 2]> =
                const { std::cell::Cell::new([None, None]) };
        }
        let mut cached = THEMES.get();
        if let Some((key, theme)) = cached[dark as usize]
            && std::ptr::eq(key, tokens)
        {
            return theme;
        }
        let theme = palette_theme(tokens, dark);
        cached[dark as usize] = Some((tokens, theme));
        THEMES.set(cached);
        return theme;
    }
    palette_theme(&p, dark)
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

pub fn svg_bitmap(source: &str, width: u32, height: u32) -> Option<Bitmap> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_str(source, &resvg::usvg::Options::default()).ok()?;
    let mut pixels = resvg::tiny_skia::Pixmap::new(width, height)?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    if source.contains("<image") {
        // The Antigravity badge is a single PNG, optionally inside the sidebar's
        // inset group. Keep usvg's sizing and the original bicubic sampling.
        use resvg::{
            tiny_skia as sk,
            usvg::{ImageKind, Node},
        };
        let mut nodes = tree.root().children();
        while let [Node::Group(group)] = nodes {
            nodes = group.children();
        }
        let [Node::Image(image)] = nodes else {
            return None;
        };
        let ImageKind::PNG(bytes) = image.kind() else {
            return None;
        };
        let png = sk::Pixmap::decode_png(bytes).ok()?;
        let paint = sk::Paint {
            shader: sk::Pattern::new(
                png.as_ref(),
                sk::SpreadMode::Pad,
                sk::FilterQuality::Bicubic,
                1.,
                sk::Transform::identity(),
            ),
            ..Default::default()
        };
        let rect = sk::Rect::from_xywh(0., 0., png.width() as f32, png.height() as f32)?;
        pixels.fill_rect(
            rect,
            &paint,
            transform.pre_concat(image.abs_transform()),
            None,
        );
    } else {
        resvg::render(&tree, transform, &mut pixels.as_mut());
    }
    Bitmap::from_rgba(width, height, straight_rgba(pixels))
}

pub(crate) fn straight_rgba(pixels: resvg::tiny_skia::Pixmap) -> Vec<u8> {
    let mut data = pixels.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        if let Some(alpha) = std::num::NonZeroU32::new(u32::from(pixel[3])) {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    data
}

/// Draw the multicolor app mark without SVG tinting or per-frame PNG decoding.
pub(crate) fn arco_mark(ui: &mut Ui<'_>, size: f32) {
    thread_local! {
        static MARK: Bitmap = Bitmap::from_png(APP_MARK).expect("bundled app icon");
    }
    MARK.with(|icon| {
        ui.image(icon).size(size, size);
    });
}

pub fn project_folder(ui: &mut Ui<'_>, size: f32) {
    let icon = icon_color_at(ui, "project-folder", false, Color::hex(0), size);
    ui.image(&icon).size(size, size);
}

pub fn icon(ui: &Ui<'_>, name: &str, agent: bool) -> Bitmap {
    icon_color(ui, name, agent, ui.theme().muted_foreground)
}
pub fn icon_color(ui: &Ui<'_>, name: &str, agent: bool, color: Color) -> Bitmap {
    icon_color_at(ui, name, agent, color, 20.)
}
pub fn icon_color_at(ui: &Ui<'_>, name: &str, agent: bool, color: Color, size: f32) -> Bitmap {
    let kind = if agent { IconKind::Agent } else { IconKind::Ui };
    cached_icon(ui, name, kind, color, size)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum IconKind {
    Ui,
    Agent,
    SidebarAgent,
    Settings,
}

/// Render each category tile once per scale with the same bundled glyphs
/// and bitmap cache as the rest of the application.
pub(crate) fn settings_icon(ui: &Ui<'_>, name: &str, tint: u32, size: f32) -> Bitmap {
    cached_icon(ui, name, IconKind::Settings, Color::hex(tint), size)
}

// Keep a separate last bitmap for each footer icon. Streaming frames with both
// visible should never alternate cache keys or allocate icon names.
type FooterIcon = RefCell<Option<([u32; 5], Bitmap)>>;

pub(crate) fn usage_icon(ui: &Ui<'_>) -> Bitmap {
    thread_local! { static CHART: FooterIcon = const {RefCell::new(None)}; }
    footer_icon(ui, &CHART, "usage-chart")
}

pub(crate) fn speed_icon(ui: &Ui<'_>) -> Bitmap {
    thread_local! { static SPEED: FooterIcon = const {RefCell::new(None)}; }
    footer_icon(ui, &SPEED, "output-speed")
}

fn footer_icon(
    ui: &Ui<'_>,
    cache: &'static std::thread::LocalKey<FooterIcon>,
    name: &str,
) -> Bitmap {
    let color = ui.theme().muted_foreground;
    let key = [
        color.r,
        color.g,
        color.b,
        color.a,
        ui.scale_factor() * ui.zoom(),
    ]
    .map(f32::to_bits);
    cache.with_borrow_mut(|slot| {
        if let Some((last, image)) = slot
            && *last == key
        {
            return image.clone();
        }
        let image = icon_color_at(ui, name, false, color, 16.);
        *slot = Some((key, image.clone()));
        image
    })
}

pub fn sidebar_agent_icon(ui: &Ui<'_>, name: &str) -> Bitmap {
    cached_icon(
        ui,
        name,
        IconKind::SidebarAgent,
        ui.theme().muted_foreground,
        16.,
    )
}

fn settings_tile(source: &str, rgba: [u8; 4]) -> String {
    let glyph = source.replace("currentColor", "white").replacen(
        "<svg ",
        r#"<svg x="3.5" y="3.5" width="17" height="17" "#,
        1,
    );
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <linearGradient id="shine" x2="0" y2="1">
        <stop stop-color="white" stop-opacity=".19"/>
        <stop offset="1" stop-color="white" stop-opacity="0"/>
        </linearGradient>
        <rect width="24" height="24" rx="6" fill="#{:02x}{:02x}{:02x}"/>
        <rect width="24" height="24" rx="6" fill="url(#shine)"/>
        {glyph}</svg>"##,
        rgba[0], rgba[1], rgba[2]
    )
}

fn cached_icon(ui: &Ui<'_>, name: &str, kind: IconKind, color: Color, size: f32) -> Bitmap {
    let name = if matches!(kind, IconKind::Agent | IconKind::SidebarAgent)
        && arco_core::registry::is_codex_profile(name)
    {
        "codex"
    } else {
        name
    };
    type IconKey = (String, u32, bool, IconKind, [u8; 4]);
    thread_local! {static CACHE: RefCell<HashMap<IconKey, Bitmap>> = RefCell::new(HashMap::new());}
    let dark = ui.theme().is_dark();
    let resolution = (size * ui.scale_factor() * ui.zoom()).ceil().max(size) as u32;
    let rgba = [color.r, color.g, color.b, color.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    CACHE.with_borrow_mut(|cache| {
        let key = (name.to_owned(), resolution, dark, kind, rgba);
        if cache.len() >= 128 && !cache.contains_key(&key) {
            cache.clear();
        }
        cache
            .entry(key)
            .or_insert_with(|| {
                let source = if matches!(kind, IconKind::Agent | IconKind::SidebarAgent) {
                    product()["agents"][name][if dark { "dark" } else { "light" }].as_str()
                } else if name == "output-speed" {
                    Some(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M4 19a10 10 0 1 1 16 0H4Z" stroke-linejoin="round"/><path d="M12 5v1.5M5.8 9l1.3.8M12 14l5-5"/><circle cx="12" cy="14" r="1" fill="currentColor"/></svg>"#)
                } else if name == "usage-chart" {
                    Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M3 4v14a2 2 0 0 0 2 2h16M8 15v-4m5 4V4m5 11V8"/></svg>"#)
                } else if name == "project-folder" {
                    Some(include_str!("../assets/project-folder.svg"))
                } else {
                    product()["icons"][name].as_str()
                };
                let source = source.unwrap_or_else(|| product()["icons"]["bot"].as_str().unwrap());
                let source = if kind == IconKind::Settings {
                    settings_tile(source, rgba)
                } else {
                    source.replace(
                        "currentColor",
                        &format!(
                            "#{:02x}{:02x}{:02x}{:02x}",
                            rgba[0], rgba[1], rgba[2], rgba[3]
                        ),
                    )
                };
                // Keep the sidebar's 16 px slot so the 12 px mark does not shift the title.
                let source = if kind == IconKind::SidebarAgent {
                    let icon = source.replacen("<svg ", r#"<svg x="2" y="2" width="12" height="12" "#, 1);
                    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">{icon}</svg>"#)
                } else {
                    source
                };
                svg_bitmap(&source, resolution, resolution).expect("bundled icon")
            })
            .clone()
    })
}

/// The bundled icon name of a file's type: by its whole name, such as `Dockerfile`, else by its
/// extension, else the plain file. On a light page an icon too pale for it is swapped for its
/// darker twin.
pub fn file_icon_name(path: &str, dark: bool) -> &'static str {
    let icons = &product()["fileIcons"];
    let file = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_lowercase();
    let extension = file.rsplit_once('.').map(|(_, extension)| extension);
    let name = icons["names"][file.as_str()]
        .as_str()
        .or_else(|| extension.and_then(|extension| icons["extensions"][extension].as_str()))
        .or_else(|| icons["file"].as_str())
        .unwrap_or("file");
    if dark {
        return name;
    }
    icons["light"][name].as_str().unwrap_or(name)
}

/// A file type's icon in its own colours, `size` pixels square with `gap` clear pixels after it,
/// so it can sit in a line of text; each size is rendered once.
pub fn file_icon(ui: &Ui<'_>, path: &str, size: f32, gap: f32) -> Option<Bitmap> {
    type Key = (&'static str, u32, u32);
    thread_local! {static CACHE: RefCell<HashMap<Key, Option<Bitmap>>> = RefCell::new(HashMap::new());}
    let name = file_icon_name(path, ui.theme().is_dark());
    let scale = ui.scale_factor() * ui.zoom();
    let height = (size * scale).ceil().max(size) as u32;
    let width = ((size + gap) * scale).ceil().max(size + gap) as u32;
    CACHE.with_borrow_mut(|cache| {
        cache
            .entry((name, width, height))
            .or_insert_with(|| {
                let source = product()["fileIcons"]["icons"][name].as_str()?;
                let icon = source.replacen("<svg ", &format!(r#"<svg width="{size}" height="{size}" "#), 1);
                let line = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {} {size}">{icon}</svg>"#,
                    size + gap
                );
                svg_bitmap(&line, width, height)
            })
            .clone()
    })
}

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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_png_badge_keeps_sidebar_inset_and_theme_variants() {
        for mode in ["light", "dark"] {
            let source = product()["agents"]["antigravity"][mode].as_str().unwrap();
            let inset = source.replacen("<svg ", r#"<svg x="2" y="2" width="12" height="12" "#, 1);
            let inset = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">{inset}</svg>"#
            );
            for size in [16, 20, 24, 32] {
                let blank =
                    Bitmap::from_rgba(size, size, vec![0; (size * size * 4) as usize]).unwrap();
                let full = svg_bitmap(source, size, size).unwrap();
                let sidebar = svg_bitmap(&inset, size, size).unwrap();
                assert!(full != blank && sidebar != blank && full != sidebar);
            }
        }
    }

    #[test]
    fn framework_words_follow_the_app_language() {
        let words = |language: &str| locale(&serde_json::json!({ "language": language }));
        assert_eq!(words("zh").cancel, "取消");
        assert_eq!(words("en").cancel, "Cancel");
        assert_eq!(words("zh").cancel, "取消");
        let german = words("de");
        assert_eq!(german.cancel, "Abbrechen");
        assert_eq!(german.no_results, "Keine Treffer");
        assert_eq!(german.cut, cpui::Locale::en().cut);
    }
    #[cfg(windows)]
    #[test]
    fn default_windows_fonts_avoid_family_enumeration_and_keep_configured_fonts_first() {
        let defaults = fonts(&serde_json::json!({}));
        assert!(
            defaults
                .ui
                .iter()
                .chain(&defaults.mono)
                .chain(defaults.stacks.iter().flat_map(|stack| &stack.fonts))
                .all(|spec| !matches!(spec, FontSpec::Name(_) | FontSpec::Generic(_)))
        );
        assert_eq!(defaults.stacks.len(), 1);
        let system = cpui::FontSystem::new(&defaults).unwrap();
        for kind in [FontKind::Ui, FontKind::Mono, FontKind::Custom(0)] {
            assert!(system.measure(cpui::Font::new(kind, 15.5), "中文消息与 Latin 123") > 0.);
        }
        let configured = fonts(&serde_json::json!({"fontSans":"Arial", "fontMono":"Consolas"}));
        assert_eq!(configured.ui.first(), Some(&FontSpec::Name("Arial".into())));
        assert_eq!(
            configured.mono.first(),
            Some(&FontSpec::Name("Consolas".into()))
        );
        assert!(
            configured
                .ui
                .iter()
                .any(|spec| matches!(spec, FontSpec::Bytes(_)))
        );
        assert!(
            configured
                .mono
                .iter()
                .any(|spec| matches!(spec, FontSpec::Path(_)))
        );
    }
    #[test]
    fn font_presets_and_numeric_bounds_match_the_original_reader() {
        assert_eq!(chat_size(&serde_json::json!({"fontScale":"large"})), 15.5);
        assert_eq!(chat_size(&serde_json::json!({"fontScale":"xlarge"})), 17.);
        assert_eq!(
            chat_size(&serde_json::json!({"fontScale":"xlarge","chatFontSize":15.5})),
            15.5
        );
        assert_eq!(chat_size(&serde_json::json!({"chatFontSize":80})), 24.);
        assert_eq!(chat_size(&serde_json::json!({"chatFontSize":2})), 11.);
    }
    #[test]
    fn default_secondary_caption_and_icon_tokens_keep_stylesheet_defaults() {
        let theme = product()["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "default")
            .unwrap();
        assert_eq!(
            theme["dark"]["secondaryLabel"],
            serde_json::json!([143, 143, 143, 255])
        );
        assert_eq!(theme["dark"]["iconMuted"], theme["dark"]["mutedForeground"]);
        assert_eq!(
            theme["light"]["secondaryLabel"],
            theme["light"]["mutedForeground"]
        );
    }
    #[test]
    fn product_assets_cover_original_themes_and_icons() {
        assert_eq!(product()["themes"].as_array().unwrap().len(), 10);
        for theme in product()["themes"].as_array().unwrap() {
            for mode in ["light", "dark"] {
                assert_eq!(theme[mode]["background"].as_array().unwrap().len(), 4);
            }
        }
        for icon in product()["icons"].as_object().unwrap().values() {
            assert!(svg_bitmap(icon.as_str().unwrap(), 20, 20).is_some());
        }
        for agent in product()["agents"].as_object().unwrap().values() {
            for mode in ["light", "dark"] {
                assert!(
                    svg_bitmap(
                        &agent[mode]
                            .as_str()
                            .unwrap()
                            .replace("currentColor", "#777777"),
                        20,
                        20
                    )
                    .is_some()
                );
            }
        }
    }
}
