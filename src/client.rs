//! Desktop-side protocol and local settings. All sensitive process/connection
//! detail is resolved with the desktop user's token, outside the service.
use crate::{
    admin::Action,
    history::Query,
    host,
    monitor::{self, Call, Envelope, Settings, VERSION},
    network, pipe, protection, reports, rules,
    traffic::{Bytes, external_socket},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command as Process, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Clone)]
pub enum Endpoint {
    Service,
    Portable(PathBuf),
    Smoke(PathBuf),
}
impl Endpoint {
    pub fn machine(&self) -> bool {
        matches!(self, Self::Service)
    }
    pub fn request(&self, call: Call) -> Result<Value> {
        let timeout = match &call {
            Call::Query { .. }
            | Call::ArchiveSync
            | Call::ArchiveVerify
            | Call::Backup
            | Call::Clear { .. } => Duration::from_secs(60),
            _ => Duration::from_secs(5),
        };
        let payload = serde_json::to_vec(&Envelope { v: VERSION, call })?;
        let response = match self {
            Self::Service => pipe::request_with_timeout(&payload, timeout)?,
            Self::Portable(dir) | Self::Smoke(dir) => {
                pipe::request_dev_with_timeout(dir, &payload, timeout)?
            }
        };
        let mut obj: Value = serde_json::from_slice(&response)?;
        ensure!(obj["v"] == VERSION, "请将界面和后台更新到同一版本");
        if let Some(reason) = obj["error"].as_str() {
            bail!("{reason}");
        }
        Ok(obj["data"].take())
    }
    pub fn spawn_worker(&self) -> Result<()> {
        let Self::Portable(dir) = self else {
            bail!("当前模式由独立服务管理")
        };
        ensure!(
            host::status() == "missing",
            "已安装系统服务，请使用服务管理"
        );
        fs::create_dir_all(dir)?;
        if self
            .request(Call::Snapshot {
                instance: String::new(),
                after: 0,
            })
            .is_ok()
        {
            return Ok(());
        }
        // Start an adjacent copy so a long-running development collector
        // leaves the main Cargo output available for rebuilds.
        let exe = std::env::current_exe()?;
        let worker = exe.with_file_name("FlowLens.Worker.exe");
        let launch = if cfg!(debug_assertions) && fs::copy(&exe, &worker).is_ok() {
            worker
        } else {
            exe
        };
        Process::new(launch)
            .arg("--background")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    fn mode(&self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Portable(_) => "portable",
            Self::Smoke(_) => "smoke",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    bits: bool,
    theme: String,
    lang: String,
    read: i64,
    pub close_to_tray: bool,
    pub auto_update: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            bits: false,
            theme: String::new(),
            lang: String::new(),
            read: 0,
            close_to_tray: false,
            auto_update: true,
        }
    }
}

impl Preferences {
    pub fn load(root: &std::path::Path) -> Self {
        monitor::read(&root.join("preferences.json"))
            .or_else(|| monitor::read(&root.join("settings.json")))
            .unwrap_or_default()
    }

