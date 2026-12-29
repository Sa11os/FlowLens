//! The UI thread owns the view state. Pipe calls and CSV exports stay on their
//! existing workers. A response can only replace the latest query for its view.
use super::*;
use gpui_component::{Theme, ThemeMode};

#[derive(Default)]
pub(super) struct Queries {
    next: u64,
    pending: HashMap<&'static str, (u64, Value)>,
    results: HashMap<&'static str, Value>,
    requested: HashMap<&'static str, Value>,
}
impl Queries {
    fn start(&mut self, key: &'static str, q: &Value) -> Option<u64> {
        if self.pending.get(key).is_some_and(|(_, old)| old == q) {
            return None;
        }
        if self.requested.get(key) != Some(q) {
            self.results.remove(key);
            self.requested.insert(key, q.clone());
        }
        self.next += 1;
        self.pending.insert(key, (self.next, q.clone()));
        Some(self.next)
    }
    fn finish(&mut self, id: u64) -> Option<&'static str> {
        let key = self
            .pending
            .iter()
            .find_map(|(&key, (n, _))| (*n == id).then_some(key))?;
        self.pending.remove(key);
        Some(key)
    }
    fn clear(&mut self) {
        self.results.clear();
        self.requested.clear();
        self.pending.clear();
    }
}

fn append_samples(buffer: &mut Vec<Value>, delta: Value, at: u64) {
    if let Value::Array(points) = delta {
        for point in points {
            if let Some(last) = buffer.last() {
                if num(&point["seq"]) <= num(&last["seq"]) {
                    continue;
                }
                if num(&point["at"]) <= num(&last["at"]) {
                    buffer.clear();
                }
            }
            buffer.push(point);
        }
    }
    let start = buffer.partition_point(|p| num(&p["at"]) < at.saturating_sub(905_000));
    buffer.drain(..start.max(buffer.len().saturating_sub(920)));
}

