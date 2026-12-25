//! Desktop-side IP geolocation (GeoIP) engine.
//!
//! Runs strictly under the normal desktop user token (never in the privileged
//! collector service):
//! 1. Built-in offline classification for LAN / Proxy TUN / CGNAT / Link-Local / Loopback.
//! 2. Pure-Rust MaxMind `.mmdb` offline database reader (GeoLite2-City / Country / DB-IP).
//! 3. Optional polite batch online lookup (`ip-api.com/batch`) with persistent local disk cache
//!    so public IPs resolve immediately out of the box without requiring manual DB setup.
pub mod countries;
pub mod mmdb;

use anyhow::{Context, Result, anyhow, bail, ensure};
use countries::{classify_special, lookup_country};
use mmdb::MmdbReader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File},
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_CUSTOM,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    WinHttpSetTimeouts,
};

const CITY_MMDB_URL: &str =
    "https://github.com/P3TERX/GeoLite.mmdb/releases/latest/download/GeoLite2-City.mmdb";
const COUNTRY_MMDB_URL: &str =
    "https://github.com/P3TERX/GeoLite.mmdb/releases/latest/download/GeoLite2-Country.mmdb";
const IP_API_BATCH_HOST: &str = "ip-api.com";
const IP_API_BATCH_PATH: &str =
    "/batch?lang=zh-CN&fields=status,country,countryCode,regionName,city,isp,org,lat,lon,query";
const MAX_MMDB_DOWNLOAD_BYTES: u64 = 160 * 1024 * 1024;
const MAX_BATCH_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_CACHE_ENTRIES: usize = 8192;
const CACHE_TTL_SECS: i64 = 30 * 86_400;
const NEGATIVE_RETRY_SECS: i64 = 600;
const BATCH_SIZE: usize = 100;

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GeoInfo {
    /// ISO 3166-1 alpha-2 ("CN", "US", "JP") or special tag ("LAN", "TUN", "CGNAT", "LINK", "LOCAL", "MULTI", "RES").
    pub code: String,
    pub zh: String,
    pub en: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub city: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub isp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub special: bool,
}

