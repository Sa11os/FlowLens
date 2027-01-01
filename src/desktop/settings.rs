//! Per-user display and startup controls alongside the collector configuration.
//! The latter always goes through the existing privileged management workflow.
use super::*;
use crate::archive::{ArchiveConfig, ArchiveStatus, MAX_TARGETS, validate_target_path};
use crate::history::Retention;
use chrono::NaiveDate;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Display,
    Geo,
    Startup,
    Data,
    Service,
    Ai,
    Update,
}

#[derive(Default)]
pub(super) struct SettingsUi {
    pub(super) section: Section,
    archive: Option<ArchiveConfig>,
    purge: bool,
}

impl SettingsUi {
    fn add_target(&mut self, saved: &ArchiveConfig, raw: &str) -> bool {
        let Ok(path) = validate_target_path(raw) else {
            return false;
        };
        let path = path.to_string_lossy().into_owned();
        let draft = self.archive.as_ref().unwrap_or(saved);
        if draft.targets.len() >= MAX_TARGETS
            || draft.targets.iter().any(|s| s.eq_ignore_ascii_case(&path))
        {
            return false;
        }
        self.archive
            .get_or_insert_with(|| saved.clone())
            .targets
            .push(path);
        true
    }
}

fn completed_days(from: &str, to: &str, today: NaiveDate) -> Option<Value> {
    let from = NaiveDate::parse_from_str(from.trim(), "%Y-%m-%d").ok()?;
    let to = NaiveDate::parse_from_str(to.trim(), "%Y-%m-%d").ok()?;
    (from <= to && to < today).then(|| json!({"from":from.to_string(), "to":to.to_string()}))
}

impl Desktop {
    pub(super) fn show_update(&mut self) {
        self.settings_ui.section = Section::Update;
    }

