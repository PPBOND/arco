use std::ffi::OsStr;

pub(crate) fn side_by_side_tag() -> Option<String> {
    let requested = std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--new-instance");
    let configured = std::env::var_os("ARCO_MULTI_INSTANCE");
    let executable = std::env::current_exe().ok();
    instance_tag(
        requested,
        configured.as_deref(),
        executable.as_deref().and_then(std::path::Path::file_stem),
    )
}

pub(crate) fn instance_tag(
    requested: bool,
    configured: Option<&OsStr>,
    stem: Option<&OsStr>,
) -> Option<String> {
    if requested || configured.is_some_and(|value| !value.is_empty() && value != "0") {
        return Some(format!("pid-{}", std::process::id()));
    }
    let stem = stem?.to_string_lossy();
    if stem.eq_ignore_ascii_case("arco-desktop") {
        return None;
    }
    Some(
        stem.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '-'
                }
            })
            .collect(),
    )
}

pub(crate) fn instance_title(base: &str, tag: Option<&str>) -> String {
    let Some(tag) = tag else { return base.into() };
    let label = tag
        .strip_prefix("arco-desktop-")
        .or_else(|| tag.strip_prefix("arco-"))
        .filter(|label| !label.is_empty())
        .unwrap_or(tag);
    format!("{base} ({label})")
}

pub(crate) fn normalize_desktop_lang(tag: &str) -> Option<&'static str> {
    match tag {
        "en" => return Some("en"),
        "zh" => return Some("zh"),
        "zh-Hant" => return Some("zh-Hant"),
        "ja" => return Some("ja"),
        "ko" => return Some("ko"),
        "es" => return Some("es"),
        "de" => return Some("de"),
        "fr" => return Some("fr"),
        _ => {}
    }
    let cleaned = tag
        .trim()
        .split(['.', '@'])
        .next()?
        .to_ascii_lowercase()
        .replace('_', "-");
    if cleaned.is_empty() {
        return None;
    }
    let mut parts = cleaned.split('-').filter(|part| !part.is_empty());
    match parts.next()? {
        "zh" => {
            for sub in parts {
                if sub.len() == 1 {
                    break;
                }
                if matches!(sub, "hant" | "tw" | "hk" | "mo") {
                    return Some("zh-Hant");
                }
                if matches!(sub, "hans" | "cn" | "sg") {
                    return Some("zh");
                }
            }
            Some("zh")
        }
        "en" => Some("en"),
        "ja" => Some("ja"),
        "ko" => Some("ko"),
        "es" => Some("es"),
        "de" => Some("de"),
        "fr" => Some("fr"),
        _ => None,
    }
}

pub(crate) fn tray_labels(lang: &str, tag: Option<&str>) -> (String, String) {
    match lang {
        "zh" => (instance_title("打开 Arco", tag), "退出".into()),
        "zh-Hant" => (instance_title("開啟 Arco", tag), "結束".into()),
        "ja" => (instance_title("Arco を開く", tag), "終了".into()),
        "ko" => (instance_title("Arco 열기", tag), "종료".into()),
        "es" => (instance_title("Abrir Arco", tag), "Salir".into()),
        "de" => (instance_title("Arco öffnen", tag), "Beenden".into()),
        "fr" => (instance_title("Ouvrir Arco", tag), "Quitter".into()),
        _ => (instance_title("Open Arco", tag), "Quit".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instance_and_locale_rules_match_the_original_shell() {
        let standard = Some(OsStr::new("ArCo-DeSkToP"));
        for configured in [None, Some(OsStr::new("")), Some(OsStr::new("0"))] {
            assert_eq!(instance_tag(false, configured, standard), None);
            assert_eq!(
                instance_tag(true, configured, standard),
                Some(format!("pid-{}", std::process::id()))
            );
        }
        let tag = instance_tag(false, None, Some(OsStr::new("arco-desktop-new build!_2")));
        assert_eq!(
            instance_title("Arco", tag.as_deref()),
            "Arco (new-build-_2)"
        );
        for (tag, expected) in [
            ("zh-TW", "zh-Hant"),
            ("zh_HK.UTF-8", "zh-Hant"),
            ("zh-Hant-TW", "zh-Hant"),
            ("zh-x-hk", "zh"),
            ("zh-Hans-u-ca-chinese", "zh"),
            ("ja_JP.UTF-8", "ja"),
            ("ko-KR", "ko"),
            ("es-MX", "es"),
            ("de-AT", "de"),
            ("fr-CA", "fr"),
        ] {
            assert_eq!(normalize_desktop_lang(tag), Some(expected));
        }
        assert_eq!(normalize_desktop_lang("pt-BR"), None);
        assert_eq!(
            tray_labels("zh", Some("arco-dev")),
            ("打开 Arco (dev)".into(), "退出".into())
        );
    }
}