impl GeoInfo {
    pub fn location_summary(&self, english: bool) -> String {
        let mut parts = Vec::new();
        if !self.region.is_empty() {
            parts.push(self.region.as_str());
        }
        if !self.city.is_empty() && !self.city.eq_ignore_ascii_case(&self.region) {
            parts.push(self.city.as_str());
        }
        if parts.is_empty() && self.special {
            return if english {
                self.en.clone()
            } else {
                self.zh.clone()
            };
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedEntry {
    info: GeoInfo,
    at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct GeoConfig {
    online_enabled: bool,
    custom_db_path: Option<String>,
}

impl Default for GeoConfig {
    fn default() -> Self {
        Self {
            online_enabled: true,
            custom_db_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct GeoStatus {
    /// "mmdb" | "online" | "local"
    pub mode: String,
    pub online_enabled: bool,
    pub db_path: Option<String>,
    pub db_name: Option<String>,
    pub db_type: Option<String>,
    pub db_built_at: Option<i64>,
    pub db_size: u64,
    pub cache_count: usize,
    pub pending_count: usize,
    pub downloading: bool,
    pub download_kind: Option<String>,
    pub downloaded: u64,
    pub total: u64,
    pub speed_bps: u64,
    pub error: Option<String>,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn special_to_geo(ip: IpAddr) -> Option<GeoInfo> {
    let sp = classify_special(ip)?;
    Some(GeoInfo {
        code: sp.code.to_owned(),
        zh: sp.zh.to_owned(),
        en: sp.en.to_owned(),
        region: sp.detail_zh.to_owned(),
        city: String::new(),
        isp: String::new(),
        lat: None,
        lon: None,
        special: true,
    })
}

fn mmdb_record_to_geo(rec: mmdb::MmdbRecord) -> GeoInfo {
    let code = rec.iso_code.to_ascii_uppercase();
    let meta = lookup_country(&code);
    let zh = meta
        .map(|m| m.zh.to_owned())
        .or_else(|| (!rec.country_zh.is_empty()).then_some(rec.country_zh.clone()))
        .or_else(|| (!rec.country_en.is_empty()).then_some(rec.country_en.clone()))
        .unwrap_or_else(|| code.clone());
    let en = meta
        .map(|m| m.en.to_owned())
        .or_else(|| (!rec.country_en.is_empty()).then_some(rec.country_en.clone()))
        .unwrap_or_else(|| code.clone());
    let region = if !rec.region_zh.is_empty() {
        rec.region_zh
    } else {
        rec.region_en
    };
    let city = if !rec.city_zh.is_empty() {
        rec.city_zh
    } else {
        rec.city_en
    };
    let (lat, lon) = match (rec.lat, rec.lon) {
        (Some(la), Some(lo)) if la.is_finite() && lo.is_finite() => (Some(la), Some(lo)),
        _ => meta.map_or((None, None), |m| (Some(m.lat), Some(m.lon))),
    };
    GeoInfo {
        code,
        zh,
        en,
        region,
        city,
        isp: rec.isp,
        lat,
        lon,
        special: false,
    }
}

fn parse_online_entry(item: &Value) -> Option<(String, GeoInfo)> {
    if item["status"].as_str() != Some("success") {
        return None;
    }
    let ip = item["query"].as_str()?.trim().to_owned();
    let code = item["countryCode"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if ip.is_empty() || code.len() != 2 {
        return None;
    }
    let meta = lookup_country(&code);
    let zh = meta
        .map(|m| m.zh.to_owned())
        .or_else(|| {
            item["country"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| code.clone());
    let en = meta
        .map(|m| m.en.to_owned())
        .or_else(|| {
            item["country"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| code.clone());
    let region = item["regionName"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let city = item["city"].as_str().unwrap_or_default().trim().to_owned();
    let isp = item["isp"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| item["org"].as_str().filter(|s| !s.trim().is_empty()))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let (lat, lon) = match (item["lat"].as_f64(), item["lon"].as_f64()) {
        (Some(la), Some(lo)) if la.is_finite() && lo.is_finite() => (Some(la), Some(lo)),
        _ => meta.map_or((None, None), |m| (Some(m.lat), Some(m.lon))),
    };
    Some((
        ip,
        GeoInfo {
            code,
            zh,
            en,
            region,
            city,
            isp,
            lat,
            lon,
            special: false,
        },
    ))
}

struct LoadedDb {
    path: PathBuf,
    reader: MmdbReader,
}

struct Inner {
    dir: PathBuf,
    smoke: bool,
    config: GeoConfig,
    db: Option<LoadedDb>,
    cache: HashMap<String, CachedEntry>,
    failed: HashMap<String, i64>,
    queue: VecDeque<String>,
    queued: HashSet<String>,
    downloading: bool,
    download_kind: Option<String>,
    downloaded: u64,
    total: u64,
    speed_bps: u64,
    error: Option<String>,
    dirty_cache: bool,
}

pub struct GeoIpManager {
    inner: Arc<Mutex<Inner>>,
    wake: Arc<Condvar>,
    cancel_dl: Arc<AtomicBool>,
    emit: Arc<dyn Fn(String) + Send + Sync>,
    stop: Arc<AtomicBool>,
}

impl GeoIpManager {
    pub fn new(root_dir: &Path, smoke: bool, emit: Arc<dyn Fn(String) + Send + Sync>) -> Arc<Self> {
        let dir = root_dir.join("GeoIP");
        let config = if smoke {
            GeoConfig {
                online_enabled: false,
                custom_db_path: None,
            }
        } else {
            load_config(&dir)
        };
        let cache = if smoke {
            HashMap::new()
        } else {
            load_cache(&dir)
        };
        let mut error = None;
        let db = if smoke {
            None
        } else {
            discover_db(&dir, config.custom_db_path.as_deref(), &mut error)
        };

        let manager = Arc::new(Self {
            inner: Arc::new(Mutex::new(Inner {
                dir,
                smoke,
                config,
                db,
                cache,
                failed: HashMap::new(),
                queue: VecDeque::new(),
                queued: HashSet::new(),
                downloading: false,
                download_kind: None,
                downloaded: 0,
                total: 0,
                speed_bps: 0,
                error,
                dirty_cache: false,
            })),
            wake: Arc::new(Condvar::new()),
            cancel_dl: Arc::new(AtomicBool::new(false)),
            emit,
            stop: Arc::new(AtomicBool::new(false)),
        });

        if !smoke {
            let worker_ref = Arc::clone(&manager);
            let _ = thread::Builder::new()
                .name("desktop-geoip".into())
                .spawn(move || worker_ref.worker_loop());
        }
        manager
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.cancel_dl.store(true, Ordering::SeqCst);
        self.wake.notify_all();
        if let Ok(mut guard) = self.inner.lock()
            && guard.dirty_cache
            && !guard.smoke
        {
            let _ = save_cache(&guard.dir, &guard.cache);
            guard.dirty_cache = false;
        }
    }

    pub fn status(&self) -> GeoStatus {
        let guard = self.inner.lock().unwrap();
        status_from(&guard)
    }

    pub fn emit_status(&self) {
        let st = self.status();
        if let Ok(json) = serde_json::to_string(&st) {
            (self.emit)(format!("window.geoStatus&&window.geoStatus({json})"));
        }
    }

    fn emit_updates(&self, updates: &HashMap<String, GeoInfo>) {
        if updates.is_empty() {
            return;
        }
        if let Ok(json) = serde_json::to_string(updates) {
            (self.emit)(format!("window.geoUpdate&&window.geoUpdate({json})"));
        }
    }

    /// Synchronously resolves any IP that is special, present in the loaded MMDB,
    /// or already cached on disk. Queues uncached public IPs for background online
    /// lookup when online mode is active and no MMDB is loaded.
    pub fn resolve_many<I, S>(&self, ips: I) -> HashMap<String, GeoInfo>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = HashMap::new();
        let mut to_queue = Vec::new();
        let now = now_secs();
        let mut guard = self.inner.lock().unwrap();
        let has_db = guard.db.is_some();
        let online_ok = !guard.smoke && !has_db && guard.config.online_enabled;

        for raw in ips {
            let key = raw.as_ref().trim();
            if key.is_empty() || out.contains_key(key) {
                continue;
            }
            let Ok(parsed) = key.parse::<IpAddr>() else {
                continue;
            };
            let canonical = parsed.to_canonical();
            if let Some(sp) = special_to_geo(canonical) {
                out.insert(key.to_owned(), sp);
                continue;
            }
            if let Some(loaded) = &guard.db {
                if let Some(rec) = loaded.reader.lookup(canonical) {
                    out.insert(key.to_owned(), mmdb_record_to_geo(rec));
                }
                continue;
            }
            if let Some(entry) = guard.cache.get(key)
                && now.saturating_sub(entry.at) <= CACHE_TTL_SECS
            {
                out.insert(key.to_owned(), entry.info.clone());
                continue;
            }
            if online_ok {
                let recently_failed = guard
                    .failed
                    .get(key)
                    .is_some_and(|&t| now.saturating_sub(t) < NEGATIVE_RETRY_SECS);
                if !recently_failed && !guard.queued.contains(key) {
                    to_queue.push(key.to_owned());
                }
            }
        }

        if !to_queue.is_empty() {
            for ip in to_queue {
                if guard.queue.len() >= 1024 {
                    break;
                }
                if guard.queued.insert(ip.clone()) {
                    guard.queue.push_back(ip);
                }
            }
            drop(guard);
            self.wake.notify_one();
        }
        out
    }

    pub fn lookup_cached_only(&self, ip_str: &str) -> Option<GeoInfo> {
        let parsed = ip_str.trim().parse::<IpAddr>().ok()?.to_canonical();
        if let Some(sp) = special_to_geo(parsed) {
            return Some(sp);
        }
        let guard = self.inner.lock().unwrap();
        if let Some(loaded) = &guard.db {
            return loaded.reader.lookup(parsed).map(mmdb_record_to_geo);
        }
        guard.cache.get(ip_str.trim()).map(|e| e.info.clone())
    }

    pub fn set_online(&self, enabled: bool) -> Result<()> {
        let mut guard = self.inner.lock().unwrap();
        if guard.smoke {
            return Ok(());
        }
        guard.config.online_enabled = enabled;
        guard.error = None;
        save_config(&guard.dir, &guard.config)?;
        drop(guard);
        self.wake.notify_one();
        self.emit_status();
        Ok(())
    }

    pub fn select_db(&self, path: PathBuf) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mmdb")),
            "请选择 .mmdb 格式的 GeoIP 数据库文件"
        );
        let reader = MmdbReader::open(&path)?;
        let mut guard = self.inner.lock().unwrap();
        guard.config.custom_db_path = Some(path.to_string_lossy().into_owned());
        guard.db = Some(LoadedDb { path, reader });
        guard.error = None;
        guard.queue.clear();
        guard.queued.clear();
        save_config(&guard.dir, &guard.config)?;
        drop(guard);
        self.emit_status();
        Ok(())
    }

    pub fn clear_db(&self) -> Result<()> {
        let mut guard = self.inner.lock().unwrap();
        if guard.smoke {
            return Ok(());
        }
        guard.config.custom_db_path = None;
        // Also remove any managed GeoIP mmdb in our GeoIP directory if user explicitly removes DB.
        if let Some(loaded) = guard.db.take()
            && loaded.path.parent() == Some(guard.dir.as_path())
        {
            let _ = fs::remove_file(&loaded.path);
        }
        guard.error = None;
        save_config(&guard.dir, &guard.config)?;
        drop(guard);
        self.emit_status();
        Ok(())
    }

    pub fn clear_cache(&self) -> Result<()> {
        let mut guard = self.inner.lock().unwrap();
        guard.cache.clear();
        guard.failed.clear();
        guard.dirty_cache = false;
        let _ = fs::remove_file(guard.dir.join("cache.json"));
        drop(guard);
        self.emit_status();
        Ok(())
    }

    pub fn cancel_download(&self) {
        self.cancel_dl.store(true, Ordering::SeqCst);
    }

    pub fn download_db(self: &Arc<Self>, kind: &str) -> Result<()> {
        let (url, filename) = match kind {
            "city" => (CITY_MMDB_URL, "GeoLite2-City.mmdb"),
            "country" => (COUNTRY_MMDB_URL, "GeoLite2-Country.mmdb"),
            _ => bail!("不支持的数据库类型"),
        };
        let dir = {
            let mut guard = self.inner.lock().unwrap();
            if guard.smoke {
                return Ok(());
            }
            if guard.downloading {
                return Ok(());
            }
            guard.downloading = true;
            guard.download_kind = Some(kind.to_owned());
            guard.downloaded = 0;
            guard.total = 0;
            guard.speed_bps = 0;
            guard.error = None;
            guard.dir.clone()
        };
        self.cancel_dl.store(false, Ordering::SeqCst);
        self.emit_status();

        let mgr = Arc::clone(self);
        let kind_owned = kind.to_owned();
        thread::Builder::new()
            .name("geoip-download".into())
            .spawn(move || {
                let outcome = (|| -> Result<(PathBuf, MmdbReader)> {
                    fs::create_dir_all(&dir).context("创建 GeoIP 目录失败")?;
                    let dest = dir.join(filename);
                    let tmp = dir.join(format!("{filename}.part"));
                    let _ = fs::remove_file(&tmp);
                    let mut file = File::create(&tmp).context("创建临时 MMDB 文件失败")?;
                    let started = Instant::now();
                    let mut last_push = Instant::now();
                    let result = http_download_mmdb(
                        url,
                        Some(&mgr.cancel_dl),
                        |chunk, downloaded, total| {
                            file.write_all(chunk)?;
                            if last_push.elapsed() >= Duration::from_millis(200) {
                                let elapsed = started.elapsed().as_secs_f64().max(0.05);
                                let speed = (downloaded as f64 / elapsed) as u64;
                                if let Ok(mut guard) = mgr.inner.lock() {
                                    guard.downloaded = downloaded;
                                    guard.total = total.unwrap_or(0);
                                    guard.speed_bps = speed;
                                }
                                mgr.emit_status();
                                last_push = Instant::now();
                            }
                            Ok(())
                        },
                    );
                    drop(file);
                    if let Err(err) = result {
                        let _ = fs::remove_file(&tmp);
                        return Err(err);
                    }
                    let reader = MmdbReader::open(&tmp).inspect_err(|_| {
                        let _ = fs::remove_file(&tmp);
                    })?;
                    let _ = fs::remove_file(&dest);
                    fs::rename(&tmp, &dest).context("写入 MMDB 文件失败")?;
                    Ok((dest, reader))
                })();

                {
                    let mut guard = mgr.inner.lock().unwrap();
                    guard.downloading = false;
                    guard.download_kind = None;
                    guard.speed_bps = 0;
                    match outcome {
                        Ok((dest, reader)) => {
                            guard.config.custom_db_path = Some(dest.to_string_lossy().into_owned());
                            let _ = save_config(&guard.dir, &guard.config);
                            guard.db = Some(LoadedDb { path: dest, reader });
                            guard.error = None;
                            guard.queue.clear();
                            guard.queued.clear();
                            let msg = if kind_owned == "city" {
                                "GeoLite2-City 离线库已就绪"
                            } else {
                                "GeoLite2-Country 离线库已就绪"
                            };
                            (mgr.emit)(format!("toast({})", json!(msg)));
                        }
                        Err(err) => {
                            let cancelled = mgr.cancel_dl.load(Ordering::Relaxed);
                            guard.error = (!cancelled).then(|| err.to_string());
                            if cancelled {
                                (mgr.emit)("toast('已取消下载 GeoIP 数据库')".into());
                            }
                        }
                    }
                }
                mgr.emit_status();
            })
            .ok();
        Ok(())
    }

    fn worker_loop(&self) {
        let mut next_allowed = Instant::now();
        loop {
            let batch = {
                let mut guard = self.inner.lock().unwrap();
                while !self.stop.load(Ordering::Relaxed)
                    && (guard.queue.is_empty()
                        || guard.db.is_some()
                        || !guard.config.online_enabled)
                {
                    guard = self.wake.wait(guard).unwrap();
                }
                if self.stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut items = Vec::with_capacity(BATCH_SIZE);
                while items.len() < BATCH_SIZE {
                    let Some(ip) = guard.queue.pop_front() else {
                        break;
                    };
                    guard.queued.remove(&ip);
                    items.push(ip);
                }
                items
            };
            if batch.is_empty() {
                continue;
            }
            let now_inst = Instant::now();
            if next_allowed > now_inst {
                let wait = next_allowed - now_inst;
                let guard = self.inner.lock().unwrap();
                let _ = self.wake.wait_timeout(guard, wait);
                if self.stop.load(Ordering::Relaxed) {
                    break;
                }
            }

            match query_ip_api_batch(&batch) {
                Ok((resolved, wait_secs)) => {
                    let ts = now_secs();
                    let mut pushed = HashMap::new();
                    {
                        let mut guard = self.inner.lock().unwrap();
                        for ip in &batch {
                            if let Some(info) = resolved.get(ip) {
                                guard.cache.insert(
                                    ip.clone(),
                                    CachedEntry {
                                        info: info.clone(),
                                        at: ts,
                                    },
                                );
                                guard.failed.remove(ip);
                                pushed.insert(ip.clone(), info.clone());
                            } else {
                                guard.failed.insert(ip.clone(), ts);
                            }
                        }
                        trim_cache(&mut guard.cache);
                        guard.error = None;
                        guard.dirty_cache = true;
                        let _ = save_cache(&guard.dir, &guard.cache);
                        guard.dirty_cache = false;
                    }
                    self.emit_updates(&pushed);
                    self.emit_status();
                    next_allowed = Instant::now() + Duration::from_secs(wait_secs.max(4));
                }
                Err(err) => {
                    let ts = now_secs();
                    {
                        let mut guard = self.inner.lock().unwrap();
                        for ip in &batch {
                            guard.failed.insert(ip.clone(), ts);
                        }
                        guard.error = Some(err.to_string());
                    }
                    self.emit_status();
                    next_allowed = Instant::now() + Duration::from_secs(15);
                }
            }
        }
    }
}

/// Extract IPs from live frame (`hosts` & `connections`) and attach incremental `geo` map.
pub struct FrameGeoEnricher {
    manager: Arc<GeoIpManager>,
    sent: HashMap<String, GeoInfo>,
}

impl FrameGeoEnricher {
    pub fn new(manager: Arc<GeoIpManager>) -> Self {
        Self {
            manager,
            sent: HashMap::new(),
        }
    }

    pub fn update(&mut self, frame: &mut Value) {
        let mut ips = HashSet::new();
        if let Some(hosts) = frame["hosts"].as_array() {
            for h in hosts {
                if let Some(ip) = h["ip"].as_str() {
                    ips.insert(ip.to_owned());
                }
            }
        }
        if let Some(conns) = frame["connections"].as_array() {
            for c in conns {
                if let Some(remote) = c["remote"].as_str()
                    && let Ok(addr) = remote.parse::<SocketAddr>()
                {
                    ips.insert(addr.ip().to_canonical().to_string());
                }
            }
        }
        if ips.is_empty() {
            return;
        }
        let resolved = self.manager.resolve_many(ips.iter());
        let mut delta = HashMap::new();
        for (ip, info) in resolved {
            if self.sent.get(&ip) != Some(&info) {
                self.sent.insert(ip.clone(), info.clone());
                delta.insert(ip, info);
            }
        }
        if self.sent.len() > 4096 {
            self.sent.retain(|k, _| ips.contains(k));
        }
        if !delta.is_empty() {
            frame["geo"] = json!(delta);
        }
    }
}

fn status_from(inner: &Inner) -> GeoStatus {
    let mode = if inner.db.is_some() {
        "mmdb"
    } else if inner.config.online_enabled && !inner.smoke {
        "online"
    } else {
        "local"
    };
    let (db_path, db_name, db_type, db_built_at, db_size) = match &inner.db {
        Some(loaded) => {
            let meta = loaded.reader.metadata();
            (
                Some(loaded.path.to_string_lossy().into_owned()),
                loaded
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned()),
                Some(meta.database_type.clone()),
                (meta.build_epoch > 0).then_some(meta.build_epoch as i64 * 1000),
                loaded.reader.byte_len() as u64,
            )
        }
        None => (None, None, None, None, 0),
    };
    GeoStatus {
        mode: mode.to_owned(),
        online_enabled: inner.config.online_enabled,
        db_path,
        db_name,
        db_type,
        db_built_at,
        db_size,
        cache_count: inner.cache.len(),
        pending_count: inner.queue.len(),
        downloading: inner.downloading,
        download_kind: inner.download_kind.clone(),
        downloaded: inner.downloaded,
        total: inner.total,
        speed_bps: inner.speed_bps,
        error: inner.error.clone(),
    }
}

fn discover_db(dir: &Path, custom: Option<&str>, error: &mut Option<String>) -> Option<LoadedDb> {
    if let Some(raw) = custom {
        let p = PathBuf::from(raw);
        if p.is_file() {
            match MmdbReader::open(&p) {
                Ok(reader) => return Some(LoadedDb { path: p, reader }),
                Err(err) => *error = Some(format!("加载已配置 MMDB 失败 · {err}")),
            }
        }
    }
    for name in [
        "GeoLite2-City.mmdb",
        "GeoLite2-Country.mmdb",
        "Country.mmdb",
    ] {
        let p = dir.join(name);
        if p.is_file()
            && let Ok(reader) = MmdbReader::open(&p)
        {
            return Some(LoadedDb { path: p, reader });
        }
    }
    None
}

fn load_config(dir: &Path) -> GeoConfig {
    let path = dir.join("config.json");
    fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_config(dir: &Path, cfg: &GeoConfig) -> Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("config.json");
    let tmp = dir.join(format!("config.{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec_pretty(cfg)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn load_cache(dir: &Path) -> HashMap<String, CachedEntry> {
    let path = dir.join("cache.json");
    let Ok(bytes) = fs::read(&path) else {
        return HashMap::new();
    };
    let Ok(mut map) = serde_json::from_slice::<HashMap<String, CachedEntry>>(&bytes) else {
        return HashMap::new();
    };
    let now = now_secs();
    map.retain(|_, v| now.saturating_sub(v.at) <= CACHE_TTL_SECS);
    trim_cache(&mut map);
    map
}

fn save_cache(dir: &Path, cache: &HashMap<String, CachedEntry>) -> Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("cache.json");
    let tmp = dir.join(format!("cache.{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(cache)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn trim_cache(cache: &mut HashMap<String, CachedEntry>) {
    if cache.len() <= MAX_CACHE_ENTRIES {
        return;
    }
    let mut keys: Vec<(String, i64)> = cache.iter().map(|(k, v)| (k.clone(), v.at)).collect();
    keys.sort_unstable_by_key(|(_, at)| *at);
    let drop_count = cache.len().saturating_sub(MAX_CACHE_ENTRIES);
    for (k, _) in keys.into_iter().take(drop_count) {
        cache.remove(&k);
    }
}

pub fn pick_mmdb_file() -> Result<Option<PathBuf>> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::w;

    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = init.is_ok();
        let result = (|| -> Result<Option<PathBuf>> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let opts = dialog.GetOptions()?;
            dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
            dialog.SetTitle(w!("选择 GeoIP 离线数据库 (.mmdb)"))?;
            let specs = [COMDLG_FILTERSPEC {
                pszName: w!("MaxMind GeoIP 数据库 (*.mmdb)"),
                pszSpec: w!("*.mmdb"),
            }];
            let _ = dialog.SetFileTypes(&specs);
            if dialog.Show(None).is_err() {
                return Ok(None);
            }
            let item = dialog.GetResult()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let text = raw.to_string()?;
            CoTaskMemFree(Some(raw.0.cast()));
            Ok(Some(PathBuf::from(text)))
        })();
        if need_uninit {
            CoUninitialize();
        }
        result
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct WinHttpHandle(*mut core::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn open_session(receive_timeout_ms: i32) -> Result<WinHttpHandle> {
    let agent = wide(&format!("FlowLens/{}", env!("CARGO_PKG_VERSION")));
    let mut handle = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if handle.is_null() {
        handle = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
    }
    ensure!(!handle.is_null(), "初始化网络会话失败");
    let session = WinHttpHandle(handle);
    unsafe {
        let protocols = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        let _ = WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&raw const protocols).cast(),
            size_of::<u32>() as u32,
        );
        let _ = WinHttpSetTimeouts(session.0, 8_000, 12_000, 12_000, receive_timeout_ms);
    }
    Ok(session)
}

fn query_header_string(
    request: *mut core::ffi::c_void,
    level: u32,
    custom_name: Option<&str>,
) -> Option<String> {
    let name_w = custom_name.map(wide);
    let name_ptr = name_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            request,
            level,
            name_ptr,
            std::ptr::null_mut(),
            &raw mut len,
            std::ptr::null_mut(),
        );
    }
    if len == 0 || len > 16384 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 1];
    let mut buf_bytes = (buf.len() * size_of::<u16>()) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            level,
            name_ptr,
            buf.as_mut_ptr().cast(),
            &raw mut buf_bytes,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let units = (buf_bytes as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..units]).trim().to_owned())
}

fn query_status_code(request: *mut core::ffi::c_void) -> Result<u32> {
    let mut status: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &raw mut size,
            std::ptr::null_mut(),
        )
    };
    ensure!(ok != 0, "读取响应状态码失败");
    Ok(status)
}

fn query_ip_api_batch(ips: &[String]) -> Result<(HashMap<String, GeoInfo>, u64)> {
    let session = open_session(15_000)?;
    let host_w = wide(IP_API_BATCH_HOST);
    let path_w = wide(IP_API_BATCH_PATH);
    let post_w = wide("POST");
    let headers_w = wide("Content-Type: application/json\r\n");
    let body = serde_json::to_vec(ips)?;

    let conn_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), 80, 0) };
    ensure!(!conn_raw.is_null(), "无法连接 GeoIP 查询服务");
    let conn = WinHttpHandle(conn_raw);

    let req_raw = unsafe {
        WinHttpOpenRequest(
            conn.0,
            post_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    ensure!(!req_raw.is_null(), "创建 GeoIP 请求失败");
    let req = WinHttpHandle(req_raw);

    let sent = unsafe {
        WinHttpSendRequest(
            req.0,
            headers_w.as_ptr(),
            (headers_w.len() - 1) as u32,
            body.as_ptr().cast(),
            body.len() as u32,
            body.len() as u32,
            0,
        )
    };
    ensure!(sent != 0, "发送 GeoIP 查询失败，请检查网络连接");
    let received = unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) };
    ensure!(received != 0, "等待 GeoIP 响应超时");

    let status = query_status_code(req.0)?;
    let rl = query_header_string(req.0, WINHTTP_QUERY_CUSTOM, Some("X-Rl"))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(10);
    let ttl = query_header_string(req.0, WINHTTP_QUERY_CUSTOM, Some("X-Ttl"))
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(5);

    if status == 429 {
        return Err(anyhow!(
            "GeoIP 在线查询触发限流，将在 {} 秒后重试",
            ttl.max(15)
        ));
    }
    ensure!(status == 200, "GeoIP 服务返回异常状态码 HTTP {status}");

    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let mut read = 0u32;
        let ok = unsafe {
            WinHttpReadData(
                req.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &raw mut read,
            )
        };
        ensure!(ok != 0, "读取 GeoIP 响应失败");
        if read == 0 {
            break;
        }
        out.extend_from_slice(&buf[..read as usize]);
        ensure!(
            out.len() as u64 <= MAX_BATCH_RESPONSE_BYTES,
            "GeoIP 响应体积超限"
        );
    }

