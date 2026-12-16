use super::*;

#[test]
fn badge_glyphs_distinguish_the_count_and_overflow_marker() {
    let digits: std::collections::HashSet<_> = ('1'..='9').map(digit_rows).collect();
    assert_eq!(digits.len(), 9);
    assert!(!digits.contains(&[0; 7]));
    assert!(!digits.contains(&digit_rows('+')));
    assert_ne!(digit_rows('+'), [0; 7]);
    assert_eq!(digit_rows('?'), [0; 7]);
}

#[test]
fn instance_tags_and_titles_distinguish_parallel_builds() {
    let normal = Some(OsStr::new("ArCo-DeSkToP"));
    let pid_tag = format!("pid-{}", std::process::id());
    for configured in [None, Some(OsStr::new("")), Some(OsStr::new("0"))] {
        assert_eq!(instance_tag(false, configured, normal), None);
        assert_eq!(
            instance_tag(true, configured, normal).as_deref(),
            Some(pid_tag.as_str())
        );
    }
    assert_eq!(
        instance_tag(false, Some(OsStr::new("1")), normal).as_deref(),
        Some(pid_tag.as_str())
    );
    let tag = instance_tag(false, None, Some(OsStr::new("arco-desktop-new build!_2")));
    assert_eq!(tag.as_deref(), Some("arco-desktop-new-build-_2"));
    assert_eq!(
        instance_title("Arco", tag.as_deref()),
        "Arco (new-build-_2)"
    );
    assert_eq!(
        instance_title("Open Arco", Some("arco-dev")),
        "Open Arco (dev)"
    );
    assert_eq!(instance_title("Arco", Some("preview")), "Arco (preview)");
    assert_eq!(instance_title("Arco", None), "Arco");
    assert_eq!(instance_title("Open Arco", None), "Open Arco");
}

#[test]
fn tray_labels_and_badge_icon_match_language_and_counts() {
    assert_eq!(normalize_desktop_lang("zh-TW"), Some("zh-Hant"));
    assert_eq!(normalize_desktop_lang("zh_HK.UTF-8"), Some("zh-Hant"));
    assert_eq!(normalize_desktop_lang("zh-Hant-TW"), Some("zh-Hant"));
    assert_eq!(normalize_desktop_lang("zh-CN"), Some("zh"));
    assert_eq!(normalize_desktop_lang("zh-x-hk"), Some("zh"));
    assert_eq!(normalize_desktop_lang("zh-Hans-u-ca-chinese"), Some("zh"));
    assert_eq!(normalize_desktop_lang("ja_JP.UTF-8"), Some("ja"));
    assert_eq!(normalize_desktop_lang("ko-KR"), Some("ko"));
    assert_eq!(normalize_desktop_lang("es-MX"), Some("es"));
    assert_eq!(normalize_desktop_lang("de-AT"), Some("de"));
    assert_eq!(normalize_desktop_lang("fr-CA"), Some("fr"));
    assert_eq!(normalize_desktop_lang("pt-BR"), None);

    check_badge_counts()
}

fn check_badge_counts() {
    assert_eq!(resolve_desktop_lang(Some("zh")), "zh");
    assert_eq!(resolve_desktop_lang(Some("zh-Hant")), "zh-Hant");
    assert_eq!(resolve_desktop_lang(Some("zh-TW")), "zh-Hant");
    assert_eq!(resolve_desktop_lang(Some("ja")), "ja");
    assert_eq!(resolve_desktop_lang(Some("ko")), "ko");
    assert_eq!(resolve_desktop_lang(Some("es")), "es");
    assert_eq!(resolve_desktop_lang(Some("de")), "de");
    assert_eq!(resolve_desktop_lang(Some("fr")), "fr");
    assert_eq!(resolve_desktop_lang(Some("en")), "en");
    assert_eq!(resolve_desktop_lang(Some("system")), system_lang());

    assert_eq!(
        tray_labels("zh", Some("arco-dev")),
        ("打开 Arco (dev)".into(), "退出".into())
    );
    assert_eq!(
        tray_labels("zh-Hant", None),
        ("開啟 Arco".into(), "結束".into())
    );
    assert_eq!(
        tray_labels("ja", None),
        ("Arco を開く".into(), "終了".into())
    );
    assert_eq!(tray_labels("ko", None), ("Arco 열기".into(), "종료".into()));
    assert_eq!(
        tray_labels("es", None),
        ("Abrir Arco".into(), "Salir".into())
    );
    assert_eq!(
        tray_labels("de", None),
        ("Arco öffnen".into(), "Beenden".into())
    );
    assert_eq!(
        tray_labels("fr", None),
        ("Ouvrir Arco".into(), "Quitter".into())
    );
    assert_eq!(tray_labels("en", None), ("Open Arco".into(), "Quit".into()));
    assert!(render_badge_icon(0).is_none());
    let single = render_badge_icon(3).unwrap();
    assert_eq!((single.width(), single.height()), (32, 32));
    assert_eq!(single.rgba().len(), 32 * 32 * 4);
    assert!(single.rgba().as_chunks::<4>().0.iter().any(|px| px[3] > 0));
    let overflow = render_badge_icon(14).unwrap();
    assert_eq!(overflow.rgba().len(), 32 * 32 * 4);
    assert!(
        overflow
            .rgba()
            .as_chunks::<4>()
            .0
            .contains(&[255, 255, 255, 255])
    );
}
