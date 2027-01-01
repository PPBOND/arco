use super::*;
use crate::wall_time::now_ms as now;
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Invites {
    profile: Option<String>,
    expired: bool,
    direct: Option<(String, cpui::Bitmap)>,
}

impl Panel {
    pub(crate) fn invitation(&mut self, reply: Value) {
        self.qr = None;
        if reply.is_null() {
            self.invites = Invites::default();
            self.browser_qr = false;
            self.web.clear();
        } else if self.invites.profile.is_none() {
            return;
        }
        self.offer = reply;
    }

    fn begin_invitation(&mut self, profile: &str) -> Request {
        self.invitation(Value::Null);
        self.invites.profile = Some(profile.into());
        (
            "remote.createRelayInvitation",
            json!({"profileId":profile}),
            "relayInvitation",
        )
    }

    fn sync_invitation(&mut self, profile: &str, status: &Value) {
        if self.invites.profile.as_deref() != Some(profile)
            || status["relayOnline"] != true
            || status["relayPairing"]["invitationId"].is_string()
        {
            self.invitation(Value::Null);
        } else if !self.offer.is_null()
            && self.offer["expiresAt"].as_i64().unwrap_or_default() <= now()
        {
            self.offer = Value::Null;
            self.qr = None;
            self.invites.expired = true;
        }
    }

    pub(crate) fn direct_qr(&mut self, ui: &mut Ui<'_>, url: Option<&str>) {
        if self.invites.direct.as_ref().map(|(s, _)| s.as_str()) != url {
            self.invites.direct = url.and_then(|s| Some((s.into(), bitmap(s)?)));
        }
        if let Some((_, image)) = &self.invites.direct {
            show_qr(ui, image);
        }
    }
}

fn show_qr(ui: &mut Ui<'_>, image: &cpui::Bitmap) {
    let edge = (image.size().0 as f32).min(ui.available_width());
    ui.row().w_fill().justify_center().children(|ui| {
        ui.image(image).size(edge, edge);
    });
}

