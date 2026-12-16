use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Stdio,
    Http,
    Json,
}

#[derive(Default)]
pub(super) struct Editor {
    pub original: Option<String>,
    pub listing: Option<String>,
    pub server: McpServer,
    args: String,
    env: String,
    import: String,
    mode: Mode,
    pub error: Option<&'static str>,
}

impl Editor {
    pub fn new(server: McpServer) -> Self {
        Self {
            original: (!server.name.is_empty()).then(|| server.name.clone()),
            args: if server.args.is_empty() {
                String::new()
            } else {
                json!(server.args).to_string()
            },
            env: server.env_vars.join(", "),
            mode: if server.url.is_empty() {
                Mode::Stdio
            } else {
                Mode::Http
            },
            server,
            ..Self::default()
        }
    }
    pub fn parse(&self) -> Result<McpServer, &'static str> {
        if self.mode == Mode::Json {
            return import(&self.import);
        }
        let mut s = McpServer {
            name: self.server.name.trim().into(),
            enabled: self.server.enabled,
            ..Default::default()
        };
        if self.mode == Mode::Stdio {
            s.command = self.server.command.trim().into();
            s.args = if self.args.trim().is_empty() {
                vec![]
            } else {
                serde_json::from_str(&self.args)
                    .map_err(|_| "Arguments must be a JSON string array")?
            };
            s.env_vars = self
                .env
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect();
        } else {
            s.url = self.server.url.trim().into();
            s.bearer_env = self.server.bearer_env.trim().into();
        }
        Ok(s)
    }
    pub fn form(&mut self, ui: &mut Ui<'_>, zh: bool) -> Option<bool> {
        let t = |cn, en| if zh { cn } else { en };
        let mut action = None;
        card(ui, |ui| {
            ui.text(if let Some(source) = &self.listing {
                source.as_str()
            } else if self.original.is_none() {
                t("添加服务器", "Add server")
            } else {
                t("编辑服务器", "Edit server")
            })
            .font_semibold()
            .w_fill();
            ui.row().gap(6).flex_wrap().children(|ui| {
                for (i, label) in [
                    (Mode::Stdio, "stdio"),
                    (Mode::Http, "HTTP"),
                    (Mode::Json, "JSON"),
                ] {
                    if (self.original.is_some() || self.listing.is_some()) && i == Mode::Json {
                        break;
                    }
                    if choice(ui, label, self.mode == i) {
                        self.mode = i;
                        self.error = None
                    }
                }
            });
            if self.mode == Mode::Json {
                ui.text(t(
                    "粘贴包含一个服务的 mcpServers 配置",
                    "Paste one server in mcpServers format",
                ))
                .muted()
                .text_sm()
                .w_fill();
                ui.text_input(&mut self.import)
                    .multiline(5)
                    .w_fill()
                    .aria_label("mcpServers JSON");
            } else {
                field(ui, t("名称", "Name"), &mut self.server.name, "hindsight");
                if self.mode == Mode::Stdio {
                    field(
                        ui,
                        t("可执行文件", "Executable"),
                        &mut self.server.command,
                        "uvx",
                    );
                    field(
                        ui,
                        t("参数 · JSON 数组", "Arguments · JSON array"),
                        &mut self.args,
                        r#"["example-server", "--stdio"]"#,
                    );
                    field(
                        ui,
                        t(
                            "环境变量名 · 逗号分隔",
                            "Environment variable names · comma separated",
                        ),
                        &mut self.env,
                        "API_KEY",
                    );
                } else {
                    field(
                        ui,
                        t("服务地址", "Endpoint"),
                        &mut self.server.url,
                        "http://127.0.0.1:8888/mcp",
                    );
                    field(
                        ui,
                        t(
                            "Bearer 令牌的环境变量名 · 可选",
                            "Bearer token variable · optional",
                        ),
                        &mut self.server.bearer_env,
                        "API_TOKEN",
                    );
                }
            }
            ui.text(t("仅添加可信服务。启用或测试会运行命令或连接网络。请勿在参数中填写密钥。","Only trust known servers. Enabling or testing may run commands or connect to the network. Keep secrets out of arguments.")).text_sm().muted().w_fill();
            if let Some(error) = self.error {
                ui.text(error).w_fill();
            }
            dialog_footer(ui, |ui| {
                if ui.button(t("取消", "Cancel")).outline().small().clicked() {
                    action = Some(false)
                }
                let label = if self.mode == Mode::Json {
                    t("预览", "Preview")
                } else if self.listing.is_some() {
                    t("安装并启用", "Install and enable")
                } else if self.original.is_none() {
                    t("添加并启用", "Add and enable")
                } else {
                    t("保存", "Save")
                };
                if ui.button(label).small().primary().clicked() {
                    action = Some(true)
                }
            });
        });
        action
    }
    pub fn preview(&self) -> bool {
        self.mode == Mode::Json
    }
}

fn field(ui: &mut Ui<'_>, label: &str, value: &mut String, hint: &str) {
    ui.text(label).text_sm().muted();
    ui.text_input(value)
        .w_fill()
        .placeholder(hint)
        .aria_label(label);
}

fn import(input: &str) -> Result<McpServer, &'static str> {
    if input.len() > 8192 {
        return Err("JSON exceeds 8 KiB");
    }
    let v: Value = serde_json::from_str(input).map_err(|_| "Invalid JSON")?;
    let servers = v["mcpServers"]
        .as_object()
        .filter(|m| m.len() == 1)
        .ok_or("Expected one mcpServers entry")?;
    let (name, cfg) = servers.iter().next().unwrap();
    let mut cfg = cfg.as_object().cloned().ok_or("Invalid MCP entry")?;
    let kind = cfg.remove("type");
    if kind.as_ref().is_some_and(|v| {
        v != if cfg.contains_key("url") {
            "http"
        } else {
            "stdio"
        }
    }) {
        return Err("Expected stdio or http");
    }
    if let Some(env) = cfg.remove("env") {
        let vars = env.as_object().ok_or("Invalid env")?;
        if vars.iter().any(|(k, v)| v != &format!("${{{k}}}")) || cfg.contains_key("envVars") {
            return Err("Use matching environment references, e.g. API_KEY = ${API_KEY}");
        }
        cfg.insert("envVars".into(), json!(vars.keys().collect::<Vec<_>>()));
    }
    if let Some(headers) = cfg.remove("headers") {
        let key = headers["Authorization"]
            .as_str()
            .and_then(|v| v.strip_prefix("Bearer ${"))
            .and_then(|v| v.strip_suffix('}'))
            .filter(|v| !v.is_empty())
            .ok_or("Use Bearer ${TOKEN} only")?;
        if headers.as_object().unwrap().len() != 1 || cfg.contains_key("bearerEnv") {
            return Err("Only one bearer header is supported");
        }
        cfg.insert("bearerEnv".into(), json!(key));
    }
    cfg.insert("name".into(), json!(name));
    cfg.insert("enabled".into(), json!(true));
    serde_json::from_value(Value::Object(cfg)).map_err(|_| "Unsupported MCP fields")
}

#[test]
fn import_references_and_reject_plaintext() {
    let s = import(r#"{"mcpServers":{"test":{"command":"uvx","env":{"KEY":"${KEY}"}}}}"#).unwrap();
    assert_eq!(s.env_vars, ["KEY"]);
    assert!(
        import(r#"{"mcpServers":{"demo":{"command":"uvx","env":{"KEY":"literal"}}}}"#).is_err()
    );
    assert!(import(r#"{"mcpServers":{"demo":{"command":"uvx","other":true}}}"#).is_err());
}
