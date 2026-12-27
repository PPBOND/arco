use super::*;

#[test]
fn icon_rasters_apply_interface_zoom_once() {
    struct Page(u32);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            for image in [
                sidebar_agent_icon(ui, "codex"),
                settings_icon(ui, "settings", 0x687687, 16.),
                usage_icon(ui),
                file_icon(ui, "lib.rs", 16., 0.).unwrap(),
            ] {
                assert_eq!(image.size(), (self.0, self.0));
            }
        }
    }
    let mut target = cpui::Offscreen::new(100., 100., 2.).unwrap();
    let mut ctx = cpui::Context::new(Theme::light());
    for (zoom, side) in [(0.8, 26), (1.5, 48), (1., 32)] {
        ctx.set_zoom(zoom);
        ctx.frame(&mut target, &mut Page(side));
    }
}

#[test]
fn icon_overflow_keeps_recently_used_variants() {
    let mut cache = IconCache::default();
    let key = |size| ("folder".to_string(), (size, false, IconKind::Ui, [0; 4]));
    let image = Bitmap::from_rgba(1, 1, vec![0; 4]).unwrap();
    for n in 0..ICON_CAPACITY {
        cache.insert(key(n as u32), image.clone());
    }
    assert!(cache.lookup("folder", key(0).1).is_some());
    cache.insert(key(999), image);
    assert_eq!(cache.len, ICON_CAPACITY);
    assert!(cache.contains(&key(0)) && cache.contains(&key(999)));
    assert!(!cache.contains(&key(1)));

    struct Settings;
    impl cpui::App for Settings {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let titles = std::iter::once(("settings", 0))
                .inspect(|_| panic!("a full cache cannot accept warm icons"));
            warm_settings_icons(ui, titles, &[]);
        }
    }
    let previous = ICONS.replace(cache);
    crate::test_driver::Driver::new(Settings);
    ICONS.set(previous);
}

#[test]
fn file_icons_preserve_case_insensitive_extensions_on_mixed_script_paths() {
    assert_eq!(
        file_icon_name("src/文档.rs", false),
        file_icon_name("src/文档.RS", false)
    );
    assert_eq!(file_icon_name("src/FILE.RS", false), "rust");
}

#[test]
fn embedded_png_badge_keeps_sidebar_inset_and_theme_variants() {
    for mode in ["light", "dark"] {
        let source = product()["agents"]["antigravity"][mode].as_str().unwrap();
        let inset = source.replacen("<svg ", r#"<svg x="2" y="2" width="12" height="12" "#, 1);
        let inset =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">{inset}</svg>"#);
        for size in [16, 20, 24, 32] {
            let blank = Bitmap::from_rgba(size, size, vec![0; (size * size * 4) as usize]).unwrap();
            let full = svg_bitmap(source, size, size).unwrap();
            let sidebar = svg_bitmap(&inset, size, size).unwrap();
            assert!(full != blank && sidebar != blank && full != sidebar);
        }
    }
}

#[test]
fn system_language_uses_the_first_supported_desktop_locale() {
    assert_eq!(
        preferred_language(&["pt_BR".into(), "zh_HK.UTF-8".into(), "ja".into()]),
        "zh-Hant"
    );
    assert_eq!(preferred_language(&["pt_BR".into()]), "en");
}

#[test]
fn custom_preview_keeps_the_selected_variant_across_background_edits() {
    let mut prefs = serde_json::json!({
        "theme": "dark", "themeId": "custom-a",
        "customThemes": [{
            "id": "custom-a", "appearance": "light",
            "light": {"background": "#ffffff", "foreground": "#222222"},
            "dark": {"background": "#111111", "foreground": "#eeeeee"}
        }]
    });
    let mut ctx = cpui::Context::new(Theme::light());
    for rgb in [0xffffff, 0x333333, 0xffffff] {
        prefs["customThemes"][0]["light"]["background"] = format!("#{rgb:06x}").into();
        ctx.set_themes(theme(&prefs, false), theme(&prefs, true));
        ctx.set_appearance(appearance(&prefs));
        set_current(&prefs, ctx.theme().is_dark());
        assert_eq!(ctx.theme().background, Color::hex(rgb));
        assert_eq!(
            color(&current_palette()["background"]),
            ctx.theme().background
        );
    }
}

#[test]
fn framework_words_follow_the_app_language() {
    for language in ["zh", "de", "en"] {
        let prefs = serde_json::json!({ "language": language });
        set_current(&prefs, false);
        assert_eq!(t("common.cancel"), text(&prefs, "common.cancel"));
        assert_eq!(t("common.cancel"), localized("common.cancel"));
        assert_eq!(t("missing.test.label"), "missing.test.label");
    }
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
        serde_json::json!([142, 142, 147, 255])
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
