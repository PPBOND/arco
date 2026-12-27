use super::*;

/// The original's toast for a status: its icon, color role and seconds shown. Most statuses
/// are failures; these few are notes.
pub(super) fn status_kind(status: &str) -> (&'static str, &'static str, u64) {
    if status == assets::t("history.rewound") {
        return ("circle-check", "success", 3);
    }
    // The update's prefix alone ("Arco " in English) also starts real errors.
    let field = |key, placeholder: &str| {
        let (before, after) = assets::t(key).split_once(placeholder)?;
        status.strip_prefix(before)?.strip_suffix(after)
    };
    if field("history.rewoundSkipped", "{n}").is_some_and(|n| n.parse::<u64>().is_ok()) {
        return ("triangle-alert", "warning", 6);
    }
    let note = [
        "history.imagesNotRestored",
        "voice.empty",
        "voice.transcribing",
        "composer.editQueuedUnknown",
        "composer.editQueuedImageUnavailable",
        "split.full",
        "split.narrow",
    ]
    .into_iter()
    .any(|key| status == assets::t(key));
    if note
        || field("update.availableToast", "{version}").is_some_and(|v| v.starts_with('v'))
        || field("open.there", "{computer}").is_some()
    {
        ("info", "info", 3)
    } else {
        ("circle-alert", "error", 6)
    }
}

#[test]
fn status_kind_distinguishes_localized_notices_from_failures() {
    for language in assets::product()["locales"].as_object().unwrap().keys() {
        assets::set_current(&serde_json::json!({"language": language}), false);
        let update = assets::t("update.availableToast").replace("{version}", "v1.2.3");
        let opened = assets::t("open.there").replace("{computer}", "Office");
        let skipped = assets::t("history.rewoundSkipped").replace("{n}", "2");
        let progress = assets::t("voice.transcribing");
        for text in [update.as_str(), opened.as_str(), progress] {
            assert_eq!(status_kind(text), ("info", "info", 3), "{text}");
        }
        assert_eq!(status_kind(&skipped), ("triangle-alert", "warning", 6));
        let success = status_kind(assets::t("history.rewound"));
        let failure = status_kind(assets::t("composer.deliveryUnknown"));
        assert_eq!(success, ("circle-check", "success", 3));
        assert_eq!(failure, ("circle-alert", "error", 6));
        assert_eq!(status_kind(&format!("{update} Failed.")), failure);
    }
}

/// One line for a header, as HTML shows text: runs of whitespace, line breaks included, become
/// one space.
pub(crate) fn single_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

/// An agent notice as a one-line work row, as the original timeline shows it: startup and
/// stderr warnings stay out of the way of the conversation.
pub(super) fn notice_row(ui: &mut Ui<'_>, level: arco_proto::NoticeLevel, text: &str) {
    let (icon, icon_color, text_color) = match level {
        arco_proto::NoticeLevel::Error => ("circle-alert", "error", "errorForeground"),
        arco_proto::NoticeLevel::Warning => ("triangle-alert", "warning", "warningForeground"),
        arco_proto::NoticeLevel::Info => ("info", "info", "secondaryLabel"),
    };
    let line = single_line(text);
    work_header::Header {
        hint: None,
        name: &line,
        icon: Some((icon, work_header::token(icon_color))),
        expanded: None,
        clock: None,
    }
    .line(ui, work_header::token(text_color));
}

/// An icon button in the capsule of the conversation header.
pub(super) fn header_button(ui: &mut Ui<'_>, name: &str, label: &str) -> bool {
    header_button_of(ui, name, label, "")
}

/// `about` tells a screen reader what the button is for, when its label says too little.
pub(super) fn header_button_of(ui: &mut Ui<'_>, name: &str, label: &str, about: &str) -> bool {
    let icon = assets::icon(ui, name, false);
    let mut theme = ui.theme();
    // CPUI hovers ghost buttons with `muted`; the original UI uses the `accent` token.
    theme.muted = theme.foreground.alpha(0.07);
    theme.control_height = HEADER_BUTTON;
    theme.radius = 8.;
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(HEADER_ICON)
            .icon_only()
            .ghost()
            .tooltip(label)
            .aria_description(about)
            .clicked()
    })
}

pub(super) fn jump_latest_button(ui: &mut Ui<'_>, end: f32, unseen: bool) -> bool {
    const SIZE: f32 = 32.;
    ui.column()
        .absolute()
        .right(end)
        .bottom(12)
        .w(SIZE)
        .h(SIZE)
        .children(|ui| {
            let label = assets::t("thread.jumpLatest");
            let mut theme = ui.theme();
            theme.control_height_sm = SIZE;
            theme.radius = SIZE * 0.5;
            let clicked = ui.with_theme(theme, |ui| {
                ui.row().rounded_full().shadow_md().children(|ui| {
                    let icon =
                        assets::icon_color_at(ui, "arrow-down", false, ui.theme().foreground, 16.);
                    ui.button(label)
                        .outline()
                        .small()
                        .icon(&icon)
                        .icon_size(16.)
                        .icon_only()
                        .tooltip(label)
                        .clicked()
                })
            });
            if unseen {
                let background = ui.theme().background;
                ui.column()
                    .absolute()
                    .top(0)
                    .right(0)
                    .w(9)
                    .h(9)
                    .rounded_full()
                    .bg(work_header::token("infoForeground"))
                    .border(1.5, background)
                    .children(|_| {});
            }
            clicked
        })
}