    let items: Value = serde_json::from_slice(&out).context("解析 GeoIP 响应失败")?;
    let mut resolved = HashMap::new();
    if let Some(arr) = items.as_array() {
        for item in arr {
            if let Some((ip, info)) = parse_online_entry(item) {
                resolved.insert(ip, info);
            }
        }
    }
    let wait_secs = if rl <= 1 { ttl.clamp(5, 65) } else { 4 };
    Ok((resolved, wait_secs))
}

fn is_allowed_mmdb_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    matches!(lower.as_str(), "github.com" | "api.github.com")
        || (lower.ends_with(".githubusercontent.com")
            && lower.len() > ".githubusercontent.com".len())
}

fn parse_https_url(url: &str) -> Result<(String, u16, String)> {
    ensure!(
        !url.is_empty() && url.len() <= 4096 && !url.chars().any(char::is_control),
        "无效的下载地址"
    );
    let rest = url
        .strip_prefix("https://")
        .context("仅允许通过 HTTPS 下载 GeoIP 数据库")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path) = match rest.find(['/', '?']) {
        Some(idx) => {
            let (a, p) = rest.split_at(idx);
            let normalized = if p.starts_with('/') {
                p.to_owned()
            } else {
                format!("/{p}")
            };
            (a, normalized)
        }
        None => (rest, "/".to_owned()),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@') && !authority.contains(' '),
        "无效的服务器地址"
    );
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse::<u16>().context("无效的端口号")?),
        None => (authority.to_owned(), 443),
    };
    ensure!(
        !host.is_empty() && is_allowed_mmdb_host(&host),
        "拒绝从非 GitHub 域名下载数据库: {host}"
    );
    Ok((host, port, path))
}

