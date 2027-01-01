//! Local Windows Firewall status and paginated event history.
use super::analytics::{period, timed_range};
use super::*;
use chrono::{Local, NaiveDate};

pub(super) struct Guard {
    days: u32,
    custom: Value,
    level: &'static str,
    filter: String,
    page: usize,
    query: Value,
    changed: bool,
    latest: u64,
    typing: Option<Task<()>>,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            days: 30,
            custom: Value::Null,
            level: "all",
            filter: String::new(),
            page: 0,
            query: Value::Null,
            changed: false,
            latest: 0,
            typing: None,
        }
    }
}

fn custom_dates(from: &str, to: &str) -> Option<Value> {
    let date = |s: &str| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok();
    let (start, end) = (date(from)?, date(to)?);
    let span = (end - start).num_days();
    (0..crate::history::MAX_RETENTION_DAYS as i64)
        .contains(&span)
        .then(|| json!({"from":start.to_string(), "to":end.to_string()}))
}

fn event_window(at: i64, now: i64, retention_days: i64, archived: bool) -> Value {
    let day = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .with_timezone(&Local)
            .date_naive()
    };
    let center = at / 60_000 * 60_000;
    if (archived || (day(now) - day(at)).num_days() < retention_days)
        && let Some(q) = timed_range(center - 15 * 60_000, center + 16 * 60_000)
    {
        q
    } else {
        period(1, at)
    }
}

impl Desktop {
    pub(super) fn enter_guard(&mut self) {
        if !self.connected {
            return;
        }
        self.guard.latest = num(&self.data["alerts"][0]["at"]);
        let mut q = if self.guard.days == 0 {
            self.guard.custom.clone()
        } else {
            period(self.guard.days, num(&self.data["at"]) as i64)
        };
        q["kind"] = json!("events");
        q["level"] = json!(self.guard.level);
        q["filter"] = json!(self.guard.filter);
        q["offset"] = json!(self.guard.page * 100);
        self.guard.changed |= self.guard.query != q;
        self.guard.query = q.clone();
        self.query("events", q);
    }

    fn restart_events(&mut self) {
        self.guard.page = 0;
        self.enter_guard();
    }

