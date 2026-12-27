use cpui::Color;
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub fn css(source: &str) -> Option<Color> {
    parse(source.trim(), 0)
}
fn parse(source: &str, depth: u8) -> Option<Color> {
    if source.len() > 1024 || depth > 8 {
        return None;
    }
    if let Some(inner) = source
        .strip_prefix("color-mix(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (mut level, mut begin) = (0, 0);
        let mut parts = Vec::new();
        for (index, ch) in inner.char_indices() {
            match ch {
                '(' => level += 1,
                ')' => level -= 1,
                ',' if level == 0 => {
                    parts.push(inner[begin..index].trim());
                    begin = index + 1;
                }
                _ => {}
            }
        }
        parts.push(inner[begin..].trim());
        if parts.len() != 3 || parts[0] != "in srgb" {
            return None;
        }
        let (first, share) = parts[1].rsplit_once(' ')?;
        let share = share.strip_suffix('%')?.parse::<f32>().ok()? / 100.;
        if !share.is_finite() || !(0.0..=1.0).contains(&share) {
            return None;
        }
        return Some(mix(
            parse(first, depth + 1)?,
            share,
            parse(parts[2], depth + 1)?,
        ));
    }
    let value = source.parse::<csscolorparser::Color>().ok()?;
    let rgba = value.to_rgba8();
    Some(Color {
        r: rgba[0] as f32 / 255.,
        g: rgba[1] as f32 / 255.,
        b: rgba[2] as f32 / 255.,
        a: rgba[3] as f32 / 255.,
    })
}
fn mix(a: Color, share: f32, b: Color) -> Color {
    let alpha = a.a * share + b.a * (1. - share);
    let channel = |a_value: f32, b_value: f32| {
        if alpha > 0. {
            (a_value * a.a * share + b_value * b.a * (1. - share)) / alpha
        } else {
            0.
        }
    };
    Color {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: alpha,
    }
}
pub fn hex(color: Color) -> String {
    let c = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", c(color.r), c(color.g), c(color.b))
}
pub fn string(color: Color) -> String {
    if color.a >= 0.999 {
        hex(color)
    } else {
        format!(
            "rgba({}, {}, {}, {:.5})",
            (color.r * 255.).round() as u8,
            (color.g * 255.).round() as u8,
            (color.b * 255.).round() as u8,
            color.a.clamp(0., 1.)
        )
    }
}
fn value(color: Color) -> Value {
    json!([color.r, color.g, color.b, color.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8))
}
fn luminance(color: Color) -> f32 {
    let channel = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}
pub const SEEDS: [&str; 6] = [
    "background",
    "sidebar",
    "primary",
    "foreground",
    "card",
    "messageSurface",
];
pub fn tokens(theme: &Value, dark: bool) -> Option<Value> {
    let mode = if dark { "dark" } else { "light" };
    let other = if dark { "light" } else { "dark" };
    let seed = theme[mode]
        .as_object()
        .or_else(|| theme[other].as_object())?;
    let mut colors = HashMap::<String, Color>::new();
    for (name, color) in seed {
        if let Some(color) = color.as_str().and_then(css) {
            colors.insert(name.clone(), color);
        }
    }
    let bg = *colors.get("background")?;
    let fg = *colors.get("foreground")?;
    let sidebar = sidebar_color(&colors, dark, bg, fg);
    fill_surfaces(&mut colors, dark, bg, fg, sidebar);
    fill_sidebar(&mut colors, dark, bg, fg, sidebar);
    if let Some(overrides) = theme["overrides"][mode].as_object() {
        for (name, color) in overrides {
            if let Some(color) = color.as_str().and_then(css) {
                colors.insert(name.clone(), color);
            }
        }
    }
    let default = crate::assets::product()["themes"]
        .as_array()?
        .iter()
        .find(|t| t["id"] == "default")?;
    let mut result = default[mode].as_object()?.clone();
    for (name, color) in colors {
        result.insert(name, value(color));
    }
    for alias in ["secondaryLabel", "iconMuted"] {
        result.insert(alias.into(), result["mutedForeground"].clone());
    }
    result.insert("bgHex".into(), value(bg));
    Some(Value::Object(result))
}

