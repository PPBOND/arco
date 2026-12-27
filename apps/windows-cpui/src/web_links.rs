use crate::Conversation;
use cpui::Ui;
use reqwest::Url;

fn web(url: &str) -> Option<Url> {
    Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "https" | "http") && u.host_str().is_some())
}

pub(crate) fn for_each_bare<'a>(text: &'a str, mut found: impl FnMut(usize, &'a str)) {
    let mut finder = linkify::LinkFinder::new();
    finder.kinds(&[linkify::LinkKind::Url]);
    // Linkify needs a path separator after the authority and does not
    // recognize bracketed IPv6. Preserve byte offsets, then validate the
    // original slices with the URL parser before making them clickable.
    let mut scan = std::borrow::Cow::Borrowed(text);
    if text.contains('#') {
        // A '?' would make linkify trim the entire '#/' of a hash router's home link.
        scan = std::borrow::Cow::Owned(text.replace('#', "/"));
    }
    for (start, _) in text.match_indices("://[") {
        let at = start + 3;
        let literal = &text[at + 1..];
        if let Some(end) = literal.as_bytes().iter().take(46).position(|&b| b == b']')
            && let Some(addr) = literal.get(..end)
            && addr.parse::<std::net::Ipv6Addr>().is_ok()
        {
            let len = addr.len() + 2;
            scan.to_mut().replace_range(at..at + len, &"x".repeat(len));
        }
    }
    for link in finder.links(&scan) {
        let url = text[link.start()..link.end()]
            .trim_end_matches(['。', '，', '；', '！', '？', '）', '】', '、']);
        if web(url).is_some() {
            found(link.start(), url);
        }
    }
}

pub(crate) fn target((key, hit): (Option<&str>, cpui::Response)) -> Option<String> {
    key.filter(|url| {
        hit.clicked()
            || (cfg!(windows) && web(url).is_some())
            || (hit.secondary_clicked() && crate::document::file_link(url).is_some())
    })
    .map(str::to_owned)
}

#[cfg(not(windows))]
impl Conversation {
    pub(crate) fn web_link(&mut self, _: &mut Ui<'_>, _: &str) -> bool {
        false
    }
}

