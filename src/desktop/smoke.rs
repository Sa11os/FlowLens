//! Exercise the same GPUI tree and IPC workers as a visible launch. Hidden
//! Win32 windows may receive no WM_PAINT, so explicitly run layout and paint.
use super::*;
use anyhow::ensure;
use settings::Section;

impl Desktop {
    pub(super) fn start_smoke(
        &mut self,
        reopening: bool,
        outcome: Rc<RefCell<anyhow::Result<()>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |view, cx| {
            let result = exercise(&view, reopening, cx).await;
            outcome.replace(result).ok();
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
    fn smoke_step(
        &mut self,
        stage: usize,
        reopening: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<bool> {
        let sections = [
            Section::Display,
            Section::Geo,
            Section::Startup,
            Section::Data,
            Section::Service,
            Section::Ai,
            Section::Update,
        ];
        match stage {
            0 => {
                ensure!(
                    (window.viewport_size().width - px(1190.)).abs() <= px(3.)
                        && (window.viewport_size().height - px(790.)).abs() <= px(3.),
                    "GPUI 视口异常: {:?}",
                    window.viewport_size()
                );
                if self.samples.len() < 3 || num(&self.data["saved"]) == 0 {
                    return Ok(false);
                }
                ensure!(self.data["storage_error"].is_null(), "SQLite 写入异常");
                ensure!(
                    self.samples
                        .windows(2)
                        .all(|p| num(&p[0]["seq"]) < num(&p[1]["seq"])),
                    "重复采样"
                );
                ensure!(self.prefs.auto_update != reopening, "自动更新偏好读取失败");
                if reopening {
                    let from = num(&self.data["away"]["from"]);
                    let to = num(&self.data["away"]["to"]);
                    ensure!(
                        from > 0 && to >= from + 5000 && num(&self.data["saved"]) > from,
                        "关窗统计或落盘异常"
                    );
                    for at in [from, to] {
                        ensure!(
                            self.samples.iter().any(|sample| num(&sample["at"]) == at),
                            "增量回填边界缺失"
                        );
                    }
                    ensure!(
                        self.samples
                            .iter()
                            .filter(|sample| (from + 1..=to).contains(&num(&sample["at"])))
                            .count()
                            >= 5,
                        "关窗期间采样缺失"
                    );
                }
                self.overview.seconds = 300;
                self.overview.adapter = txt(&self.data["links"][0]["id"]).into();
                self.toggle_freeze();
                ensure!(self.overview.frozen(), "冻结失败");
            }
            1 => {
                self.toggle_freeze();
                ensure!(!self.overview.frozen(), "恢复失败");
                self.overview.adapter.clear();
                self.overview.period = 365;
            }
            2 | 3 => {
                if self.pending("home") {
                    return Ok(false);
                }
                ensure!(
                    !rows(&self.result("home")["buckets"]).is_empty(),
                    "首页历史查询异常"
                );
                self.overview.period = if stage == 2 { 7 } else { 0 };
            }
            4 => {
                self.set_value("quick-search", "flowlens", window, cx);
            }
            5 => {
                ensure!(
                    self.page == Page::Apps && self.value("app-search", cx) == "flowlens",
                    "全局搜索联动失败"
                );
                self.set_value("quick-search", "", window, cx);
                self.set_apps_mode("hosts");
            }
            6 => {
                self.set_apps_mode("sockets");
                self.set_value("app-search", "no-match-55331", window, cx);
            }
            7 => {
                ensure!(
                    self.value("app-search", cx) == "no-match-55331",
                    "搜索输入异常"
                );
                self.go(Page::Map, window, cx);
            }
            8 => self.go(Page::Usage, window, cx),
            9 | 10 => {
                if self.pending("usage") {
                    return Ok(false);
                }
                let report = self.result("usage");
                ensure!(
                    !rows(&report["buckets"]).is_empty() && report["total"]["rx"].is_number(),
                    "历史查询异常"
                );
                if stage == 9 {
                    self.open_usage(
                        analytics::period(30, num(&self.data["at"]) as i64),
                        window,
                        cx,
                    );
                } else {
                    ensure!(report["granularity"] == "day", "历史粒度异常");
                    self.go(Page::Ai, window, cx);
                }
            }
            11 => {
                let end = num(&self.data["at"]) as i64;
                self.open_ai(end - 3_600_000, end, window, cx);
            }
            12 => {
                ensure!(
                    !self.value("ai-from", cx).is_empty() && !self.value("ai-to", cx).is_empty(),
                    "AI 时间字段缺失"
                );
                self.go(Page::Guard, window, cx);
            }
            13 => {
                if self.pending("events") {
                    return Ok(false);
                }
                ensure!(self.result("events")["events"].is_array(), "事件查询失败");
                self.go(Page::Prefs, window, cx);
            }
            14..=20 => self.settings_ui.section = sections[stage - 14],
            21 => {
                ensure!(
                    self.inputs.contains_key("ai-key") && self.inputs.contains_key("upload-limit"),
                    "设置表单缺失"
                );
                ensure!(
                    self.update["status"] == "idle" && self.geo_status["mode"] == "local",
                    "隔离状态异常"
                );
                self.go(Page::Live, window, cx);
                window.resize(size(px(830.), px(600.)));
                self.prefs.auto_update = false;
                self.prefs.lang = if reopening { "zh" } else { "en" }.into();
                self.prefs.theme = if reopening { "light" } else { "dark" }.into();
                self.save_prefs();
            }
            22 => {
                if self.saved_prefs.auto_update || self.saved_prefs.theme != self.prefs.theme {
                    return Ok(false);
                }
                ensure!(
                    self.c.dark != reopening && self.en != reopening,
                    "显示偏好应用失败"
                );
                ensure!(
                    (window.viewport_size().width - px(830.)).abs() <= px(3.)
                        && (window.viewport_size().height - px(600.)).abs() <= px(3.),
                    "最小视口异常: {:?}",
                    window.viewport_size()
                );
                self.open_updates(window, cx);
            }
            23 => {
                ensure!(
                    self.page == Page::Prefs && self.settings_ui.section == Section::Update,
                    "更新入口异常"
                );
                self.go(Page::Apps, window, cx);
            }
            24 => self.go(Page::Map, window, cx),
            25 => self.go(Page::Usage, window, cx),
            26 => self.go(Page::Ai, window, cx),
            27 => self.go(Page::Guard, window, cx),
            _ => {
                println!(
                    "PASS GPUI seven pages, 7 settings sections, global search, queries, preferences, samples={}, replay={reopening}, viewports=1190x790 and {:?}",
                    self.samples.len(),
                    window.viewport_size()
                );
            }
        }
        cx.notify();
        Ok(true)
    }
}

async fn exercise(
    view: &WeakEntity<Desktop>,
    reopening: bool,
    cx: &mut AsyncWindowContext,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(45);
    for stage in 0..=28 {
        loop {
            Timer::after(Duration::from_millis(55)).await;
            ensure!(Instant::now() < deadline, "GPUI 自检在第 {stage} 步超时");
            if view.update_in(cx, |ui, window, cx| {
                ui.smoke_step(stage, reopening, window, cx)
            })?? {
                break;
            }
        }
        cx.update(|window, cx| window.draw(cx).clear())?;
    }
    Ok(())
}
