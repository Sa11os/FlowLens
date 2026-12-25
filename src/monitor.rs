//! The sampler has no window handles or per-client channels. Pipe readers take
//! immutable snapshots. SQLite, firewall COM and slow clients have independent workers.
use crate::{
    app_stats::AppStats,
    archive::ArchiveConfig,
    history::{self, Query, Retention, Sample},
    host, network, pipe,
    protection::{self, Profile},
    traffic::{
        Alert, Application, Applications, Bytes, Host, Hosts, Link, Meter, Watch, external_socket,
    },
    writer::{self, DATABASE, Writer},
};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub limit: u32,
    #[serde(default)]
    pub retention: Retention,
    #[serde(default)]
    pub archive: ArchiveConfig,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            limit: 5,
            retention: Retention::default(),
            archive: ArchiveConfig::default(),
        }
    }
}
impl Settings {
    pub fn valid(&self) -> bool {
        self.limit <= 10000 && self.retention.valid() && self.archive.valid()
    }
}

pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(value)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}
pub fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    Snapshot { instance: String, after: u64 },
    Query { query: Query },
    Configure { settings: Settings },
    Backup,
    ArchiveSync,
    ArchiveVerify,
    Clear { from: String, to: String },
    RuleEvent { name: String, block: bool },
    Stop,
}
#[derive(Deserialize, Serialize)]
pub struct Envelope {
    pub v: u32,
    pub call: Call,
}

#[derive(Serialize)]
struct RateLink {
    id: String,
    rate: Bytes,
}
#[derive(Serialize)]
struct Point {
    at: i64,
    seq: u64,
    rate: Bytes,
    gap: bool,
    links: Vec<RateLink>,
}
#[derive(Serialize, Default)]
struct Frame {
    revision: u64,
    instance: String,
    started: i64,
    seq: u64,
    at: i64,
    session: Bytes,
    today: Bytes,
    rate: Bytes,
    links: Vec<Link>,
    apps: Vec<Application>,
    hosts: Vec<Host>,
    alerts: VecDeque<Alert>,
    totals: HashMap<String, Bytes>,
    lost: u64,
    gaps: u64,
    network_error: Option<String>,
    tcp_error: Option<String>,
    app_error: Option<String>,
}

#[derive(Default)]
struct Published {
    latest: Option<Arc<Frame>>,
    ring: VecDeque<Arc<Point>>,
}
impl Published {
    fn publish(&mut self, frame: Frame, gap: bool) {
        let links = frame
            .links
            .iter()
            .take(48)
            .map(|l| RateLink {
                id: l.id.clone(),
                rate: l.rate,
            })
            .collect();
        if self.ring.back().is_some_and(|p| p.at >= frame.at) {
            self.ring.clear();
        }
        self.ring.push_back(Arc::new(Point {
            at: frame.at,
            seq: frame.seq,
            rate: frame.rate,
            gap,
            links,
        }));
        while self.ring.len() > 902 || self.ring.front().is_some_and(|p| frame.at - p.at > 900_000)
        {
            self.ring.pop_front();
        }
        self.latest = Some(Arc::new(frame));
    }
}