fn remaining(ui: &mut Ui<'_>, expires: i64) -> String {
    ui.request_repaint_after(Duration::from_secs(1));
    let seconds = expires.saturating_sub(now()).max(0) as u64;
    let seconds = seconds.div_ceil(1000);
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn bitmap(value: &str) -> Option<cpui::Bitmap> {
    let qr = QrCode::encode_text(value, QrCodeEcc::Medium).ok()?;
    let edge = (qr.size() + 8) * 3;
    let mut pixels = Vec::with_capacity((edge * edge * 4) as usize);
    for y in 0..edge {
        for x in 0..edge {
            let c = if qr.get_module(x / 3 - 4, y / 3 - 4) {
                0
            } else {
                255
            };
            pixels.extend_from_slice(&[c, c, c, 255])
        }
    }
    cpui::Bitmap::from_rgba(edge as u32, edge as u32, pixels)
}

type Request = (&'static str, Value, &'static str);

#[derive(Default)]
pub(super) struct Setup {
    address: String,
    key: String,
    edit: Option<Edit>,
    pending: Option<PendingSetup>,
    failed: bool,
}

#[derive(PartialEq)]
enum Edit {
    Address,
    Key,
}

struct PendingSetup {
    profile: String,
    previous: Value,
    saved: Value,
    params: Option<Value>,
}

fn relay_origin(input: &str) -> Option<String> {
    let text = input.trim();
    let raw = if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    let url = reqwest::Url::parse(&raw).ok()?;
    let authority = raw.split_once("://")?.1;
    let host = authority.strip_suffix('/').unwrap_or(authority);
    if url.scheme() != "https"
        || host.contains(['/', '@', '\\', '?', '#'])
        || host.ends_with(':')
        || !host.bytes().all(|b| b.is_ascii_graphic())
        || url.port() == Some(0)
        || !url.has_host()
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

impl Setup {
    fn check(&mut self, status: &Value) -> Option<Request> {
        self.failed = true;
        let origin = relay_origin(&self.address)?;
        let (slot, secret) = arco_relay_wire::decode_access_key(self.key.trim())?;
        let profile = status["relaySavedId"]
            .as_str()
            .filter(|_| status["relayOrigin"] == origin)
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let params = json!({"profileId":profile,"origin":origin,"slot":slot,"secret":secret});
        self.pending = Some(PendingSetup {
            profile,
            previous: status["relayProfileId"].clone(),
            saved: status["relaySavedId"].clone(),
            params: Some(params.clone()),
        });
        self.key.clear();
        self.failed = false;
        Some(("remote.checkRelay", params, "relayCheck"))
    }
}

impl Conversation {
    pub(crate) fn pairing_busy(&self, key: &str) -> bool {
        self.product.pending.values().any(|pending| {
            matches!(
                pending, crate::application::Pending::Data(k, _, revision)
                    if *k == key && self.product.revisions.get(key) == Some(revision)
            )
        })
    }

    pub(crate) fn clear_relay_invitation(&mut self) {
        if self.relay.invites.profile.is_some() {
            self.supersede_fetch("relayInvitation");
            self.relay.invitation(Value::Null);
        }
    }

    pub(crate) fn clear_direct_pairing(&mut self) {
        if self.relay.invites.direct.is_some()
            || !self.product.host.pairing.is_null()
            || self.pairing_busy("pairing")
        {
            self.supersede_fetch("pairing");
            self.product.host.pairing = Value::Null;
            self.relay.invites.direct = None;
        }
    }

    pub(crate) fn leave_add_device(&mut self) {
        self.clear_relay_invitation();
        self.clear_direct_pairing();
    }

    pub(crate) fn start_add_device(&mut self) {
        let status = &self.product.host.remote;
        if self.product.settings_page.as_deref() != Some("remote")
            || !self.full_access()
            || self.pairing_busy("relayInvitation")
            || self.pairing_busy("relayAnswer")
        {
            return;
        }
        if let Some(profile) = status["relayProfileId"].as_str()
            && status["relayOnline"] == true
            && !status["relayPairing"]["invitationId"].is_string()
            && self.relay.offer.is_null()
        {
            let (method, params, key) = self.relay.begin_invitation(profile);
            self.fetch(method, params, key);
        } else if self.needs_direct_pairing() && !self.pairing_busy("pairing") {
            self.fetch("remote.createPairing", json!({}), "pairing");
        }
    }

    pub(crate) fn relay_setup_pending(&self) -> bool {
        self.relay.setup.pending.is_some() || self.relay.setup.edit.is_some()
    }

    pub(crate) fn cancel_relay_setup(&mut self) {
        self.supersede_fetch("relayCheck");
        self.supersede_fetch("relayProfile");
        self.relay.clear_setup();
    }

    pub(crate) fn relay_setup_failed(&mut self) {
        if self.relay.setup.pending.take().is_some() {
            self.relay.setup.failed = true;
        }
    }

    fn setup_current(&self, value: &Value, pending: &PendingSetup) -> bool {
        let status = &self.product.host.remote;
        self.full_access()
            && self.product.settings_page.as_deref() == Some("remote")
            && status["relayProfileId"] == pending.previous
            && status["relaySavedId"] == pending.saved
            && (status["enabled"] != true || pending.previous.is_string())
            && value["profileId"] == pending.profile
    }

    pub(crate) fn relay_checked(&mut self, value: Value) {
        let Some(mut pending) = self.relay.setup.pending.take() else {
            return;
        };
        if self.setup_current(&value, &pending)
            && let Some(params) = pending.params.take()
        {
            self.clear_relay_invitation();
            self.relay.setup.pending = Some(pending);
            self.fetch("remote.configureRelay", params, "relayProfile");
        }
    }

    pub(crate) fn profile_saved(&mut self, value: Value) {
        let Some(pending) = self.relay.setup.pending.take() else {
            return;
        };
        self.relay.clear_setup();
        if pending.params.is_none()
            && self.setup_current(&value, &pending)
            && pending.previous != pending.profile
        {
            self.fetch(
                "remote.set",
                json!({"enabled":true,"relayProfileId":pending.profile}),
                "remote",
            );
        }
    }

    pub(crate) fn pairing_visible(&self) -> bool {
        !self.relay.offer.is_null()
            || self.product.host.remote["relayPairing"]["expiresAt"]
                .as_i64()
                .is_some_and(|expiry| expiry > now())
    }

    pub(crate) fn relay_settings(&mut self, ui: &mut Ui<'_>, width: f32) {
        let own = !self.remote_files();
        let creating = self.relay.invites.profile.is_some() && self.pairing_busy("relayInvitation");
        let answering = self.pairing_busy("relayAnswer");
        let status = &self.product.host.remote;
        let mut request = None;
        let mut connect_other = false;
        let initial_resume = self.product.settings["relayResume"]
            .as_bool()
            .unwrap_or_else(|| {
                !status["relayProfileId"].is_string()
                    || self.product.settings["remoteResume"] == true
            });
        let mut resume = initial_resume;
        let surface = ui.theme().surface;
        ui.column()
            .w_fill()
            .gap(12)
            .px(16)
            .py(12)
            .mb(16)
            .rounded(12)
            .bg(surface)
            .children(|ui| {
                let panel = &mut self.relay;
                let saved = status["relayOrigin"].as_str();
                let active = status["relayProfileId"].as_str();
                if let Some(profile) = active {
                    panel.sync_invitation(profile, status);
                } else {
                    panel.invitation(Value::Null);
                }
                request = panel.setup.form(ui, status, saved, width, &mut resume);
            });
        if let Some(id) = status["relayProfileId"].as_str()
            && self.relay.setup.pending.is_none()
            && self.relay.setup.edit.is_none()
        {
            ui.column().w_fill().gap(10).pb(10).children(|ui| {
                (request, connect_other) = self
                    .relay
                    .active(ui, id, status, creating, answering, width, own);
            });
        }
        if resume != initial_resume {
            self.setting("relayResume", json!(resume));
        }
        if connect_other {
            self.leave_add_device();
            self.open_add_computer();
        } else if let Some((method, params, key)) = request {
            if method == "remote.set" {
                self.set_remote(params);
            } else {
                self.fetch(method, params, key)
            }
        }
    }
}

impl Setup {
    fn form(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Value,
        saved: Option<&str>,
        width: f32,
        resume: &mut bool,
    ) -> Option<Request> {
        let active = status["relayProfileId"].is_string();
        let online = status["relayOnline"] == true;
        let editing = self.edit.is_some() || (saved.is_none() && !active);
        let pending = self.pending.is_some();
        let narrow = width < 480. * ui.theme().text_scale;
        let address = saved.unwrap_or_default().trim_start_matches("https://");
        let mut connect = false;
        for (which, label) in [
            (Edit::Address, tr("中继地址", "Relay address")),
            (Edit::Key, tr("访问密钥", "Access key")),
        ] {
            let key = which == Edit::Key;
            if key {
                let color = ui.theme().border;
                ui.row().w_fill().pl(46).children(|ui| {
                    ui.row().w_fill().h(1).bg(color).children(|_| {});
                });
            }
            let input = editing && (key || self.edit != Some(Edit::Key));
            let stacked = narrow && input && !pending;
            ui.key(label, |ui| {
                let layout = if stacked {
                    ui.column()
                } else {
                    ui.row().items_center()
                };
                layout.w_fill().gap(10).children(|ui| {
                    ui.row().w_fill().gap(12).items_center().children(|ui| {
                        let tint = if key {
                            ui.theme().muted_foreground
                        } else {
                            cpui::Color::hex(0x6571d9)
                        };
                        ui.row()
                            .w(34)
                            .h(34)
                            .rounded(10)
                            .bg(tint.alpha(0.11))
                            .items_center()
                            .justify_center()
                            .children(|ui| {
                                icon(ui, if key { "key-round" } else { "server" }, 18., tint);
                            });
                        ui.column().w_fill().gap(3).children(|ui| {
                            let title = if input || key || address.is_empty() {
                                label
                            } else {
                                address
                            };
                            ui.text(title)
                                .font_medium()
                                .text_size(15.)
                                .line_height(20)
                                .w_fill()
                                .truncate()
                                .tooltip(title);
                            if !input && !key {
                                let state = if online {
                                    tr("已连接", "Connected")
                                } else if active {
                                    tr("正在连接…", "Connecting…")
                                } else {
                                    tr("未连接", "Disconnected")
                                };
                                let color = if online {
                                    token("success")
                                } else {
                                    ui.theme().muted_foreground
                                };
                                ui.row().gap(6).items_center().children(|ui| {
                                    ui.row().w(6).h(6).rounded(3).bg(color).children(|_| {});
                                    ui.text(state).muted().text_size(12.).line_height(16);
                                    if online
                                        && let Some(ms) = status["relayRegistrationMs"].as_u64()
                                    {
                                        ui.text(format_args!("· {ms} ms"))
                                            .text_size(12.)
                                            .muted()
                                            .tooltip(tr(
                                                "本机到中继的注册往返耗时",
                                                "Registration round trip to the relay",
                                            ));
                                    }
                                });
                            } else if !input {
                                ui.text("ark_••••••••")
                                    .mono()
                                    .muted()
                                    .text_size(13.)
                                    .line_height(16);
                            }
                        });
                    });
                    if input && pending {
                        ui.text(if key {
                            "ark_••••••••"
                        } else {
                            self.address.as_str()
                        })
                        .muted()
                        .text_size(13.)
                        .truncate();
                    } else if input {
                        let field = ui.row();
                        let field = if stacked {
                            field.w_fill()
                        } else {
                            field.w((width * 0.52).min(340.))
                        };
                        field.items_center().gap(6).children(|ui| {
                            let mut theme = ui.theme();
                            theme.font_size = 13.;
                            theme.border_strong = theme.border;
                            ui.with_theme(theme, |ui| {
                                if key {
                                    connect = ui
                                        .text_input(&mut self.key)
                                        .password()
                                        .w_fill()
                                        .max_length(256)
                                        .aria_label(label)
                                        .placeholder(tr("输入访问密钥", "Enter access key"))
                                        .submitted();
                                } else {
                                    let old = self.address.clone();
                                    ui.text_input(&mut self.address)
                                        .w_fill()
                                        .max_length(320)
                                        .aria_label(label)
                                        .placeholder("relay.example.org:50000");
                                    if old != self.address {
                                        self.key.clear();
                                    }
                                }
                            });
                            if key && ui.button(tr("粘贴", "Paste")).ghost().small().clicked() {
                                self.key = ui
                                    .clipboard_text()
                                    .filter(|v| v.len() <= 256)
                                    .unwrap_or_default();
                            }
                        });
                    } else if !editing
                        && ui
                            .button(tr("更换…", "Change…"))
                            .outline()
                            .small()
                            .clicked()
                    {
                        self.address = address.into();
                        self.edit = Some(which);
                    }
                });
            });
        }
        if self.failed {
            ui.text(tr(
                "连接失败，请检查中继地址和访问密钥。",
                "Check the relay address and access key.",
            ))
            .text_color(token("errorForeground"))
            .text_size(13.)
            .w_fill();
        } else if self.edit == Some(Edit::Address) {
            ui.text(tr(
                "请使用新中继的访问密钥，更换后需重新配对。",
                "Use the new relay’s key and pair devices again.",
            ))
            .muted()
            .text_size(13.)
            .w_fill();
        }
        let ready = !editing || (!self.address.trim().is_empty() && !self.key.trim().is_empty());
        let edge = ui.theme().border;
        ui.row().w_fill().h(1).bg(edge).children(|_| {});
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            let label = tr("启动时自动连接中继", "Connect to the relay at launch");
            ui.switch(resume, "").size(34, 20).aria_label(label);
            ui.text(label).text_size(13.).w_fill();
            if active && !editing {
                return;
            }
            let cancellable = self
                .pending
                .as_ref()
                .map_or(self.edit.is_some(), |p| p.params.is_some());
            if cancellable && ui.button(tr("取消", "Cancel")).ghost().small().clicked() {
                *self = Self::default();
                connect = false;
                return;
            }
            let action = if pending {
                tr("正在连接…", "Connecting…")
            } else {
                tr("连接", "Connect")
            };
            connect |= ui
                .button(action)
                .primary()
                .small()
                .disabled(!ready || pending)
                .clicked();
        });
        if !connect || !ready || pending {
            return None;
        }
        if editing {
            self.check(status)
        } else {
            Some((
                "remote.set",
                json!({"enabled":true,"relayProfileId":status["relaySavedId"]}),
                "remote",
            ))
        }
    }
}

