use super::*;
use catalog::Page;

#[derive(Clone, Default)]
struct Location {
    query: String,
    previous: Vec<Option<String>>,
    cursor: Option<String>,
}

#[derive(Default)]
enum Load {
    #[default]
    Idle,
    Loading(Location, Receiver<Outcome<Page>>),
    Failed(Location, &'static str),
}

#[derive(Default)]
pub(super) struct Market {
    input: String,
    shown: Location,
    page: Option<Page>,
    load: Load,
}

impl Market {
    #[cfg(test)]
    pub(super) fn fixture(&mut self) {
        self.page = Some(Page {
            items: (0..12)
                .map(|i| catalog::Listing {
                    name: format!("Service {i}"),
                    source: "example.org/demo".into(),
                    detail: "Sample registry description".into(),
                    options: vec![McpServer {
                        name: format!("service-{i}"),
                        url: format!("https://example.org/{i}"),
                        ..Default::default()
                    }],
                })
                .collect(),
            cursor: None,
        });
    }
    pub fn busy(&self) -> bool {
        matches!(self.load, Load::Loading(..))
    }
    fn load(&mut self, ui: &Ui<'_>, zh: bool, target: Location) {
        if self.busy() {
            return;
        }
        let q = target.query.clone();
        let cursor = target.cursor.clone();
        self.load = Load::Loading(
            target,
            worker(ui, move || {
                if q.is_empty() {
                    Ok(catalog::featured(zh))
                } else {
                    catalog::search(&q, cursor.as_deref()).map(|mut page| {
                        if cursor.is_none() && q.eq_ignore_ascii_case("hindsight") {
                            let local = catalog::featured(zh)
                                .items
                                .into_iter()
                                .filter(|item| item.name.starts_with("Hindsight"))
                                .map(|mut item| {
                                    item.source = format!(
                                        "{}  ·  {}",
                                        if zh { "本机模板" } else { "Local template" },
                                        item.source
                                    );
                                    item
                                });
                            page.items.splice(0..0, local);
                        }
                        page
                    })
                }
            }),
        );
    }
    pub(super) fn poll(&mut self) {
        let Load::Loading(_, rx) = &self.load else {
            return;
        };
        let Some(result) = ready(rx) else { return };
        let Load::Loading(target, _) = std::mem::take(&mut self.load) else {
            return;
        };
        match result {
            Ok(page) => {
                self.page = Some(page);
                self.shown = target
            }
            Err(e) => self.load = Load::Failed(target, e),
        }
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_>,
        zh: bool,
        installed: &[McpServer],
        native: Option<&[String]>,
    ) -> Option<Editor> {
        let t = |cn, en| if zh { cn } else { en };
        if self.page.is_none() && matches!(self.load, Load::Idle) {
            self.load(ui, zh, Location::default())
        }
        let mut submit = false;
        let mut featured = false;
        ui.row()
            .w_fill()
            .gap(6)
            .items_center()
            .pb(8)
            .children(|ui| {
                let field = ui
                    .text_input(&mut self.input)
                    .w_fill()
                    .placeholder(t(
                        "搜索 MCP 服务，例如 context7",
                        "Search MCP servers, e.g. context7",
                    ))
                    .aria_label(t("搜索插件", "Search plugins"))
                    .response();
                submit = field.submitted();
                ui.row().disabled(self.busy()).gap(6).children(|ui| {
                    submit |= ui.button(t("搜索", "Search")).small().primary().clicked();
                    featured = ui.button(t("精选", "Featured")).small().outline().clicked();
                });
            });
        ui.text(t(
            "搜索词会发送到 MCP Registry。浏览不会运行插件。",
            "Search terms go to the MCP Registry. Browsing never starts a plugin.",
        ))
        .muted()
        .text_sm()
        .w_fill()
        .mb(12);
        if (submit || featured) && !self.busy() {
            if featured {
                self.input.clear()
            }
            self.load(
                ui,
                zh,
                Location {
                    query: self.input.trim().to_owned(),
                    ..Default::default()
                },
            )
        }
        if self.busy() {
            ui.text(t("正在加载…", "Loading…")).muted();
        }
        if let Load::Failed(target, e) = &self.load {
            ui.text(format!("{} · {e}", t("加载失败", "Load failed")))
                .w_fill();
            if ui.button(t("重试", "Retry")).small().clicked() {
                self.load(ui, zh, target.clone())
            }
        }
        let page = self.page.as_ref()?;
        ui.text(if self.shown.query.is_empty() {
            t("精选连接模板", "Featured connections").to_owned()
        } else {
            format!(
                "MCP Registry  /  {}  ·  {}",
                self.shown.query,
                self.shown.previous.len() + 1
            )
        })
        .font_semibold()
        .mb(10)
        .w_fill();
        if page.items.is_empty() {
            ui.text(t(
                "没有匹配的插件，请尝试英文名称。",
                "No matches. Try another name.",
            ))
            .w_fill();
        }
        let mut pick = None;
        for (i, item) in page.items.iter().enumerate() {
            ui.key(i, |ui| {
                card(ui, |ui| {
                    ui.row().w_fill().gap(10).items_center().children(|ui| {
                        let icon = assets::settings_icon(ui, "plug", 0x087f78, 30.);
                        ui.image(&icon).size(30, 30);
                        ui.column().gap(3).w_fill().children(|ui| {
                            ui.text(&item.name)
                                .font_semibold()
                                .w_fill()
                                .truncate()
                                .tooltip(&item.name);
                            ui.text(&item.source)
                                .text_sm()
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(&item.source);
                        });
                    });
                    if !item.detail.is_empty() {
                        ui.text(&item.detail).text_sm().w_fill();
                    }
                    if item.options.is_empty() {
                        ui.text(t(
                            "需手动配置 · 暂不支持此安装格式",
                            "Manual setup required for this format",
                        ))
                        .text_sm()
                        .muted()
                        .w_fill();
                    }
                    ui.row()
                        .gap(6)
                        .w_fill()
                        .flex_wrap()
                        .items_center()
                        .children(|ui| {
                            for s in &item.options {
                                let same = installed.iter().any(|a| {
                                    a.command == s.command && a.args == s.args && a.url == s.url
                                });
                                if same {
                                    ui.badge(t("已安装", "Installed")).success();
                                    continue;
                                }
                                let kind = if !s.url.is_empty() {
                                    "HTTP"
                                } else if s.command == "npx" {
                                    "npm"
                                } else if s.command == "uvx" {
                                    "PyPI"
                                } else {
                                    "stdio"
                                };
                                let label =
                                    format!("{} · {kind}", t("预览安装", "Preview install"));
                                if ui.button(&label).small().outline().clicked() {
                                    let mut editor = Editor::new(s.clone());
                                    editor.original = None;
                                    editor.listing =
                                        Some(format!("{}  /  {}", item.name, item.source));
                                    if installed
                                        .iter()
                                        .any(|a| a.name.eq_ignore_ascii_case(&s.name))
                                        || native.is_some_and(|names| {
                                            names.iter().any(|n| n.eq_ignore_ascii_case(&s.name))
                                        })
                                    {
                                        editor.error = Some(t(
                                            "已有同名配置，请修改名称。",
                                            "Name in use. Choose another name.",
                                        ));
                                    }
                                    pick = Some(editor);
                                }
                            }
                        });
                })
            });
        }
        if !self.busy() {
            let mut go = None;
            ui.row().w_fill().gap(8).children(|ui| {
                if !self.shown.previous.is_empty()
                    && ui
                        .button(t("上一页", "Previous"))
                        .small()
                        .outline()
                        .clicked()
                {
                    let mut target = self.shown.clone();
                    target.cursor = target.previous.pop().flatten();
                    go = Some(target)
                }
                if let Some(next) = &page.cursor
                    && self.shown.previous.len() < 100
                    && ui.button(t("下一页", "Next")).small().outline().clicked()
                {
                    let mut target = self.shown.clone();
                    target.previous.push(target.cursor.replace(next.clone()));
                    go = Some(target)
                }
            });
            if let Some(target) = go {
                self.load(ui, zh, target)
            }
        }
        pick
    }
}

#[test]
fn failed_market_page_keeps_the_previous_result() {
    let mut market = Market {
        page: Some(Page {
            cursor: Some("next".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (tx, rx) = mpsc::sync_channel(1);
    market.load = Load::Loading(
        Location {
            cursor: Some("next".into()),
            ..Default::default()
        },
        rx,
    );
    tx.send(Err("timeout")).unwrap();
    market.poll();
    assert!(matches!(market.load, Load::Failed(..)));
    assert!(market.shown.cursor.is_none());
    assert_eq!(market.page.unwrap().cursor.as_deref(), Some("next"));
}