fn http_download_mmdb<F>(
    initial_url: &str,
    cancel: Option<&AtomicBool>,
    mut on_chunk: F,
) -> Result<u64>
where
    F: FnMut(&[u8], u64, Option<u64>) -> Result<()>,
{
    let session = open_session(60_000)?;
    let mut current_url = initial_url.to_owned();
    let get = wide("GET");

    for _hop in 0..=MAX_REDIRECTS {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            bail!("下载已取消");
        }
        let (host, port, path) = parse_https_url(&current_url)?;
        let host_w = wide(&host);
        let path_w = wide(&path);
        let conn_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        ensure!(!conn_raw.is_null(), "无法连接 GitHub 下载服务器");
        let conn = WinHttpHandle(conn_raw);

        let req_raw = unsafe {
            WinHttpOpenRequest(
                conn.0,
                get.as_ptr(),
                path_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        ensure!(!req_raw.is_null(), "创建下载请求失败");
        let req = WinHttpHandle(req_raw);

        let disable_redirects = WINHTTP_DISABLE_REDIRECTS;
        unsafe {
            let _ = WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disable_redirects).cast(),
                size_of::<u32>() as u32,
            );
        }

        let sent =
            unsafe { WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) };
        ensure!(sent != 0, "发送下载请求失败，请检查网络或代理设置");
        let received = unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) };
        ensure!(received != 0, "等待 GitHub 响应失败");

        let status = query_status_code(req.0)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = query_header_string(req.0, WINHTTP_QUERY_LOCATION, None)
                .context("重定向缺少目标地址")?;
            current_url = if location.starts_with('/') {
                format!("https://{host}{location}")
            } else {
                location
            };
            continue;
        }
        ensure!(status == 200, "下载失败，服务器返回 HTTP {status}");

        let content_length = query_header_string(req.0, WINHTTP_QUERY_CONTENT_LENGTH, None)
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(total) = content_length {
            ensure!(total <= MAX_MMDB_DOWNLOAD_BYTES, "数据库体积超出安全上限");
        }

        let mut buf = vec![0u8; 64 * 1024];
        let mut downloaded = 0u64;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                bail!("下载已取消");
            }
            let mut read = 0u32;
            let ok = unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &raw mut read,
                )
            };
            ensure!(ok != 0, "读取数据库响应中断");
            if read == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(u64::from(read));
            ensure!(
                downloaded <= MAX_MMDB_DOWNLOAD_BYTES,
                "数据库体积超出安全上限"
            );
            on_chunk(&buf[..read as usize], downloaded, content_length)?;
        }
        return Ok(downloaded);
    }
    bail!("下载重定向次数过多")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ip_api_batch_items_and_normalizes_country() {
        let payload = json!({
            "status": "success",
            "country": "澳大利亞",
            "countryCode": "AU",
            "regionName": "Queensland",
            "city": "South Brisbane",
            "lat": -27.4766,
            "lon": 153.0166,
            "isp": "Cloudflare, Inc",
            "query": "1.1.1.1"
        });
        let (ip, info) = parse_online_entry(&payload).unwrap();
        assert_eq!(ip, "1.1.1.1");
        assert_eq!(info.code, "AU");
        assert_eq!(info.zh, "澳大利亚");
        assert_eq!(info.en, "Australia");
        assert_eq!(info.region, "Queensland");
        assert_eq!(info.city, "South Brisbane");
        assert_eq!(info.isp, "Cloudflare, Inc");
        assert!(!info.special);
    }

    #[test]
    fn resolves_special_ips_offline_without_network() {
        let tmp = std::env::temp_dir().join(format!("flowlens-geoip-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mgr = GeoIpManager::new(&tmp, true, Arc::new(|_| {}));
        let res = mgr.resolve_many(["198.18.0.1", "192.168.0.103", "8.8.8.8"]);
        assert_eq!(res["198.18.0.1"].code, "TUN");
        assert!(res["198.18.0.1"].special);
        assert_eq!(res["192.168.0.103"].code, "LAN");
        assert!(!res.contains_key("8.8.8.8"));
        mgr.shutdown();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validates_mmdb_download_hosts() {
        assert!(parse_https_url(CITY_MMDB_URL).is_ok());
        assert!(parse_https_url("https://objects.githubusercontent.com/a/b.mmdb").is_ok());
        assert!(parse_https_url("http://github.com/a.mmdb").is_err());
        assert!(parse_https_url("https://evil.example.com/a.mmdb").is_err());
    }
}