impl Panel {
    pub(super) fn clear_setup(&mut self) {
        self.setup = Setup::default();
    }

    /// `own` is the relay of this PC, which also has the list of other computers.
    #[allow(clippy::too_many_arguments)]
    fn active(
        &mut self,
        ui: &mut Ui<'_>,
        profile: &str,
        status: &Value,
        creating: bool,
        answering: bool,
        width: f32,
        own: bool,
    ) -> (Option<Request>, bool) {
        let online = status["relayOnline"] == true;
        let mut request = None;
        let mut connect_other = false;
        let pairing = &status["relayPairing"];
        let until = pairing["expiresAt"].as_i64().unwrap_or_default();
        let claim = pairing["invitationId"]
            .as_str()
            .filter(|_| until > now() && online);
        let has_offer = !self.offer.is_null();
        ui.row()
            .w_fill()
            .pl(4)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(assets::t("settings.devices"))
                        .text_size(13.)
                        .font_semibold()
                        .truncate();
                    if let Some(devices) = status["devices"]
                        .as_array()
                        .filter(|items| !items.is_empty())
                    {
                        let tint = ui.theme().muted_foreground;
                        ui.row()
                            .rounded(8)
                            .px(6)
                            .bg(tint.alpha(0.10))
                            .children(|ui| {
                                ui.text(devices.len())
                                    .text_size(11.)
                                    .line_height(17)
                                    .muted()
                                    .tabular_nums(true);
                            });
                    }
                });
                if claim.is_none()
                    && ui
                        .button(if creating {
                            tr("正在生成…", "Generating…")
                        } else if has_offer || self.invites.expired {
                            tr("重新生成", "Regenerate")
                        } else {
                            tr("添加设备", "Add device")
                        })
                        .primary()
                        .small()
                        .disabled(!online || creating || answering)
                        .clicked()
                {
                    request = Some(self.begin_invitation(profile));
                }
                let trigger = more(ui);
                ui.dropdown_menu(&trigger).children(|ui| {
                    connect_other = own
                        && ui
                            .menu_item(tr("连接另一台电脑", "Connect another computer"))
                            .clicked();
                    if ui.menu_item(tr("停止中继", "Stop relay")).clicked() {
                        self.invitation(Value::Null);
                        request = Some(("remote.set", json!({"enabled":false}), "remote"));
                    }
                });
            });
        if connect_other || request.is_some() || creating {
            return (request, connect_other);
        }
        if let Some(id) = claim {
            let fingerprint = pairing["fingerprint"].as_str().unwrap_or("");
            let surface = ui.theme().surface;
            ui.column()
                .w_fill()
                .rounded(12)
                .bg(surface)
                .p(16)
                .gap(12)
                .children(|ui| {
                    ui.row().items_center().gap(8).w_fill().children(|ui| {
                        icon(ui, "key-round", 17., token("warningForeground"));
                        ui.text(tr("核对配对码", "Check the pairing code"))
                            .font_semibold();
                        ui.spacer();
                        let left = remaining(ui, until);
                        ui.text(left)
                            .mono()
                            .text_size(13.)
                            .muted();
                    });
                    ui.text(tr(
                        "请逐组核对两台设备上的 5 组代码。全部一致才允许访问，否则请拒绝。",
                        "Check all five groups on both devices. Deny access unless every group matches.",
                    ))
                    .muted()
                    .w_fill();
                    let bg = ui.theme().muted;
                    ui.row()
                        .w_fill()
                        .bg(bg)
                        .rounded(10)
                        .py(14)
                        .justify_center()
                        .children(|ui| {
                            ui.text(fingerprint).mono().text_size(21.).font_semibold();
                        });
                    ui.row().gap(8).w_fill().justify_end().children(|ui| {
                        for (label, allow) in [
                            (tr("拒绝", "Deny"), false),
                            (tr("一致，允许连接", "Codes match · Allow"), true),
                        ] {
                            let button = ui
                                .button(label)
                                .disabled(answering || until <= now() || (allow && fingerprint.is_empty()));
                            let button = if allow {
                                button.primary()
                            } else {
                                button.ghost()
                            };
                            if button.clicked() {
                                let params = json!({"invitationId":id,"allow":allow});
                                request =
                                    Some(("remote.answerRelayPairing", params, "relayAnswer"));
                            }
                        }
                    });
                });
        } else if has_offer {
            let surface = ui.theme().surface;
            ui.column()
                .w_fill()
                .rounded(12)
                .p(16)
                .gap(12)
                .bg(surface)
                .children(|ui| {
                    self.share(ui, width);
                });
        } else if online {
            let hint = if self.invites.expired || pairing["invitationId"].is_string() {
                tr(
                    "邀请已失效。请重新生成并在另一台设备上扫码。",
                    "Invitation expired. Generate a new one and scan again.",
                )
            } else if self.invites.profile.is_some() {
                tr(
                    "生成邀请失败，请重试。",
                    "Could not create an invitation. Try again.",
                )
            } else {
                return (None, false);
            };
            ui.text(hint).muted().w_fill();
        }
        (request, false)
    }
    fn share(&mut self, ui: &mut Ui<'_>, width: f32) {
        let Some(raw) = self.offer["url"].as_str() else {
            return;
        };
        let expires = self.offer["expiresAt"].as_i64().unwrap_or_default();
        let left = remaining(ui, expires);
        let browser = self.browser_qr;
        let link = browser.then(|| browser_link(&self.web, raw)).flatten();
        let value = if browser { link.as_deref() } else { Some(raw) };
        if self.qr.is_none() {
            self.qr = value.and_then(bitmap);
        }
        let wide = self.qr.as_ref().is_some_and(|image| {
            width > image.size().0 as f32 + 64. + 260. * ui.theme().text_scale
        });
        let layout = if wide {
            ui.row().items_center()
        } else {
            ui.column()
        };
        layout.w_fill().gap(18).children(|ui| {
            if let Some(image) = &self.qr {
                if wide {
                    let edge = image.size().0 as f32;
                    ui.image(image).size(edge, edge);
                } else {
                    show_qr(ui, image);
                }
            }
            ui.column().w_fill().gap(12).children(|ui| {
                ui.row().gap(6).items_center().w_fill().children(|ui| {
                    for (web, label) in [
                        (false, tr("手机与电脑", "Phone & PC")),
                        (true, tr("浏览器", "Browser")),
                    ] {
                        let button = ui.button(label).small();
                        let button = if web == browser { button.outline() } else { button.ghost() };
                        if button.clicked() && web != browser {
                            self.browser_qr = web;
                            self.qr = None;
                            ui.request_repaint();
                        }
                    }
                    ui.spacer();
                    ui.text(left).mono().font_medium();
                });
                if self.browser_qr != browser { return; }
                if browser {
                    ui.text(tr("填写可信的 Arco 网页地址，再用相机扫码或复制链接。", "Enter a trusted Arco Web address, then scan or copy the link.")).w_fill();
                    let old = self.web.clone();
                    ui.text_input(&mut self.web).w_fill().max_length(320).placeholder("https://web.example.org");
                    if old != self.web {
                        self.qr = None;
                        ui.request_repaint();
                        return;
                    }
                    if value.is_none() {
                        ui.text(tr("仅支持可信站点的 HTTPS 地址。", "Use the trusted site's HTTPS origin.")).muted().w_fill();
                        return;
                    }
                } else {
                    ui.text(tr("用手机上的 Arco 扫码。", "Scan with Arco on your phone.")).font_medium().w_fill();
                    ui.text(tr("在另一台电脑打开「设置 → 远程访问」，选择「连接另一台电脑」并粘贴邀请。", "On the other PC, open Settings → Remote access, choose Connect another computer and paste the invitation.")).w_fill();
                }
                if self.qr.is_none() {
                    ui.text(tr("二维码生成失败，请复制邀请。", "QR unavailable. Copy the invitation instead.")).w_fill();
                }
                let label = if browser { tr("复制网页链接", "Copy browser link") } else { tr("复制邀请", "Copy invitation") };
                if let Some(value) = value && ui.button(label).outline().small().disabled(expires <= now()).clicked() {
                    ui.copy_text(value);
                }
                ui.text(tr("离开本页只会隐藏二维码。重新生成或停止中继可使邀请失效。", "Leaving hides this code. Regenerate or stop the relay to invalidate it.")).muted().text_size(12.).w_fill();
            });
        });
    }
}

