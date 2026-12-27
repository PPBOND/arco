use super::{Ui, assets};
use arco_proto::{InteractionRequest, PermissionOption, PermissionOptionKind, RequestResolution};
use std::borrow::Cow;

pub(crate) fn title(text: &str) -> Cow<'_, str> {
    if !assets::current_language().starts_with("zh") {
        return text.into();
    }
    match text {
        "Allow Bash?" => "允许执行 Bash 命令？",
        "Approve command execution" => "允许执行命令？",
        "Approve file changes" => "允许修改文件？",
        "Approve additional permissions" => "授予额外权限？",
        "Approve Claude's plan" => "批准 Claude 的计划？",
        "Allow Claude to enter plan mode" => "允许 Claude 进入计划模式？",
        "Permission request" => "权限请求",
        _ => {
            if let Some(tool) = text
                .strip_prefix("Allow ")
                .and_then(|t| t.strip_suffix('?'))
            {
                return format!("允许使用 {tool}？").into();
            }
            text
        }
    }
    .into()
}

pub(crate) fn label(text: &str) -> &str {
    if !assets::current_language().starts_with("zh") {
        return text;
    }
    match text {
        "Allow once" | "Allow Once" => "允许一次",
        "Allow for this turn" => "本轮允许",
        "Allow for this session" => "本会话允许",
        "Always allow (Claude's suggested rules)" => "按建议规则始终允许",
        "Allow similar commands" => "允许同类命令",
        "Always allow this host" => "始终允许此主机",
        "Always deny this host" => "始终拒绝此主机",
        "Always allow" | "Allow always" => "始终允许",
        "Allow" => "允许",
        "Approve" => "批准",
        "Accept" => "接受",
        "Decline" | "Deny" | "Reject" => "拒绝",
        "Cancel" => "取消",
        _ => text,
    }
}

// Bound layout work on the collapsed path, including single-line scripts and JSON.
fn preview(text: &str) -> &str {
    let start = &text[..text.floor_char_boundary(360.min(text.len()))];
    start
        .match_indices('\n')
        .nth(2)
        .map_or(start, |(at, _)| &start[..at])
}

fn reason_and_body(detail: &str) -> (&str, &str) {
    // Only a single line of at most 160 bytes can precede the command.
    let prefix = &detail[..detail.floor_char_boundary(161)];
    if let Some(at) = prefix.find('\n')
        && let Some(body) = detail[at..].strip_prefix("\n\n")
        && !body.is_empty()
    {
        return (&detail[..at], body);
    }
    ("", detail)
}

#[test]
fn a_permission_reason_ends_within_160_bytes_and_keeps_the_full_command() {
    let reason = "a".repeat(160);
    let body = "操作".repeat(500);
    let detail = format!("{reason}\n\n{body}");
    assert_eq!(reason_and_body(&detail), (reason.as_str(), body.as_str()));
    for detail in [
        format!("{reason}地\n\ncmd"),
        "a\nb\n\ncmd".into(),
        "a\n\n".into(),
    ] {
        assert_eq!(reason_and_body(&detail), ("", detail.as_str()));
    }
}

