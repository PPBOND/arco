use super::*;
use cpui::Color;

pub(super) fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if assets::current_language().starts_with("zh") {
        zh
    } else {
        en
    }
}

pub(super) fn token(name: &str) -> Color {
    assets::color(&assets::current_palette()[name])
}

pub(super) fn icon(ui: &mut Ui<'_>, name: &str, size: f32, color: Color) {
    let glyph = assets::icon_color_at(ui, name, false, color, size);
    ui.image(&glyph).size(size, size);
}

pub(super) fn tile(ui: &mut Ui<'_>, name: &str, color: Color) {
    ui.row()
        .w(40)
        .h(40)
        .rounded(12)
        .bg(color.alpha(0.10))
        .justify_center()
        .items_center()
        .children(|ui| {
            icon(ui, name, 20., color);
        });
}

pub(super) fn action(ui: &mut Ui<'_>, name: &str, label: &str) -> bool {
    let glyph = assets::icon_color_at(ui, name, false, ui.theme().muted_foreground, 16.);
    ui.button(label)
        .icon(&glyph)
        .icon_size(16.)
        .ghost()
        .small()
        .clicked()
}

pub(super) fn more(ui: &mut Ui<'_>) -> cpui::Response {
    let glyph = assets::icon(ui, "ellipsis", false);
    let label = tr("更多操作", "More actions");
    ui.button(label)
        .icon(&glyph)
        .icon_only()
        .icon_size(18.)
        .ghost()
        .small()
        .tooltip(label)
        .response()
}

pub(super) fn nav_row(ui: &mut Ui<'_>, name: &str, title: &str, selected: bool) -> bool {
    let theme = ui.theme();
    ui.action_row(title, None, |ui, response| {
        let bg = if selected {
            theme.surface
        } else if response.hovered() {
            token("sidebarRowHover")
        } else {
            theme.surface.alpha(0.)
        };
        let color = if name == "folder" || name == "folder-open" || selected {
            token("info")
        } else {
            theme.muted_foreground
        };
        ui.row()
            .w_fill()
            .h(34)
            .px(10)
            .gap(9)
            .rounded(8)
            .items_center()
            .bg(bg)
            .children(|ui| {
                icon(ui, name, 16., color);
                ui.text(title)
                    .text_size(13.)
                    .w_fill()
                    .truncate()
                    .tooltip(title);
                if selected {
                    ui.row().w(6).h(6).rounded(3).bg(color).children(|_| {});
                }
            });
    })
    .clicked()
}

pub(super) fn section(ui: &mut Ui<'_>, title: &str) {
    ui.row().w_fill().px(10).pt(10).pb(4).children(|ui| {
        ui.text(title)
            .text_size(12.)
            .font_medium()
            .muted()
            .truncate();
    });
}

pub(super) fn failure(error: arco_mobile::Failure) -> &'static str {
    use arco_mobile::Failure::*;
    match error {
        InvalidOffer => tr(
            "邀请已过期或格式不正确，请在另一台电脑上重新生成。",
            "Invalid or expired invitation. Create a new one on the host.",
        ),
        HostUnavailable | TransportClosed => tr(
            "暂时无法连接，请检查对方电脑和网络。",
            "Can't connect. Check the computer and network.",
        ),
        UntrustedKey => tr(
            "无法验证设备身份，请核对后重新配对。",
            "Unable to verify this device. Check the host and pair again.",
        ),
        Locked => tr(
            "无法读取设备密钥，请解锁后重试。",
            "Device key unavailable. Unlock and try again.",
        ),
        Busy => tr("当前操作尚未完成，请稍后重试。", "Busy. Try again shortly."),
        PermissionDenied => tr("没有此操作的权限。", "Permission denied."),
        StaleView => tr(
            "会话已变化，请重新打开。",
            "The conversation changed. Reopen it to continue.",
        ),
        DeliveryUnknown => tr(
            "尚未确认送达，请先核对历史记录。",
            "Delivery unconfirmed. Check history before resending.",
        ),
        UnsupportedVersion => tr(
            "版本不兼容，请更新两端的 Arco。",
            "Update Arco on both computers.",
        ),
        TooLarge => tr("文件超出预览限制。", "File too large to preview."),
        RevokeUnconfirmed => tr(
            "请在对方电脑上确认是否已撤销授权。",
            "Check revocation on the host.",
        ),
        DuplicateHost => tr(
            "这台电脑已保存，可直接打开。",
            "This computer is already saved. Open its card.",
        ),
    }
}
