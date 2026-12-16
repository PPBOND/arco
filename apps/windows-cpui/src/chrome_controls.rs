use super::*;

/// The original's toast for a status: its icon, color role and seconds shown. Most statuses
/// are failures; these few are notes.
pub(super) fn status_kind(status: &str) -> (&'static str, &'static str, u64) {
    if status == assets::t("history.rewound") {
        return ("circle-check", "success", 3);
    }
    let update = assets::t("update.availableToast");
    let update = update.split('{').next().unwrap_or(update);
    let note = [
        "history.imagesNotRestored",
        "voice.empty",
        "composer.editQueuedUnknown",
        "composer.editQueuedImageUnavailable",
    ]
    .into_iter()
    .any(|key| status == assets::t(key));
    if note || (!update.is_empty() && status.starts_with(update)) {
        ("info", "info", 3)
    } else {
        ("circle-alert", "error", 6)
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
        shown: &line,
        icon,
        spinning: false,
        icon_color: work_header::token(icon_color),
        expanded: None,
        clock: None,
    }
    .show(
        ui,
        |ui| {
            ui.text(&line)
                .text_size(14.)
                .line_height(22.75)
                .text_color(work_header::token(text_color))
                .w_fill()
                .truncate()
                .selectable();
        },
        |_| {},
    );
}

/// An icon button in the conversation header, at the original's full control size.
pub(super) fn header_button(ui: &mut Ui<'_>, name: &str, label: &str) -> bool {
    let icon = assets::icon(ui, name, false);
    let mut theme = ui.theme();
    // CPUI hovers ghost buttons with `muted`; the original UI uses the `accent` token.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(HEADER_ICON)
            .icon_only()
            .ghost()
            .tooltip(label)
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