pub(super) fn card(
    ui: &mut Ui<'_>,
    request: &InteractionRequest,
    options: &[PermissionOption],
    expanded: &mut bool,
    disabled: bool,
) -> Option<RequestResolution> {
    let zh = assets::current_language().starts_with("zh");
    let theme = ui.theme();
    let icon = assets::icon_color_at(ui, "lock", false, theme.foreground, 14.);
    let mut detail = request.detail.as_deref().unwrap_or("");
    // ACP can put the whole command in the title. Only localize what could fit.
    let heading = (request.title.len() <= 44 * 4)
        .then(|| title(&request.title))
        .filter(|text| !text.contains('\n') && text.chars().nth(44).is_none());
    let (heading, extra) = if let Some(heading) = heading {
        (heading, "")
    } else {
        let label = if zh {
            "权限请求"
        } else {
            "Permission request"
        };
        let extra = detail;
        detail = &request.title;
        (label.into(), extra)
    };
    let (reason, body) = reason_and_body(detail);
    let short = preview(body);
    let more = short.len() < body.len() || !extra.is_empty();
    let mut response = None;
    ui.column()
        .w_fill()
        .px(14)
        .py(12)
        .gap(9)
        .rounded(14)
        .bg(theme.surface)
        .border(1, theme.border_strong)
        .children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.row()
                    .w(24)
                    .h(24)
                    .rounded(7)
                    .bg(theme.muted)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        ui.image(&icon).size(14, 14);
                    });
                ui.text(heading.as_ref())
                    .font_medium()
                    .text_size(14.)
                    .w_fill()
                    .selectable();
                if more {
                    let name = match (zh, *expanded) {
                        (true, true) => "收起",
                        (true, false) => "查看全文",
                        (false, true) => "Collapse",
                        (false, false) => "Show all",
                    };
                    let arrow = assets::icon_color_at(
                        ui,
                        if *expanded {
                            "chevron-up"
                        } else {
                            "chevron-down"
                        },
                        false,
                        theme.muted_foreground,
                        12.,
                    );
                    if ui
                        .button(name)
                        .small()
                        .ghost()
                        .icon_end(&arrow)
                        .icon_end_size(12.)
                        .clicked()
                    {
                        *expanded = !*expanded;
                    }
                }
            });
            if !reason.is_empty() {
                ui.text(reason).text_size(13.).muted().w_fill().selectable();
            }
            if !body.is_empty() || !extra.is_empty() {
                ui.column()
                    .w_fill()
                    .px(10)
                    .py(7)
                    .rounded(7)
                    .bg(theme.background.mix(theme.foreground, 0.05))
                    .children(|ui| {
                        ui.scroll()
                            .w_fill()
                            .max_h(if *expanded { 190 } else { 64 })
                            .children(|ui| {
                                let shown = if more && !*expanded {
                                    Cow::Owned(format!("{short}…"))
                                } else {
                                    Cow::Borrowed(body)
                                };
                                ui.text(shown.as_ref())
                                    .mono()
                                    .text_size(12.)
                                    .w_fill()
                                    .selectable();
                                if *expanded && !extra.is_empty() {
                                    ui.text(extra).text_size(12.).w_fill().selectable();
                                }
                            });
                    });
            }
            ui.row()
                .w_fill()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(6)
                .disabled(disabled)
                .children(|ui| {
                    use PermissionOptionKind::*;
                    // The same quiet ink as the send button.
                    let action = cpui::Theme {
                        disabled_opacity: theme.disabled_opacity,
                        ..super::composer_style::action_theme(theme, true)
                    };
                    for kind in [RejectAlways, RejectOnce, AllowAlways, AllowOnce] {
                        for option in options.iter().filter(|o| o.kind == kind) {
                            let name = label(&option.label);
                            let clicked = ui.key(&option.id, |ui| {
                                let room = ui.available_width().max(64.);
                                let font = cpui::Font::ui(ui.theme().text_size(13.));
                                let clipped = ui.font_system().measure(font, name) + 28. > room;
                                ui.with_theme(action, |ui| {
                                    let button = ui.button(name).small();
                                    let button = match kind {
                                        AllowOnce => button.primary(),
                                        AllowAlways | RejectAlways => button.outline(),
                                        RejectOnce => button.ghost(),
                                    };
                                    if clipped {
                                        button.w(room).truncate().tooltip(name).clicked()
                                    } else {
                                        button.clicked()
                                    }
                                })
                            });
                            if clicked && !disabled {
                                response = Some(RequestResolution::Selected {
                                    option_id: option.id.clone(),
                                });
                            }
                        }
                    }
                });
        });
    response
}