    pub(super) fn open_geo_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_ui.section = Section::Geo;
        self.go(Page::Prefs, window, cx);
    }

    pub(super) fn settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let wide = window.viewport_size().width >= px(980.);
        let items = [
            (Section::Display, "theme", "外观与显示", "Appearance"),
            (Section::Geo, "map", "GeoIP 与地图", "GeoIP & Map"),
            (Section::Startup, "power", "启动与后台", "Startup & Tray"),
            (Section::Data, "usage", "数据与历史", "Data & Retention"),
            (
                Section::Service,
                "settings",
                "服务与诊断",
                "Service & Diagnostics",
            ),
            (Section::Ai, "ai", "AI 分析", "AI Analysis"),
            (Section::Update, "export", "软件更新", "Updates"),
        ];
        let mut nav = if wide {
            col().w(px(196.)).flex_shrink_0().gap(px(3.))
        } else {
            row().flex_wrap().gap(px(4.))
        };
        for (i, (section, icon_name, zh, en)) in items.into_iter().enumerate() {
            let active = self.settings_ui.section == section;
            nav = nav.child(
                row()
                    .id(("settings-tab", i))
                    .relative()
                    .when(wide, |d| d.w_full())
                    .h(px(34.))
                    .px(px(12.))
                    .gap(px(9.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if active { c.layer } else { rgba(0x00000000) })
                    .text_size(px(13.))
                    .text_color(if active { c.text } else { c.muted })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(!active, |d| {
                        d.hover(move |s| s.bg(c.hover).text_color(c.text))
                    })
                    .when(active && wide, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(8.))
                                .bottom(px(8.))
                                .w(px(3.))
                                .rounded_full()
                                .bg(c.accent),
                        )
                    })
                    .child(
                        svg()
                            .path(icon_name)
                            .size(px(15.))
                            .text_color(if active { c.accent } else { c.muted })
                            .flex_shrink_0(),
                    )
                    .child(self.t(zh, en))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_ui.section = section;
                        if section == Section::Startup {
                            this.send("startup:get");
                        }
                        cx.notify();
                    })),
            );
        }
        let body = match self.settings_ui.section {
            Section::Display => self.display_settings(window, cx),
            Section::Geo => self.geo_settings(cx),
            Section::Startup => self.startup_settings(cx),
            Section::Data => self.data_settings(window, cx),
            Section::Service => self.service_settings(cx),
            Section::Ai => self.ai_settings(window, cx),
            Section::Update => self.update_settings(cx),
        };
        let content = col()
            .flex_1()
            .min_w_0()
            .max_w(px(860.))
            .gap(px(10.))
            .child(body);
        if wide {
            row().items_start().gap(px(18.)).child(nav).child(content)
        } else {
            col().gap(px(12.)).child(nav).child(content)
        }
    }

    fn setting_row(
        &self,
        title: &'static str,
        detail: &'static str,
        control: impl IntoElement,
    ) -> Div {
        row()
            .w_full()
            .flex_wrap()
            .justify_between()
            .px(px(16.))
            .py(px(12.))
            .gap(px(14.))
            .rounded(px(8.))
            .bg(self.c.card)
            .border_1()
            .border_color(self.c.border)
            .child(
                col()
                    .gap(px(2.))
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .when(!detail.is_empty(), |v| v.child(self.muted(detail))),
            )
            .child(control)
    }

    fn setting_line(
        &self,
        title: &'static str,
        detail: &'static str,
        control: impl IntoElement,
    ) -> Div {
        row()
            .w_full()
            .gap_4()
            .py_2()
            .child(
                col()
                    .gap_1()
                    .min_w_0()
                    .flex_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .when(!detail.is_empty(), |v| v.child(self.muted(detail))),
            )
            .child(control)
    }

    fn setting_value(&self, title: &'static str, value: impl Into<SharedString>) -> Div {
        row()
            .w_full()
            .items_start()
            .py_1()
            .child(self.muted(title).w(px(156.)).flex_shrink_0())
            .child(div().flex_1().min_w_0().child(value.into()))
    }

    fn setting_toggle(
        &self,
        id: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        let label = if enabled {
            self.t("已开启", "On")
        } else {
            self.t("已关闭", "Off")
        };
        self.button(id, label, enabled, cx, move |this, _, _| toggle(this))
    }

    fn setting_action(
        &self,
        cmd: &'static str,
        label: &'static str,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.button(cmd, label, active, cx, move |this, _, _| this.send(cmd))
    }

    fn display_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let auto = self.t("跟随系统", "System");
        let mut languages = self.segments();
        for (value, label) in [("auto", auto), ("zh", "简体中文"), ("en", "English")] {
            let selected =
                self.prefs.lang == value || (value == "auto" && self.prefs.lang.is_empty());
            languages = languages.child(self.seg_button(
                format!("lang-{value}"),
                label,
                selected,
                cx,
                move |this, _, _| {
                    this.prefs.lang = value.into();
                    this.save_prefs();
                },
            ));
        }
        let mut themes = self.segments();
        for (value, label) in [
            ("auto", auto),
            ("light", self.t("浅色", "Light")),
            ("dark", self.t("深色", "Dark")),
        ] {
            let selected =
                self.prefs.theme == value || (value == "auto" && self.prefs.theme.is_empty());
            themes = themes.child(self.seg_button(
                format!("theme-{value}"),
                label,
                selected,
                cx,
                move |this, _, _| {
                    this.prefs.theme = value.into();
                    this.save_prefs();
                },
            ));
        }
        let mut units = self.segments();
        for (bits, label) in [(false, "字节/秒 (MiB/s)"), (true, "比特/秒 (Mbps)")] {
            let text = if self.en {
                if bits { "Mbps" } else { "MiB/s" }
            } else {
                label
            };
            units = units.child(self.seg_button(
                format!("unit-{bits}"),
                text,
                self.prefs.bits == bits,
                cx,
                move |this, _, _| {
                    this.prefs.bits = bits;
                    this.save_prefs();
                },
            ));
        }
        let group = col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .px(px(2.))
                    .child(self.t("外观与显示", "Appearance")),
            )
            .child(self.setting_row(
                self.t("界面语言", "Language"),
                self.t(
                    "支持简体中文与 English，切换后立即生效并同步托盘菜单",
                    "Switch between Simplified Chinese and English (syncs tray menu immediately)",
                ),
                languages,
            ))
            .child(self.setting_row(
                self.t("主题外观", "Theme"),
                self.t(
                    "跟随 Windows 系统主题，或固定浅色 / 深色模式",
                    "Follow Windows theme or force Light / Dark mode",
                ),
                themes,
            ))
            .child(self.setting_row(
                self.t("速率单位", "Rate Unit"),
                self.t(
                    "影响流量总览与应用列表中的实时速率显示",
                    "Applies to live speed readings in Overview and Apps",
                ),
                units,
            ));
        if !self.connected {
            return group.child(self.muted(self.t(
                "连接采集服务后可修改上传提醒。",
                "Connect to the collector to change upload alerts.",
            )));
        }
        let input = self.input(
            "upload-limit",
            num(&self.data["settings"]["limit"]).to_string(),
            "0–10000",
            false,
            window,
            cx,
        );
        let controls = row()
            .child(div().w(px(100.)).child(input))
            .child(self.muted("MiB/s"))
            .child(self.button(
                "limit-save",
                self.t("保存设置", "Save"),
                true,
                cx,
                |this, _, cx| match this.value("upload-limit", cx).trim().parse::<u32>() {
                    Ok(n) if n <= 10_000 => this.update_collector("limit", json!(n)),
                    _ => this.toast(this.t(
                        "请输入 0 到 10000 的整数",
                        "Enter an integer between 0 and 10000",
                    )),
                },
            ));
        group.child(self.setting_row(
            self.t("持续上传提醒", "High Upload Alert"),
            self.t(
                "整机上传连续 10 秒达到阈值时提醒，间隔 5 分钟再次提醒；设为 0 关闭",
                "Alert after 10s sustained upload above threshold (5m cooldown; 0 disables)",
            ),
            controls,
        ))
    }

    // Each form submits only its own change on top of the latest collector snapshot.
    fn update_collector(&mut self, key: &str, value: Value) {
        if !self.connected {
            self.toast(self.t("请先连接采集服务", "Connect to the collector first"));
            return;
        }
        let mut settings = self.data["settings"].clone();
        settings["bits"] = json!(self.prefs.bits);
        settings["retention"] = self.data["retention"].clone();
        settings["archive"] = self.data["archive"].clone();
        settings[key] = value;
        self.send(format!("settings:{settings}"));
    }

    fn startup_settings(&self, cx: &mut Context<Self>) -> Div {
        let mut card = self
            .card()
            .child(self.title(self.t("启动与后台", "Startup & background")));
        if self.startup.available {
            card = card.child(self.setting_line(
                self.t("登录 Windows 时自动打开", "Open at Windows sign-in"),
                self.t(
                    "仅影响当前 Windows 账户。采集服务独立运行。",
                    "Applies to this account. The collector runs independently.",
                ),
                self.setting_toggle("autostart", self.startup.enabled, cx, |this| {
                    this.startup.enabled = !this.startup.enabled;
                    if !this.startup.enabled {
                        this.startup.silent = false;
                    }
                }),
            ));
            if self.startup.enabled {
                card = card.child(self.setting_line(
                    self.t("静默启动", "Start minimized"),
                    self.t(
                        "登录后最小化至任务栏或系统托盘。",
                        "Start in the taskbar or system tray.",
                    ),
                    self.setting_toggle("silent", self.startup.silent, cx, |this| {
                        this.startup.silent = !this.startup.silent
                    }),
                ));
            }
            card = card.child(row().child(self.button(
                "save-startup",
                self.t("保存启动选项", "Save startup options"),
                true,
                cx,
                |this, _, _| {
                    this.send(format!(
                        "startup:set:{}",
                        json!([this.startup.enabled, this.startup.silent])
                    ));
                },
            )));
        }
        if let Some(message) = &self.startup.error {
            card = card.child(self.muted(message.clone()).text_color(self.c.orange));
        }
        let mut close = row();
        for (tray, label) in [
            (false, self.t("退出桌面端", "Exit app")),
            (true, self.t("隐藏至托盘", "Hide to tray")),
        ] {
            close = close.child(self.button(
                format!("close-{tray}"),
                label,
                self.prefs.close_to_tray == tray,
                cx,
                move |this, _, _| {
                    this.prefs.close_to_tray = tray;
                    this.save_prefs();
                },
            ));
        }
        card.child(self.setting_line(
            self.t("关闭主窗口时", "When the window closes"),
            self.t("后台采集继续运行", "The collector keeps running"),
            close,
        ))
    }

    fn service_settings(&self, cx: &mut Context<Self>) -> Div {
        let data = &self.data;
        let connected = self.connected;
        let status = if connected {
            match txt(&data["mode"]) {
                "service" => self.t("系统服务", "Windows service"),
                "portable" => self.t("开发后台", "Portable collector"),
                _ => self.t("隔离自检", "Isolated check"),
            }
        } else {
            match self.connection.as_str() {
                "missing" => self.t("尚未安装", "Service missing"),
                "stopped" => self.t("已停止", "Stopped"),
                "starting" => self.t("正在启动", "Starting"),
                _ => self.t("正在重连", "Reconnecting"),
            }
        };
        let mut controls = row().flex_wrap().child(self.setting_action(
            "refresh",
            self.t("重新连接", "Reconnect"),
            false,
            cx,
        ));
        if connected {
            controls = controls.child(self.setting_action(
                "service:stop",
                self.t("停止采集", "Stop collector"),
                false,
                cx,
            ));
        } else if self.connection != "starting" {
            controls = controls.child(self.setting_action(
                "service:start",
                self.t("启动采集", "Start collector"),
                true,
                cx,
            ));
        }
        let mut card = self
            .card()
            .child(self.title(self.t("采集服务状态", "Collector status")))
            .child(self.setting_value(
                self.t("桌面版本", "App version"),
                format!("v{}", env!("CARGO_PKG_VERSION")),
            ))
            .child(self.setting_value(self.t("连接状态", "Connection"), status))
            .child(self.setting_value(self.t("启动时间", "Started"), date(&data["started"])))
            .child(self.setting_value(self.t("最近采样", "Last sample"), date(&data["at"])))
            .child(
                self.setting_value(
                    self.t("应用计量", "App metering"),
                    if connected {
                        data["app_error"]
                            .as_str()
                            .unwrap_or(self.t("ETW 正常", "ETW active"))
                    } else {
                        "—"
                    }
                    .to_string(),
                ),
            )
            .child(
                self.setting_value(
                    self.t("丢失的事件", "Events lost"),
                    data["lost"]
                        .as_u64()
                        .map_or_else(|| "—".into(), |n| n.to_string()),
                ),
            );
        for key in [
            "network_error",
            "storage_error",
            "setting_error",
            "tcp_error",
            "profile_error",
            "rule_error",
        ] {
            if let Some(err) = data[key].as_str() {
                card = card.child(self.muted(err.to_owned()).text_color(self.c.orange));
            }
        }
        let note = if connected {
            self.t(
                "关闭窗口后采集继续运行。停止服务期间会产生历史缺口。",
                "Closing the window keeps collection running. Stopping it creates gaps in history.",
            )
        } else if self.connection == "stopped" {
            self.t(
                "可在数据与历史中恢复最近一次手动备份。",
                "Restore your last manual backup in Storage.",
            )
        } else {
            self.t(
                "正在自动重试连接，请核对服务及查看权限。",
                "Retrying automatically. Check the service and viewing permissions.",
            )
        };
        card.child(self.muted(note)).child(controls)
    }

    fn data_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut stack = col().gap_4();
        if self.connected {
            let mut form = row().flex_wrap().gap_3();
            for (key, zh, en) in [
                ("minutes", "分钟统计", "Minutes"),
                ("hours", "小时统计", "Hours"),
                ("days", "每日统计", "Days"),
                ("events", "监测事件", "Events"),
            ] {
                let value = num(&self.data["retention"][key]).to_string();
                let field = self.input(key, value, "1–36500", false, window, cx);
                form = form.child(
                    col()
                        .w(px(118.))
                        .child(self.muted(self.t(zh, en)))
                        .child(field),
                );
            }
            let keep = self
                .card()
                .child(self.title(self.t("本机热库保留期", "Local retention")))
                .child(self.muted(self.t(
                    "按天设置，范围为 1 到 36500 天。缩短保留期会清理过期记录。",
                    "Set 1 to 36500 days. Shorter periods remove older records.",
                )))
                .child(form)
                .child(row().child(self.button(
                    "save-retention",
                    self.t("保存保留期", "Save retention"),
                    true,
                    cx,
                    |this, _, cx| {
                        let days = |key| {
                            this.value(key, cx)
                                .trim()
                                .parse::<u32>()
                                .unwrap_or_default()
                        };
                        let retention = Retention {
                            minutes: days("minutes"),
                            hours: days("hours"),
                            days: days("days"),
                            events: days("events"),
                        };
                        if retention.valid() {
                            this.update_collector("retention", json!(retention));
                        } else {
                            this.toast(this.t(
                                "请填写 1 到 36500 天，且分钟统计 ≤ 小时统计 ≤ 每日统计",
                                "Use 1–36500 days with minutes ≤ hours ≤ days",
                            ));
                        }
                    },
                )));
            stack = stack.child(keep).child(self.archive_settings(window, cx));
        }
        let data = &self.data;
        let dir = match txt(&data["mode"]) {
            "service" => r"%ProgramData%\FlowLens",
            "portable" => r"%LOCALAPPDATA%\FlowLens\portable",
            "smoke" => r"%TEMP%\FlowLens-probe",
            _ => "—",
        };
        let maintenance = &data["maintenance"];
        let mut card = self
            .card()
            .child(self.title(self.t("本机存储与维护", "Storage & maintenance")))
            .child(self.setting_value(self.t("数据库", "Database"), bytes(num(&data["db_bytes"]))))
            .child(self.setting_value(self.t("日志", "Logs"), bytes(num(&data["log_bytes"]))))
            .child(self.setting_value(self.t("保存时间", "Last saved"), date(&data["saved"])))
            .child(self.setting_value(
                self.t("待写入", "Write backlog"),
                num(&data["backlog"]).to_string(),
            ))
            .child(self.setting_value(
                self.t("上次维护", "Last maintenance"),
                format!(
                    "{}  {}",
                    date(&maintenance["at"]),
                    txt(&maintenance["message"])
                ),
            ))
            .child(self.setting_value(self.t("数据目录", "Data folder"), dir))
            .child(self.setting_value(
                self.t("导出目录", "Exports"),
                r"%LOCALAPPDATA%\FlowLens\Exports",
            ));
        if self.connection == "stopped" {
            card = card.child(row().child(self.setting_action(
                "restore",
                self.t("恢复备份", "Restore backup"),
                false,
                cx,
            )));
        } else if self.connected {
            card = card
                .child(self.muted(self.t(
                    "如需恢复备份，请先在服务与诊断中停止采集。",
                    "Stop collection in Diagnostics to restore a backup.",
                )))
                .child(
                    row()
                        .child(self.setting_action(
                            "backup",
                            self.t("立即备份", "Back up now"),
                            false,
                            cx,
                        ))
                        .child(self.button(
                            "purge",
                            self.t("清理记录", "Clear history"),
                            false,
                            cx,
                            |this, _, _| this.settings_ui.purge = !this.settings_ui.purge,
                        )),
                );
            if self.settings_ui.purge {
                let from = self.input("purge-from", "", "YYYY-MM-DD", false, window, cx);
                let to = self.input("purge-to", "", "YYYY-MM-DD", false, window, cx);
                card = card.child(self.muted(self.t("永久清理所选日期内的热库历史与事件，含首尾两天。冷归档将保留。","Permanently remove local history and events for completed dates, inclusive. Cold archives are retained.")).text_color(self.c.orange))
                    .child(row().child(from).child(self.muted(self.t("至","to"))).child(to)
                        .child(self.button("purge-go", self.t("确认日期","Review dates"),false,cx,|this,_,cx|{
                            let today = chrono::Local::now().date_naive();
                            if let Some(range) = completed_days(&this.value("purge-from",cx), &this.value("purge-to",cx), today) {
                                this.settings_ui.purge = false;
                                this.send(format!("clear:{range}"));
                            } else {
                                this.toast(this.t("请按先后顺序填写今天之前的日期","Enter completed dates in chronological order"));
                            }
                        })));
            }
        }
        stack.child(card)
    }

    fn saved_archive(&self) -> ArchiveConfig {
        serde_json::from_value(self.data["archive"].clone()).unwrap_or_default()
    }

    pub(super) fn archive_picked(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.saved_archive();
        if self.settings_ui.add_target(&saved, &path) {
            self.set_value("archive-path", "", window, cx);
        } else {
            self.toast(self.t(
                "请使用有效的本机子目录，最多 8 个不同路径",
                "Choose up to 8 distinct, valid local subfolders",
            ));
        }
    }

    fn archive_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let saved = self.saved_archive();
        if self.settings_ui.archive.as_ref() == Some(&saved) {
            self.settings_ui.archive = None;
        }
        let draft = self.settings_ui.archive.as_ref().unwrap_or(&saved);
        let st: ArchiveStatus =
            serde_json::from_value(self.data["archive_status"].clone()).unwrap_or_default();
        let mut card = self
            .card()
            .child(self.title(self.t("长期冷归档", "Cold storage")))
            .child(self.muted(self.t(
                "将已结束月份的统计与事件保存为只读 SQLite 分片。历史查询自动加载对应分片。",
                "Completed months are mirrored as read-only SQLite shards and loaded on demand.",
            )));
        for (i, (label, checked)) in [
            (
                self.t("按月归档至镜像盘", "Archive completed months"),
                draft.enabled,
            ),
            (
                self.t("日汇总常驻热库", "Keep daily totals in local storage"),
                draft.keep_daily_hot,
            ),
            (
                self.t(
                    "全部镜像校验通过后再清理热库",
                    "Prune only after every mirror is verified",
                ),
                draft.require_all_mirrors,
            ),
            (
                self.t("同步归档诊断日志", "Archive diagnostic logs"),
                draft.archive_logs,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            card = card.child(self.setting_line(
                label,
                "",
                self.setting_toggle(
                    ["arc-enabled", "arc-daily", "arc-mirrors", "arc-logs"][i],
                    checked,
                    cx,
                    move |this| {
                        let saved = this.saved_archive();
                        let draft = this.settings_ui.archive.get_or_insert(saved);
                        match i {
                            0 => draft.enabled = !draft.enabled,
                            1 => draft.keep_daily_hot = !draft.keep_daily_hot,
                            2 => draft.require_all_mirrors = !draft.require_all_mirrors,
                            _ => draft.archive_logs = !draft.archive_logs,
                        }
                    },
                ),
            ));
        }
        card = card.child(
            self.muted(self.t("本机镜像目录 · 最多 8 个", "Local mirror folders · up to 8")),
        );
        for (i, path) in draft.targets.iter().enumerate() {
            let state = st
                .targets
                .iter()
                .find(|s| s.path.eq_ignore_ascii_case(path));
            let info = if let Some(target) = state {
                let label = if target.online {
                    self.t("在线", "Online")
                } else {
                    self.t("离线", "Offline")
                };
                format!(
                    "{} · {} {} · {} · {} {}  {}",
                    label,
                    target.shard_count,
                    self.t("个分片", "shards"),
                    bytes(target.total_bytes),
                    self.t("缺失", "Missing"),
                    target.missing_shards,
                    target.error.as_deref().unwrap_or_default()
                )
            } else {
                self.t("待保存", "Pending save").to_owned()
            };
            let remove = path.clone();
            card = card.child(
                row()
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(path.clone())
                            .child(self.muted(info)),
                    )
                    .child(self.button(
                        format!("remove-{i}"),
                        self.t("移除", "Remove"),
                        false,
                        cx,
                        move |this, _, _| {
                            let saved = this.saved_archive();
                            this.settings_ui
                                .archive
                                .get_or_insert(saved)
                                .targets
                                .retain(|p| p != &remove);
                        },
                    )),
            );
        }
        let dirty = self.settings_ui.archive.is_some();
        if draft.targets.len() < MAX_TARGETS {
            let path = self.input("archive-path", "", r"D:\FlowLensArchive", false, window, cx);
            card = card.child(
                row()
                    .child(path)
                    .child(self.setting_action(
                        "archive:pick",
                        self.t("选择目录", "Browse"),
                        false,
                        cx,
                    ))
                    .child(self.button(
                        "add-folder",
                        self.t("添加路径", "Add folder"),
                        false,
                        cx,
                        |this, w, cx| {
                            this.archive_picked(this.value("archive-path", cx), w, cx);
                        },
                    )),
            );
        }
        let mut controls = row().flex_wrap();
        if dirty {
            controls = controls
                .child(self.button(
                    "save-archive",
                    self.t("保存归档设置", "Save archive"),
                    true,
                    cx,
                    |this, _, _| {
                        if let Some(draft) = this
                            .settings_ui
                            .archive
                            .as_ref()
                            .filter(|draft| draft.valid())
                        {
                            this.update_collector("archive", json!(draft));
                        } else {
                            this.toast(this.t(
                                "启用归档需添加至少一个有效目录",
                                "Add at least one valid archive folder",
                            ));
                        }
                    },
                ))
                .child(self.button(
                    "reset-archive",
                    self.t("撤销更改", "Discard changes"),
                    false,
                    cx,
                    |this, _, _| this.settings_ui.archive = None,
                ));
        } else if saved.enabled && !st.syncing {
            controls = controls
                .child(self.setting_action(
                    "archive:sync",
                    self.t("立即归档同步", "Sync now"),
                    true,
                    cx,
                ))
                .child(self.setting_action(
                    "archive:verify",
                    self.t("校验并修复镜像", "Verify and repair"),
                    false,
                    cx,
                ));
        }
        let status = if st.syncing {
            self.t("同步中", "Syncing")
        } else if st.prune_paused {
            self.t("暂停清理", "Pruning paused")
        } else if saved.enabled {
            self.t("已启用", "Enabled")
        } else {
            self.t("已关闭", "Off")
        };
        card = card.child(controls).child(self.muted(format!(
            "{status} · {} {} · {} {} · {}",
            st.shard_count,
            self.t("个分片", "shards"),
            st.log_count,
            self.t("份日志", "logs"),
            bytes(st.total_bytes)
        )));
        if let (Some(first), Some(last)) = (st.oldest_month, st.newest_month) {
            card = card.child(self.setting_value(
                self.t("归档区间", "Archived months"),
                format!("{first} – {last}"),
            ));
        }
        for (label, at) in [
            (self.t("上次同步", "Last sync"), st.last_sync_at),
            (self.t("上次校验", "Last check"), st.last_verify_at),
        ] {
            if at > 0 {
                card = card.child(self.setting_value(label, timestamp(at)));
            }
        }
        if let Some(msg) = st.last_message {
            card = card.child(self.muted(msg));
        }
        if let Some(msg) = st.prune_pause_reason.or(st.error) {
            card = card.child(self.muted(msg).text_color(self.c.orange));
        }
        card
    }

    fn download_progress(&self, state: &Value) -> Div {
        let downloaded = num(&state["downloaded"]);
        let total = num(&state["total"]);
        let speed = rate(num(&state["speed_bps"]) as f64, false);
        if total == 0 {
            return col().child(self.muted(format!("{}  ·  {}", bytes(downloaded), speed)));
        }
        let part = (downloaded as f32 / total as f32).min(1.);
        col()
            .child(
                div()
                    .h(px(5.))
                    .w_full()
                    .rounded_full()
                    .bg(self.c.soft)
                    .child(
                        div()
                            .h_full()
                            .w(relative(part))
                            .rounded_full()
                            .bg(self.c.accent),
                    ),
            )
            .child(self.muted(format!(
                "{} / {}  ·  {:.0}%  ·  {speed}",
                bytes(downloaded),
                bytes(total),
                part * 100.
            )))
    }

    fn geo_settings(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.geo_status;
        let online = st["online_enabled"] == true;
        let mode = match txt(&st["mode"]) {
            "mmdb" => self.t("离线数据库", "Offline MMDB"),
            "online" => self.t("在线查询", "Online lookups"),
            _ => self.t("仅本地识别", "Local only"),
        };
        let mut card = self.card()
            .child(self.title(self.t("IP 归属地与地图","IP geolocation")))
            .child(self.setting_line(self.t("缺少离线库时允许在线查询","Use online lookups when MMDB is absent"),
                self.t("仅查询公网 IP，结果缓存 30 天。加载离线库后自动切换至本地查询。","Public IP addresses only. Results are cached for 30 days. A loaded MMDB takes precedence."),
                self.setting_toggle("geo-online",online,cx,move |this| this.send(format!("geoip:online:{}",!online)))))
            .child(self.setting_value(self.t("当前模式","Current mode"),mode))
            .child(self.setting_value(self.t("本地缓存","Cached IPs"),num(&st["cache_count"]).to_string()))
            .child(self.setting_value(self.t("等待查询","Pending"),num(&st["pending_count"]).to_string()));
        if let Some(path) = st["db_path"].as_str() {
            card = card
                .child(self.setting_value(
                    self.t("离线库", "Database"),
                    format!(
                        "{}  ·  {}  ·  {}",
                        txt(&st["db_type"]),
                        bytes(num(&st["db_size"])),
                        date(&st["db_built_at"])
                    ),
                ))
                .child(self.muted(path.to_owned()));
        }
        if let Some(message) = st["error"].as_str() {
            card = card.child(self.muted(message.to_owned()).text_color(self.c.red));
        }
        if st["downloading"] == true {
            return card
                .child(self.download_progress(st))
                .child(row().child(self.setting_action(
                    "geoip:cancel",
                    self.t("取消下载", "Cancel download"),
                    false,
                    cx,
                )));
        }
        let mut controls = row()
            .flex_wrap()
            .child(self.setting_action(
                "geoip:download:city",
                self.t("下载城市库", "Download City"),
                true,
                cx,
            ))
            .child(self.setting_action(
                "geoip:download:country",
                self.t("下载国家库", "Download Country"),
                false,
                cx,
            ))
            .child(self.setting_action(
                "geoip:pick",
                self.t("选择本地 .mmdb", "Open .mmdb"),
                false,
                cx,
            ));
        if num(&st["cache_count"]) > 0 {
            controls = controls.child(self.button(
                "geo-clear-cache",
                self.t("清空缓存", "Clear cache"),
                false,
                cx,
                |this, _, _| {
                    this.confirm(
                        this.t("清空本机 GeoIP 查询缓存？", "Clear the local GeoIP cache?"),
                        "geoip:clear-cache",
                    );
                },
            ));
        }
        if st["db_path"].is_string() {
            controls = controls.child(self.button(
                "geo-clear-db",
                self.t("移除离线库", "Remove MMDB"),
                false,
                cx,
                |this, _, _| {
                    this.confirm(
                        this.t(
                            "移除离线库？FlowLens 管理的数据库文件将同步删除。",
                            "Remove the offline database? FlowLens-managed files will be deleted.",
                        ),
                        "geoip:clear-db",
                    );
                },
            ));
        }
        card.child(controls)
    }

    fn update_settings(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.update;
        let release = &state["release"];
        let has_asset = !txt(&release["asset_url"]).is_empty();
        let status = txt(&state["status"]);
        let message = match status {
            "checking" => self.t(
                "正在检查 GitHub 最新正式版…",
                "Checking GitHub for the latest stable version…",
            ),
            "up_to_date" => self.t("当前已是最新正式版", "You are up to date"),
            "available" if has_asset => self.t("有新版本可用", "Update available"),
            "available" => self.t(
                "已发现新版本，等待上传 x64 安装包",
                "New release found. The x64 installer is pending.",
            ),
            "downloading" => self.t("正在下载安装包…", "Downloading installer…"),
            "downloaded" => self.t("安装包已就绪", "Installer ready"),
            "error" => self.t("更新失败", "Update failed"),
            _ => self.t(
                "在 GitHub 查看最新正式版与发布说明。",
                "Find stable releases and notes on GitHub.",
            ),
        };
        let mut controls = row().flex_wrap();
        if !matches!(status, "checking" | "downloading") {
            controls = controls.child(self.setting_action(
                "update:check",
                self.t("检查更新", "Check for updates"),
                !has_asset,
                cx,
            ));
        }
        match status {
            "downloading" => {
                controls = controls.child(self.setting_action(
                    "update:cancel",
                    self.t("取消下载", "Cancel download"),
                    false,
                    cx,
                ))
            }
            "downloaded" => {
                controls = controls
                    .child(self.setting_action(
                        "update:install",
                        self.t("运行安装程序", "Run installer"),
                        true,
                        cx,
                    ))
                    .child(self.setting_action(
                        "update:folder",
                        self.t("打开所在文件夹", "Open folder"),
                        false,
                        cx,
                    ))
            }
            "available" | "error" if has_asset => {
                controls = controls.child(self.setting_action(
                    "update:download",
                    self.t("下载安装包", "Download installer"),
                    true,
                    cx,
                ))
            }
            _ => {}
        };
        controls = controls.child(self.setting_action(
            "update:page",
            self.t("GitHub 发布页", "GitHub releases"),
            false,
            cx,
        ));
        let mut card = self.card()
            .child(self.title(format!("FlowLens  v{}",env!("CARGO_PKG_VERSION"))))
            .child(self.setting_line(self.t("自动检查更新","Automatic updates"),
                self.t("启动时及运行期间每 24 小时检查，下载和安装均由你确认。","Check at startup and every 24 hours. Download and installation require your confirmation."),
                self.setting_toggle("auto-update",self.prefs.auto_update,cx,|this|{
                    this.prefs.auto_update = !this.prefs.auto_update;
                    if !this.prefs.auto_update { this.update_notice = false; }
                    this.save_prefs();
                })))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(message));
        if let Some(err) = state["error"].as_str() {
            card = card.child(self.muted(err.to_owned()).text_color(self.c.red));
        }
        if !matches!(status, "checking" | "downloading") && state["checked_at"].is_number() {
            card = card.child(self.setting_value(
                self.t("上次检查", "Last checked"),
                date(&state["checked_at"]),
            ));
        }
        if let Some(version) = release["version"].as_str() {
            card = card.child(self.setting_value(
                self.t("新版本", "New version"),
                format!("v{version}  ·  {}", txt(&release["published_at"])),
            ));
        }
        if has_asset {
            card = card.child(self.setting_value(
                self.t("安装包", "Installer"),
                format!(
                    "{}  ·  {}",
                    txt(&release["asset_name"]),
                    bytes(num(&release["asset_size"]))
                ),
            ));
        }
        if status == "downloading" {
            card = card.child(self.download_progress(state));
        }
        if state["verified"] == true {
            card = card.child(
                self.muted(self.t("已验证 SHA-256 校验值", "SHA-256 verified"))
                    .text_color(self.c.green),
            );
        }
        card = card.child(controls);
        if let Some(notes) = release["notes"].as_str().filter(|notes| !notes.is_empty()) {
            card = card
                .child(self.title(self.t("发布说明", "Release notes")))
                .child(
                    div()
                        .w_full()
                        .p_3()
                        .bg(self.c.bg)
                        .rounded_md()
                        .child(notes.to_owned()),
                );
        }
        card
    }
}

