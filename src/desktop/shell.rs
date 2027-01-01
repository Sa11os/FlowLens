//! Application chrome, frameless Argus titlebar, page routing and keyboard navigation.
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
            "ai" => "M12 2.5l2.1 6.4 6.4 2.1-6.4 2.1-2.1 6.4-2.1-6.4-6.4-2.1 6.4-2.1Z",
            "guard" => "M12 2l8 3v6q0 7-8 11-8-4-8-11V5zM8 12l3 3 5-6",
            "settings" => {
                "M3 6h5m4 0h9M8 4h4v4H8zM3 12h11m4 0h3M14 10h4v4h-4zM3 18h3m4 0h11M6 16h4v4H6z"
            }
            "theme" => "M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z",
            "pin" => "M16 3l5 5-2 2-2-1-4 4 1 4-2 2-3-5-5 5-1-1 5-5-5-3 2-2 4 1 4-4-1-2 2-2Z",
            "search" => "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0m-2 5 6 6",
            "power" => "M12 2v10M18.4 6.6a9 9 0 1 1-12.8 0",
            "export" => "M12 3v12M7 10l5 5 5-5M4 15v5h16v-5",
            "pause" => "M8 5v14m8-14v14",
            "play" => "M7 4v16l13-8z",
            "right" => "M9 5l7 7-7 7",
            "refresh" => "M20 10a8 8 0 1 0-1 7M20 4v6h-6",
            "wmin" => "M5 12h14",
            "wmax" => "M5 5h14v14H5Z",
            "wrestore" => "M8 5h11v11M5 8h11v11H5Z",
            "wclose" => "M6 6L18 18M18 6L6 18",
            _ => return Ok(None),
        };
        let stroke = if path == "pause" { "2.8" } else { "1.8" };
        Ok(Some(Cow::Owned(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}" fill="none" stroke="black" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/></svg>"#).into_bytes())))
    }
}

const TABS: [(Page, &str, &str, &str); 7] = [
    (Page::Live, "live", "流量总览", "Overview"),
    (Page::Apps, "apps", "应用与连接", "Apps & IPs"),
    (Page::Map, "map", "访问地图", "World Map"),
    (Page::Usage, "usage", "用量分析", "Usage"),
    (Page::Ai, "ai", "AI 分析", "AI Analysis"),
    (Page::Guard, "guard", "事件与防护", "Events & Firewall"),
    (Page::Prefs, "settings", "设置与诊断", "Settings"),
];

fn dot(color: Rgba) -> Div {
    div().size(px(6.)).rounded_full().bg(color).flex_shrink_0()
}

