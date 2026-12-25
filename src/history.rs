//! The collector owns one writer. Readers use short, read-only WAL snapshots.
//! Stored bucket starts are UTC seconds. "day" is the captured local date
//! encoded as midnight on the same calendar date in UTC, independent of DST.

use crate::traffic::{Alert, Bytes};
use anyhow::{Context, Result, ensure};
use chrono::{Local, NaiveDate};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    time::{Duration, Instant},
};

#[path = "history/archive.rs"]
mod archive;
#[path = "history/read.rs"]
mod read;
#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;
#[path = "history/write.rs"]
mod write;

pub use archive::{backup, damaged, restore, snapshot_legacy};
pub use read::{last_at, legacy, query, query_with_archive, recent, seen, today};
pub use write::PrunePolicy;

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86400;
const APP_ID: i32 = 0x464C4E53; // FLNS
const SCHEMA: i32 = 1;
pub const MAX_RETENTION_DAYS: u32 = 36_500;

#[derive(Clone, Default)]
pub struct Sample {
    pub at: i64,
    pub offset_seconds: i32,
    pub instance: String,
    pub seq: u64,
    pub usage: Bytes,
    pub apps: Vec<(String, Bytes)>,
    pub hosts: Vec<(String, Bytes)>,
    pub adapters: Vec<(String, Bytes)>,
    pub alerts: Vec<Alert>,
    pub covered_ms: u64,
    pub app_ms: u64,
    pub lost: u64,
}

/// All values are inclusive calendar-day counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retention {
    pub minutes: u32,
    pub hours: u32,
    pub days: u32,
    pub events: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            minutes: 30,
            hours: 365,
            days: 1095,
            events: 90,
        }
    }
}

impl Retention {
    pub fn valid(&self) -> bool {
        1 <= self.minutes
            && self.minutes <= self.hours
            && self.hours <= self.days
            && self.days <= MAX_RETENTION_DAYS
            && (1..=MAX_RETENTION_DAYS).contains(&self.events)
    }
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    pub from: String,
    pub to: String,
    pub adapter: String,
    pub offset: u32,
    pub filter: String,
    pub kind: String,
    pub level: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

fn date_key(date: NaiveDate) -> i64 {
    date.and_time(chrono::NaiveTime::MIN).and_utc().timestamp()
}

fn parse_date(value: &str) -> Result<i64> {
    ensure!(value.len() == 10, "日期格式应为 YYYY-MM-DD");
    Ok(date_key(NaiveDate::parse_from_str(value, "%Y-%m-%d")?))
}

fn app_name(raw: &str) -> &str {
    let name = raw.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    if name.is_empty()
        || name.chars().count() > 255
        || name.chars().any(char::is_control)
        || name.contains(':')
        || name.parse::<IpAddr>().is_ok()
        || name.parse::<SocketAddr>().is_ok()
        || name
            .strip_prefix("PID ")
            .is_some_and(|s| s.parse::<u32>().is_ok())
    {
        "未知应用"
    } else {
        name
    }
}

fn require_schema(db: &Connection) -> Result<()> {
    let id: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        id == APP_ID && version == SCHEMA,
        "需要兼容的 FlowLens 整机历史库"
    );
    Ok(())
}

fn read_only(path: &Path, timed: bool) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .context("打开只读流量历史失败")?;
    db.busy_timeout(Duration::from_millis(500))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON")?;
    if timed {
        let deadline = Instant::now() + Duration::from_secs(3);
        db.progress_handler(10_000, Some(move || Instant::now() > deadline))?;
    }
    Ok(db)
}

fn reader(path: &Path) -> Result<Connection> {
    let db = read_only(path, true)?;
    require_schema(&db)?;
    Ok(db)
}

pub struct History {
    db: Connection,
    // Retention work is chunked across commits when substantial data expires.
    pruned: Option<(i64, Retention, PrunePolicy)>,
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).context("创建流量历史目录失败")?;
        }
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .context("打开流量历史数据库失败")?;
        db.busy_timeout(Duration::from_millis(500))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON")?;
        let empty: bool = db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema) AND application_id=0 AND user_version=0
             FROM pragma_application_id, pragma_user_version",
            [],
            |r| r.get(0),
        )?;
        if !empty {
            require_schema(&db)?;
        }
        if empty {
            // Enable incremental auto-vacuum on newly created DBs so cold-pruned pages
            // can be returned to the OS without full-database locking VACUUMs.
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL")?;
        }
        let journal: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(
            journal == "wal" || journal == "memory",
            "流量历史需要 WAL 支持"
        );
        db.execute_batch("PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=1000")?;
        if empty {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("history/schema.sql"))?;
            tx.pragma_update(None, "application_id", APP_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA)?;
            tx.commit()?;
        }
        Ok(Self { db, pruned: None })
    }

    /// Reclaim freed SQLite pages back to the filesystem after cold-archive pruning.
    pub fn reclaim_space(&mut self) -> Result<()> {
        let mode: i64 = self.db.query_row("PRAGMA auto_vacuum", [], |r| r.get(0))?;
        let freelist: i64 = self
            .db
            .query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
        if freelist == 0 {
            return Ok(());
        }
        if mode == 2 {
            self.db.execute_batch("PRAGMA incremental_vacuum(512)")?;
        } else if mode == 0 && freelist >= 1024 {
            self.db
                .execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")?;
        }
        Ok(())
    }

    /// Completed local days only. Keep sequence watermarks and a tombstone
    /// so a queued batch arriving after maintenance cannot re-create the range.
    pub fn clear(&mut self, from: &str, to: &str) -> Result<()> {
        let (first, last) = (parse_date(from)?, parse_date(to)?);
        ensure!(
            first <= last && last < date_key(Local::now().date_naive()),
            "请选择已经结束的自然日"
        );
        let tx = self.db.transaction()?;
        for sql in [
            "DELETE FROM counters WHERE day BETWEEN ?1 AND ?2",
            "DELETE FROM coverage WHERE day BETWEEN ?1 AND ?2",
            "DELETE FROM events WHERE day BETWEEN ?1 AND ?2",
        ] {
            tx.execute(sql, [first, last])?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO cleared VALUES (?1,?2)",
            [first, last],
        )?;
        write::discard_unused_names(&tx)?;
        tx.commit()?;
        Ok(())
    }
}