fn date(value: &Value) -> String {
    value
        .as_i64()
        .filter(|at| *at > 0)
        .map(timestamp)
        .unwrap_or_else(|| "—".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_completed_ordered_days_are_eligible_for_cleanup() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        assert!(completed_days("2024-02-29", "2024-02-29", today).is_some());
        assert!(completed_days("2024-02-29", "2024-03-01", today).is_none());
        assert!(completed_days("2024-02-29", "2024-02-28", today).is_none());
        assert!(completed_days("2024-02-30", "2024-02-30", today).is_none());
    }

    #[test]
    fn archive_edits_preserve_saved_targets_and_normalize_drafts() {
        let saved = ArchiveConfig {
            enabled: true,
            targets: vec![r"D:\Mirror".into()],
            ..Default::default()
        };
        let mut state = SettingsUi::default();
        assert!(!state.add_target(&saved, "d:/mirror/"));
        assert!(!state.add_target(&saved, "D:/"));
        assert!(state.archive.is_none());
        assert!(state.add_target(&saved, "E:/Mirror/"));
        assert_eq!(state.archive.unwrap().targets, [r"D:\Mirror", r"E:\Mirror"]);
        assert_eq!(saved.targets.len(), 1);
    }

    #[test]
    fn archive_editor_enforces_limit_before_saving() {
        let saved = ArchiveConfig::default();
        let mut state = SettingsUi::default();
        for i in 0..MAX_TARGETS {
            assert!(state.add_target(&saved, &format!(r"D:\Mirror{i}")));
        }
        assert!(!state.add_target(&saved, r"E:\Overflow"));
        assert_eq!(state.archive.unwrap().targets.len(), MAX_TARGETS);
    }
}