    fn profile_name<'a>(&self, name: &'a str) -> &'a str {
        match name {
            "Domain" => self.t("域网络", "Domain"),
            "Private" => self.t("专用网络", "Private"),
            "Public" => self.t("公用网络", "Public"),
            _ => name,
        }
    }

    fn protection_summary(&self, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let mut profiles = self.card().flex_1().min_w(px(260.)).child(
            row()
                .justify_between()
                .flex_wrap()
                .child(self.title(self.t("Windows 防火墙", "Windows Firewall")))
                .child(self.link_button(
                    "refresh-fw",
                    self.t("刷新状态", "Refresh"),
                    cx,
                    |this, _, _| this.send("refresh"),
                )),
        );
        if let Some(err) = self.data["profile_error"].as_str() {
            profiles = profiles.child(self.muted(err.to_owned()).text_color(c.orange));
        } else {
            let mut tiles = row().flex_wrap().gap_2();
            for profile in rows(&self.data["profiles"]) {
                let enabled = profile["enabled"] == true;
                let label = if enabled {
                    self.t("已开启", "Enabled")
                } else {
                    self.t("已关闭", "Disabled")
                };
                tiles = tiles.child(
                    row()
                        .flex_1()
                        .min_w(px(110.))
                        .justify_between()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(7.))
                        .bg(c.bg)
                        .border_1()
                        .border_color(c.rule)
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(self.profile_name(txt(&profile["name"])).to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(if enabled { c.green } else { c.red })
                                .child(label),
                        ),
                );
            }
            profiles = profiles.child(tiles);
        }
        profiles = profiles.child(self.muted(self.t(
            "本地配置每 30 秒刷新，实际防护受组策略影响。",
            "Local profiles refresh every 30s. Group policy may override them.",
        )));
        let mut blocked = self.card().flex_1().min_w(px(260.)).child(
            row()
                .justify_between()
                .flex_wrap()
                .child(self.title(self.t("已阻止的应用", "Blocked Apps")))
                .child(self.link_button(
                    "choose-app",
                    self.t("选择联网应用 ›", "Browse Apps ›"),
                    cx,
                    |this, window, cx| {
                        this.set_apps_mode("apps");
                        this.go(Page::Apps, window, cx);
                    },
                )),
        );
        if let Some(err) = self.data["rule_error"].as_str() {
            blocked = blocked.child(self.muted(err.to_owned()).text_color(self.c.orange));
        } else if rows(&self.data["blocked"]).is_empty() {
            blocked = blocked.child(
                self.muted(self.t("暂无 FlowLens 出站阻止规则", "No FlowLens outbound rules")),
            );
        } else {
            let lines = rows(&self.data["blocked"])
                .iter()
                .enumerate()
                .map(|(i, path)| self.rule_line(i, txt(path), true, cx));
            blocked = blocked.child(
                col()
                    .id("blocked-list")
                    .max_h(px(170.))
                    .overflow_y_scroll()
                    .children(lines),
            );
        }
        row()
            .items_start()
            .flex_wrap()
            .child(profiles)
            .child(blocked)
    }

    fn read_event_filter(&mut self, cx: &mut Context<Self>) {
        let filter = self
            .value("event-search", cx)
            .trim()
            .chars()
            .take(256)
            .collect::<String>();
        if self.guard.filter != filter {
            self.guard.filter = filter;
            self.guard.page = 0;
            // Dropping the prior task cancels it, so one edit burst costs a single query.
            self.guard.typing = Some(cx.spawn(async move |weak, cx| {
                Timer::after(std::time::Duration::from_millis(260)).await;
                let _ = weak.update(cx, |this, cx| {
                    if this.page == Page::Guard {
                        this.restart_events();
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn guard_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.connected
            && !self.pending("events")
            && (self.guard.query.is_null()
                || self.guard.latest != num(&self.data["alerts"][0]["at"]))
        {
            self.enter_guard();
        }
        let search = self.input(
            "event-search",
            "",
            self.t("搜索事件或应用", "Search events or apps"),
            false,
            window,
            cx,
        );
        self.read_event_filter(cx);
        let mut ranges = self.segments();
        for (days, label) in [
            (1, self.t("今天", "Today")),
            (7, self.t("7 天", "7d")),
            (30, self.t("30 天", "30d")),
            (90, self.t("90 天", "90d")),
            (1095, self.t("3 年", "3y")),
            (0, self.t("自定义", "Custom")),
        ] {
            ranges = ranges.child(self.seg_button(
                format!("event-period-{days}"),
                label,
                self.guard.days == days,
                cx,
                move |this, window, cx| {
                    if days == 0 {
                        this.guard.custom = this.guard.query.clone();
                        if this.guard.custom.is_null() {
                            this.guard.custom = period(30, Local::now().timestamp_millis());
                        }
                        let q = &this.guard.custom;
                        let from = txt(&q["from"]).to_owned();
                        let to = txt(&q["to"]).to_owned();
                        this.set_value("event-from", from, window, cx);
                        this.set_value("event-to", to, window, cx);
                    }
                    this.guard.days = days;
                    this.restart_events();
                },
            ));
        }
        let mut filters = self.segments();
        for (level, title) in [
            ("all", self.t("全部", "All")),
            ("warn", self.t("提醒", "Warn")),
            ("info", self.t("信息", "Info")),
        ] {
            filters = filters.child(self.seg_button(
                format!("event-level-{level}"),
                title,
                self.guard.level == level,
                cx,
                move |this, _, _| {
                    this.guard.level = level;
                    this.restart_events();
                },
            ));
        }
        let mut card = self
            .card()
            .child(
                row()
                    .child(self.title(self.t("监测事件", "Events")))
                    .child(search)
                    .child(self.button(
                        "guard-refresh",
                        self.t("刷新", "Refresh"),
                        false,
                        cx,
                        |this, _, _| {
                            this.send("refresh");
                            this.enter_guard();
                        },
                    )),
            )
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .child(ranges)
                    .child(filters),
            );
        if self.guard.days == 0 {
            let field = |this: &mut Self, key, window: &mut Window, cx: &mut Context<Self>| {
                this.input(key, "", "YYYY-MM-DD", false, window, cx)
            };
            card = card.child(
                row()
                    .child(field(self, "event-from", window, cx))
                    .child("–")
                    .child(field(self, "event-to", window, cx))
                    .child(self.button(
                        "query-events",
                        self.t("查询", "Apply"),
                        true,
                        cx,
                        |this, _, cx| {
                            if let Some(q) = custom_dates(
                                &this.value("event-from", cx),
                                &this.value("event-to", cx),
                            ) {
                                this.guard.custom = q;
                                this.restart_events();
                            } else {
                                this.toast(this.t(
                                    "请检查起止日期，格式为 YYYY-MM-DD",
                                    "Check the date range (YYYY-MM-DD)",
                                ));
                            }
                        },
                    )),
            );
        }
        // Background refreshes use the same filter and keep the scroll position.
        // For a new filter, suppress old rows and their export action until it resolves.
        self.guard.changed &= self.pending("events");
        let loading = self.guard.changed || self.guard.query["filter"] != self.guard.filter;
        let latest = num(&self.result("events")["events"][0]["at"]) as i64;
        if latest > self.prefs.read && !loading && self.connected {
            self.prefs.read = latest;
            self.save_prefs();
        }
        let report = self.result("events");
        let events = rows(&report["events"]);
        let mut tools = row().flex_wrap().child(self.muted(self.t(
            "选择事件查看相应时段的流量",
            "Select an event to inspect nearby traffic",
        )));
        if self.connected && !events.is_empty() && !loading {
            let mut query = self.guard.query.clone();
            query["offset"] = json!(0);
            tools = tools.child(self.button(
                "export-events",
                self.t("导出 CSV", "Export CSV"),
                false,
                cx,
                move |this, _, _| this.send(format!("export:{query}")),
            ));
        }
        let page = self.guard.page;
        let mut pager = row().child(self.muted(format!("{} {}", self.t("页", "Page"), page + 1)));
        if page > 0 && !loading {
            pager = pager.child(self.button(
                "events-prev",
                self.t("上一页", "Previous"),
                false,
                cx,
                |this, _, _| {
                    this.guard.page = this.guard.page.saturating_sub(1);
                    this.enter_guard();
                },
            ));
        }
        if report["more"] == true && page < 1000 && !loading {
            pager = pager.child(self.button(
                "events-next",
                self.t("下一页", "Next"),
                false,
                cx,
                |this, _, _| {
                    this.guard.page += 1;
                    this.enter_guard();
                },
            ));
        }
        card = card.child(
            row()
                .justify_between()
                .flex_wrap()
                .child(tools)
                .child(pager),
        );
        let mut list = col().gap_0();
        if loading {
            list = list.child(self.muted(self.t("正在读取事件…", "Reading events…")));
        } else if events.is_empty() {
            list = list.child(self.muted(self.t(
                "所选范围内暂无匹配事件",
                "No matching events in this period",
            )));
        } else {
            let c = self.c;
            for (idx, e) in events.iter().enumerate() {
                let at = num(&e["at"]) as i64;
                let count = num(&e["count"]);
                let mut title = txt(&e["title"]).to_owned();
                if count > 1 {
                    title.push_str(&format!("  × {count}"));
                }
                list = list.child(
                    row()
                        .id(("event", idx))
                        .py_2()
                        .border_t_1()
                        .border_color(c.border)
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.soft))
                        .child(self.muted(timestamp(at)).flex_shrink_0())
                        .child(
                            div()
                                .w(relative(0.3))
                                .text_color(if e["warn"] == true { c.orange } else { c.text })
                                .child(title),
                        )
                        .child(
                            self.muted(self.profile_name(txt(&e["detail"])).to_owned())
                                .min_w_0()
                                .flex_1(),
                        )
                        .child(self.muted("›"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let d = &this.data;
                            let q = event_window(
                                at,
                                num(&d["at"]) as i64,
                                num(&d["retention"]["minutes"]) as i64,
                                d["archive"]["enabled"] == true,
                            );
                            this.open_usage(q, window, cx);
                            cx.notify();
                        })),
                );
            }
        }
        col()
            .gap_3()
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .child(self.page_title(self.t("事件与防护", "Events & Firewall")))
                    .child(self.button(
                        "firewall",
                        self.t("高级防火墙", "Windows Firewall"),
                        false,
                        cx,
                        |this, _, _| this.send("firewall"),
                    )),
            )
            .child(self.protection_summary(cx))
            .child(card.child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn event_filter_rejects_bad_or_reversed_dates() {
        assert!(custom_dates("2026-02-29", "2026-03-01").is_none());
        assert!(custom_dates("2026-02-28", "2026-02-27").is_none());
        assert!(custom_dates("2026-02-28", "2026-02-28").is_some());
    }
    #[test]
    fn recent_or_archived_event_opens_minute_window_otherwise_day() {
        let at = 1_750_000_000_000;
        let now = at + 60 * 86_400_000;
        assert!(event_window(at, now, 30, false)["start_ms"].is_null());
        let query = event_window(at, now, 30, true);
        assert_eq!(num(&query["end_ms"]) - num(&query["start_ms"]), 31 * 60_000);
        assert_eq!(event_window(at, at, 30, false), query);
    }
}