fn bar_clock(ts: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

impl Desktop {
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let compact = window.viewport_size().width < px(980.);

        // Row 1: Argus frameless 38px titlebar
        let brand = row()
            .id("drag-left")
            .flex_1()
            .h_full()
            .min_w_0()
            .pl(px(14.))
            .gap(px(8.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                row()
                    .size(px(18.))
                    .rounded_full()
                    .justify_center()
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(rgb(0x2393f1), 0.),
                        linear_color_stop(rgb(0x2353f1), 1.),
                    ))
                    .flex_shrink_0()
                    .child(svg().path("wave").size(px(14.)).text_color(rgb(0xffffff))),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.))
                    .text_color(c.text)
                    .child("FlowLens"),
            );

        let quick_state = self.ensure_input(
            "quick-search",
            "",
            self.t(
                "搜索应用、PID、国家或远端 IP",
                "Search app, PID, country, or IP",
            ),
            false,
            window,
            cx,
        );
        let quick = row()
            .w(if compact { px(240.) } else { px(360.) })
            .h(px(28.))
            .px(px(10.))
            .gap(px(7.))
            .rounded(px(6.))
            .bg(c.control)
            .border_1()
            .border_color(c.border)
            .flex_shrink_0()
            .child(
                svg()
                    .path("search")
                    .size(px(13.))
                    .text_color(c.muted)
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&quick_state).appearance(false).small()),
            )
            .when(!compact, |d| {
                d.child(
                    div()
                        .px(px(5.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c.border)
                        .text_size(px(10.))
                        .text_color(c.faint)
                        .flex_shrink_0()
                        .child("Ctrl+F"),
                )
            });

        let win_btn = |id: &'static str, icon_name: &'static str, area: WindowControlArea| {
            row()
                .id(id)
                .w(px(44.))
                .h_full()
                .justify_center()
                .cursor_pointer()
                .flex_shrink_0()
                .text_color(c.muted)
                .hover(move |s| s.bg(c.hover_strong).text_color(c.text))
                .window_control_area(area)
                .child(svg().path(icon_name).size(px(12.)).text_color(c.muted))
        };

        let is_max = window.is_maximized();
        let right = row()
            .flex_1()
            .h_full()
            .gap_0()
            .justify_end()
            .child(
                div()
                    .id("drag-right")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                row()
                    .id("pin")
                    .w(px(44.))
                    .h_full()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .hover(move |s| s.bg(c.hover_strong))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.toggle_pin();
                        cx.notify();
                    }))
                    .child(svg().path("pin").size(px(12.)).text_color(if self.pinned {
                        c.accent
                    } else {
                        c.muted
                    })),
            )
            .child(win_btn("win-min", "wmin", WindowControlArea::Min))
            .child(win_btn(
                "win-max",
                if is_max { "wrestore" } else { "wmax" },
                WindowControlArea::Max,
            ))
            .child(
                row()
                    .id("win-close")
                    .group("win-close")
                    .w(px(44.))
                    .h_full()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .hover(|s| s.bg(rgb(0xc42b1c)))
                    .window_control_area(WindowControlArea::Close)
                    .child(
                        svg()
                            .path("wclose")
                            .size(px(12.))
                            .text_color(c.muted)
                            .group_hover("win-close", |s| s.text_color(rgb(0xffffff))),
                    ),
            );

        let titlebar = row()
            .h(px(38.))
            .gap(px(10.))
            .justify_between()
            .child(brand)
            .child(quick)
            .child(right);

        // Row 2: Argus 36px compact tab strip (text-only tabs + centered bottom accent bar)
        let mut nav = row().h_full().gap(px(2.)).flex_1().min_w_0();
        for (page, icon, zh, en) in TABS {
            let current = self.page == page;
            let badge = match page {
                Page::Guard => Some(c.tx).filter(|_| {
                    rows(&self.data["alerts"])
                        .iter()
                        .any(|alert| alert["at"].as_i64().unwrap_or_default() > self.prefs.read)
                }),
                Page::Prefs => Some(c.accent).filter(|_| !self.update["release"].is_null()),
                _ => None,
            };
            nav = nav.child(
                row()
                    .id(icon)
                    .relative()
                    .h_full()
                    .justify_center()
                    .cursor_pointer()
                    .flex_shrink_0()
                    .px(if compact { px(8.) } else { px(11.) })
                    .text_size(px(13.))
                    .text_color(if current { c.text } else { c.muted })
                    .font_weight(if current {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .whitespace_nowrap()
                    .when(!current, |d| d.hover(move |s| s.text_color(c.text)))
                    .child(self.t(zh, en))
                    .when_some(badge, |d, color| {
                        d.child(div().absolute().right(px(4.)).top(px(8.)).child(dot(color)))
                    })
                    .when(current, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(px(2.))
                                .w(px(18.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(c.accent),
                        )
                    })
                    .on_click(cx.listener(move |ui, _, window, cx| ui.go(page, window, cx))),
            );
        }

        let status_label = match (self.connected, txt(&self.data["mode"])) {
            (false, _) if self.connection == "stopped" => self.t("服务已停止", "Stopped"),
            (false, _) if self.connection == "missing" => self.t("服务待安装", "Not Installed"),
            (false, _) => self.t("正在重连", "Connecting"),
            (true, "service") => self.t("服务运行中", "Running"),
            (true, "smoke") => self.t("隔离自检", "Smoke Test"),
            _ => self.t("开发后台进程", "Portable"),
        };
        let status_color = if self.connected {
            c.green
        } else if self.connection == "stopped" || self.connection == "missing" {
            c.orange
        } else {
            c.muted
        };

        let actions = row()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                row()
                    .id("theme")
                    .size(px(28.))
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.hover_strong))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.prefs.theme = if ui.c.dark { "light" } else { "dark" }.into();
                        ui.save_prefs();
                        cx.notify();
                    }))
                    .child(svg().path("theme").size(px(15.)).text_color(c.muted)),
            )
            .child(
                row()
                    .id("status")
                    .h(px(26.))
                    .px(px(9.))
                    .gap(px(7.))
                    .rounded(px(6.))
                    .bg(c.control)
                    .border_1()
                    .border_color(c.border)
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(status_color)
                    .hover(move |s| s.bg(c.hover_strong).border_color(c.border_strong))
                    .child(dot(status_color))
                    .child(status_label)
                    .on_click(cx.listener(|ui, _, window, cx| {
                        ui.settings_ui.section = settings::Section::Service;
                        ui.go(Page::Prefs, window, cx);
                    })),
            );

        let tabbar = row()
            .h(px(36.))
            .px(px(14.))
            .justify_between()
            .gap(px(10.))
            .child(nav)
            .child(actions);

        col()
            .gap_0()
            .flex_shrink_0()
            .bg(c.bg)
            .border_b_1()
            .border_color(c.border)
            .child(titlebar)
            .child(tabbar)
    }

    fn footer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let c = self.c;
        let compact = window.viewport_size().width < px(980.);
        let sep = || {
            div()
                .w(px(1.))
                .h(px(12.))
                .bg(c.border_strong)
                .flex_shrink_0()
        };
        let apps_n = rows(&self.data["apps"]).len();
        let hosts_n = rows(&self.data["hosts"]).len();
        let conns_n = rows(&self.data["connections"]).len();
        let saved_at = num(&self.data["saved"]) as i64;
        let saved_text = if self.data["storage_error"].is_string() {
            txt(&self.data["storage_error"]).to_owned()
        } else if saved_at > 0 {
            if self.en {
                format!("Saved {}", bar_clock(saved_at))
            } else {
                format!("已保存至 {}", bar_clock(saved_at))
            }
        } else {
            self.t("等待保存", "Unsaved").to_owned()
        };
        let frozen = self.overview.frozen();
        let (mode_text, mode_color) = if !self.connected {
            (self.t("离线", "Offline"), c.muted)
        } else if frozen {
            (self.t("● 图表已冻结", "● Paused"), c.orange)
        } else {
            (self.t("● 每 1 秒刷新", "● 1s refresh"), c.green)
        };

        let left = row()
            .gap(px(10.))
            .min_w_0()
            .flex_1()
            .child(
                row()
                    .id("version")
                    .gap(px(5.))
                    .px(px(6.))
                    .h(px(20.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(if !self.update["release"].is_null() {
                        c.accent
                    } else {
                        c.muted
                    })
                    .hover(move |s| s.bg(c.hover_strong).text_color(c.text))
                    .child(concat!("FlowLens v", env!("CARGO_PKG_VERSION")))
                    .when(!self.update["release"].is_null(), |d| {
                        d.child(dot(c.accent))
                    })
                    .on_click(cx.listener(|ui, _, window, cx| {
                        ui.open_updates(window, cx);
                        if ui.update["status"] == "idle" {
                            ui.send("update:check");
                        }
                    })),
            )
            .child(sep())
            .child(
                div()
                    .text_color(c.muted)
                    .whitespace_nowrap()
                    .child(if self.en {
                        format!("Apps {apps_n}")
                    } else {
                        format!("应用 {apps_n}")
                    }),
            )
            .child(
                div()
                    .text_color(c.muted)
                    .whitespace_nowrap()
                    .child(if self.en {
                        format!("IPs {hosts_n}")
                    } else {
                        format!("远端 IP {hosts_n}")
                    }),
            )
            .when(!compact, |d| {
                d.child(
                    div()
                        .text_color(c.muted)
                        .whitespace_nowrap()
                        .child(if self.en {
                            format!("TCP {conns_n}")
                        } else {
                            format!("TCP 连接 {conns_n}")
                        }),
                )
                .child(sep())
                .child(
                    div()
                        .truncate()
                        .text_color(if self.data["storage_error"].is_string() {
                            c.red
                        } else {
                            c.muted
                        })
                        .child(saved_text),
                )
            });

        let right = row()
            .gap(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .px(px(7.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(c.control)
                    .border_1()
                    .border_color(c.border)
                    .text_size(px(11.))
                    .text_color(mode_color)
                    .child(mode_text),
            )
            .child(
                row()
                    .id("sb-pause")
                    .size(px(22.))
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.hover_strong))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.toggle_freeze();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if frozen { "play" } else { "pause" })
                            .size(px(12.))
                            .text_color(if frozen { c.accent } else { c.muted }),
                    ),
            );

        row()
            .flex_shrink_0()
            .h(px(26.))
            .px(px(12.))
            .justify_between()
            .bg(c.bg)
            .border_t_1()
            .border_color(c.border)
            .text_size(px(11.5))
            .child(left)
            .child(right)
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
            .text_size(px(13.))
            .font_family("Microsoft YaHei UI")
            // Keep `track_focus` off `root` (and out of `header`): on Windows, `track_focus`
            // calls `window.prevent_default()` on `MouseDownEvent`, which causes GPUI's
            // `WM_NCLBUTTONDOWN` handler to swallow `WindowControlArea::{Drag,Min,Max,Close}`.
            .capture_key_down(cx.listener(Self::on_key))
            .child(header);
        if self.update_notice {
            let version = txt(&self.update["release"]["version"]);
            root = root.child(
                row()
                    .px(px(16.))
                    .py(px(7.))
                    .bg(c.soft)
                    .border_b_1()
                    .border_color(c.border)
                    .flex_shrink_0()
                    .child(
                        svg()
                            .path("refresh")
                            .size(px(14.))
                            .text_color(c.accent)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(12.5))
                            .child(format!(
                                "{}  v{version}",
                                self.t("发现新版本", "Update available")
                            )),
                    )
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
        let mut inner = col()
            .gap_3()
            .w_full()
            .max_w(px(1560.))
            .mx_auto()
            .px(px(16.))
            .py(px(12.));
        if !self.offline.is_empty() {
            inner = inner.child(
                self.warning_banner(self.offline.clone())
                    .child(self.button(
                        "refresh-offline",
                        self.t("重新连接", "Reconnect"),
                        false,
                        cx,
                        |ui, _, _| ui.send("refresh"),
                    ))
                    .child(self.link_button(
                        "offline-diag",
                        self.t("服务诊断", "Diagnostics"),
                        cx,
                        |ui, w, cx| {
                            ui.settings_ui.section = settings::Section::Service;
                            ui.go(Page::Prefs, w, cx);
                        },
                    )),
            );
        }
        root = root
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .child(
                        div()
                            .id("workspace")
                            .size_full()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .child(inner.child(content.w_full())),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .child(self.footer(window, cx));
        if let Some((text, _)) = &self.notification {
            root = root.child(
                row()
                    .absolute()
                    .bottom(px(38.))
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(
                        div()
                            .id("toast")
                            .cursor_pointer()
                            .max_w(px(700.))
                            .px(px(16.))
                            .py(px(9.))
                            .rounded(px(7.))
                            .shadow_lg()
                            .bg(c.card_solid)
                            .border_1()
                            .border_color(c.border_strong)
                            .text_color(c.text)
                            .text_size(px(12.5))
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
                    .bg(rgba(0x0000006b))
                    .child(
                        col()
                            .w(px(448.))
                            .shadow_xl()
                            .p(px(18.))
                            .gap_4()
                            .rounded(px(8.))
                            .bg(c.card_solid)
                            .border_1()
                            .border_color(c.border_strong)
                            .child(self.title(self.t("确认操作", "Confirm action")))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(c.muted)
                                    .child(text.clone()),
                            )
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
