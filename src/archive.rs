//! Monthly cold archive shards with multi-path RAID-1 mirroring, SHA-256 integrity
//! verification, automatic mirror healing (resilver), and rotated log archiving.
//!
//! Layout inside each configured archive directory:
//!   <target>/
//!     manifest.json                 -- atomic index of shards & archived logs with SHA-256
//!     shards/YYYY-MM.sqlite3        -- compact, read-only SQLite 3 (DELETE journal, VACUUMed)
//!     logs/service-<stamp>.log      -- archived diagnostic service logs

use crate::update::sha256_file;
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Local, NaiveDate, NaiveTime};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const APP_ID: i32 = 0x464C4E53; // FLNS
const SCHEMA: i32 = 1;
const MANIFEST_VERSION: u32 = 1;
pub const MAX_TARGETS: usize = 8;
const STATE_FILE: &str = "archive-state.json";
const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveConfig {
    pub enabled: bool,
    pub targets: Vec<String>,
    /// Keep daily rollups resident in the SSD hot DB for instant multi-decade overviews.
    pub keep_daily_hot: bool,
    /// Strict RAID-1 guard: only prune hot DB rows once ALL configured targets have
    /// verified copies of the completed month shard.
    pub require_all_mirrors: bool,
    /// Archive rotated diagnostic service logs before local expiration deletes them.
    pub archive_logs: bool,
}

impl Default for ArchiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            targets: Vec::new(),
            keep_daily_hot: true,
            require_all_mirrors: true,
            archive_logs: true,
        }
    }
}

impl ArchiveConfig {
    pub fn normalized(&self) -> Self {
        let mut seen = BTreeSet::new();
        let mut targets = Vec::new();
        for raw in &self.targets {
            let clean = normalize_slashes(raw.trim());
            if clean.is_empty() {
                continue;
            }
            let key = clean.to_ascii_lowercase();
            if seen.insert(key) {
                targets.push(clean);
            }
        }
        Self {
            enabled: self.enabled,
            targets,
            keep_daily_hot: self.keep_daily_hot,
            require_all_mirrors: self.require_all_mirrors,
            archive_logs: self.archive_logs,
        }
    }

