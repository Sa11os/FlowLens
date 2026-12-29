//! Application chrome, page routing and keyboard navigation.
use super::*;
use gpui_component::scroll::Scrollbar;
use std::borrow::Cow;

pub(super) struct Icons;
impl AssetSource for Icons {
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![])
    }
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let d = match path {
            "wave" => "M2 13C8 14 8 7 14 11S20 13 22 10",
            "live" => "M2 12h5l3-9 4 18 3-9h5",
            "apps" => "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
            "map" => "M22 12A10 10 0 1 1 2 12a10 10 0 1 1 20 0M2 12h20M12 2q-9 10 0 20q9-10 0-20",
            "usage" => "M4 3v17h17M9 15v-5m5 5V4m5 11V8",
            "ai" => "M10 3c1 7 2 8 9 9-7 1-8 2-9 9-1-7-2-8-9-9 7-1 8-2 9-9zM19 2v6m-3-3h6",
            "guard" => "M12 2l8 3v6q0 7-8 11-8-4-8-11V5zM8 12l3 3 5-6",
            "settings" => {
                "M3 6h5m4 0h9M8 4h4v4H8zM3 12h11m4 0h3M14 10h4v4h-4zM3 18h3m4 0h11M6 16h4v4H6z"
            }
            "theme" => "M22 12A10 10 0 1 1 2 12a10 10 0 1 1 20 0M12 2v20M15 4v16M18 5v14",
            "pin" => "M15 3l6 6-2 1-5 4-1 5-8-8 5-1 4-5zM9 15l-6 6",
            _ => return Ok(None),
        };
        Ok(Some(Cow::Owned(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="black" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"/></svg>"#).into_bytes())))
    }
}

const TABS: [(Page, &str, &str, &str); 7] = [
    (Page::Live, "live", "流量总览", "Overview"),
    (Page::Apps, "apps", "应用与连接", "Apps"),
    (Page::Map, "map", "访问地图", "Map"),
    (Page::Usage, "usage", "用量分析", "Usage"),
    (Page::Ai, "ai", "AI 分析", "AI analysis"),
    (Page::Guard, "guard", "事件与防护", "Protection"),
    (Page::Prefs, "settings", "设置与诊断", "Settings"),
];
fn dot(color: Rgba) -> Div {
    div().size(px(7.)).rounded_full().bg(color).flex_shrink_0()
}
impl Desktop {
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let compact = window.viewport_size().width < px(975.);
        let brand = row()
            .gap_3()
            .child(
                row()
                    .size(px(30.))
                    .rounded_full()
                    .justify_center()
                    .bg(rgb(0x236cef))
                    .child(svg().path("wave").size(px(24.)).text_color(rgb(0xffffff))),
            )
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(21.))
                    .child("FlowLens"),
            );
        let quick = self.input(
            "quick-search",
            "",
            self.t(
                "搜索应用、PID、国家或远端 IP",
                "Search apps, PIDs, countries or IPs",
            ),
            false,
            window,
            cx,
        );
        let status = match (self.connected, txt(&self.data["mode"])) {
            (false, _) if self.connection == "stopped" => self.t("已停止", "Stopped"),
            (false, _) => self.t("连接中", "Connecting"),
            (true, "service") => self.t("服务已连接", "Connected"),
            (true, "smoke") => self.t("隔离自检", "Test mode"),
            _ => self.t("独立采集", "Portable"),
        };
        let controls = row()
            .gap_2()
            .child(
                row()
                    .id("status")
                    .cursor_pointer()
                    .px_2()
                    .h_8()
                    .rounded_md()
                    .hover(move |v| v.bg(c.soft))
                    .child(dot(if self.connected { c.green } else { c.orange }))
                    .child(status)
                    .on_click(cx.listener(|ui, _, window, cx| {
                        ui.settings_ui.section = settings::Section::Service;
                        ui.go(Page::Prefs, window, cx);
                    })),
            )
            .child(
                self.button(
                    "pin",
                    if self.pinned {
                        self.t("取消置顶", "Unpin")
                    } else {
                        self.t("置顶", "Pin")
                    },
                    self.pinned,
                    cx,
                    |ui, _, _| ui.toggle_pin(),
                )
                .child(svg().path("pin").size_4().text_color(if self.pinned {
                    c.card
                } else {
                    c.text
                })),
            )
            .child(
                self.button(
                    "theme",
                    if c.dark {
                        self.t("浅色", "Light")
                    } else {
                        self.t("深色", "Dark")
                    },
                    false,
                    cx,
                    |ui, _, _| {
                        ui.prefs.theme = if ui.c.dark { "light" } else { "dark" }.into();
                        ui.save_prefs();
                    },
                )
                .child(svg().path("theme").size_4().text_color(c.text)),
            );
        let top = row()
            .h(px(60.))
            .px_5()
            .justify_between()
            .child(brand)
            .child(
                row()
                    .w(if compact { px(300.) } else { px(396.) })
                    .child(quick)
                    .child(self.muted("Ctrl+F")),
            )
            .child(controls);
        let mut nav = row().h(px(43.)).gap_1().px_3();
        for (page, icon, zh, en) in TABS {
            let current = self.page == page;
            let badge = match page {
                Page::Guard => rows(&self.data["alerts"])
                    .iter()
                    .any(|alert| alert["at"].as_i64().unwrap_or_default() > self.prefs.read),
                Page::Prefs => !self.update["release"].is_null(),
                _ => false,
            };
            let fg = if current { c.accent } else { c.muted };
            nav = nav.child(
                row()
                    .id(icon)
                    .h_full()
                    .justify_center()
                    .cursor_pointer()
                    .px(if compact { px(9.) } else { px(15.) })
                    .border_b_2()
                    .border_color(if current { c.accent } else { c.card })
                    .text_color(fg)
                    .font_weight(if current {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .hover(move |d| d.bg(c.soft).text_color(c.accent))
                    .when(!compact, |d| {
                        d.child(svg().path(icon).size(px(17.)).text_color(fg))
                    })
                    .child(self.t(zh, en))
                    .when(badge, |d| d.child(dot(c.red)))
                    .on_click(cx.listener(move |ui, _, window, cx| ui.go(page, window, cx))),
            );
        }
        col()
            .gap_0()
            .flex_shrink_0()
            .bg(c.card)
            .border_b_1()
            .border_color(c.border)
            .child(top)
            .child(nav)
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let saved = timestamp(num(&self.data["saved"]) as i64);
        let message = if self.data["storage_error"].is_string() {
            txt(&self.data["storage_error"]).to_owned()
        } else if self.connected {
            format!(
                "{}  {}     ·     {}  {}",
                self.t("最近写入", "Last saved"),
                saved,
                self.t("数据库", "Storage"),
                bytes(num(&self.data["db_bytes"]))
            )
        } else {
            self.offline.clone()
        };
        row()
            .flex_shrink_0()
            .h(px(32.))
            .px_5()
            .bg(c.card)
            .border_t_1()
            .border_color(c.border)
            .text_size(px(12.))
            .text_color(c.muted)
            .child(
                row()
                    .id("version")
                    .cursor_pointer()
                    .text_color(c.accent)
                    .child(concat!("FlowLens  v", env!("CARGO_PKG_VERSION")))
                    .when(!self.update["release"].is_null(), |d| d.child(dot(c.red)))
                    .on_click(cx.listener(|ui, _, window, cx| {
                        ui.open_updates(window, cx);
                        if ui.update["status"] == "idle" {
                            ui.send("update:check");
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .truncate()
                    .when(self.data["storage_error"].is_string(), |d| {
                        d.text_color(c.red)
                    })
                    .child(message),
            )
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.confirmation.is_some() {
            if key.key == "escape" {
                self.confirmation = None;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if key.modifiers.control && key.key == "f" {
            let input = match self.page {
                Page::Usage => self.inputs.get("usage-filter").map(|f| &f.state),
                Page::Guard => self.inputs.get("event-search").map(|f| &f.state),
                Page::Apps => self.inputs.get("app-search").map(|f| &f.state),
                Page::Ai => self.assistant_ui.question.as_ref(),
                _ => None,
            }
            .or_else(|| self.inputs.get("quick-search").map(|f| &f.state));
            if let Some(field) = input {
                field.update(cx, |state, cx| state.focus(window, cx));
            }
            cx.stop_propagation();
        }
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.c;
        let header = self.header(window, cx);
        let content = match self.page {
            Page::Live => self.overview_page(window, cx),
            Page::Apps => self.apps_page(window, cx),
            Page::Map => self.map_page(window, cx),
            Page::Usage => self.usage_page(window, cx),
            Page::Ai => self.ai_page(window, cx),
            Page::Guard => self.guard_page(window, cx),
            Page::Prefs => self.settings_page(window, cx),
        };
        if self.page == Page::Prefs && self.settings_ui.section == settings::Section::Update {
            self.update_notice = false;
        }
        let mut root = col()
            .relative()
            .size_full()
            .overflow_hidden()
            .gap_0()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(14.))
            .font_family("Microsoft YaHei UI")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .child(header);
        if self.update_notice {
            let version = txt(&self.update["release"]["version"]);
            root = root.child(
                row()
                    .px_5()
                    .py_2()
                    .bg(c.soft)
                    .flex_shrink_0()
                    .child(format!(
                        "{}  v{version}",
                        self.t("发现新版本", "Update available")
                    ))
                    .child(div().flex_1())
                    .child(self.button(
                        "view-update",
                        self.t("查看更新", "View update"),
                        true,
                        cx,
                        |ui, w, cx| ui.open_updates(w, cx),
                    ))
                    .child(self.button(
                        "later",
                        self.t("稍后", "Later"),
                        false,
                        cx,
                        |ui, _, _| ui.update_notice = false,
                    )),
            );
        }
        if !self.offline.is_empty() {
            root = root.child(
                row()
                    .px_5()
                    .py_2()
                    .bg(c.soft)
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .text_color(c.orange)
                            .child(self.offline.clone()),
                    )
                    .child(self.button(
                        "refresh-offline",
                        self.t("重试", "Retry"),
                        false,
                        cx,
                        |ui, _, _| ui.send("refresh"),
                    )),
            );
        }
        root = root
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("workspace")
                            .size_full()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .child(div().w_full().p_4().child(content.w_full())),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .child(self.footer(cx));
        if let Some((text, _)) = &self.notification {
            root = root.child(
                row()
                    .absolute()
                    .bottom(px(48.))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(
                        div()
                            .id("toast")
                            .cursor_pointer()
                            .max_w(px(700.))
                            .p_3()
                            .rounded_lg()
                            .shadow_md()
                            .bg(c.text)
                            .text_color(c.bg)
                            .child(text.clone())
                            .on_click(cx.listener(|ui, _, _, cx| {
                                ui.notification = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        if let Some((text, _)) = &self.confirmation {
            root = root.child(
                row()
                    .id("confirmation")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .justify_center()
                    .bg(rgba(0x08182f70))
                    .child(
                        self.card()
                            .w(px(448.))
                            .shadow_xl()
                            .p_6()
                            .gap_5()
                            .child(self.title(self.t("确认操作", "Confirm action")))
                            .child(text.clone())
                            .child(
                                row()
                                    .justify_end()
                                    .child(self.button(
                                        "cancel",
                                        self.t("取消", "Cancel"),
                                        false,
                                        cx,
                                        |ui, _, _| ui.confirmation = None,
                                    ))
                                    .child(self.button(
                                        "confirm",
                                        self.t("确认", "Confirm"),
                                        true,
                                        cx,
                                        |ui, _, _| {
                                            if let Some((_, cmd)) = ui.confirmation.take() {
                                                ui.send(cmd);
                                            }
                                        },
                                    )),
                            ),
                    ),
            );
        }
        root
    }
}