enum Event {
    Stop,
    Profiles(Vec<Profile>),
    Rule(String, bool),
}
struct Hub {
    dir: PathBuf,
    config: Arc<Mutex<Settings>>,
    published: Mutex<Published>,
    writer: Writer,
    events: SyncSender<Event>,
    service: bool,
}
impl Hub {
    fn snapshot(&self, instance: &str, after: u64) -> Result<Value> {
        let (frame, points) = {
            let live = self.published.lock().unwrap();
            let frame = live.latest.clone().context("正在准备首次采样")?;
            let after = if frame.instance == instance && after <= frame.seq {
                after
            } else {
                0
            };
            let points = live
                .ring
                .iter()
                .filter(|p| p.seq > after)
                .cloned()
                .collect::<Vec<_>>();
            (frame, points)
        };
        let mut value = serde_json::to_value(&*frame)?;
        let points: Vec<_> = points.iter().map(Arc::as_ref).collect();
        value["samples"] = serde_json::to_value(points)?;
        let status = self.writer.status();
        value["saved"] = json!(status.saved);
        value["db_bytes"] = json!(status.db_bytes);
        value["log_bytes"] = json!(status.log_bytes);
        value["backlog"] = json!(status.backlog);
        value["storage_error"] = json!(status.error);
        value["maintenance"] = json!(
            status
                .maintenance
                .map(|(at, message)| json!({"at":at,"message":message}))
        );
        let settings = self.config.lock().unwrap().clone();
        value["settings"] = json!({"limit":settings.limit});
        value["retention"] = json!(settings.retention);
        value["archive"] = json!(settings.archive);
        value["archive_status"] = json!(self.writer.archive_status());
        Ok(value)
    }
    fn handle(&self, request: Envelope, elevated: bool) -> Result<Value> {
        ensure!(request.v == VERSION, "服务和客户端版本有差异，请更新后重启");
        let call = request.call;
        // Desktop users only get typed read operations on the machine service.
        // The portable server has no system privileges and is restricted to its own SID.
        if self.service && !elevated {
            ensure!(
                matches!(call, Call::Snapshot { .. } | Call::Query { .. }),
                "该操作需要管理员权限"
            );
        }
        match call {
            Call::Snapshot { instance, after } => return self.snapshot(&instance, after),
            Call::Query { query } => {
                let archive_cfg = self.config.lock().unwrap().archive.clone();
                return history::query_with_archive(
                    &self.dir.join(DATABASE),
                    &archive_cfg,
                    &self.dir,
                    &query,
                );
            }
            Call::Configure { mut settings } => {
                settings.archive = settings.archive.normalized();
                ensure!(settings.valid(), "监测参数或归档路径超出范围");
                let mut config = self.config.lock().unwrap();
                save(&self.dir.join("monitor.json"), &settings)?;
                *config = settings;
                drop(config);
                self.writer.notify_config_changed();
            }
            Call::Backup => self.writer.maintain(None)?,
            Call::ArchiveSync => {
                return Ok(serde_json::to_value(self.writer.archive_sync()?)?);
            }
            Call::ArchiveVerify => {
                return Ok(serde_json::to_value(self.writer.archive_verify()?)?);
            }
            Call::Clear { from, to } => {
                self.writer.maintain(Some((from, to)))?;
            }
            Call::RuleEvent { name, block } => {
                ensure!(
                    name.len() <= 1024
                        && !name.contains(['/', '\\', ':'])
                        && !name.chars().any(char::is_control),
                    "应用名无效"
                );
                self.events.try_send(Event::Rule(name, block))?;
            }
            Call::Stop => {
                ensure!(!self.service, "系统服务由 Windows 管理");
                self.events.try_send(Event::Stop)?;
            }
        }
        Ok(Value::Null)
    }
    fn reply(&self, bytes: Vec<u8>, admin: bool) -> Vec<u8> {
        let result = serde_json::from_slice(&bytes)
            .map_err(anyhow::Error::from)
            .and_then(|r| self.handle(r, admin));
        let response = match result {
            Ok(value) => json!({"v":VERSION,"data":value}),
            Err(e) => json!({"v":VERSION,"error":e.to_string()}),
        };
        let bytes = serde_json::to_vec(&response).unwrap();
        if bytes.len() > 8 * 1024 * 1024 {
            return json!({"v":VERSION,"error":"结果过大，请缩小范围"})
                .to_string()
                .into_bytes();
        }
        bytes
    }
}

pub fn service(dir: PathBuf, stop: Receiver<()>) -> Result<()> {
    run(dir, true, false, Some(stop))
}
pub fn portable(dir: PathBuf, test: bool) -> Result<()> {
    run(dir, false, test, None)
}