    pub fn valid(&self) -> bool {
        if self.targets.len() > MAX_TARGETS {
            return false;
        }
        if self.enabled && self.targets.is_empty() {
            return false;
        }
        let mut seen = BTreeSet::new();
        for raw in &self.targets {
            let Ok(path) = validate_target_path(raw) else {
                return false;
            };
            let key = path.to_string_lossy().to_ascii_lowercase();
            if !seen.insert(key) {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardMeta {
    pub month: String,
    pub first_day: i64,
    pub last_day: i64,
    pub sha256: String,
    pub bytes: u64,
    pub coverage_rows: u64,
    pub counter_rows: u64,
    pub event_rows: u64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogMeta {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
    pub archived_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub version: u32,
    pub updated_at: i64,
    pub shards: BTreeMap<String, ShardMeta>,
    pub logs: BTreeMap<String, LogMeta>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetState {
    pub shards: BTreeSet<String>,
    pub logs: BTreeSet<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveState {
    pub version: u32,
    pub shards: BTreeMap<String, ShardMeta>,
    pub logs: BTreeMap<String, LogMeta>,
    pub targets: BTreeMap<String, TargetState>,
    pub last_sync_at: i64,
    pub last_verify_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TargetStatus {
    pub path: String,
    pub online: bool,
    pub shard_count: usize,
    pub log_count: usize,
    pub total_bytes: u64,
    pub missing_shards: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArchiveStatus {
    pub enabled: bool,
    pub syncing: bool,
    pub shard_count: usize,
    pub log_count: usize,
    pub total_bytes: u64,
    pub oldest_month: Option<String>,
    pub newest_month: Option<String>,
    pub last_sync_at: i64,
    pub last_verify_at: i64,
    pub prune_paused: bool,
    pub prune_pause_reason: Option<String>,
    pub last_message: Option<String>,
    pub error: Option<String>,
    pub targets: Vec<TargetStatus>,
}

#[derive(Debug, Clone, Default)]
pub struct SyncOutcome {
    pub status: ArchiveStatus,
    pub safe_prune_before: Option<i64>,
    pub newly_archived: usize,
    pub healed: usize,
}

#[derive(Debug, Clone, Default)]
pub struct VerifyOutcome {
    pub status: ArchiveStatus,
    #[allow(dead_code)]
    pub checked: usize,
    pub repaired: usize,
    pub corrupted: usize,
}

fn normalize_slashes(raw: &str) -> String {
    let mut s = raw.replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// Validate a local Windows archive directory path.
/// Rejects relative paths, UNC/device paths, parent traversal, bare drive roots,
/// and protected Windows/FlowLens system directories.
pub fn validate_target_path(raw: &str) -> Result<PathBuf> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= 240,
        "归档路径不能为空且不能超过 240 个字符"
    );
    ensure!(
        !trimmed.chars().any(char::is_control),
        "归档路径包含无效控制字符"
    );
    ensure!(
        !trimmed.starts_with(r"\\"),
        "暂仅支持本机磁盘目录路径（如 D:\\FlowLensArchive）"
    );
    let normalized = normalize_slashes(trimmed);
    let bytes = normalized.as_bytes();
    ensure!(
        bytes.len() >= 4 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\',
        "请使用带盘符的本机子目录路径（如 D:\\FlowLensArchive）"
    );
    let tail = &normalized[3..];
    ensure!(
        !tail
            .chars()
            .any(|c| matches!(c, ':' | '"' | '<' | '>' | '|' | '*' | '?')),
        "归档路径包含非法文件名字符"
    );
    let path = PathBuf::from(&normalized);
    let mut normal_segments = 0usize;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                ensure!(
                    !s.is_empty() && !s.ends_with(' ') && !s.ends_with('.'),
                    "归档目录名称无效"
                );
                normal_segments += 1;
            }
            Component::ParentDir | Component::CurDir => {
                bail!("归档路径不允许包含相对目录片段");
            }
        }
    }
    ensure!(
        normal_segments >= 1,
        "请指定磁盘下的子目录（例如 D:\\FlowLensArchive），不要直接使用盘符根目录"
    );
    let lower = normalized.to_ascii_lowercase();
    let tail_lower = &lower[2..]; // starts with '\'
    const BLOCKED_PREFIXES: &[&str] = &[
        "\\windows",
        "\\program files",
        "\\program files (x86)",
        "\\programdata\\flowlens",
        "\\recovery",
        "\\$recycle.bin",
        "\\system volume information",
    ];
    for blocked in BLOCKED_PREFIXES {
        if tail_lower == *blocked
            || tail_lower
                .strip_prefix(blocked)
                .is_some_and(|rest| rest.starts_with('\\'))
        {
            bail!("不能将系统目录或 FlowLens 主数据目录设为归档目标");
        }
    }
    Ok(path)
}

fn target_key(path: &Path) -> String {
    normalize_slashes(&path.to_string_lossy()).to_ascii_lowercase()
}

fn reject_reparse_point(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "归档路径不允许使用符号链接或目录联接：{}",
                path.display()
            );
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn drive_root(path: &Path) -> Option<PathBuf> {
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
        Some(PathBuf::from(&s[..3]))
    } else {
        None
    }
}

fn ensure_target_ready(root: &Path) -> Result<()> {
    let drive = drive_root(root).context("归档目标缺少盘符")?;
    ensure!(
        drive.exists(),
        "归档磁盘当前离线或未挂载（{}）",
        drive.display()
    );
    reject_reparse_point(root)?;
    fs::create_dir_all(root).with_context(|| format!("创建归档目录失败：{}", root.display()))?;
    reject_reparse_point(root)?;
    for sub in ["shards", "logs"] {
        let dir = root.join(sub);
        reject_reparse_point(&dir)?;
        fs::create_dir_all(&dir)
            .with_context(|| format!("创建归档子目录失败：{}", dir.display()))?;
        reject_reparse_point(&dir)?;
    }
    Ok(())
}

pub fn date_key(date: NaiveDate) -> i64 {
    date.and_time(NaiveTime::MIN).and_utc().timestamp()
}

pub fn month_of_day(day: i64) -> Option<String> {
    DateTime::from_timestamp(day, 0).map(|dt| dt.format("%Y-%m").to_string())
}

pub fn current_local_month() -> String {
    Local::now().format("%Y-%m").to_string()
}

pub fn valid_month(month: &str) -> bool {
    let b = month.as_bytes();
    if b.len() != 7 || b[4] != b'-' {
        return false;
    }
    let Ok(y) = month[0..4].parse::<i32>() else {
        return false;
    };
    let Ok(m) = month[5..7].parse::<u32>() else {
        return false;
    };
    (1970..=9999).contains(&y) && (1..=12).contains(&m)
}

pub fn month_bounds(month: &str) -> Result<(i64, i64)> {
    ensure!(valid_month(month), "归档月份格式无效：{month}");
    let year: i32 = month[0..4].parse()?;
    let mon: u32 = month[5..7].parse()?;
    let first = NaiveDate::from_ymd_opt(year, mon, 1).context("月份起始日无效")?;
    let next = if mon == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1).context("下月起始日无效")?
    } else {
        NaiveDate::from_ymd_opt(year, mon + 1, 1).context("下月起始日无效")?
    };
    let last = next.pred_opt().context("月份结束日无效")?;
    Ok((date_key(first), date_key(last)))
}

pub fn months_in_range(first_day: i64, last_day: i64) -> Result<Vec<String>> {
    ensure!(first_day <= last_day, "日期范围无效");
    let start = DateTime::from_timestamp(first_day, 0)
        .context("起始日期无效")?
        .date_naive();
    let end = DateTime::from_timestamp(last_day, 0)
        .context("结束日期无效")?
        .date_naive();
    let mut out = Vec::new();
    let mut y = start.year();
    let mut m = start.month();
    use chrono::Datelike;
    while (y, m) <= (end.year(), end.month()) {
        out.push(format!("{y:04}-{m:02}"));
        if m == 12 {
            y += 1;
            m = 1;
        } else {
            m += 1;
        }
    }
    Ok(out)
}

pub fn shard_file_path(target_root: &Path, month: &str) -> PathBuf {
    target_root.join("shards").join(format!("{month}.sqlite3"))
}

fn log_archive_path(target_root: &Path, name: &str) -> PathBuf {
    target_root.join("logs").join(name)
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        Local::now().timestamp_micros()
    ));
    let result = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn copy_atomic_verified(src: &Path, dest: &Path, expected_sha: &str) -> Result<()> {
    reject_reparse_point(dest)?;
    let parent = dest.parent().context("目标缺少父目录")?;
    let tmp = parent.join(format!(
        ".{}.{}.{}.tmp",
        dest.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        Local::now().timestamp_micros()
    ));
    let result = (|| -> Result<()> {
        let mut reader = fs::File::open(src)?;
        let mut writer = fs::File::create(&tmp)?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
        }
        writer.sync_all()?;
        drop(writer);
        let actual = sha256_file(&tmp)?;
        ensure!(
            actual == expected_sha,
            "镜像文件写入校验失败：{}",
            dest.display()
        );
        fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn load_state(data_dir: &Path) -> ArchiveState {
    fs::read(data_dir.join(STATE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(ArchiveState {
            version: MANIFEST_VERSION,
            ..Default::default()
        })
}

fn save_state(data_dir: &Path, state: &ArchiveState) -> Result<()> {
    write_atomic_json(&data_dir.join(STATE_FILE), state)
}

fn read_manifest(target_root: &Path) -> Option<Manifest> {
    fs::read(target_root.join(MANIFEST_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

fn write_manifest(target_root: &Path, manifest: &Manifest) -> Result<()> {
    write_atomic_json(&target_root.join(MANIFEST_FILE), manifest)
}

fn open_hot_readonly(hot_db: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        hot_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .context("打开热库只读快照失败")?;
    db.busy_timeout(Duration::from_millis(2000))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    let id: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let ver: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(id == APP_ID && ver == SCHEMA, "热库结构版本不兼容");
    Ok(db)
}

/// Discover all distinct calendar months currently present in the hot DB.
fn list_hot_months(hot_db: &Path) -> Result<BTreeSet<String>> {
    if !hot_db.try_exists()? {
        return Ok(BTreeSet::new());
    }
    let db = open_hot_readonly(hot_db)?;
    let mut stmt = db.prepare(
        "SELECT DISTINCT day FROM coverage
         UNION
         SELECT DISTINCT day FROM events",
    )?;
    let days = stmt
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut months = BTreeSet::new();
    for day in days {
        if let Some(m) = month_of_day(day) {
            months.insert(m);
        }
    }
    Ok(months)
}

/// Export one completed calendar month from `hot_db` into a standalone, compact,
/// integrity-checked SQLite shard at `dest_tmp`. Returns `Ok(None)` if the month has no rows.
pub fn export_month_shard(
    hot_db: &Path,
    month: &str,
    dest_tmp: &Path,
) -> Result<Option<ShardMeta>> {
    let (first_day, last_day) = month_bounds(month)?;
    let mut src = open_hot_readonly(hot_db)?;
    let rtx = src.transaction()?;

    let cov_count: i64 = rtx.query_row(
        "SELECT count(*) FROM coverage WHERE day BETWEEN ?1 AND ?2",
        [first_day, last_day],
        |r| r.get(0),
    )?;
    let ev_count: i64 = rtx.query_row(
        "SELECT count(*) FROM events WHERE day BETWEEN ?1 AND ?2",
        [first_day, last_day],
        |r| r.get(0),
    )?;
    if cov_count == 0 && ev_count == 0 {
        return Ok(None);
    }

    fs::File::create_new(dest_tmp).context("创建归档分片临时文件失败")?;
    let build = (|| -> Result<ShardMeta> {
        let mut dst = Connection::open_with_flags(
            dest_tmp,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        dst.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;",
        )?;
        let (coverage_rows, counter_rows, event_rows) = {
            let wtx = dst.transaction()?;
            wtx.execute_batch(include_str!("history/schema.sql"))?;
            wtx.pragma_update(None, "application_id", APP_ID)?;
            wtx.pragma_update(None, "user_version", SCHEMA)?;

            // Copy all names referenced by this month's counters (preserving dim IDs).
            {
                let mut q = rtx.prepare(
                    "SELECT id, kind, name, folded FROM names
                     WHERE id IN (SELECT DISTINCT dim FROM counters WHERE day BETWEEN ?1 AND ?2)",
                )?;
                let mut ins = wtx
                    .prepare("INSERT INTO names(id, kind, name, folded) VALUES(?1, ?2, ?3, ?4)")?;
                let mut rows = q.query([first_day, last_day])?;
                while let Some(r) = rows.next()? {
                    ins.execute(params![
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ])?;
                }
            }

            // Copy coverage (all steps: minute, hour, day).
            let mut coverage_rows = 0u64;
            let mut max_at = 0i64;
            {
                let mut q = rtx.prepare(
                    "SELECT step, day, at, off, rx, tx, covered_ms, app_ms, lost, first_ms
                     FROM coverage WHERE day BETWEEN ?1 AND ?2",
                )?;
                let mut ins = wtx.prepare(
                    "INSERT INTO coverage VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )?;
                let mut rows = q.query([first_day, last_day])?;
                while let Some(r) = rows.next()? {
                    let first_ms: i64 = r.get(9)?;
                    max_at = max_at.max(first_ms);
                    ins.execute(params![
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        first_ms,
                    ])?;
                    coverage_rows += 1;
                }
            }

            // Copy counters (all steps & dimensions: app, adapter, host).
            let mut counter_rows = 0u64;
            {
                let mut q = rtx.prepare(
                    "SELECT step, day, at, off, dim, rx, tx
                     FROM counters WHERE day BETWEEN ?1 AND ?2",
                )?;
                let mut ins =
                    wtx.prepare("INSERT INTO counters VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
                let mut rows = q.query([first_day, last_day])?;
                while let Some(r) = rows.next()? {
                    ins.execute(params![
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                    ])?;
                    counter_rows += 1;
                }
            }

            // Copy events.
            let mut event_rows = 0u64;
            {
                let mut q = rtx.prepare(
                    "SELECT id, at, day, minute, title, detail, warn, repeats
                     FROM events WHERE day BETWEEN ?1 AND ?2",
                )?;
                let mut ins = wtx.prepare(
                    "INSERT INTO events(id, at, day, minute, title, detail, warn, repeats)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?;
                let mut rows = q.query([first_day, last_day])?;
                while let Some(r) = rows.next()? {
                    let at: i64 = r.get(1)?;
                    max_at = max_at.max(at);
                    ins.execute(params![
                        r.get::<_, i64>(0)?,
                        at,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                    ])?;
                    event_rows += 1;
                }
            }

            // Copy overlapping cleared tombstones.
            {
                let mut q = rtx
                    .prepare("SELECT first, last FROM cleared WHERE first <= ?2 AND last >= ?1")?;
                let mut ins = wtx.prepare("INSERT OR IGNORE INTO cleared VALUES(?1, ?2)")?;
                let mut rows = q.query([first_day, last_day])?;
                while let Some(r) = rows.next()? {
                    ins.execute([r.get::<_, i64>(0)?, r.get::<_, i64>(1)?])?;
                }
            }

            // Floors stay 0 in cold shards so readers expose full precision.
            wtx.execute(
                "UPDATE state SET last_at=?1, min_day=0, hour_day=0, daily_day=0, event_day=0 WHERE id=1",
                [max_at],
            )?;
            wtx.commit()?;
            (coverage_rows, counter_rows, event_rows)
        };

        // Seal as a standalone, compact, WAL-free SQLite file for century-scale readability.
        dst.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; VACUUM;")?;
        let ok: String = dst.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        ensure!(ok == "ok", "归档分片完整性校验失败");
        let fk_bad: bool = dst.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get(0),
        )?;
        ensure!(!fk_bad, "归档分片外键校验失败");
        drop(dst);

        let bytes = fs::metadata(dest_tmp)?.len();
        let sha256 = sha256_file(dest_tmp)?;
        Ok(ShardMeta {
            month: month.to_owned(),
            first_day,
            last_day,
            sha256,
            bytes,
            coverage_rows,
            counter_rows,
            event_rows,
            created_at: Local::now().timestamp_millis(),
        })
    })();

    if build.is_err() {
        let _ = fs::remove_file(dest_tmp);
    }
    build.map(Some)
}

fn file_matches_quick(path: &Path, expected_bytes: u64) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == expected_bytes)
}

fn file_matches_sha(path: &Path, expected_bytes: u64, expected_sha: &str) -> bool {
    file_matches_quick(path, expected_bytes) && sha256_file(path).is_ok_and(|h| h == expected_sha)
}

/// Discover pre-existing shards/logs from online targets' manifests (supports migrating
/// an existing archive HDD to a new machine or reinstalling Windows).
fn discover_from_targets(
    targets: &[PathBuf],
    state: &mut ArchiveState,
) -> BTreeMap<String, Manifest> {
    let mut manifests = BTreeMap::new();
    for root in targets {
        let key = target_key(root);
        let Some(manifest) = read_manifest(root) else {
            continue;
        };
        let entry = state.targets.entry(key.clone()).or_default();
        for (month, meta) in &manifest.shards {
            if !valid_month(month) {
                continue;
            }
            let shard_path = shard_file_path(root, month);
            if file_matches_quick(&shard_path, meta.bytes) {
                state
                    .shards
                    .entry(month.clone())
                    .or_insert_with(|| meta.clone());
                entry.shards.insert(month.clone());
            }
        }
        for (name, meta) in &manifest.logs {
            let lp = log_archive_path(root, name);
            if file_matches_quick(&lp, meta.bytes) {
                state
                    .logs
                    .entry(name.clone())
                    .or_insert_with(|| meta.clone());
                entry.logs.insert(name.clone());
            }
        }
        manifests.insert(key, manifest);
    }
    manifests
}

/// Synchronize completed months from `hot_db` to all configured archive targets (RAID-1),
/// resilver missing shards onto reconnected/new targets, and compute `safe_prune_before`.
pub fn sync_all(
    data_dir: &Path,
    hot_db: &Path,
    config: &ArchiveConfig,
    current_month: &str,
) -> Result<SyncOutcome> {
    let mut state = load_state(data_dir);
    state.version = MANIFEST_VERSION;

    if !config.enabled || config.targets.is_empty() {
        return Ok(SyncOutcome {
            status: ArchiveStatus {
                enabled: false,
                ..Default::default()
            },
            safe_prune_before: None,
            newly_archived: 0,
            healed: 0,
        });
    }

    let mut target_paths = Vec::new();
    for raw in &config.targets {
        target_paths.push(validate_target_path(raw)?);
    }

    // Check online status of every configured target.
    let mut online_targets: Vec<(PathBuf, String)> = Vec::new();
    let mut target_errors: BTreeMap<String, String> = BTreeMap::new();
    for root in &target_paths {
        let key = target_key(root);
        match ensure_target_ready(root) {
            Ok(()) => online_targets.push((root.clone(), key)),
            Err(e) => {
                target_errors.insert(key, format!("{e:#}"));
            }
        }
    }

    let online_roots: Vec<PathBuf> = online_targets.iter().map(|(p, _)| p.clone()).collect();
    let mut manifests = discover_from_targets(&online_roots, &mut state);

    // 1. Discover completed months in the hot DB that are not yet known in ArchiveState.
    let hot_months = list_hot_months(hot_db)?;
    let mut newly_archived = 0usize;
    let mut healed = 0usize;

    for month in &hot_months {
        if month.as_str() >= current_month {
            continue;
        }
        if state.shards.contains_key(month) {
            continue;
        }
        if online_targets.is_empty() {
            // No target online to receive this shard yet; hot DB will not be pruned.
            continue;
        }
        let stage = data_dir.join(format!(
            "archive-stage-{}-{}-{}.tmp",
            month,
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        let exported = export_month_shard(hot_db, month, &stage);
        match exported {
            Ok(Some(meta)) => {
                let mut copied_any = false;
                for (root, key) in &online_targets {
                    let dest = shard_file_path(root, month);
                    match copy_atomic_verified(&stage, &dest, &meta.sha256) {
                        Ok(()) => {
                            copied_any = true;
                            state
                                .targets
                                .entry(key.clone())
                                .or_default()
                                .shards
                                .insert(month.clone());
                            manifests
                                .entry(key.clone())
                                .or_default()
                                .shards
                                .insert(month.clone(), meta.clone());
                        }
                        Err(e) => {
                            target_errors.insert(key.clone(), format!("{e:#}"));
                        }
                    }
                }
                let _ = fs::remove_file(&stage);
                if copied_any {
                    state.shards.insert(month.clone(), meta);
                    newly_archived += 1;
                }
            }
            Ok(None) => {
                let _ = fs::remove_file(&stage);
            }
            Err(e) => {
                let _ = fs::remove_file(&stage);
                return Err(e);
            }
        }
    }

    // 2. Resilver: ensure every online target has every known shard (copying from a healthy mirror).
    let known_months: Vec<ShardMeta> = state.shards.values().cloned().collect();
    for meta in &known_months {
        // Find targets that need this shard.
        let mut needs: Vec<(PathBuf, String)> = Vec::new();
        let mut healthy_source: Option<PathBuf> = None;

        for (root, key) in &online_targets {
            let p = shard_file_path(root, &meta.month);
            let tracked = state
                .targets
                .get(key)
                .is_some_and(|t| t.shards.contains(&meta.month));
            if tracked && file_matches_quick(&p, meta.bytes) {
                if healthy_source.is_none() {
                    healthy_source = Some(p);
                }
            } else if file_matches_sha(&p, meta.bytes, &meta.sha256) {
                state
                    .targets
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .insert(meta.month.clone());
                manifests
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .insert(meta.month.clone(), meta.clone());
                if healthy_source.is_none() {
                    healthy_source = Some(p);
                }
            } else {
                state
                    .targets
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .remove(&meta.month);
                needs.push((root.clone(), key.clone()));
            }
        }

        if needs.is_empty() {
            continue;
        }

        // Verify source SHA-256 before copying to avoid propagating silent corruption.
        let verified_source = online_targets
            .iter()
            .map(|(root, _)| shard_file_path(root, &meta.month))
            .find(|p| file_matches_sha(p, meta.bytes, &meta.sha256));

        let Some(src) = verified_source else {
            continue;
        };

        for (root, key) in needs {
            let dest = shard_file_path(&root, &meta.month);
            match copy_atomic_verified(&src, &dest, &meta.sha256) {
                Ok(()) => {
                    state
                        .targets
                        .entry(key.clone())
                        .or_default()
                        .shards
                        .insert(meta.month.clone());
                    manifests
                        .entry(key.clone())
                        .or_default()
                        .shards
                        .insert(meta.month.clone(), meta.clone());
                    healed += 1;
                }
                Err(e) => {
                    target_errors.insert(key, format!("{e:#}"));
                }
            }
        }
    }

    // 3. Resilver known logs across online targets too.
    let known_logs: Vec<LogMeta> = state.logs.values().cloned().collect();
    for meta in &known_logs {
        let mut needs = Vec::new();
        for (root, key) in &online_targets {
            let p = log_archive_path(root, &meta.name);
            let tracked = state
                .targets
                .get(key)
                .is_some_and(|t| t.logs.contains(&meta.name));
            if !(tracked && file_matches_quick(&p, meta.bytes)) {
                if file_matches_sha(&p, meta.bytes, &meta.sha256) {
                    state
                        .targets
                        .entry(key.clone())
                        .or_default()
                        .logs
                        .insert(meta.name.clone());
                    manifests
                        .entry(key.clone())
                        .or_default()
                        .logs
                        .insert(meta.name.clone(), meta.clone());
                } else {
                    needs.push((root.clone(), key.clone()));
                }
            }
        }
        if needs.is_empty() {
            continue;
        }
        let verified_src = online_targets
            .iter()
            .map(|(root, _)| log_archive_path(root, &meta.name))
            .find(|p| file_matches_sha(p, meta.bytes, &meta.sha256));
        if let Some(src) = verified_src {
            for (root, key) in needs {
                let dest = log_archive_path(&root, &meta.name);
                if copy_atomic_verified(&src, &dest, &meta.sha256).is_ok() {
                    state
                        .targets
                        .entry(key.clone())
                        .or_default()
                        .logs
                        .insert(meta.name.clone());
                    manifests
                        .entry(key.clone())
                        .or_default()
                        .logs
                        .insert(meta.name.clone(), meta.clone());
                    healed += 1;
                }
            }
        }
    }

    let now = Local::now().timestamp_millis();
    state.last_sync_at = now;

    // 4. Persist manifests to every online target.
    for (root, key) in &online_targets {
        let m = manifests.entry(key.clone()).or_default();
        m.version = MANIFEST_VERSION;
        m.updated_at = now;
        if let Err(e) = write_manifest(root, m) {
            target_errors.insert(key.clone(), format!("{e:#}"));
        }
    }
    save_state(data_dir, &state)?;

    // 5. Compute strict RAID-1 prune boundary.
    let (safe_prune_before, prune_paused, prune_pause_reason) =
        compute_prune_guard(config, &target_paths, &hot_months, &state, current_month)?;

    let status = build_status(
        config,
        &target_paths,
        &target_errors,
        &state,
        prune_paused,
        prune_pause_reason,
        if newly_archived > 0 || healed > 0 {
            Some(format!(
                "已归档 {newly_archived} 个月度分片，补齐 {healed} 份镜像"
            ))
        } else {
            None
        },
        None,
    );

    Ok(SyncOutcome {
        status,
        safe_prune_before: Some(safe_prune_before),
        newly_archived,
        healed,
    })
}

/// Archive a rotated diagnostic log file to all online mirrors before local expiration.
/// Returns `true` if the log is safely archived according to `config.require_all_mirrors`.
pub fn archive_log_file(
    data_dir: &Path,
    source_log: &Path,
    config: &ArchiveConfig,
) -> Result<bool> {
    if !config.enabled || !config.archive_logs || config.targets.is_empty() {
        return Ok(false);
    }
    let meta_fs = fs::metadata(source_log)?;
    if !meta_fs.is_file() || meta_fs.len() == 0 {
        return Ok(false);
    }
    let sha256 = sha256_file(source_log)?;
    let bytes = meta_fs.len();
    let name = format!(
        "service-{}-{}.log",
        Local::now().format("%Y%m%d-%H%M%S"),
        &sha256[..8]
    );

    let mut state = load_state(data_dir);
    let mut target_paths = Vec::new();
    for raw in &config.targets {
        target_paths.push(validate_target_path(raw)?);
    }

    let now = Local::now().timestamp_millis();
    let log_meta = LogMeta {
        name: name.clone(),
        sha256: sha256.clone(),
        bytes,
        archived_at: now,
    };

    let mut ok_count = 0usize;
    for root in &target_paths {
        if ensure_target_ready(root).is_err() {
            continue;
        }
        let dest = log_archive_path(root, &name);
        let key = target_key(root);
        let copied = if file_matches_sha(&dest, bytes, &sha256) {
            true
        } else {
            copy_atomic_verified(source_log, &dest, &sha256).is_ok()
        };
        if copied {
            ok_count += 1;
            state
                .targets
                .entry(key)
                .or_default()
                .logs
                .insert(name.clone());
            let mut manifest = read_manifest(root).unwrap_or_default();
            manifest.version = MANIFEST_VERSION;
            manifest.updated_at = now;
            manifest.logs.insert(name.clone(), log_meta.clone());
            let _ = write_manifest(root, &manifest);
        }
    }

    if ok_count > 0 {
        state.logs.insert(name, log_meta);
        let _ = save_state(data_dir, &state);
    }

    let safe = if config.require_all_mirrors {
        ok_count == target_paths.len()
    } else {
        ok_count >= 1
    };
    Ok(safe)
}

/// Scrub all online mirrors by recomputing SHA-256 of every shard, automatically
/// repairing corrupted or missing replicas from any healthy mirror.
pub fn verify_and_repair(
    data_dir: &Path,
    hot_db: &Path,
    config: &ArchiveConfig,
    current_month: &str,
) -> Result<VerifyOutcome> {
    let mut state = load_state(data_dir);
    state.version = MANIFEST_VERSION;
    if !config.enabled || config.targets.is_empty() {
        bail!("尚未启用长期冷归档或未配置归档目录");
    }

    let mut target_paths = Vec::new();
    for raw in &config.targets {
        target_paths.push(validate_target_path(raw)?);
    }

    let mut online_targets = Vec::new();
    let mut target_errors = BTreeMap::new();
    for root in &target_paths {
        let key = target_key(root);
        match ensure_target_ready(root) {
            Ok(()) => online_targets.push((root.clone(), key)),
            Err(e) => {
                target_errors.insert(key, format!("{e:#}"));
            }
        }
    }
    ensure!(
        !online_targets.is_empty(),
        "所有归档目录当前均离线，无法校验"
    );

    let online_roots: Vec<PathBuf> = online_targets.iter().map(|(p, _)| p.clone()).collect();
    let mut manifests = discover_from_targets(&online_roots, &mut state);

    let mut checked = 0usize;
    let mut repaired = 0usize;
    let mut corrupted = 0usize;

    let known_shards: Vec<ShardMeta> = state.shards.values().cloned().collect();
    for meta in &known_shards {
        let mut healthy: Option<PathBuf> = None;
        let mut broken: Vec<(PathBuf, String)> = Vec::new();

        for (root, key) in &online_targets {
            let p = shard_file_path(root, &meta.month);
            checked += 1;
            if file_matches_sha(&p, meta.bytes, &meta.sha256) {
                state
                    .targets
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .insert(meta.month.clone());
                manifests
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .insert(meta.month.clone(), meta.clone());
                if healthy.is_none() {
                    healthy = Some(p);
                }
            } else {
                state
                    .targets
                    .entry(key.clone())
                    .or_default()
                    .shards
                    .remove(&meta.month);
                broken.push((root.clone(), key.clone()));
            }
        }

        if broken.is_empty() {
            continue;
        }

        if let Some(src) = healthy {
            for (root, key) in broken {
                let dest = shard_file_path(&root, &meta.month);
                match copy_atomic_verified(&src, &dest, &meta.sha256) {
                    Ok(()) => {
                        repaired += 1;
                        state
                            .targets
                            .entry(key.clone())
                            .or_default()
                            .shards
                            .insert(meta.month.clone());
                        manifests
                            .entry(key.clone())
                            .or_default()
                            .shards
                            .insert(meta.month.clone(), meta.clone());
                    }
                    Err(e) => {
                        corrupted += 1;
                        target_errors.insert(key, format!("{e:#}"));
                    }
                }
            }
        } else {
            corrupted += broken.len();
        }
    }

    let now = Local::now().timestamp_millis();
    state.last_verify_at = now;
    for (root, key) in &online_targets {
        let m = manifests.entry(key.clone()).or_default();
        m.version = MANIFEST_VERSION;
        m.updated_at = now;
        let _ = write_manifest(root, m);
    }
    save_state(data_dir, &state)?;

    let hot_months = list_hot_months(hot_db).unwrap_or_default();
    let (_, prune_paused, prune_pause_reason) =
        compute_prune_guard(config, &target_paths, &hot_months, &state, current_month)?;

    let message = if corrupted > 0 {
        format!("校验 {checked} 份分片，自动修复 {repaired} 份，仍有 {corrupted} 份缺少健康副本")
    } else if repaired > 0 {
        format!("校验 {checked} 份分片完成，已从健康镜像自动修复 {repaired} 份")
    } else {
        format!("校验 {checked} 份分片全部通过 SHA-256 完整性检查")
    };

    let status = build_status(
        config,
        &target_paths,
        &target_errors,
        &state,
        prune_paused,
        prune_pause_reason,
        Some(message),
        (corrupted > 0).then(|| format!("检测到 {corrupted} 份归档副本损坏且无可用镜像")),
    );

    Ok(VerifyOutcome {
        status,
        checked,
        repaired,
        corrupted,
    })
}

fn compute_prune_guard(
    config: &ArchiveConfig,
    target_paths: &[PathBuf],
    hot_months: &BTreeSet<String>,
    state: &ArchiveState,
    current_month: &str,
) -> Result<(i64, bool, Option<String>)> {
    let (current_first, _) = month_bounds(current_month)?;
    let mut earliest_unmirrored: Option<i64> = None;
    let mut offline_count = 0usize;

    for root in target_paths {
        if !drive_root(root).is_some_and(|d| d.exists()) || !root.is_dir() {
            offline_count += 1;
        }
    }

    for month in hot_months {
        if month.as_str() >= current_month {
            continue;
        }
        let Some(meta) = state.shards.get(month) else {
            let (first, _) = month_bounds(month)?;
            earliest_unmirrored = Some(earliest_unmirrored.map_or(first, |v| v.min(first)));
            continue;
        };
        let mut verified_targets = 0usize;
        for root in target_paths {
            let key = target_key(root);
            let tracked = state
                .targets
                .get(&key)
                .is_some_and(|t| t.shards.contains(month));
            if tracked && file_matches_quick(&shard_file_path(root, month), meta.bytes) {
                verified_targets += 1;
            }
        }
        let satisfied = if config.require_all_mirrors {
            verified_targets == target_paths.len()
        } else {
            verified_targets >= 1
        };
        if !satisfied {
            let (first, _) = month_bounds(month)?;
            earliest_unmirrored = Some(earliest_unmirrored.map_or(first, |v| v.min(first)));
        }
    }

    if let Some(day) = earliest_unmirrored {
        let reason = if offline_count > 0 {
            format!("有 {offline_count} 个归档目录当前离线，已暂停裁剪未完成全量镜像的热库数据")
        } else {
            "尚有历史月份未完成全部镜像盘同步，已暂停裁剪对应热库数据".to_owned()
        };
        Ok((day, true, Some(reason)))
    } else {
        Ok((current_first, false, None))
    }
}

#[allow(clippy::too_many_arguments)]
fn build_status(
    config: &ArchiveConfig,
    target_paths: &[PathBuf],
    target_errors: &BTreeMap<String, String>,
    state: &ArchiveState,
    prune_paused: bool,
    prune_pause_reason: Option<String>,
    last_message: Option<String>,
    error: Option<String>,
) -> ArchiveStatus {
    let total_known_shards = state.shards.len();
    let total_bytes: u64 = state.shards.values().map(|s| s.bytes).sum::<u64>()
        + state.logs.values().map(|l| l.bytes).sum::<u64>();
    let oldest_month = state.shards.keys().next().cloned();
    let newest_month = state.shards.keys().next_back().cloned();

    let mut targets = Vec::with_capacity(target_paths.len());
    for root in target_paths {
        let key = target_key(root);
        let err = target_errors.get(&key).cloned();
        let online = err.is_none() && drive_root(root).is_some_and(|d| d.exists()) && root.is_dir();
        let tracked = state.targets.get(&key);
        let shard_count = tracked.map_or(0, |t| t.shards.len());
        let log_count = tracked.map_or(0, |t| t.logs.len());
        let t_bytes = tracked.map_or(0, |t| {
            t.shards
                .iter()
                .filter_map(|m| state.shards.get(m))
                .map(|s| s.bytes)
                .sum::<u64>()
                + t.logs
                    .iter()
                    .filter_map(|n| state.logs.get(n))
                    .map(|l| l.bytes)
                    .sum::<u64>()
        });
        targets.push(TargetStatus {
            path: root.to_string_lossy().into_owned(),
            online,
            shard_count,
            log_count,
            total_bytes: t_bytes,
            missing_shards: total_known_shards.saturating_sub(shard_count),
            error: err,
        });
    }

    ArchiveStatus {
        enabled: config.enabled,
        syncing: false,
        shard_count: total_known_shards,
        log_count: state.logs.len(),
        total_bytes,
        oldest_month,
        newest_month,
        last_sync_at: state.last_sync_at,
        last_verify_at: state.last_verify_at,
        prune_paused,
        prune_pause_reason,
        last_message,
        error,
        targets,
    }
}

/// Locate a healthy readable shard file for `month` across all configured mirrors.
/// Automatically fails over to the next mirror if a disk is offline, missing the shard,
/// or fails SQLite schema/open validation.
pub fn open_shard_readonly(
    config: &ArchiveConfig,
    data_dir: &Path,
    month: &str,
    timeout: Duration,
) -> Result<Option<Connection>> {
    if !config.enabled || config.targets.is_empty() || !valid_month(month) {
        return Ok(None);
    }
    let state = load_state(data_dir);
    let expected = state.shards.get(month);
    let mut last_error: Option<anyhow::Error> = None;

    for raw in &config.targets {
        let Ok(root) = validate_target_path(raw) else {
            continue;
        };
        if !drive_root(&root).is_some_and(|d| d.exists()) {
            continue;
        }
        let path = shard_file_path(&root, month);
        if !path.is_file() {
            continue;
        }
        if reject_reparse_point(&root).is_err() || reject_reparse_point(&path).is_err() {
            continue;
        }
        if let Some(meta) = expected
            && !file_matches_quick(&path, meta.bytes)
        {
            last_error = Some(anyhow!("分片大小与校验记录不一致：{}", path.display()));
            continue;
        }
        match open_cold_connection(&path, timeout) {
            Ok(conn) => return Ok(Some(conn)),
            Err(e) => {
                // On read/corrupt failure, transparently try the next RAID-1 mirror.
                last_error = Some(e);
            }
        }
    }

    if let Some(err) = last_error {
        Err(err).with_context(|| format!("读取冷归档分片 {month} 失败（所有镜像均不可用）"))
    } else {
        Ok(None)
    }
}

fn open_cold_connection(path: &Path, timeout: Duration) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .with_context(|| format!("打开冷归档分片失败：{}", path.display()))?;
    db.busy_timeout(Duration::from_millis(5000))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    let deadline = std::time::Instant::now() + timeout;
    db.progress_handler(10_000, Some(move || std::time::Instant::now() > deadline))?;
    let id: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let ver: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(id == APP_ID && ver == SCHEMA, "冷归档分片版本不兼容");
    Ok(db)
}

/// Check whether at least one configured archive target holds a shard for any month
/// in `[first_day, last_day]` without spinning up disks unnecessarily if state already knows.
pub fn has_any_shard_in_range(
    config: &ArchiveConfig,
    data_dir: &Path,
    first_day: i64,
    last_day: i64,
) -> bool {
    if !config.enabled || config.targets.is_empty() {
        return false;
    }
    let state = load_state(data_dir);
    let Ok(months) = months_in_range(first_day, last_day) else {
        return false;
    };
    if months.iter().any(|m| state.shards.contains_key(m)) {
        return true;
    }
    // Also check if a target has shards not yet cached in local state (e.g. freshly mounted archive).
    for raw in &config.targets {
        let Ok(root) = validate_target_path(raw) else {
            continue;
        };
        if !drive_root(&root).is_some_and(|d| d.exists()) {
            continue;
        }
        if months.iter().any(|m| shard_file_path(&root, m).is_file()) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{self, History, PrunePolicy, Query, Retention, Sample};
    use crate::traffic::{Alert, Bytes};
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Result<Self> {
            static N: AtomicUsize = AtomicUsize::new(0);
            let p = std::env::temp_dir().join(format!(
                "flowlens-archive-{tag}-{}-{}-{}",
                std::process::id(),
                Local::now().timestamp_micros(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&p)?;
            Ok(Self(p))
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mk_sample(seq: u64, y: i32, m: u32, d: u32, h: u32, rx: u64, title: &str) -> Sample {
        let dt = Local
            .with_ymd_and_hms(y, m, d, h, 15, 0)
            .earliest()
            .unwrap();
        Sample {
            at: dt.timestamp_millis(),
            offset_seconds: dt.offset().local_minus_utc(),
            instance: "arc-test".into(),
            seq,
            usage: Bytes { rx, tx: 10 },
            apps: vec![("Browser.exe".into(), Bytes { rx, tx: 5 })],
            hosts: vec![("1.1.1.1".into(), Bytes { rx: rx / 2, tx: 4 })],
            adapters: vec![("eth0".into(), Bytes { rx, tx: 10 })],
            alerts: vec![Alert {
                at: dt.timestamp_millis(),
                title: title.into(),
                detail: "Browser.exe".into(),
                warn: false,
            }],
            covered_ms: 1000,
            app_ms: 1000,
            lost: 0,
        }
    }

    #[test]
    fn path_validation_rejects_unsafe_and_accepts_local_subdirs() {
        assert!(validate_target_path(r"D:\FlowLensArchive").is_ok());
        assert!(validate_target_path(r"E:\Cold\FlowLens\Mirror1").is_ok());
        for bad in [
            "",
            "relative\\dir",
            r"D:\",
            r"D:\a\..\b",
            r"\\nas\share\flowlens",
            r"C:\Windows\Temp",
            r"C:\Program Files\FlowLens",
            r"C:\ProgramData\FlowLens",
            r"C:\ProgramData\FlowLens\sub",
            r"D:\bad|name",
        ] {
            assert!(validate_target_path(bad).is_err(), "expected err for {bad}");
        }
        let dup = ArchiveConfig {
            enabled: true,
            targets: vec![r"D:\Archive".into(), r"d:\archive\".into()],
            ..Default::default()
        };
        assert!(!dup.valid());
        assert!(dup.normalized().valid());
        assert_eq!(dup.normalized().targets.len(), 1);
        let empty_on = ArchiveConfig {
            enabled: true,
            targets: vec![],
            ..Default::default()
        };
        assert!(!empty_on.valid());
    }

    #[test]
    fn monthly_raid1_mirror_prune_guard_failover_and_repair() -> Result<()> {
        let dir = TempDir::new("raid1")?;
        let data_dir = dir.0.join("data");
        fs::create_dir_all(&data_dir)?;
        let hot_db = data_dir.join("usage-v2.sqlite3");
        let mirror_a = dir.0.join("mirror_a");
        let mirror_b = dir.0.join("mirror_b");
        let mirror_c = dir.0.join("mirror_c");

        let s_jan = mk_sample(1, 2025, 1, 15, 10, 1000, "新应用联网");
        let s_feb = mk_sample(2, 2025, 2, 10, 14, 2000, "新应用联网");
        let s_mar = mk_sample(3, 2025, 3, 5, 9, 3000, "新应用联网");

        let keep_all = Retention {
            minutes: 365,
            hours: 365,
            days: 36500,
            events: 365,
        };
        {
            let mut db = History::open(&hot_db)?;
            db.write(&[s_jan.clone(), s_feb.clone(), s_mar.clone()], &keep_all)?;
        }

        let cfg = ArchiveConfig {
            enabled: true,
            targets: vec![
                mirror_a.to_string_lossy().into_owned(),
                mirror_b.to_string_lossy().into_owned(),
            ],
            keep_daily_hot: true,
            require_all_mirrors: true,
            archive_logs: true,
        };
        assert!(cfg.valid());

        // 1. Archive completed months (< 2025-03) to both mirrors.
        let sync = sync_all(&data_dir, &hot_db, &cfg, "2025-03")?;
        assert_eq!(sync.newly_archived, 2);
        assert!(!sync.status.prune_paused);
        assert_eq!(sync.safe_prune_before, Some(month_bounds("2025-03")?.0));
        for m in ["2025-01", "2025-02"] {
            let pa = shard_file_path(&mirror_a, m);
            let pb = shard_file_path(&mirror_b, m);
            assert!(pa.is_file() && pb.is_file());
            assert_eq!(sha256_file(&pa)?, sha256_file(&pb)?);
        }
        assert!(!shard_file_path(&mirror_a, "2025-03").exists());

        // 2. Prune hot DB with tight minute/hour/event retention while keeping daily rollups hot.
        let tight = Retention {
            minutes: 1,
            hours: 1,
            days: 36500,
            events: 1,
        };
        let policy = PrunePolicy {
            archive_guard_day: sync.safe_prune_before,
            keep_daily_hot: true,
            archive_active: true,
        };
        {
            let mut db = History::open(&hot_db)?;
            let today_mar = date_key(NaiveDate::from_ymd_opt(2025, 3, 5).unwrap());
            db.apply_prune(today_mar, &tight, &policy)?;
        }

        // Verify hot DB dropped Jan/Feb minute rows & events, but KEPT daily rollups resident!
        {
            let conn = open_hot_readonly(&hot_db)?;
            let jan_min: i64 = conn.query_row(
                "SELECT count(*) FROM coverage WHERE step=60 AND day<?1",
                [month_bounds("2025-03")?.0],
                |r| r.get(0),
            )?;
            let jan_day: i64 = conn.query_row(
                "SELECT count(*) FROM coverage WHERE step=86400 AND day<?1",
                [month_bounds("2025-03")?.0],
                |r| r.get(0),
            )?;
            let old_ev: i64 = conn.query_row(
                "SELECT count(*) FROM events WHERE day<?1",
                [month_bounds("2025-03")?.0],
                |r| r.get(0),
            )?;
            assert_eq!(
                jan_min, 0,
                "archived minute rows should be pruned from hot DB"
            );
            assert_eq!(old_ev, 0, "archived events should be pruned from hot DB");
            assert_eq!(jan_day, 2, "daily rollups must stay resident in hot DB");
        }

        // 3. Daily overview across Jan..Mar should be answered 100% from SSD hot DB (cold=false)!
        let daily_q = Query {
            from: "2025-01-01".into(),
            to: "2025-03-05".into(),
            ..Default::default()
        };
        let daily_res = history::query_with_archive(&hot_db, &cfg, &data_dir, &daily_q)?;
        assert_eq!(daily_res["cold"], false);
        assert_eq!(daily_res["total"]["rx"], 6000);

        // 4. Minute zoom into archived Jan 15 wakes cold shard and returns full fidelity (apps + remote IP)!
        let jan_min_q = Query {
            from: "2025-01-15".into(),
            to: "2025-01-15".into(),
            start_ms: s_jan.at - 60_000,
            end_ms: s_jan.at + 120_000,
            kind: "hosts".into(),
            ..Default::default()
        };
        let jan_res = history::query_with_archive(&hot_db, &cfg, &data_dir, &jan_min_q)?;
        assert_eq!(jan_res["granularity"], "minute");
        assert_eq!(jan_res["cold"], true);
        assert_eq!(jan_res["cold_shards"], 1);
        assert_eq!(jan_res["total"]["rx"], 1000);
        assert_eq!(jan_res["hosts"][0]["name"], "1.1.1.1");
        assert_eq!(jan_res["hosts"][0]["rx"], 500);

        // 5. Federated events across hot (Mar) + cold (Feb, Jan) in descending order with zero duplicates.
        let ev_q = Query {
            from: "2025-01-01".into(),
            to: "2025-03-05".into(),
            kind: "events".into(),
            ..Default::default()
        };
        let ev_res = history::query_with_archive(&hot_db, &cfg, &data_dir, &ev_q)?;
        assert_eq!(ev_res["cold"], true);
        let evs = ev_res["events"].as_array().unwrap();
        assert_eq!(evs.len(), 3);
        assert_eq!(evs[0]["at"], s_mar.at);
        assert_eq!(evs[1]["at"], s_feb.at);
        assert_eq!(evs[2]["at"], s_jan.at);

        // 6. Corrupt mirror_a's 2025-01 shard -> query transparently fails over to mirror_b!
        let jan_a = shard_file_path(&mirror_a, "2025-01");
        let orig_sha = sha256_file(&jan_a)?;
        fs::write(&jan_a, b"corrupted bit rot bytes")?;
        let failover_res = history::query_with_archive(&hot_db, &cfg, &data_dir, &jan_min_q)?;
        assert_eq!(failover_res["total"]["rx"], 1000);
        assert_eq!(failover_res["cold"], true);

        // 7. Scrub & auto-repair heals mirror_a from healthy mirror_b!
        let verify = verify_and_repair(&data_dir, &hot_db, &cfg, "2025-03")?;
        assert_eq!(verify.checked, 4);
        assert_eq!(verify.repaired, 1);
        assert_eq!(verify.corrupted, 0);
        assert_eq!(sha256_file(&jan_a)?, orig_sha);

        // 8. Adding brand-new mirror_c resilvers full-fidelity shards from healthy mirrors even after hot prune!
        let mut cfg3 = cfg.clone();
        cfg3.targets.push(mirror_c.to_string_lossy().into_owned());
        let sync3 = sync_all(&data_dir, &hot_db, &cfg3, "2025-03")?;
        assert_eq!(sync3.healed, 2);
        assert_eq!(
            sha256_file(&shard_file_path(&mirror_c, "2025-01"))?,
            orig_sha
        );
        Ok(())
    }

    #[test]
    fn strict_raid1_guard_pauses_pruning_when_mirror_offline() -> Result<()> {
        let dir = TempDir::new("offline-guard")?;
        let data_dir = dir.0.join("data");
        fs::create_dir_all(&data_dir)?;
        let hot_db = data_dir.join("usage-v2.sqlite3");
        let mirror_a = dir.0.join("mirror_a");

        // Find a drive letter that does not exist on this machine to simulate an unplugged HDD.
        let offline_drive = ('J'..='Z')
            .map(|c| format!("{c}:\\"))
            .find(|d| !Path::new(d).exists())
            .context("找不到可用作模拟离线盘的未挂载盘符")?;
        let offline_mirror = format!("{offline_drive}FlowLensOfflineArchive");

        let s_jan = mk_sample(1, 2025, 1, 15, 10, 500, "新应用联网");
        let s_mar = mk_sample(2, 2025, 3, 5, 9, 900, "新应用联网");
        let keep_all = Retention {
            minutes: 365,
            hours: 365,
            days: 36500,
            events: 365,
        };
        History::open(&hot_db)?.write(&[s_jan, s_mar], &keep_all)?;

        let cfg = ArchiveConfig {
            enabled: true,
            targets: vec![mirror_a.to_string_lossy().into_owned(), offline_mirror],
            keep_daily_hot: true,
            require_all_mirrors: true,
            archive_logs: true,
        };
        let sync = sync_all(&data_dir, &hot_db, &cfg, "2025-03")?;
        assert!(sync.status.prune_paused);
        assert_eq!(sync.safe_prune_before, Some(month_bounds("2025-01")?.0));

        // Even with 1-day retention, strict guard prevents pruning Jan from hot DB!
        let tight = Retention {
            minutes: 1,
            hours: 1,
            days: 36500,
            events: 1,
        };
        let policy = PrunePolicy {
            archive_guard_day: sync.safe_prune_before,
            keep_daily_hot: true,
            archive_active: true,
        };
        let today_mar = date_key(NaiveDate::from_ymd_opt(2025, 3, 5).unwrap());
        History::open(&hot_db)?.apply_prune(today_mar, &tight, &policy)?;

        let conn = open_hot_readonly(&hot_db)?;
        let jan_min: i64 = conn.query_row(
            "SELECT count(*) FROM coverage WHERE step=60 AND day<?1",
            [month_bounds("2025-02")?.0],
            |r| r.get(0),
        )?;
        assert_eq!(
            jan_min, 1,
            "hot minute rows must NOT be pruned while a required mirror is offline"
        );
        Ok(())
    }

    #[test]
    fn multi_year_monthly_rollup_and_log_archiving() -> Result<()> {
        let dir = TempDir::new("century")?;
        let data_dir = dir.0.join("data");
        fs::create_dir_all(&data_dir)?;
        let hot_db = data_dir.join("usage-v2.sqlite3");
        let mirror_a = dir.0.join("mirror_a");
        let mirror_b = dir.0.join("mirror_b");

        let s_2020 = mk_sample(1, 2020, 1, 10, 8, 1234, "新应用联网");
        let s_2025 = mk_sample(2, 2025, 2, 20, 12, 5678, "新应用联网");
        let keep_100y = Retention {
            minutes: 36500,
            hours: 36500,
            days: 36500,
            events: 36500,
        };
        assert!(keep_100y.valid());
        History::open(&hot_db)?.write(&[s_2020, s_2025], &keep_100y)?;

        let q = Query {
            from: "2020-01-01".into(),
            to: "2025-02-28".into(),
            ..Default::default()
        };
        let res = history::query(&hot_db, &q)?;
        assert_eq!(res["granularity"], "month");
        assert_eq!(res["total"]["rx"], 1234 + 5678);
        let buckets = res["buckets"].as_array().unwrap();
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0]["label"], "2020-01");
        assert_eq!(buckets[1]["label"], "2025-02");

        // Test rotated diagnostic log archiving across both mirrors.
        let log_file = data_dir.join("service-1.log");
        fs::write(&log_file, b"2025-01-01T00:00:00+08:00 collector started\n")?;
        let cfg = ArchiveConfig {
            enabled: true,
            targets: vec![
                mirror_a.to_string_lossy().into_owned(),
                mirror_b.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        };
        assert!(archive_log_file(&data_dir, &log_file, &cfg)?);
        let state = load_state(&data_dir);
        assert_eq!(state.logs.len(), 1);
        let log_name = state.logs.keys().next().unwrap();
        assert!(log_archive_path(&mirror_a, log_name).is_file());
        assert!(log_archive_path(&mirror_b, log_name).is_file());
        Ok(())
    }
}