    pub fn load_script(&self) -> String {
        format!("window.loadPreferences({})", json!(self))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Bookmark {
    #[serde(default)]
    revision: u64,
    instance: String,
    seq: u64,
    at: i64,
    session: Bytes,
    gaps: u64,
    totals: HashMap<String, Bytes>,
}
impl Bookmark {
    fn from_frame(v: &mut Value) -> Result<Self> {
        Ok(Self {
            revision: v["revision"].as_u64().unwrap_or_default(),
            instance: v["instance"].as_str().context("采集实例缺失")?.to_owned(),
            seq: v["seq"].as_u64().context("采样序号缺失")?,
            at: v["at"].as_i64().context("采样时间缺失")?,
            session: serde_json::from_value(v["session"].clone())?,
            gaps: v["gaps"].as_u64().unwrap_or_default(),
            totals: serde_json::from_value(v["totals"].take())?,
        })
    }
    fn since(&self, old: &Self, endpoint: &Endpoint) -> Value {
        if old.at <= 0 || old.at >= self.at {
            return Value::Null;
        }
        if old.instance == self.instance && old.seq < self.seq {
            if self.revision != old.revision {
                return Value::Null;
            }
            let diff = self.session.since(old.session);
            let mut apps = self
                .totals
                .iter()
                .filter_map(|(name, total)| {
                    let amount = total.since(old.totals.get(name).copied().unwrap_or_default());
                    (amount != Bytes::default()).then_some((name, amount))
                })
                .collect::<Vec<_>>();
            apps.sort_by_key(|(_, b)| std::cmp::Reverse(b.rx.saturating_add(b.tx)));
            let apps = apps
                .iter()
                .map(|(name, b)| json!({"name":name,"rx":b.rx,"tx":b.tx}))
                .collect::<Vec<_>>();
            return json!({"from":old.at,"to":self.at,"rx":diff.rx,"tx":diff.tx,"partial":self.gaps!=old.gaps,"apps":apps});
        }
        // Different service epochs have independent counters. Only report full persisted buckets.
        let query = Query {
            start_ms: old.at,
            end_ms: self.at,
            ..Default::default()
        };
        if let Ok(data) = endpoint.request(Call::Query { query })
            && let Some(list) = data["buckets"].as_array()
            && !list.is_empty()
        {
            return json!({"from":list[0]["at"],"to":list.last().unwrap()["end"],
                "partial":true,"rx":data["total"]["rx"],"tx":data["total"]["tx"],
                "granularity":data["granularity"],"apps":data["apps"]});
        }
        Value::Null
    }
}

#[derive(Default)]
struct Details {
    paths: HashMap<String, u32>,
    blocked: Vec<String>,
    profiles: Vec<protection::Profile>,
    profile_error: Option<String>,
    rule_error: Option<String>,
    next: Option<Instant>,
    enabled: bool,
}
impl Details {
    fn update(&mut self, value: &mut Value) {
        if self.next.is_none_or(|deadline| Instant::now() >= deadline) {
            self.profile_error = match protection::profiles() {
                Ok(profiles) => {
                    self.profiles = profiles;
                    None
                }
                Err(err) => Some(err),
            };
            self.rule_error = match rules::list() {
                Ok(paths) => {
                    self.blocked = paths;
                    None
                }
                Err(err) => {
                    self.blocked.clear();
                    Some(err)
                }
            };
            self.next = Some(Instant::now() + Duration::from_secs(30));
        }
        value["blocked"] = json!(self.blocked);
        value["profiles"] = json!(self.profiles);
        value["rule_error"] = json!(self.rule_error);
        value["profile_error"] = json!(self.profile_error);
        let mut connections = vec![];
        let mut processes = HashMap::new();
        if self.enabled {
            self.paths.clear();
            match network::connections() {
                Ok(rows) => {
                    for row in rows.into_iter().filter(external_socket) {
                        let (_, path) = processes
                            .entry(row.pid)
                            .or_insert_with(|| network::process(row.pid));
                        if path.is_some() {
                            connections.push(row);
                        }
                    }
                }
                Err(e) => value["tcp_error"] = json!(e),
            }
            if let Some(apps) = value["apps"].as_array() {
                let names = apps
                    .iter()
                    .filter_map(|a| a["name"].as_str())
                    .map(str::to_lowercase)
                    .collect();
                network::find_active(&names, &mut processes);
            }
        }
        value["connections"] = json!(connections);
        if let Some(apps) = value["apps"].as_array_mut() {
            for app in apps {
                let mut ids = vec![];
                let mut paths = vec![];
                for (&pid, (name, path)) in &processes {
                    if let Some(path) = path
                        && name.to_lowercase()
                            == app["name"].as_str().unwrap_or_default().to_lowercase()
                    {
                        ids.push(pid);
                        if !paths.contains(&path) {
                            paths.push(path);
                        }
                        self.paths.insert(path.clone(), pid);
                    }
                }
                ids.sort_unstable();
                paths.sort_unstable();
                app["pids"] = json!(ids);
                app["paths"] = json!(paths);
            }
        }
    }
}

struct Desktop {
    _presence: Option<fs::File>,
    root: PathBuf,
    endpoint: Endpoint,
    prefs: Preferences,
    settings: Option<Settings>,
    details: Details,
    icons: Option<crate::icons::DesktopIcons>,
    geo: crate::geoip::FrameGeoEnricher,
    previous: Bookmark,
    last: Bookmark,
    away: Value,
    bookmark: PathBuf,
    stopped: bool,
    last_saved: Instant,
}
impl Desktop {
    fn new(
        root: PathBuf,
        endpoint: Endpoint,
        geoip: Arc<crate::geoip::GeoIpManager>,
        prefs: Preferences,
    ) -> Self {
        let bookmark = root.join(format!("last-{}.json", endpoint.mode()));
        let mut previous = monitor::read(&bookmark).unwrap_or_default();
        // A second simultaneous viewer joins the live session. It must not
        // describe the time the first viewer was open as time away.
        let presence = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(bookmark.with_extension("active"))
            .ok();
        if let Some(guard) = &presence {
            if guard.try_lock().is_ok() {
                let _ = guard.unlock();
            } else {
                previous = Bookmark::default();
            }
            let _ = guard.lock_shared();
        }
        let icons = (!matches!(endpoint, Endpoint::Smoke(_)))
            .then(crate::icons::DesktopIcons::new)
            .flatten();
        Self {
            _presence: presence,
            root,
            endpoint,
            prefs,
            settings: None,
            details: Details::default(),
            icons,
            geo: crate::geoip::FrameGeoEnricher::new(geoip),
            previous,
            last: Bookmark::default(),
            away: Value::Null,
            bookmark,
            stopped: false,
            last_saved: Instant::now(),
        }
    }
    fn pull(&mut self) -> Result<String> {
        let mut v = self.endpoint.request(Call::Snapshot {
            instance: self.last.instance.clone(),
            after: self.last.seq,
        })?;
        let latest = Bookmark::from_frame(&mut v)?;
        if latest.instance != self.last.instance {
            self.away = latest.since(&self.previous, &self.endpoint);
            self.previous = Bookmark::default();
        } else if latest.revision != self.last.revision {
            self.away = Value::Null;
            v["samples"] = self.endpoint.request(Call::Snapshot {
                instance: latest.instance.clone(),
                after: 0,
            })?["samples"]
                .take();
        }
        self.last = latest;
        self.settings = Some(Settings {
            limit: v["settings"]["limit"].as_u64().unwrap_or(5) as u32,
            retention: serde_json::from_value(v["retention"].clone())?,
            archive: serde_json::from_value(v["archive"].clone()).unwrap_or_default(),
        });
        self.details.update(&mut v);
        if let Some(icons) = &mut self.icons {
            icons.update(&mut v);
        }
        self.geo.update(&mut v);
        v["settings"]["bits"] = json!(self.prefs.bits);
        v["away"] = self.away.clone();
        v["mode"] = json!(self.endpoint.mode());
        v["version"] = json!(env!("CARGO_PKG_VERSION"));
        v["legacy"] = json!(self.root.join("usage.sqlite3").is_file());
        if self.last_saved.elapsed().as_secs() >= 15 {
            self.checkpoint();
        }
        Ok(serde_json::to_string(&v)?)
    }
    fn checkpoint(&mut self) {
        if self.last.at > 0 {
            let _ = monitor::save(&self.bookmark, &self.last);
            self.last_saved = Instant::now();
        }
    }
    fn action(&mut self, msg: &str) -> Result<&'static str> {
        if let Some(args) = msg.strip_prefix("prefs:") {
            let mut prefs: Preferences = serde_json::from_str(args)?;
            ensure!(
                matches!(prefs.theme.as_str(), "" | "auto" | "light" | "dark"),
                "主题无效"
            );
            ensure!(
                matches!(prefs.lang.as_str(), "" | "auto" | "zh" | "en"),
                "语言无效"
            );
            prefs.bits = self.prefs.bits;
            monitor::save(&self.root.join("preferences.json"), &prefs)?;
            self.prefs = prefs;
            return Ok("");
        }
        if let Some(args) = msg.strip_prefix("settings:") {
            let raw: Value = serde_json::from_str(args)?;
            let mut next = serde_json::from_value::<Settings>(raw.clone())?;
            if raw.get("archive").is_none()
                && let Some(current) = &self.settings
            {
                next.archive = current.archive.clone();
            }
            next.archive = next.archive.normalized();
            let bits = serde_json::from_value::<Preferences>(raw)?.bits;
            ensure!(next.valid(), "设置或归档路径超出范围");
            if self.settings.as_ref() != Some(&next) {
                Action::Manage(Call::Configure { settings: next }).launch(&self.endpoint)?;
            }
            self.prefs.bits = bits;
            monitor::save(&self.root.join("preferences.json"), &self.prefs)?;
            return Ok("设置已保存");
        }
        let (action, message) = match msg {
            "backup" => (Action::Manage(Call::Backup), "手动备份已保存"),
            "archive:sync" => (Action::Manage(Call::ArchiveSync), "冷归档同步已完成"),
            "archive:verify" => (Action::Manage(Call::ArchiveVerify), "归档镜像校验已完成"),
            "restore" => (Action::Restore, "恢复完成，请启动采集服务"),
            "service:start" => (Action::Service(true), "已请求启动后台采集"),
            "service:stop" => (Action::Service(false), "已请求停止采集"),
            s if s.starts_with("clear:") => {
                let q: Query = serde_json::from_str(&s[6..])?;
                (
                    Action::Manage(Call::Clear {
                        from: q.from,
                        to: q.to,
                    }),
                    "指定范围的历史已清理",
                )
            }
            s if s.starts_with("rule:") => {
                let (path, block): (String, bool) = serde_json::from_str(&s[5..])?;
                let pid = if block {
                    *self
                        .details
                        .paths
                        .get(&path)
                        .context("应用状态已改变，请刷新")?
                } else {
                    ensure!(self.details.blocked.contains(&path), "规则状态已改变");
                    0
                };
                (Action::Rule { path, pid, block }, "已更新出站规则")
            }
            _ => bail!("未知操作"),
        };
        action.launch(&self.endpoint)?;
        if msg == "service:stop" {
            self.stopped = true;
        }
        if msg == "service:start" {
            self.stopped = false;
        }
        if msg.starts_with("clear:") || msg == "restore" {
            self.away = Value::Null;
            self.previous = Bookmark::default();
        }
        self.details.next = None;
        Ok(message)
    }
    fn offline(&self, e: anyhow::Error) -> String {
        let state = if self.endpoint.machine() {
            host::status()
        } else if self.stopped {
            "stopped".into()
        } else {
            "reconnecting".into()
        };
        let label = match state.as_str() {
            "missing" => "请使用随包安装程序注册服务".into(),
            "stopped" => "请在设置与诊断中启动采集".into(),
            _ => format!("正在连接后台 · {e}"),
        };
        format!("window.serviceStatus({},{})", json!(state), json!(label))
    }
}

pub enum Command {
    Stop,
    Ui(String),
}
pub fn run(
    root: PathBuf,
    endpoint: Endpoint,
    geoip: Arc<crate::geoip::GeoIpManager>,
    prefs: Preferences,
    rx: Receiver<Command>,
    emit: impl Fn(crate::Message) -> bool + Send + Clone + 'static,
) {
    let (tx, queries) = mpsc::sync_channel::<String>(8);
    let output = emit.clone();
    let source = endpoint.clone();
    let base = root.clone();
    let query_geo = Arc::clone(&geoip);
    thread::spawn(move || {
        while let Ok(msg) = queries.recv() {
            if !output(crate::Message::Script(reports::respond(
                &source,
                &base,
                Some(&query_geo),
                &msg,
            ))) {
                break;
            }
        }
    });
    let mut client = Desktop::new(root, endpoint, geoip, prefs);
    let mut next = Instant::now() + Duration::from_secs(45);
    loop {
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Err(RecvTimeoutError::Disconnected) | Ok(Command::Stop) => break,
            Ok(Command::Ui(s)) => {
                match s.as_str() {
                    "ready" | "refresh" => client.details.next = None,
                    "details:on" => client.details.enabled = true,
                    "details:off" => client.details.enabled = false,
                    s if s.starts_with("query:") || s.starts_with("export:") => {
                        if tx.try_send(s.to_owned()).is_err() {
                            let id = serde_json::from_str::<Value>(s.split_once(':').unwrap().1)
                                .unwrap_or_default()["id"]
                                .clone();
                            emit(crate::Message::Script(format!(
                                "window.queryResult({id},null,'查询繁忙，请稍后重试')"
                            )));
                        }
                        continue;
                    }
                    _ => {
                        let message = match client.action(&s) {
                            Ok(m) => {
                                if s.starts_with("clear:") || s == "restore" {
                                    emit(crate::Message::Script("window.resetHistory?.()".into()));
                                }
                                m.to_string()
                            }
                            Err(e) => e.to_string(),
                        };
                        if !message.is_empty() {
                            emit(crate::Message::Script(format!("toast({})", json!(message))));
                        }
                        if s.starts_with("prefs:") {
                            if message.is_empty() {
                                emit(crate::Message::Preferences(client.prefs.clone()));
                            } else {
                                emit(crate::Message::Script(client.prefs.load_script()));
                            }
                            continue;
                        }
                    }
                }
                next = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {
                let output = match client.pull() {
                    Ok(s) => crate::Message::Frame(s),
                    Err(e) => crate::Message::Script(client.offline(e)),
                };
                if !emit(output) {
                    break;
                }
                next = Instant::now() + Duration::from_millis(975);
            }
        }
    }
    client.checkpoint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_updates_default_on_and_respect_saved_opt_out() {
        assert!(Preferences::default().auto_update);
        let legacy: Preferences = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(legacy.auto_update);
        let saved: Preferences = serde_json::from_str(r#"{"auto_update":false}"#).unwrap();
        assert!(!saved.auto_update);
        assert!(
            !serde_json::from_value::<Preferences>(json!(saved))
                .unwrap()
                .auto_update
        );
    }

    /// Read-only installation check. Use the desktop transport and its normal
    /// identity checks. Keep names, addresses and live traffic out of the log.
    #[test]
    #[ignore = "requires a running FlowLens service and an authorized desktop user"]
    fn installed_service_collects_while_disconnected() -> Result<()> {
        if host::status() == "missing" {
            println!("Service absent, skipping live installation check.");
            return Ok(());
        }
        ensure!(host::status() == "running", "请先启动 FlowLens 服务");
        let endpoint = Endpoint::Service;
        let first = endpoint.request(Call::Snapshot {
            instance: String::new(),
            after: 0,
        })?;
        let instance = first["instance"].as_str().context("缺少服务实例标识")?;
        let seq = first["seq"].as_u64().context("缺少采样序号")?;
        let at = first["at"].as_i64().context("缺少采样时间")?;
        thread::sleep(Duration::from_secs(8));
        let latest = endpoint.request(Call::Snapshot {
            instance: instance.to_owned(),
            after: seq,
        })?;
        ensure!(latest["instance"] == instance, "采集实例已更换");
        let points = latest["samples"].as_array().context("缺少采样数据")?;
        ensure!(
            points.len() >= 6 && points[0]["seq"] == seq + 1,
            "后台采样中断"
        );
        ensure!(
            latest["storage_error"].is_null() && latest["saved"].as_i64().unwrap_or_default() > at,
            "历史写入异常 · {}",
            latest["storage_error"]
        );
        let report = endpoint.request(Call::Query {
            query: Query::default(),
        })?;
        let events = endpoint.request(Call::Query {
            query: Query {
                kind: "events".into(),
                ..Query::default()
            },
        })?;
        let count = |rows: &Value| rows.as_array().map_or(0, Vec::len);
        ensure!(count(&report["buckets"]) > 0, "历史查询为空");
        println!(
            "samples={} seq={} saved={} storage_bytes={} history_buckets={} apps={} events={} covered_ms={} app_ms={} etw_error={} lost={} network_error={}",
            points.len(),
            latest["seq"],
            latest["saved"],
            latest["db_bytes"],
            count(&report["buckets"]),
            count(&report["apps"]),
            count(&events["events"]),
            report["covered_ms"],
            report["app_ms"],
            latest["app_error"],
            latest["lost"],
            latest["network_error"]
        );
        Ok(())
    }

    #[test]
    fn closed_window_uses_session_deltas_including_exited_processes() {
        let old = Bookmark {
            instance: "epoch".into(),
            seq: 40,
            at: 1000,
            session: Bytes { rx: 120, tx: 40 },
            totals: HashMap::from([("exited.exe".into(), Bytes { rx: 4, tx: 1 })]),
            ..Default::default()
        };
        let mut new = Bookmark {
            instance: "epoch".into(),
            seq: 100,
            at: 61000,
            session: Bytes { rx: 200, tx: 80 },
            gaps: 1,
            totals: HashMap::from([
                ("exited.exe".into(), Bytes { rx: 8, tx: 1 }),
                ("active.exe".into(), Bytes { rx: 60, tx: 30 }),
            ]),
            ..Default::default()
        };
        let away = new.since(&old, &Endpoint::Service);
        assert_eq!(away["rx"], 80);
        assert_eq!(away["tx"], 40);
        assert_eq!(away["apps"][1]["rx"], 4);
        assert_eq!(away["partial"], true);
        new.revision = 1;
        assert!(new.since(&old, &Endpoint::Service).is_null());
    }
}