fn sidebar_color(colors: &HashMap<String, Color>, dark: bool, bg: Color, fg: Color) -> Color {
    colors
        .get("sidebar")
        .copied()
        .unwrap_or_else(|| mix(fg, if dark { 0.03 } else { 0.025 }, bg))
}
fn fill_surfaces(
    colors: &mut HashMap<String, Color>,
    dark: bool,
    bg: Color,
    fg: Color,
    sidebar: Color,
) {
    let primary = colors
        .get("primary")
        .copied()
        .unwrap_or(Color::hex(if dark { 0x6b8cff } else { 0x2563eb }));
    let card = colors.get("card").copied().unwrap_or_else(|| {
        if dark {
            mix(fg, 0.04, bg)
        } else {
            mix(Color::hex(0xffffff), 0.6, bg)
        }
    });
    // Pick readable ink for the accent as it appears over the page.
    let on = cpui::Theme::light()
        .with_accent(bg.mix(primary, primary.a))
        .accent_foreground;
    let muted = mix(fg, if dark { 0.64 } else { 0.62 }, bg);
    for (name, color) in [
        ("background", bg),
        ("foreground", fg),
        ("primary", primary),
        ("sidebar", sidebar),
        ("card", card),
        ("surfaceRaised", card),
        ("popover", card),
        ("primaryForeground", on),
        ("mutedForeground", muted),
        ("secondary", mix(fg, if dark { 0.06 } else { 0.05 }, bg)),
        ("secondaryForeground", fg),
        ("muted", mix(fg, if dark { 0.05 } else { 0.04 }, bg)),
        ("accent", mix(fg, if dark { 0.09 } else { 0.07 }, bg)),
        ("accentForeground", fg),
        ("border", mix(fg, if dark { 0.13 } else { 0.12 }, bg)),
        ("input", mix(fg, if dark { 0.19 } else { 0.18 }, bg)),
        ("ring", primary),
        (
            "messageSurface",
            mix(fg, if dark { 0.10 } else { 0.08 }, bg),
        ),
        ("messageForeground", fg),
        ("messageAction", primary),
        ("messageActionForeground", on),
        ("messageActionHover", mix(primary, 0.9, bg)),
        ("codeBackground", mix(card, 0.7, bg)),
    ] {
        colors.entry(name.into()).or_insert(color);
    }
}
fn fill_sidebar(
    colors: &mut HashMap<String, Color>,
    dark: bool,
    bg: Color,
    fg: Color,
    sidebar: Color,
) {
    let muted = mix(fg, if dark { 0.64 } else { 0.62 }, bg);
    let clear = Color::hex(0).alpha(0.);
    for (name, color) in [
        ("sidebarForeground", fg),
        ("sidebarMutedForeground", muted),
        (
            "sidebarRowHover",
            mix(fg, if dark { 0.07 } else { 0.06 }, sidebar),
        ),
        (
            "sidebarRowActive",
            if dark {
                mix(fg, 0.11, sidebar)
            } else {
                mix(Color::hex(0xffffff), 0.7, sidebar)
            },
        ),
        (
            "sidebarBorder",
            mix(fg, if dark { 0.11 } else { 0.10 }, sidebar),
        ),
        (
            "scrollbarThumb",
            mix(fg, if dark { 0.26 } else { 0.18 }, clear),
        ),
        (
            "scrollbarThumbHover",
            mix(fg, if dark { 0.38 } else { 0.30 }, clear),
        ),
    ] {
        colors.entry(name.into()).or_insert(color);
    }
}
fn read(source: &Value, t3: bool) -> Result<Map<String, Value>, String> {
    let mut result = Map::new();
    let Some(source) = source.as_object() else {
        return Ok(result);
    };
    let known = crate::assets::product()["themes"][0]["light"]
        .as_object()
        .unwrap();
    for (name, color) in source {
        let role = if t3 {
            match name.as_str() {
                "canvas" => "background",
                "surface" => "card",
                "surfaceOverlay" => "popover",
                "text" => "foreground",
                "textMuted" => "mutedForeground",
                "accent" => "primary",
                "accentForeground" => "primaryForeground",
                "hover" => "accent",
                "focusRing" => "ring",
                "messageText" => "messageForeground",
                "danger" | "destructive" => "error",
                other => other,
            }
        } else {
            name
        };
        if matches!(role, "bgHex" | "secondaryLabel" | "iconMuted") || !known.contains_key(role) {
            continue;
        }
        let color = color
            .as_str()
            .map(str::trim)
            .filter(|s| css(s).is_some())
            .ok_or_else(|| format!("Invalid color: {name}"))?;
        result.insert(role.into(), json!(color));
    }
    Ok(result)
}
fn seed(tokens: Map<String, Value>, dark: bool) -> Option<(Value, Value)> {
    if !tokens.contains_key("background") || !tokens.contains_key("foreground") {
        return None;
    }
    let theme = json!({(if dark{"dark"}else{"light"}):tokens});
    let full = self::tokens(&theme, dark)?;
    let mut seed = Map::new();
    let mut overrides = Map::new();
    for role in SEEDS {
        seed.insert(
            role.into(),
            json!(
                tokens
                    .get(role)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| hex(crate::assets::color(&full[role])))
            ),
        );
    }
    for (role, color) in tokens {
        if !SEEDS.contains(&role.as_str()) {
            overrides.insert(role, color);
        }
    }
    Some((Value::Object(seed), Value::Object(overrides)))
}
pub fn import(raw: &str) -> Result<Value, String> {
    if raw.len() > 256 * 1024 {
        return Err("Theme file exceeds 256 KiB".into());
    }
    let data: Value = serde_json::from_str(raw).map_err(|_| "Invalid theme JSON")?;
    if !data.is_object() {
        return Err("Expected a theme object".into());
    }
    if data.get("version").is_some_and(|v| v != 1) {
        return Err("Unsupported theme version".into());
    }
    let t3 = data.get("colors").is_some() || data.get("variants").is_some();
    let name = data["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| crate::assets::t("native.importedTheme"));
    let mut result = json!({
        "id": format!("custom-{}", uuid::Uuid::new_v4().simple()),
        "name": name.chars().take(60).collect::<String>(),
        "overrides": {}
    });
    for mode in ["light", "dark"] {
        let dark = mode == "dark";
        let mut entries = if t3 {
            let own = &data["variants"][mode];
            let own = if own.get("colors").is_some() {
                &own["colors"]
            } else {
                own
            };
            let mut own = read(own, true)?;
            if !own.contains_key("background") {
                let mut base = if !own.is_empty()
                    || data["appearance"]
                        .as_str()
                        .is_none_or(|p| p == "both" || p == "system" || p == mode)
                {
                    read(&data["colors"], true)?
                } else {
                    Map::new()
                };
                base.append(&mut own);
                own = base;
            }
            own
        } else {
            let mut own = read(&data[mode], false)?;
            if own.is_empty()
                && ((dark && data["appearance"] == "dark")
                    || (!dark && data["appearance"] != "dark"))
            {
                own = read(&data["seed"], false)?;
            }
            own
        };
        entries.extend(read(&data["overrides"][mode], false)?);
        if let Some((seed, overrides)) = seed(entries, dark) {
            result[mode] = seed;
            result["overrides"][mode] = overrides;
        }
    }
    import_appearance(t3, data, result)
}

fn import_appearance(t3: bool, data: Value, mut result: Value) -> Result<Value, String> {
    if t3
        && data["appearance"].is_null()
        && data["variants"]["light"].is_null()
        && data["variants"]["dark"].is_null()
        && let Some(bg) = result["light"]["background"].as_str().and_then(css)
    {
        let unused = if luminance(bg) < 0.2 { "light" } else { "dark" };
        result.as_object_mut().unwrap().remove(unused);
        result["overrides"].as_object_mut().unwrap().remove(unused);
    }
    let (light, dark) = (result["light"].is_object(), result["dark"].is_object());
    result["appearance"] = json!(match (light, dark) {
        (true, true) => match data["appearance"].as_str() {
            Some(single @ ("light" | "dark")) => single,
            _ => "both",
        },
        (true, false) => "light",
        (false, true) => "dark",
        _ => return Err("A theme needs background and foreground colors".into()),
    });
    Ok(result)
}
#[cfg(test)]
mod tests {
    #[test]
    fn custom_header_aliases_follow_muted_color_overrides_and_edits() {
        let mut theme = serde_json::json!({"id":"custom-header","light":{"background":"#ffffff","foreground":"#111111","primary":"#00ff00"},"dark":{"background":"#111111","foreground":"#eeeeee","primary":"#00ff00"},"overrides":{"light":{"mutedForeground":"#ff0000"},"dark":{"mutedForeground":"#0000ff"}}});
        for dark in [false, true] {
            let palette = tokens(&theme, dark).unwrap();
            assert_eq!(palette["secondaryLabel"], palette["mutedForeground"]);
            assert_eq!(palette["iconMuted"], palette["mutedForeground"]);
        }
        theme["overrides"]["dark"]["mutedForeground"] = serde_json::json!("#00ff00");
        let palette = tokens(&theme, true).unwrap();
        assert_eq!(
            palette["secondaryLabel"],
            serde_json::json!([0, 255, 0, 255])
        );
        assert_eq!(palette["iconMuted"], palette["secondaryLabel"]);
    }

    use super::*;
    #[test]
    fn custom_accent_ink_contrasts_with_the_fill_unless_overridden() {
        let mut theme = json!({
            "light": {"background": "#fff", "foreground": "#111", "primary": "#fff"},
            "dark": {"background": "#111", "foreground": "#fff", "primary": "#ffffff10"}
        });
        for (dark, ink) in [(false, 0), (true, 255)] {
            let palette = tokens(&theme, dark).unwrap();
            assert_eq!(palette["primaryForeground"], json!([ink, ink, ink, 255]));
            assert_eq!(
                palette["messageActionForeground"],
                palette["primaryForeground"]
            );
        }
        theme["overrides"] = json!({"light": {"primaryForeground": "#123456"}});
        assert_eq!(
            tokens(&theme, false).unwrap()["primaryForeground"],
            json!([18, 52, 86, 255])
        );
    }

    #[test]
    fn imports_keep_declared_appearance_and_only_infer_unqualified_t3_colors() {
        let theme = import(
            r##"{
                "appearance":"dark", "light":{"background":"#fff","foreground":"#111"},
                "dark":{"background":"#111","foreground":"#fff"}
            }"##,
        )
        .unwrap();
        assert_eq!(theme["appearance"], "dark");
        assert!(theme["light"].is_object());

        let variant = import(
            r##"{
                "appearance":"light", "colors":{"canvas":"#fff","text":"#111"},
                "variants":{"dark":{"colors":{"accent":"#abc"}}}
            }"##,
        )
        .unwrap();
        assert_eq!(variant["appearance"], "light");
        assert_eq!(variant["dark"]["primary"], "#abc");

        let inferred = import(
            r##"{
                "name":"  ", "variants":{},
                "colors":{"canvas":"#111","text":"#fff","textMuted":"#aaa"}
            }"##,
        )
        .unwrap();
        assert_eq!(inferred["appearance"], "dark");
        assert_eq!(inferred["name"], crate::assets::t("native.importedTheme"));
        assert!(inferred["overrides"]["light"].is_null());
        assert_eq!(inferred["overrides"]["dark"]["mutedForeground"], "#aaa");
    }

    #[test]
    fn imports_both_formats_and_ignores_css() {
        let theme=import(r##"{"version":1,"colors":{"canvas":"#ffffff","text":"#111111","accent":"oklch(0.5 0.1 200)"},"css":"@import url(file:///private)"}"##).unwrap();
        assert_eq!(theme["appearance"], "light");
        assert!(tokens(&theme, true).is_some());
        assert!(theme.get("css").is_none());
        assert!(import(r##"{"version":1,"light":{"background":"url(file:///private)","foreground":"#fff"}}"##).is_err());
        assert!(
            import(r##"{"version":2,"seed":{"background":"#fff","foreground":"#111"}}"##).is_err()
        );
    }
    #[test]
    fn srgb_mixing_preserves_alpha_and_source_colors() {
        assert_eq!(
            hex(css("color-mix(in srgb, #ffffff 50%, #000000)").unwrap()),
            "#808080"
        );
        let color = css("color-mix(in srgb, #ff0000 20%, transparent)").unwrap();
        assert_eq!(hex(color), "#ff0000");
        assert!((color.a - 0.2).abs() < 0.001);
    }
}