fn run(dir: PathBuf, service: bool, test: bool, stop: Option<Receiver<()>>) -> Result<()> {
    fs::create_dir_all(&dir)?;
    let _lock = writer::exclusive(&dir)?;
    if !service && !test {
        ensure!(host::status() == "missing", "请连接已安装的系统服务");
    }
    let settings = read::<Settings>(&dir.join("monitor.json"))
        .filter(Settings::valid)
        .unwrap_or_default();
    let config = Arc::new(Mutex::new(settings));
    let (tx, rx) = mpsc::sync_channel(64);
    let db = dir.join(DATABASE);
    let mut state = Sampler::new(&db, test);
    let hub = Arc::new(Hub {
        dir: dir.clone(),
        writer: Writer::start(dir.clone(), config.clone())?,
        published: Mutex::default(),
        config,
        events: tx.clone(),
        service,
    });
    let share = hub.clone();
    let handler = Arc::new(move |bytes, admin| share.reply(bytes, admin));
    let _server = if service {
        pipe::serve(&dir, handler)?
    } else {
        pipe::serve_dev(&dir, handler)?
    };
    if let Some(stop) = stop {
        let notify = tx.clone();
        thread::spawn(move || {
            let _ = stop.recv();
            let _ = notify.send(Event::Stop);
        });
    }
    let (quit, done) = mpsc::channel::<()>();
    let profiles = thread::spawn(move || {
        loop {
            if let Ok(p) = protection::profiles() {
                let _ = tx.try_send(Event::Profiles(p));
            }
            if !matches!(
                done.recv_timeout(Duration::from_secs(30)),
                Err(RecvTimeoutError::Timeout)
            ) {
                break;
            }
        }
    });
    let mut next = Instant::now();
    let mut check_service = next + Duration::from_secs(5);
    loop {
        if Instant::now() >= next {
            if !service && !test && Instant::now() >= check_service {
                if host::status() != "missing" {
                    break;
                }
                check_service = Instant::now() + Duration::from_secs(5);
            }
            next = Instant::now() + Duration::from_secs(1);
            state.tick(&hub, false);
        }
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(event) => state.event(event),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    let _ = quit.send(());
    state.tick(&hub, true);
    drop(state);
    let result = hub.writer.stop();
    let _ = profiles.join();
    result
}

#[derive(Default)]
struct Etw {
    session: Option<AppStats>,
    retry: Option<Instant>,
    failures: u8,
    error: Option<String>,
    last_lost: u64,
    lost: u64,
}
impl Etw {
    fn fail(&mut self, reason: String, now: Instant) {
        self.session = None;
        self.retry = Some(
            now + Duration::from_secs(match self.failures {
                0 => 5,
                1 => 30,
                _ => 120,
            }),
        );
        self.failures = self.failures.saturating_add(1);
        self.error = Some(reason);
    }
    fn take(
        &mut self,
        now: Instant,
        test: bool,
        stopping: bool,
        service_dir: Option<&Path>,
    ) -> Vec<(u32, std::net::IpAddr, u64, u64)> {
        if test {
            self.error = Some("隔离自检，应用事件采集已关闭".into());
            return vec![];
        }
        if self.session.is_none() && self.retry.is_none_or(|r| r <= now) && !stopping {
            match AppStats::start(service_dir) {
                Ok(stats) => {
                    self.session = Some(stats);
                    self.failures = 0;
                    self.error = None;
                    self.last_lost = 0;
                }
                Err(e) => self.fail(e, now),
            }
        }
        if let Some(session) = &mut self.session {
            if let Some(count) = session.lost() {
                self.lost += count.saturating_sub(self.last_lost);
                self.last_lost = count;
            }
            match if stopping {
                session.finish()
            } else {
                session.take()
            } {
                Ok(rows) => return rows,
                Err(e) => self.fail(e, now),
            }
        }
        vec![]
    }
}
struct Sampler {
    revision: u64,
    started: i64,
    instance: String,
    seq: u64,
    test: bool,
    watch: Watch,
    meter: Meter,
    programs: Applications,
    hosts: Hosts,
    etw: Etw,
    today: Bytes,
    day: chrono::NaiveDate,
    session: Bytes,
    instant: Instant,
    last_at: i64,
    network_ok: bool,
    gaps: u64,
    storage_failed: bool,
    profiles: Vec<Profile>,
}
impl Sampler {
    fn new(db: &Path, test: bool) -> Self {
        let now = Local::now();
        let started = now.timestamp_millis();
        let mut watch = Watch::default();
        let mut today = Bytes::default();
        if db.exists() {
            today = history::today(db).unwrap_or_default();
            watch.alerts = history::recent(db).unwrap_or_default().into();
            watch.seed(history::seen(db).unwrap_or_default());
            if let Ok(last) = history::last_at(db)
                && last > 0
                && started - last > 3000
            {
                watch.note(
                    started,
                    "采集缺口",
                    format!("距上次写入 {} 秒", (started - last) / 1000),
                    true,
                );
            }
        }
        watch.note(started, "服务已启动", "开始采集整机流量".into(), false);
        Self {
            revision: 0,
            started,
            instance: format!("{}-{}", now.timestamp_micros(), std::process::id()),
            seq: 0,
            test,
            watch,
            meter: Meter::default(),
            programs: Applications::default(),
            hosts: Hosts::default(),
            etw: Etw::default(),
            today,
            day: now.date_naive(),
            session: Bytes::default(),
            instant: Instant::now(),
            last_at: started,
            network_ok: false,
            gaps: 0,
            storage_failed: false,
            profiles: vec![],
        }
    }
    fn event(&mut self, event: Event) {
        let at = Local::now().timestamp_millis();
        match event {
            Event::Profiles(profiles) => {
                for entry in &profiles {
                    let previous = self.profiles.iter().find(|p| p.name == entry.name);
                    if previous.is_none_or(|p| p.enabled) && !entry.enabled {
                        self.watch
                            .note(at, "防火墙配置已关闭", entry.name.clone(), true);
                    } else if previous.is_some_and(|p| !p.enabled) && entry.enabled {
                        self.watch
                            .note(at, "防火墙配置已开启", entry.name.clone(), false);
                    }
                }
                self.profiles = profiles;
            }
            Event::Rule(name, block) => self.watch.note(
                at,
                if block {
                    "已添加出站阻止规则"
                } else {
                    "已移除出站阻止规则"
                },
                name,
                false,
            ),
            Event::Stop => {}
        }
    }

    fn tick(&mut self, hub: &Hub, stopping: bool) {
        let revision = hub.writer.status().revision;
        // Publish invalidation after the actual write, even if the initiating
        // client closed while maintenance was queued. Today stays intact.
        if revision != self.revision {
            self.revision = revision;
            let date = Local::now().date_naive();
            let keep = |at| {
                chrono::DateTime::from_timestamp_millis(at)
                    .is_some_and(|v| v.with_timezone(&Local).date_naive() == date)
            };
            self.watch.alerts.retain(|a| keep(a.at));
            hub.published.lock().unwrap().ring.retain(|s| keep(s.at));
        }
        let limit = hub.config.lock().unwrap().limit;
        if limit != self.watch.limit {
            self.watch.set_limit(limit);
        }
        let interfaces = network::interfaces();
        let current = Instant::now();
        let elapsed = current.duration_since(self.instant);
        let elapsed_ms = elapsed.as_millis() as u64;
        let now = Local::now();
        let at = now.timestamp_millis();
        let interrupted =
            elapsed_ms > 3000 || (at - self.last_at - elapsed_ms as i64).unsigned_abs() > 3000;
        self.last_at = at;
        self.instant = current;
        self.seq += 1;
        let network_error = interfaces.as_ref().err().cloned();
        let online = interfaces.as_ref().is_ok_and(|v| !v.is_empty());
        if interrupted || !self.network_ok {
            self.meter.reset_baseline();
        }
        let (sum, links) = match interfaces {
            Ok(rows) => self.meter.sample(rows, elapsed),
            Err(_) => (Bytes::default(), vec![]),
        };
        let reset = links.iter().any(|l| l.reset);
        let gap = interrupted || !online || !self.network_ok || reset;
        if reset {
            self.watch
                .note(at, "网卡计数重置", "已更新计数基线".into(), true);
        }
        if interrupted || (!online && (self.network_ok || self.seq == 1)) {
            self.watch.note(
                at,
                "采集缺口",
                if interrupted {
                    "采样间隔或系统时间发生变化"
                } else {
                    "暂无可用网卡采样"
                }
                .into(),
                true,
            );
        } else if self.seq > 1 && online && !self.network_ok {
            self.watch
                .note(at, "网卡采集恢复", "已重新建立计数基线".into(), false);
        }
        if gap {
            self.gaps += 1;
        }
        self.network_ok = online;
        if self.day != now.date_naive() {
            self.today = Bytes::default();
            self.day = now.date_naive();
        }
        self.session.add(sum);
        self.today.add(sum);
        let rate = sum.rate(elapsed);
        self.watch
            .upload(at, if gap { 0 } else { rate.tx }, elapsed);
        let previous = self.etw.session.is_some();
        let lost_before = self.etw.lost;
        let counts = self.etw.take(
            current,
            self.test,
            stopping,
            hub.service.then_some(hub.dir.as_path()),
        );
        let lost = self.etw.lost - lost_before;
        let app_ok = self.etw.session.is_some();
        if !app_ok && (previous || self.seq == 1) {
            self.watch
                .note(at, "应用计量中断", "整机统计独立运行".into(), true);
        } else if app_ok && !previous && self.seq > 1 {
            self.watch
                .note(at, "应用计量恢复", "应用字节统计已恢复".into(), false);
        }
        if lost > 0 {
            self.watch
                .note(at, "ETW 事件丢失", format!("本次丢失 {lost} 条事件"), true);
        }
        let sockets = network::connections();
        let tcp_error = sockets.as_ref().err().cloned();
        let mut connections = sockets.unwrap_or_default();
        connections.retain(external_socket);
        let effective_counts = if interrupted { &[][..] } else { &counts[..] };
        let mut pid_names = HashMap::new();
        let apps = self
            .programs
            .sample(&connections, effective_counts, elapsed, &mut pid_names);
        let (hosts, host_deltas) =
            self.hosts
                .sample(at, &connections, effective_counts, elapsed, &mut pid_names);
        if tcp_error.is_none() {
            self.watch.observe(at, &apps);
        }
        if stopping {
            self.watch
                .note(at, "服务已停止", "停止整机采集".into(), false);
        }
        let row = Sample {
            at,
            offset_seconds: now.offset().local_minus_utc(),
            instance: self.instance.clone(),
            seq: self.seq,
            usage: sum,
            apps: apps
                .iter()
                .filter(|a| a.delta != Bytes::default())
                .map(|a| (a.name.clone(), a.delta))
                .collect(),
            hosts: host_deltas,
            adapters: links.iter().map(|l| (l.id.clone(), l.delta)).collect(),
            alerts: self.watch.drain(),
            covered_ms: if gap { 0 } else { elapsed_ms },
            app_ms: if app_ok && previous && lost == 0 && !interrupted {
                elapsed_ms
            } else {
                0
            },
            lost,
        };
        let accepted = hub.writer.push(row);
        if !accepted {
            self.gaps += 1;
            self.watch
                .note(at, "存储积压", "缓存达到上限，部分采样缺失".into(), true);
        } else if hub.writer.status().error.is_some() {
            if !self.storage_failed {
                self.watch
                    .note(at, "存储积压", "正在重试历史写入".into(), true);
            }
            self.storage_failed = true;
        } else {
            self.storage_failed = false;
        }
        let frame = Frame {
            revision: self.revision,
            at,
            instance: self.instance.clone(),
            seq: self.seq,
            started: self.started,
            session: self.session,
            today: self.today,
            rate,
            links,
            apps,
            hosts,
            alerts: self.watch.alerts.clone(),
            totals: self.programs.totals().clone(),
            lost: self.etw.lost,
            gaps: self.gaps,
            network_error,
            tcp_error,
            app_error: self.etw.error.clone(),
        };
        hub.published.lock().unwrap().publish(frame, gap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reconnect_ring_has_time_limit_and_handles_clock_change() {
        let mut published = Published::default();
        for seq in 1..=1500 {
            published.publish(
                Frame {
                    seq,
                    at: seq as i64 * 1000,
                    ..Default::default()
                },
                false,
            );
        }
        assert_eq!(published.ring.len(), 901);
        assert_eq!(published.ring[0].seq, 600);
        published.publish(
            Frame {
                seq: 1501,
                at: 1024,
                ..Default::default()
            },
            true,
        );
        assert_eq!(published.ring.len(), 1);
        assert!(published.ring[0].gap);
    }
    #[test]
    fn ordinary_machine_client_is_read_only() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "flowlens-access-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        fs::create_dir(&dir)?;
        let (tx, _rx) = mpsc::sync_channel(4);
        let config = Arc::new(Mutex::new(Settings::default()));
        let hub = Hub {
            dir: dir.clone(),
            writer: Writer::start(dir.clone(), config.clone())?,
            config,
            published: Mutex::default(),
            events: tx,
            service: true,
        };
        hub.published.lock().unwrap().publish(
            Frame {
                seq: 1,
                instance: "test".into(),
                ..Default::default()
            },
            false,
        );
        let call = |call| Envelope { v: VERSION, call };
        for op in [
            Call::Configure {
                settings: Settings::default(),
            },
            Call::Backup,
            Call::Clear {
                from: "2024-01-01".into(),
                to: "2024-02-01".into(),
            },
            Call::RuleEvent {
                name: "foo.exe".into(),
                block: true,
            },
            Call::Stop,
        ] {
            assert!(hub.handle(call(op), false).is_err());
        }
        assert!(hub.handle(call(Call::Stop), true).is_err());
        let snapshot = hub.handle(
            call(Call::Snapshot {
                instance: String::new(),
                after: 0,
            }),
            false,
        )?;
        assert_eq!(snapshot["samples"][0]["seq"], 1);
        assert!(snapshot.get("connections").is_none());
        assert!(!dir.join("backup.sqlite3").exists());
        hub.writer.stop()?;
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn retry_is_bounded() {
        let mut etw = Etw::default();
        let now = Instant::now();
        for delay in [5, 30, 120, 120] {
            etw.fail("test".into(), now);
            assert_eq!(etw.retry.unwrap().duration_since(now).as_secs(), delay);
        }
    }
    #[test]
    fn reject_extra_control_arguments() {
        assert!(
            serde_json::from_str::<Call>(
                r#"{"op":"configure","settings":{"limit":4},"path":"anything"}"#
            )
            .is_err()
        );
    }
}