fn browser_link(origin: &str, raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(origin).ok()?;
    if url.scheme() != "https"
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(format!("{}relay.html#{raw}", url.as_str()))
}

#[test]
fn relay_browser_link_keeps_offer_in_fragment_only() {
    assert_eq!(
        browser_link("https://trusted.example", "ARCO1.test").as_deref(),
        Some("https://trusted.example/relay.html#ARCO1.test")
    );
    for invalid in [
        "http://example.org",
        "https://user@example.org",
        "https://example.org/?x",
        "https://example.org/route",
    ] {
        assert!(browser_link(invalid, "ARCO1.test").is_none());
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
impl Panel {
    pub(crate) fn sample_edit_key(&mut self, address: &str) {
        self.setup.address = address.into();
        self.setup.edit = Some(Edit::Key);
    }

    pub(crate) fn sample_invitation(&mut self, profile: &str) {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let expires = now() + 600_000;
        let envelope = json!({
            "v":1, "origin":"https://relay.example.org", "route":B64.encode([1;24]),
            "hostKey":B64.encode([2;32]), "inviteId":B64.encode([3;16]),
            "psk":B64.encode([4;32]), "expiresAt":expires,
        });
        let raw = format!("ARCO1.{}", B64.encode(envelope.to_string()));
        self.begin_invitation(profile);
        self.invitation(json!({"url":raw,"expiresAt":expires}));
    }
}