#[cfg(windows)]
pub(crate) use windows::LinkUi;

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::assets::{self, t};
    use serde_json::{Value, json};

    #[derive(Default)]
    pub(crate) struct LinkUi {
        pub(crate) available: Option<bool>,
        menu: Option<Url>,
        opening: bool,
        prompt: Option<Request>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Destination {
        System,
        Internal,
    }
    use Destination::*;

    impl Destination {
        fn label(self) -> &'static str {
            t(match self {
                System => "links.system",
                Internal => "links.internal",
            })
        }
        fn icon(self) -> &'static str {
            match self {
                System => "external-link",
                Internal => "globe",
            }
        }
        fn choice(self, ui: &mut Ui<'_>, preferred: bool) -> bool {
            let theme = ui.theme();
            let ink = theme.foreground;
            ui.action_row(self.label(), None, |ui, hit| {
                let selected = hit.hovered() || hit.focused() || hit.pressed();
                let tint = if selected || preferred {
                    ink
                } else {
                    theme.muted_foreground
                };
                let bg = theme.surface.mix(
                    tint,
                    if hit.pressed() {
                        0.18
                    } else if selected {
                        0.11
                    } else if preferred {
                        0.06
                    } else {
                        0.035
                    },
                );
                ui.row()
                    .w_fill()
                    .items_center()
                    .px(13)
                    .py(11)
                    .gap(12)
                    .rounded(12)
                    .border(
                        1,
                        if selected {
                            ink
                        } else if preferred {
                            ink.alpha(0.32)
                        } else {
                            theme.border.alpha(0.72)
                        },
                    )
                    .bg(bg)
                    .children(|ui| {
                        if self == Internal {
                            assets::arco_mark(ui, 34.);
                        } else {
                            let globe = assets::icon_color_at(ui, "globe", false, ink, 22.);
                            ui.row()
                                .w(34)
                                .h(34)
                                .rounded(9)
                                .bg(ink.alpha(0.12))
                                .justify_center()
                                .items_center()
                                .children(|ui| {
                                    ui.image(&globe).size(22, 22);
                                });
                        }
                        ui.column().gap(2).w_fill().children(|ui| {
                            ui.text(self.label()).text_size(14.).font_medium().w_fill();
                            ui.text(t(if self == Internal {
                                "links.tab"
                            } else {
                                "links.external"
                            }))
                            .text_size(12.)
                            .muted()
                            .w_fill();
                        });
                        let arrow = assets::icon_color_at(
                            ui,
                            if self == System {
                                "external-link"
                            } else {
                                "arrow-right"
                            },
                            false,
                            tint,
                            16.,
                        );
                        ui.image(&arrow).size(16, 16);
                    });
            })
            .clicked()
        }
        fn other(self) -> Self {
            match self {
                System => Internal,
                Internal => System,
            }
        }
    }

    enum Menu {
        Open(Destination),
        Copy,
        Forget,
    }

    struct Request {
        url: Url,
        site: String,
        destination: Destination,
        remember: bool,
    }

    fn local(host: &str) -> bool {
        let host = host.strip_suffix('.').unwrap_or(host);
        matches!(host, "localhost" | "[::1]" | "0.0.0.0")
            || host.ends_with(".localhost")
            || host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    fn site(host: &str) -> &str {
        if host.parse::<std::net::Ipv4Addr>().is_ok() {
            return host;
        }
        psl::domain_str(host).unwrap_or(host)
    }

    fn plan(
        prefs: &Value,
        host: &str,
        explicit: Option<Destination>,
        flip: bool,
    ) -> (Destination, bool) {
        let local = local(host);
        let site = site(host);
        let saved = prefs["linkSites"][site].as_str();
        let mode = prefs["openLinksIn"].as_str();
        let default = if local {
            Internal
        } else {
            match saved.or(mode) {
                Some("session") => Internal,
                _ => System,
            }
        };
        let dest = explicit.unwrap_or(if flip { default.other() } else { default });
        let ask = !local
            && saved.is_none()
            && (mode == Some("ask")
                || (prefs["confirmLinks"] != false && prefs["knownLinkSites"][site] != true));
        (dest, ask)
    }

    impl Conversation {
        pub(crate) fn web_link(&mut self, ui: &mut Ui<'_>, link: &str) -> bool {
            let Some(url) = web(link) else {
                return false;
            };
            if !crate::browser::allowed(url.as_str()) {
                self.status = t("links.credentials").into();
            } else if ui.input().secondary {
                self.browser_available();
                self.link_ui.menu = Some(url);
                self.link_ui.opening = true;
            } else {
                let explicit = ui.input().shift.then_some(Internal);
                self.request_link(ui, url, explicit, ui.input().command);
            }
            true
        }

        fn request_link(
            &mut self,
            ui: &mut Ui<'_>,
            url: Url,
            explicit: Option<Destination>,
            flip: bool,
        ) {
            let host = url.host_str().unwrap();
            let (mut destination, mut ask) = plan(&self.product.prefs, host, explicit, flip);
            if (destination == Internal || ask) && !self.browser_available() {
                // A saved choice of the internal browser is not consent to open an external app.
                destination = System;
                ask = true;
            }
            let req = Request {
                site: site(host).to_owned(),
                url,
                destination,
                remember: false,
            };
            if ask {
                self.link_ui.prompt = Some(req);
                ui.open_dialog("web-link");
            } else {
                self.launch_link(ui, req);
            }
        }

        fn launch_link(&mut self, ui: &mut Ui<'_>, req: Request) {
            let local = local(req.url.host_str().unwrap());
            match req.destination {
                System => {
                    if let Err(error) = crate::shell::open_url(req.url.as_str()) {
                        self.status = error;
                        return;
                    }
                }
                Internal => self.show_browser(ui, Some(req.url.into())),
            }
            if local {
                return;
            }
            let (key, value) = if req.remember {
                (
                    "linkSites",
                    json!(if req.destination == Internal {
                        "session"
                    } else {
                        "browser"
                    }),
                )
            } else {
                if self.product.prefs["knownLinkSites"][&req.site] == true
                    || self.product.prefs["linkSites"][&req.site].is_string()
                {
                    return;
                }
                ("knownLinkSites", json!(true))
            };
            let mut sites = self.product.prefs[key]
                .as_object()
                .cloned()
                .unwrap_or_default();
            sites.shift_remove(&req.site);
            sites.insert(req.site, value);
            while sites.len() > 500 {
                let first = sites.keys().next().unwrap().clone();
                sites.shift_remove(&first);
            }
            self.pref(key, Value::Object(sites));
        }

        pub(crate) fn link_popups(&mut self, ui: &mut Ui<'_>) {
            if self.link_ui.menu.is_some() || self.link_ui.prompt.is_some() {
                ui.with_theme(crate::browser::chrome_theme(ui.theme()), |ui| {
                    self.draw_link_popups(ui)
                });
            }
        }

        fn draw_link_popups(&mut self, ui: &mut Ui<'_>) {
            if let Some(url) = self.link_ui.menu.take() {
                let opening = std::mem::take(&mut self.link_ui.opening);
                let host = site(url.host_str().unwrap());
                let saved = self.product.prefs["linkSites"][host].is_string();
                let action = ui.pointer_menu("web-link", opening).children(|ui| {
                    let current = plan(&self.product.prefs, url.host_str().unwrap(), None, false).0;
                    let mut theme = ui.theme();
                    theme.row_height = 34.;
                    theme.radius_sm = 7.;
                    theme.font_size = 13.;
                    theme.spacing = 10.;
                    ui.with_theme(theme, |ui| {
                        let authority = url.authority();
                        if authority.len() > 30 && url.host_str() != Some(host) {
                            let port = url.port().map(|v| format!(":{v}")).unwrap_or_default();
                            ui.menu_label(format!("….{host}{port}"));
                        } else {
                            ui.menu_label(authority);
                        }
                        for dest in [System, Internal] {
                            if dest == Internal && self.link_ui.available == Some(false) {
                                continue;
                            }
                            let icon = assets::icon_color_at(
                                ui,
                                dest.icon(),
                                false,
                                theme.foreground,
                                16.,
                            );
                            if ui
                                .menu_item(dest.label())
                                .icon(&icon)
                                .checked(dest == current)
                                .clicked()
                            {
                                return Some(Menu::Open(dest));
                            }
                        }
                        ui.menu_separator();
                        if assets::context_action(ui, "copy", t("links.copy"), true, false) {
                            return Some(Menu::Copy);
                        }
                        if saved
                            && assets::context_action(
                                ui,
                                "rotate-ccw",
                                t("links.forget"),
                                true,
                                false,
                            )
                        {
                            return Some(Menu::Forget);
                        }
                        None
                    })
                });
                match action {
                    Some(Some(Menu::Open(destination))) => self.launch_link(
                        ui,
                        Request {
                            site: host.to_owned(),
                            url,
                            destination,
                            remember: false,
                        },
                    ),
                    Some(Some(Menu::Copy)) => ui.copy_text(url),
                    Some(Some(Menu::Forget)) => {
                        let mut patch = serde_json::Map::new();
                        for key in ["linkSites", "knownLinkSites"] {
                            if let Some(mut map) = self.product.prefs[key].as_object().cloned() {
                                map.shift_remove(host);
                                patch.insert(key.to_owned(), Value::Object(map));
                            }
                        }
                        self.apply_pref_patch(patch);
                    }
                    Some(None) => self.link_ui.menu = Some(url),
                    None => {}
                }
            }
            let Some(mut req) = self.link_ui.prompt.take() else {
                return;
            };
            if !ui.is_dialog_open("web-link") {
                return;
            }
            let mut chosen = None;
            let mut cancel = false;
            ui.dialog("web-link")
                .title(t("links.title"))
                .w(430)
                .children(|ui| {
                    let theme = ui.theme();
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(9)
                        .pb(5)
                        .children(|ui| {
                            let icon = assets::icon_color_at(
                                ui,
                                if req.url.scheme() == "https" {
                                    "lock"
                                } else {
                                    "lock-open"
                                },
                                false,
                                theme.muted_foreground,
                                16.,
                            );
                            ui.image(&icon).size(16, 16);
                            ui.column().gap(2).w_fill().children(|ui| {
                                ui.text(req.url.authority())
                                    .font_medium()
                                    .text_size(15.)
                                    .w_fill();
                                ui.text(req.url.as_str())
                                    .text_size(12.)
                                    .muted()
                                    .w_fill()
                                    .truncate()
                                    .selectable()
                                    .tooltip(req.url.as_str());
                            });
                        });
                    ui.column().gap(8).w_fill().children(|ui| {
                        for dest in [req.destination, req.destination.other()] {
                            if dest == Internal && self.link_ui.available == Some(false) {
                                continue;
                            }
                            if dest.choice(ui, dest == req.destination) {
                                chosen = Some(dest);
                            }
                        }
                    });
                    ui.row().items_center().w_fill().gap(10).children(|ui| {
                        if local(req.url.host_str().unwrap()) {
                            ui.spacer();
                        } else {
                            ui.column().w_fill().children(|ui| {
                                ui.checkbox(
                                    &mut req.remember,
                                    t("links.remember").replace("{}", &req.site),
                                );
                            });
                        }
                        cancel = ui.button(t("common.cancel")).ghost().small().clicked();
                    });
                    if cancel || chosen.is_some() {
                        ui.close_dialog("web-link");
                    }
                });
            if let Some(dest) = chosen {
                req.destination = dest;
                self.launch_link(ui, req);
            } else if !cancel {
                self.link_ui.prompt = Some(req);
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::test_driver::{Driver, center};
        use cpui::accesskit::Role;
        #[test]
        fn precedence_and_first_visit() {
            let mut prefs = json!({});
            assert_eq!(plan(&prefs, "example.com", None, false), (System, true));
            prefs["knownLinkSites"] = json!({"example.com":true});
            assert_eq!(
                plan(&prefs, "docs.example.com", None, false),
                (System, false)
            );
            prefs["openLinksIn"] = json!("ask");
            assert_eq!(plan(&prefs, "example.com", None, false), (System, true));
            prefs["linkSites"] = json!({"example.com":"session"});
            assert_eq!(plan(&prefs, "example.com", None, false), (Internal, false));
            assert_eq!(
                plan(&prefs, "docs.example.com", None, true),
                (System, false)
            );
            assert_eq!(
                plan(&prefs, "docs.example.com", Some(System), false),
                (System, false)
            );
            for host in [
                "localhost",
                "localhost.",
                "app.localhost",
                "app.localhost.",
                "127.0.0.3",
                "[::1]",
                "0.0.0.0",
            ] {
                assert_eq!(plan(&prefs, host, None, false), (Internal, false));
                assert_eq!(plan(&prefs, host, Some(System), false), (System, false));
            }
            assert_eq!(site("a.b.example.co.uk"), "example.co.uk");
            assert_ne!(site("a.github.io"), site("b.github.io"));
            assert_eq!(site("192.168.1.1"), "192.168.1.1");
        }
        #[test]
        fn bare_links_preserve_fragments_ipv6_and_query_brackets() {
            for url in [
                "https://example.org#section",
                "https://example.org/#/",
                "http://[::1]:3000#/",
                "http://[::1]:3000/",
                "https://example.org/?ids[]=42",
            ] {
                let blocks = crate::document::markdown(url);
                let crate::document::Block::Paragraph(runs, _) = blocks[0].content() else {
                    panic!()
                };
                assert_eq!(runs[0].link.as_deref(), Some(url));
            }
        }
        #[test]
        fn plain_urls_do_not_replace_code_or_markdown_targets() {
            let blocks = crate::document::markdown(
                "文档 https://example.com/path。 [https://label.org](https://target.org) `https://code.org`",
            );
            let crate::document::Block::Paragraph(runs, _) = blocks[0].content() else {
                panic!()
            };
            assert_eq!(
                runs.iter()
                    .filter_map(|run| run.link.as_deref())
                    .collect::<Vec<_>>(),
                ["https://example.com/path", "https://target.org"]
            );
        }
        struct Fixture(Conversation);
        impl cpui::App for Fixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                crate::assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
                if let Some(link) = crate::user_message::bubble(
                    ui,
                    "参考 [项目主页](https://example.org/guide) 和 https://docs.example.com/page",
                    15.,
                    cpui::FontKind::Ui,
                    None,
                ) {
                    self.0.web_link(ui, &link);
                }
                self.0.link_popups(ui);
            }
        }
        #[test]
        fn dark_link_surfaces() {
            let mut app = Conversation::default();
            app.link_ui.available = Some(true);
            app.product.prefs = json!({"language":"zh","openLinksIn":"session"});
            let mut d = Driver::with_size(Fixture(app), 640., 440.);
            d.ctx.set_theme(cpui::Theme {
                motion: 0.,
                ..cpui::Theme::dark()
            });
            d.frame();
            d.click(Role::Link, "项目主页");
            d.frame();
            crate::render_tests::save(&d.r, "link-dialog-dark");
            d.click(Role::Button, t("common.cancel"));
            d.frame();
            d.ctx.input.pointer =
                Some(center(&d.node(Role::Link, "https://docs.example.com/page")));
            d.ctx.input.secondary = true;
            d.frame();
            d.frame();
            crate::render_tests::save(&d.r, "link-menu-dark");
            d.node(Role::MenuItemCheckBox, Internal.label());
        }

        #[test]
        fn missing_webview_leaves_the_external_choice_to_the_user() {
            let mut app = Conversation::default();
            app.link_ui.available = Some(false);
            app.product.prefs = json!({"language":"zh","linkSites":{"example.org":"session"}});
            let mut d = Driver::with_size(Fixture(app), 720., 480.);
            d.frame();
            d.click(Role::Link, "项目主页");
            d.frame();
            d.node(Role::Button, System.label());
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.label() == Some(Internal.label()))
            );
            assert!(d.app.0.browser.is_none());
            d.click(Role::Button, t("common.cancel"));
            assert_eq!(d.app.0.product.prefs["linkSites"]["example.org"], "session");
        }

        #[test]
        fn local_fallback_does_not_offer_to_save_an_ignored_choice() {
            struct Local(Conversation);
            impl cpui::App for Local {
                fn ui(&mut self, ui: &mut Ui<'_>) {
                    if self.0.link_ui.prompt.is_none() {
                        self.0.web_link(ui, "http://localhost:3000/");
                    }
                    self.0.link_popups(ui);
                }
            }
            let mut app = Conversation::default();
            app.link_ui.available = Some(false);
            let mut d = Driver::with_size(Local(app), 720., 480.);
            d.frame();
            d.node(Role::Button, System.label());
            assert!(!d.nodes().iter().any(|(_, n)| n.role() == Role::CheckBox));
        }

        #[test]
        fn menu_targets_the_right_link_and_keeps_the_saved_choice() {
            let mut app = Conversation::default();
            app.link_ui.available = Some(true);
            app.product.prefs = json!({"language":"zh","linkSites":{"example.com":"browser"}});
            let mut d = Driver::with_size(Fixture(app), 720., 480.);
            d.frame();
            let second = center(&d.node(Role::Link, "https://docs.example.com/page"));
            d.ctx.input.pointer = Some(second);
            d.ctx.input.secondary = true;
            d.frame();
            d.frame();
            assert_eq!(
                d.app.0.link_ui.menu.as_ref().unwrap().host_str(),
                Some("docs.example.com")
            );
            crate::render_tests::save(&d.r, "link-menu");
            d.click(Role::MenuItemCheckBox, Internal.label());
            assert!(d.app.0.browser.is_some());
            assert_eq!(d.app.0.product.prefs["linkSites"]["example.com"], "browser");
            d.frame();
            d.click(Role::Link, "项目主页");
            d.frame();
            assert_eq!(d.app.0.link_ui.prompt.as_ref().unwrap().site, "example.org");
            crate::render_tests::save(&d.r, "link-dialog");
            d.click(Role::Button, t("common.cancel"));
            assert!(d.app.0.link_ui.prompt.is_none());
            assert!(d.app.0.product.prefs["knownLinkSites"].is_null());
            d.frame();
            d.click(Role::Link, "项目主页");
            d.frame();
            d.click(
                Role::CheckBox,
                &t("links.remember").replace("{}", "example.org"),
            );
            d.click(Role::Button, Internal.label());
            assert_eq!(d.app.0.product.prefs["linkSites"]["example.org"], "session");
            d.frame();
            d.click(Role::Link, "项目主页");
            assert!(d.app.0.link_ui.prompt.is_none());
            d.ctx.input.pointer = Some(second);
            d.ctx.input.secondary = true;
            d.frame();
            d.frame();
            d.click(Role::MenuItem, t("links.forget"));
            assert!(d.app.0.product.prefs["linkSites"]["example.com"].is_null());
            d.frame();
            d.ctx.input.pointer = Some(second);
            d.ctx.input.secondary = true;
            d.frame();
            d.frame();
            d.click(Role::MenuItemCheckBox, Internal.label());
            assert!(d.app.0.link_ui.prompt.is_none());
            assert_eq!(d.app.0.product.prefs["knownLinkSites"]["example.com"], true);
            assert_eq!(d.app.0.product.prefs["linkSites"]["example.org"], "session");
        }
    }
}