impl Desktop {
    pub(super) fn apply_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        self.en = match self.prefs.lang.as_str() {
            "zh" => false,
            "en" => true,
            _ => unsafe { GetUserDefaultUILanguage() & 0x3ff != 4 },
        };
        gpui_component::set_locale(if self.en { "en" } else { "zh-CN" });
        if let Some(tray) = &self.services.tray {
            tray.set_english(self.en);
        }
        let dark = match self.prefs.theme.as_str() {
            "dark" => true,
            "light" => false,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        self.c = Colors::new(dark);
        crate::apply_titlebar_theme(self.hwnd, dark);
        let mode = if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        if Theme::global(cx).mode != mode {
            Theme::change(mode, Some(window), cx);
        }
        self.schedule.set_enabled(
            !self.services.smoke && self.prefs.auto_update,
            Instant::now(),
        );
        if !self.prefs.auto_update {
            self.update_notice = false;
        }
        if self.schedule.take_due(Instant::now()) {
            self.services.updater.check();
        }
        cx.notify();
    }
    pub(super) fn save_prefs(&mut self) {
        if let Err(err) = self.enqueue(format!("prefs:{}", json!(self.prefs))) {
            self.prefs = self.saved_prefs.clone();
            self.toast(err);
        }
    }
    fn enqueue(&self, cmd: String) -> Result<(), String> {
        self.services.tx.try_send(Command::Ui(cmd)).map_err(|_| {
            self.t("操作队列已满，请稍后重试", "Busy, please retry")
                .to_owned()
        })
    }
    pub(super) fn query(&mut self, key: &'static str, mut query: Value) {
        let Some(id) = self.queries.start(key, &query) else {
            return;
        };
        query["id"] = json!(id);
        if let Err(e) = self.enqueue(format!("query:{query}")) {
            self.queries.finish(id);
            self.queries.results.remove(key);
            self.toast(e);
        }
    }
    pub(super) fn result(&self, key: &str) -> &Value {
        self.queries.results.get(key).unwrap_or(&Value::Null)
    }
    pub(super) fn pending(&self, key: &str) -> bool {
        self.queries.pending.contains_key(key)
    }
    pub(super) fn send(&mut self, cmd: impl Into<String>) {
        if let Err(error) = self.dispatch(cmd.into()) {
            self.toast(format!("{error:#}"));
        }
    }
    fn dispatch(&mut self, cmd: String) -> anyhow::Result<()> {
        let geo = &self.services.geoip;
        let ai = &self.services.ai;
        let updater = &self.services.updater;
        match cmd.as_str() {
            "ready" | "refresh" | "details:on" | "details:off" => {
                self.enqueue(cmd).map_err(anyhow::Error::msg)?
            }
            "ai:config" => ai.emit_config(),
            "ai:state" => ai.emit_state(),
            "ai:cancel" => ai.cancel(),
            "geoip:status" => geo.emit_status(),
            "update:state" => updater.emit_current(),
            s if s.starts_with("geoip:lookup:") => {
                let ips: Vec<String> = serde_json::from_str(&s["geoip:lookup:".len()..])?;
                self.merge_geo(json!(geo.resolve_many(ips.iter().take(256))));
            }
            // The hidden test client can query its isolated collector and save
            // local preferences. It never launches helpers or network operations.
            _ if self.services.smoke => {}
            "geoip:download:city" => geo.download_db("city")?,
            "geoip:download:country" => geo.download_db("country")?,
            "geoip:cancel" => geo.cancel_download(),
            "geoip:clear-db" => {
                geo.clear_db()?;
                self.toast(self.t("已移除离线 GeoIP 数据库", "Offline database removed"));
            }
            "geoip:clear-cache" => {
                geo.clear_cache()?;
                self.toast(self.t("已清空 GeoIP 本地缓存", "GeoIP cache cleared"));
            }
            "geoip:online:true" | "geoip:online:false" => geo.set_online(cmd.ends_with("true"))?,
            "geoip:pick" | "archive:pick" => {
                let output = self.services.output.clone();
                let manager = geo.clone();
                std::thread::spawn(move || {
                    let result = if cmd == "geoip:pick" {
                        geoip::pick_mmdb_file().and_then(|file| {
                            file.map(|path| {
                                manager.select_db(path)?;
                                Ok(Message::Toast("已加载离线 GeoIP 数据库".to_owned()))
                            })
                            .transpose()
                        })
                    } else {
                        crate::pick_archive_folder().map(|path| path.map(Message::Folder))
                    };
                    if let Some(event) =
                        result.unwrap_or_else(|e| Some(Message::Toast(format!("{e:#}"))))
                    {
                        let _ = output.try_send(event);
                    }
                });
            }
            "update:check" => updater.check(),
            "update:cancel" => updater.cancel(),
            "update:download" => updater.download()?,
            "update:install" => updater.install()?,
            "update:folder" => updater.open_folder()?,
            "update:page" => updater.open_release_page()?,
            "startup:get" => self.startup = startup::state(),
            s if s.starts_with("startup:set:") => {
                let (enabled, silent) = serde_json::from_str(&s["startup:set:".len()..])?;
                let result = startup::set(enabled, silent);
                self.startup = startup::state();
                result?;
                self.toast(self.t("启动选项已保存", "Startup options saved"));
            }
            "monitor" => crate::protection::open_monitor().map_err(anyhow::Error::msg)?,
            "firewall" => crate::protection::open_firewall().map_err(anyhow::Error::msg)?,
            s if s.starts_with("ai:save:") => ai.save(&s["ai:save:".len()..])?,
            s if s.starts_with("ai:test:") => ai.test(&s["ai:test:".len()..])?,
            s if s.starts_with("ai:models:") => ai.models(&s["ai:models:".len()..])?,
            s if s.starts_with("ai:run:") => ai.run(&s["ai:run:".len()..])?,
            "backup" | "restore" | "archive:sync" | "archive:verify" | "service:start"
            | "service:stop" => self.enqueue(cmd).map_err(anyhow::Error::msg)?,
            s if ["clear:", "rule:", "settings:", "export:"]
                .iter()
                .any(|prefix| s.starts_with(prefix)) =>
            {
                self.enqueue(cmd).map_err(anyhow::Error::msg)?
            }
            _ => anyhow::bail!("未知操作"),
        }
        Ok(())
    }
    fn merge_geo(&mut self, delta: Value) {
        if let Value::Object(map) = delta
            && let Some(geo) = self.geo.as_object_mut()
        {
            if geo.len() + map.len() > 12288 {
                geo.clear();
            }
            geo.extend(map);
        }
    }
    fn reset_history(&mut self) {
        self.queries.clear();
        self.samples.clear();
        self.overview.reset();
        self.apps.close_detail();
        if self.data.is_object() {
            self.data["away"] = Value::Null;
        }
    }
    fn frame(&mut self, mut frame: Value) {
        let changed = self.data["instance"] != frame["instance"]
            || self.data["revision"] != frame["revision"];
        let refresh = changed
            || !self.connected
            || num(&frame["saved"]) / 60_000 != num(&self.data["saved"]) / 60_000;
        if changed && !self.data.is_null() {
            self.reset_history();
        }
        self.connected = true;
        self.last_frame = Instant::now();
        self.connection = "running".to_owned();
        self.offline.clear();
        self.apps.update_icons(&frame["icons"]);
        self.merge_geo(frame["geo"].take());
        append_samples(
            &mut self.samples,
            frame["samples"].take(),
            num(&frame["at"]),
        );
        if let Some(msg) = frame["notice"].as_str() {
            self.toast(msg);
        }
        self.data = frame;
        if refresh && !self.hidden {
            match self.page {
                Page::Usage => self.enter_usage(),
                Page::Map => self.enter_map(),
                Page::Guard => self.enter_guard(),
                _ => {}
            }
        }
    }
    fn disconnect(&mut self, status: String, detail: String) {
        self.connected = false;
        self.connection = status;
        self.offline = detail;
        self.apps.close_detail();
    }
    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self.schedule.deadline().is_some_and(|due| now >= due) && self.schedule.take_due(now) {
            self.services.updater.check();
        }
        if self.connected && self.last_frame.elapsed() > Duration::from_millis(5500) {
            self.disconnect(
                "reconnecting".into(),
                self.t("采样延迟，正在等待服务恢复", "Waiting for the collector")
                    .into(),
            );
            cx.notify();
        }
        if self
            .notification
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.notification = None;
            cx.notify();
        }
    }
    pub(super) fn receive(&mut self, event: Message, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Message::Frame(data) => self.frame(data),
            Message::Offline(status, detail) => self.disconnect(status, detail),
            Message::Toast(text) => self.toast(text),
            Message::Folder(path) => self.archive_picked(path, window, cx),
            Message::GeoStatus(value) => self.geo_status = value,
            Message::GeoUpdate(value) => self.merge_geo(value),
            Message::AiConfig(value) => {
                self.ai_config = value;
                self.ai_config_changed(window, cx);
            }
            Message::AiState(value) => self.ai_state = value,
            Message::AiModels(value) => self.ai_models = value,
            Message::AiTestResult(value) => self.ai_test = value,
            Message::Query(id, result) => {
                let Some(key) = self.queries.finish(id) else {
                    return;
                };
                match result {
                    Ok(mut data) => {
                        self.merge_geo(data["geo"].take());
                        self.queries.results.insert(key, data);
                    }
                    Err(e) => {
                        self.queries.results.remove(key);
                        self.toast(e);
                    }
                }
            }
            Message::ResetHistory => self.reset_history(),
            Message::Preferences(prefs) => {
                self.saved_prefs = prefs.clone();
                self.prefs = prefs;
                self.apply_preferences(window, cx);
            }
            Message::Update(state) => {
                let announce = self.schedule.observe(&state, Instant::now());
                if state.release.is_none() {
                    self.update_notice = false;
                }
                if announce && self.prefs.auto_update {
                    self.update_notice = true;
                    if (self.hidden || unsafe { win::IsIconic(self.hwnd as _) != 0 })
                        && let (Some(tray), Some(release)) = (&self.services.tray, &state.release)
                    {
                        tray.notify_update(&release.version);
                    }
                }
                self.update = json!(state);
            }
            Message::Tray(tray::TrayAction::Quit) => cx.quit(),
            Message::Tray(action) => {
                self.hidden = false;
                unsafe {
                    win::ShowWindowAsync(self.hwnd as _, win::SW_SHOW);
                }
                window.activate_window();
                if matches!(action, tray::TrayAction::ShowUpdate) {
                    self.open_updates(window, cx);
                } else {
                    self.go(self.page, window, cx);
                }
            }
        }
        if !self.hidden {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queries_supersede_only_their_own_page_and_invalidate_after_reset() {
        let mut q = Queries::default();
        let old = q.start("events", &json!({})).unwrap();
        assert_eq!(q.start("events", &json!({})), None);
        let other = q.start("usage", &json!({})).unwrap();
        let new = q.start("events", &json!({"page":2})).unwrap();
        assert_eq!(q.finish(old), None);
        assert_eq!(q.finish(other), Some("usage"));
        q.clear();
        assert_ne!(q.start("events", &json!({})), Some(new));
        assert_eq!(q.finish(new), None);
    }
    #[test]
    fn replay_deduplicates_overlap_and_handles_clock_and_retention_boundaries() {
        let mut samples = vec![];
        let point = |seq, at| json!({"seq":seq,"at":at});
        for delta in [
            vec![point(1, 500), point(2, 1500)],
            vec![point(2, 1500), point(3, 2500)],
        ] {
            append_samples(&mut samples, json!(delta), 2500);
        }
        assert_eq!(samples.len(), 3);
        append_samples(&mut samples, json!([point(4, 1000)]), 1000);
        assert_eq!(samples, vec![point(4, 1000)]);
        append_samples(&mut samples, json!([point(5, 999999)]), 999999);
        assert_eq!(samples, vec![point(5, 999999)]);
    }
}
