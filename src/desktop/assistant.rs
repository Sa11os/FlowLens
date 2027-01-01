//! Desktop-only AI analysis and local model configuration.
use super::*;
use chrono::{Local, NaiveDateTime, TimeZone};

const PRESETS: [(&str, &str, &str); 6] = [
    ("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini"),
    ("DeepSeek", "https://api.deepseek.com/v1", "deepseek-chat"),
    (
        "Qwen",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "qwen-plus",
    ),
    (
        "SiliconFlow",
        "https://api.siliconflow.cn/v1",
        "deepseek-ai/DeepSeek-V3",
    ),
    ("Moonshot", "https://api.moonshot.cn/v1", "moonshot-v1-8k"),
    ("Ollama", "http://127.0.0.1:11434/v1", "qwen2.5:7b"),
];

pub(super) struct AssistantUi {
    minutes: i64,
    hosts: bool,
    events: bool,
    clear_key: bool,
    model_page: usize,
    pub(super) question: Option<Entity<InputState>>,
}

impl Default for AssistantUi {
    fn default() -> Self {
        Self {
            minutes: 60,
            hosts: true,
            events: true,
            clear_key: false,
            model_page: 0,
            question: None,
        }
    }
}

fn local_time(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|x| x.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn parse_range(from: &str, to: &str) -> Option<(i64, i64)> {
    let parse = |s: &str| {
        NaiveDateTime::parse_from_str(&s.trim().replace('T', " "), "%Y-%m-%d %H:%M")
            .ok()?
            .and_local_timezone(Local)
            .single()
            .map(|time| time.timestamp_millis())
    };
    let start = parse(from)?;
    let end = parse(to)?;
    let end = if start == end { end + 60_000 } else { end };
    (start > 0 && start < end && end - start <= 366 * 86_400_000).then_some((start, end))
}

// Disable embedded content in model output. Markdown formatting remains available,
// while the clipboard still receives the original answer.
fn report_markdown(text: &str) -> String {
    text.replace('<', "&lt;")
        .replace('[', "&#91;")
        .replace("://", "&#58;//")
        .replace('@', "&#64;")
        .replace("www.", "www&#46;")
}

fn requires_new_key(saved: &Value, url: &str, key: &str, clear_key: bool) -> bool {
    saved["has_key"] == true
        && key.is_empty()
        && !clear_key
        && url.trim_end_matches('/') != txt(&saved["url"]).trim_end_matches('/')
}

impl Desktop {
    pub(super) fn ai_config_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = &self.ai_config;
        let url = txt(&cfg["url"]).to_string();
        let model = txt(&cfg["model"]).to_string();
        let temp = cfg["temperature"]
            .as_f64()
            .map(|t| t.to_string())
            .unwrap_or_default();
        self.set_value("ai-url", url, window, cx);
        self.set_value("ai-model", model, window, cx);
        self.set_value("ai-temp", temp, window, cx);
        // Drop the editor as well as its undo history when a save succeeds.
        self.inputs.remove("ai-key");
        self.assistant_ui.clear_key = false;
    }

    fn ai_submit(&mut self, command: &'static str, cx: &App) {
        let input = |key| self.value(key, cx).trim().to_owned();
        let raw = input("ai-temp");
        let temperature = if raw.is_empty() {
            None
        } else if let Ok(n) = raw.parse::<f64>()
            && (0.0..=2.0).contains(&n)
        {
            Some(n)
        } else {
            self.toast(self.t(
                "温度须在 0 至 2 之间，也可留空",
                "Use a temperature from 0 to 2 or leave it empty",
            ));
            return;
        };
        let url = input("ai-url");
        let key = input("ai-key");
        let clear_key = self.assistant_ui.clear_key && key.is_empty();
        // A saved credential belongs to the endpoint it was entered for.
        if requires_new_key(&self.ai_config, &url, &key, clear_key) {
            self.toast(self.t(
                "API 地址已变更，请重新填写或清除密钥",
                "API URL changed. Enter a new key or clear the saved key.",
            ));
            return;
        }
        let form = json!({"url":url,"model":input("ai-model"),"key":key,"clear_key":clear_key,"temperature":temperature});
        if command == "test" {
            self.ai_test = json!({"pending":true});
        }
        if command == "models" {
            self.ai_models = json!({"pending":true});
            self.assistant_ui.model_page = 0;
        }
        self.send(format!("ai:{command}:{form}"));
    }

    pub(super) fn ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut presets = row().flex_wrap();
        for (name, url, model) in PRESETS {
            presets = presets.child(self.button(
                format!("preset-{name}"),
                name,
                false,
                cx,
                move |this, w, cx| {
                    let old = this.value("ai-model", cx);
                    this.set_value("ai-url", url, w, cx);
                    if old.trim().is_empty() || PRESETS.iter().any(|p| p.2 == old.trim()) {
                        this.set_value("ai-model", model, w, cx);
                    }
                    this.ai_models = Value::Null;
                    this.ai_test = Value::Null;
                },
            ));
        }
        let url = self.input("ai-url", "", "https://api.openai.com/v1", false, window, cx);
        let model = self.input("ai-model", "", "gpt-4o-mini", false, window, cx);
        let temp = self.input("ai-temp", "", self.t("默认", "Default"), false, window, cx);
        let key = self.input("ai-key", "", "sk-…", true, window, cx);
        let key_hint = if self.assistant_ui.clear_key {
            self.t("保存时将清除密钥", "Saving will remove the key")
                .to_string()
        } else if self.ai_config["has_key"] == true {
            format!(
                "{}  {}",
                self.t("留空沿用已保存的密钥", "Leave blank to reuse"),
                txt(&self.ai_config["key_hint"])
            )
        } else {
            self.t("本地模型可留空", "Optional for local models")
                .to_owned()
        };
        let mut key_line = row().child(key);
        if self.ai_config["has_key"] == true || self.ai_config["key_error"].is_string() {
            let label = if self.assistant_ui.clear_key {
                self.t("撤销清除", "Undo")
            } else {
                self.t("清除密钥", "Clear key")
            };
            key_line = key_line.child(self.button("clear-key", label, false, cx, |this, _, _| {
                this.assistant_ui.clear_key = !this.assistant_ui.clear_key;
                this.inputs.remove("ai-key");
            }));
        }
        let mut model_line = row().child(model);
        if self.ai_models["pending"] == true {
            model_line = model_line.child(self.muted(self.t("正在获取模型…", "Loading models…")));
        } else {
            model_line = model_line.child(self.button(
                "load-models",
                self.t("获取模型列表", "List models"),
                false,
                cx,
                |this, _, cx| this.ai_submit("models", cx),
            ));
        }
        let ready = self.ai_config["configured"] == true;
        let status = if ready {
            self.t("已配置", "Configured")
        } else {
            self.t("待配置", "Setup required")
        };
        let mut config = self
            .card()
            .child(
                row()
                    .justify_between()
                    .child(self.title(self.t("OpenAI 兼容接口", "OpenAI-compatible endpoint")))
                    .child(self.muted(status).text_color(if ready {
                        self.c.green
                    } else {
                        self.c.orange
                    })),
            )
            .child(presets)
            .child(
                col()
                    .gap_1()
                    .child(self.muted(self.t(
                        "API 地址 · 基础地址或完整的 /chat/completions 地址",
                        "API URL · base URL or full /chat/completions endpoint",
                    )))
                    .child(row().child(url)),
            )
            .child(
                col()
                    .gap_1()
                    .child(self.muted(self.t("模型名称", "Model")))
                    .child(model_line),
            );
        if self.ai_models["ok"] == true {
            let models = rows(&self.ai_models["models"]);
            let page = self.assistant_ui.model_page;
            let mut choices = row().flex_wrap();
            const PAGE_SIZE: usize = 8;
            for (idx, name) in models
                .iter()
                .skip(page * PAGE_SIZE)
                .take(PAGE_SIZE)
                .enumerate()
            {
                let name = txt(name).to_string();
                choices = choices.child(
                    self.button(
                        format!("model-{idx}"),
                        name.clone(),
                        self.value("ai-model", cx) == name,
                        cx,
                        move |this, w, cx| this.set_value("ai-model", name.clone(), w, cx),
                    )
                    .max_w_full()
                    .truncate(),
                );
            }
            let mut pager = row().child(self.muted(format!(
                "{} {}",
                models.len(),
                self.t("个可用模型", "available models")
            )));
            if page > 0 {
                pager = pager.child(self.button(
                    "model-prev",
                    self.t("上一页", "Previous"),
                    false,
                    cx,
                    |this, _, _| {
                        this.assistant_ui.model_page =
                            this.assistant_ui.model_page.saturating_sub(1)
                    },
                ));
            }
            if (page + 1) * PAGE_SIZE < models.len() {
                pager = pager.child(self.button(
                    "model-next",
                    self.t("下一页", "Next"),
                    false,
                    cx,
                    |this, _, _| this.assistant_ui.model_page += 1,
                ));
            }
            config = config.child(pager).child(choices);
        }
        config = config
            .child(
                col()
                    .gap_1()
                    .child(self.muted(format!("API Key  ·  {key_hint}")))
                    .child(key_line),
            )
            .child(self.muted(self.t(
                "密钥使用 Windows DPAPI 加密，保存在当前用户账户下。",
                "Keys are protected by Windows DPAPI for this account.",
            )))
            .child(
                row()
                    .child(self.muted(self.t(
                        "温度 · 0 到 2，留空使用模型默认值",
                        "Temperature · 0 to 2, or leave blank for the model default",
                    )))
                    .child(div().w(px(120.)).child(temp)),
            );
        let mut actions = row().child(self.button(
            "save-model",
            self.t("保存 AI 设置", "Save AI settings"),
            true,
            cx,
            |this, _, cx| this.ai_submit("save", cx),
        ));
        if self.ai_test["pending"] == true {
            actions = actions.child(self.muted(self.t("正在测试…", "Testing…")));
        } else {
            actions = actions.child(self.button(
                "test-model",
                self.t("测试连接", "Test connection"),
                false,
                cx,
                |this, _, cx| this.ai_submit("test", cx),
            ));
        }
        if self.ai_test["ok"] == true {
            actions = actions.child(
                self.muted(format!(
                    "{} · {} ms · {}",
                    self.t("已连接", "Connected"),
                    num(&self.ai_test["ms"]),
                    txt(&self.ai_test["reply"])
                ))
                .text_color(self.c.green),
            );
        }
        for error in [
            &self.ai_config["key_error"],
            &self.ai_models["error"],
            &self.ai_test["error"],
        ] {
            if let Some(error) = error.as_str() {
                config = config.child(self.muted(error.to_owned()).text_color(self.c.red));
            }
        }
        config.child(actions.flex_wrap())
    }

    pub(super) fn open_ai(
        &mut self,
        start_ms: i64,
        end_ms: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.assistant_ui.minutes = 0;
        self.set_value("ai-from", local_time(start_ms), window, cx);
        self.set_value("ai-to", local_time(end_ms), window, cx);
        self.go(Page::Ai, window, cx);
    }

    fn ai_now(&self) -> i64 {
        self.data["at"]
            .as_i64()
            .unwrap_or_else(|| Local::now().timestamp_millis())
    }

    fn ai_range(&self, cx: &App) -> Option<(i64, i64)> {
        let minutes = self.assistant_ui.minutes;
        if minutes > 0 {
            let end = self.ai_now();
            return Some((end - minutes * 60_000, end));
        }
        parse_range(&self.value("ai-from", cx), &self.value("ai-to", cx))
    }

    fn run_analysis(&mut self, cx: &App) {
        if !self.connected {
            self.toast(self.t("请先连接采集服务", "Connect to the collector first"));
            return;
        }
        let Some((start, end)) = self.ai_range(cx) else {
            self.toast(self.t(
                "请输入有效的起止时间，最长 366 天",
                "Enter a valid time range of up to 366 days",
            ));
            return;
        };
        let question = self
            .assistant_ui
            .question
            .as_ref()
            .map(|field| field.read(cx).value())
            .unwrap_or_default();
        if question.trim().chars().count() > 2000 {
            self.toast(self.t(
                "提问最多 2000 字",
                "Keep your question within 2,000 characters",
            ));
            return;
        }
        let request = json!({
            "start_ms":start, "end_ms":end,
            "question":question.trim(),
            "lang":self.t("zh","en"),
            "hosts":self.assistant_ui.hosts, "events":self.assistant_ui.events,
        });
        self.send(format!("ai:run:{request}"));
    }

    pub(super) fn ai_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut periods = self.segments();
        for (duration, zh, en) in [
            (30, "30 分钟", "30m"),
            (60, "1 小时", "1h"),
            (1440, "1 天", "1d"),
            (10080, "7 天", "7d"),
            (43200, "30 天", "30d"),
            (0, "自定义", "Custom"),
        ] {
            periods = periods.child(self.seg_button(
                format!("ai-period-{duration}"),
                self.t(zh, en),
                self.assistant_ui.minutes == duration,
                cx,
                move |this, _, _| this.assistant_ui.minutes = duration,
            ));
        }
        let mut panel = col().gap_3().child(
            row()
                .flex_wrap()
                .justify_between()
                .child(self.page_title(self.t("AI 流量分析", "AI Traffic Analysis")))
                .child(periods),
        );
        if self.assistant_ui.minutes == 0 {
            let end = self.ai_now();
            let from = self.input(
                "ai-from",
                local_time(end - 3_600_000),
                "YYYY-MM-DD HH:MM",
                false,
                window,
                cx,
            );
            let to = self.input(
                "ai-to",
                local_time(end),
                "YYYY-MM-DD HH:MM",
                false,
                window,
                cx,
            );
            panel = panel.child(
                row()
                    .child(from)
                    .child(self.muted(self.t("至", "to")))
                    .child(to),
            );
        }
        let question = self
            .assistant_ui
            .question
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).multi_line(true).rows(3))
            })
            .clone();
        let prompt = col()
            .flex_1()
            .gap_1()
            .child(self.muted(self.t(
                "可选问题，例如哪些应用在后台大量上传？",
                "Optional question, e.g. Which apps upload the most in the background?",
            )))
            .child(Input::new(&question).h(px(82.)));
        let setup = self.button(
            "configure-ai",
            self.t("配置模型", "Configure model"),
            false,
            cx,
            |this, w, cx| {
                this.settings_ui.section = settings::Section::Ai;
                this.go(Page::Prefs, w, cx);
            },
        );
        let configured = self.ai_config["configured"] == true;
        let status = txt(&self.ai_state["status"]);
        let busy = matches!(status, "collecting" | "thinking" | "streaming");
        if !configured {
            panel = panel.child(
                self.warning_banner(self.t(
                    "尚未配置 AI 模型。请先填写兼容 OpenAI 格式的 API 地址、模型名称与 API Key。",
                    "AI model not configured yet. Set an OpenAI-compatible URL, model name, and API key in Settings.",
                ))
                .child(self.link_button(
                    "ai-go-cfg",
                    self.t("前往配置", "Configure Now"),
                    cx,
                    |this, w, cx| {
                        this.settings_ui.section = settings::Section::Ai;
                        this.go(Page::Prefs, w, cx);
                    },
                )),
            );
        }
        let options = self.card().child(
            row()
                .justify_between()
                .child(
                    row()
                        .gap_2()
                        .child(self.title(self.t("分析选项", "Analysis Options")))
                        .when(!txt(&self.ai_config["model"]).is_empty(), |d| {
                            d.child(self.pill(
                                txt(&self.ai_config["model"]).to_owned(),
                                self.c.accent,
                                self.c.soft,
                            ))
                        }),
                )
                .child(setup),
        );
        let mut scope = row()
            .flex_wrap()
            .child(self.button(
                "ai-hosts",
                self.t("包含远端 IP 与归属地", "Include IPs and locations"),
                self.assistant_ui.hosts,
                cx,
                |this, _, _| this.assistant_ui.hosts = !this.assistant_ui.hosts,
            ))
            .child(self.button(
                "ai-events",
                self.t("包含监测事件", "Include events"),
                self.assistant_ui.events,
                cx,
                |this, _, _| this.assistant_ui.events = !this.assistant_ui.events,
            ));
        if let Some((start, end)) = self.ai_range(cx) {
            scope = scope.child(self.muted(format!("{} – {}", local_time(start), local_time(end))));
        }
        let mut actions = row()
            .pt(px(10.))
            .border_t_1()
            .border_color(self.c.rule)
            .child(
            self.muted(self.t(
                "仅发送所选时段的统计摘要（应用名、远端 IP、事件）到你配置的 AI 服务",
                "Only aggregated statistics for the selected range are sent to your AI endpoint",
            ))
            .flex_1(),
        );
        if busy {
            actions = actions.child(self.button(
                "ai-stop",
                self.t("停止分析", "Stop"),
                false,
                cx,
                |this, _, _| this.send("ai:cancel"),
            ));
        } else if configured {
            actions = actions.child(self.button(
                "ai-run",
                self.t("开始分析", "Run analysis"),
                true,
                cx,
                |this, _, cx| this.run_analysis(cx),
            ));
        }
        panel
            .child(
                options
                    .child(row().child(prompt))
                    .child(scope)
                    .child(actions),
            )
            .child(self.analysis_report(window, cx))
    }

    fn analysis_report(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let st = &self.ai_state;
        let status = txt(&st["status"]);
        let label = match status {
            "collecting" => self.t("正在汇总数据…", "Preparing summary…"),
            "thinking" => self.t("模型思考中…", "Thinking…"),
            "streaming" => self.t("正在生成…", "Streaming…"),
            "done" => self.t("已完成", "Complete"),
            "error" => self.t("分析失败", "Analysis failed"),
            "cancelled" => self.t("已停止", "Stopped"),
            _ => "",
        };
        let text = txt(&st["text"]);
        let mut heading = row().child(self.title(self.t("分析报告", "Report"))).child(
            self.muted(label)
                .text_color(if status == "error" {
                    self.c.red
                } else {
                    self.c.accent
                })
                .flex_1(),
        );
        if !text.is_empty() {
            heading = heading.child(self.button(
                "copy-report",
                self.t("复制", "Copy"),
                false,
                cx,
                |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        txt(&this.ai_state["text"]).to_string(),
                    ));
                    this.toast(this.t("已复制报告", "Report copied"));
                },
            ));
        }
        let mut report = self.card().child(heading);
        let mut meta = Vec::new();
        if let (Some(start), Some(end)) = (
            st["start_ms"].as_i64().filter(|n| *n > 0),
            st["end_ms"].as_i64(),
        ) {
            meta.push(format!("{} – {}", local_time(start), local_time(end)));
        }
        if let Some(model) = st["model"].as_str().filter(|s| !s.is_empty()) {
            meta.push(model.to_owned());
        }
        let elapsed = num(&st["finished"]).saturating_sub(num(&st["started"]));
        if elapsed > 0 {
            meta.push(format!("{:.1} s", elapsed as f64 / 1000.));
        }
        if let Some(tokens) = st["usage"]["total_tokens"].as_u64() {
            meta.push(format!("{tokens} tokens"));
        }
        if status == "thinking" && num(&st["reasoning"]) > 0 {
            meta.push(format!(
                "{} {}",
                num(&st["reasoning"]),
                self.t("个推理字符", "reasoning characters")
            ));
        }
        if !meta.is_empty() {
            report = report.child(self.muted(meta.join("  ·  ")));
        }
        if let Some(error) = st["error"].as_str().filter(|s| !s.is_empty()) {
            report = report.child(self.muted(error.to_owned()).text_color(self.c.red));
        }
        if !text.is_empty() {
            report = report.child(
                gpui_component::text::TextView::markdown(
                    "analysis-output",
                    report_markdown(text),
                    window,
                    cx,
                )
                .selectable(true),
            );
        } else if label.is_empty() {
            report = report.child(self.muted(self.t(
                "选择分析时段后开始生成报告。",
                "Choose a period and run the analysis to generate a report.",
            )));
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_ranges_accept_minute_precision_and_reject_reversed_dates() {
        let (a, b) = parse_range("2024-01-12T17:30", "2024-01-12 17:30").unwrap();
        assert_eq!(b - a, 60_000);
        assert_eq!(local_time(a), "2024-01-12 17:30");
        assert!(parse_range("2024-01-12 17:31", "2024-01-12 17:30").is_none());
        assert!(parse_range("2022-01-12 17:30", "2024-01-12 17:30").is_none());
    }

    #[test]
    fn credentials_stay_with_the_configured_endpoint() {
        let saved = json!({"has_key":true, "url":"https://api.example.org/v1/"});
        let other = "https://other.example.org/v1";
        assert!(requires_new_key(&saved, other, "", false));
        assert!(!requires_new_key(&saved, other, "", true));
        assert!(!requires_new_key(&saved, other, "replacement", false));
        assert!(!requires_new_key(
            &saved,
            "https://api.example.org/v1",
            "",
            false
        ));
    }

    #[test]
    fn reports_render_text_instead_of_loading_resources() {
        let md = report_markdown("## **Usage**\n![image](https://example.org) <img src='local'>");
        assert!(md.starts_with("## **Usage**"));
        assert!(md.chars().all(|c| !matches!(c, '<' | '[')));
    }
}
