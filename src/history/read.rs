use super::*;
use crate::archive::{self, ArchiveConfig};
use chrono::{DateTime, TimeZone};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

const PAGE: usize = 100;
const LIMIT: i64 = PAGE as i64 + 1;
const MAX_QUERY_DAYS: i64 = 36_500;
const MONTH_ROLLUP_THRESHOLD_DAYS: i64 = 1095;
const COLD_SHARD_TIMEOUT: Duration = Duration::from_secs(30);

fn count(row: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<u64> {
    let n: i64 = row.get(i)?;
    u64::try_from(n).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(i, n))
}

fn bytes(row: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<Bytes> {
    Ok(Bytes {
        rx: count(row, i)?,
        tx: count(row, i + 1)?,
    })
}

pub fn last_at(path: &Path) -> Result<i64> {
    if !path.try_exists()? {
        return Ok(0);
    }
    Ok(reader(path)?.query_row("SELECT last_at FROM state", [], |row| row.get(0))?)
}

pub fn today(path: &Path) -> Result<Bytes> {
    if !path.try_exists()? {
        return Ok(Bytes::default());
    }
    let day = date_key(Local::now().date_naive());
    Ok(reader(path)?.query_row(
        "SELECT coalesce(sum(rx),0),coalesce(sum(tx),0) FROM coverage WHERE step=?1 AND day=?2",
        [DAY, day],
        |row| bytes(row, 0),
    )?)
}

pub fn seen(path: &Path) -> Result<Vec<String>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = reader(path)?;
    Ok(db
        .prepare(
            "SELECT DISTINCT detail COLLATE NOCASE FROM events
        WHERE title='新应用联网' AND day>=(SELECT event_day FROM state) LIMIT 100000",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn recent(path: &Path) -> Result<Vec<Alert>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = reader(path)?;
    Ok(db
        .prepare(
            "SELECT at,title,detail,warn FROM events
        WHERE day>=(SELECT event_day FROM state) ORDER BY at DESC,id DESC LIMIT 100",
        )?
        .query_map([], |r| {
            Ok(Alert {
                at: r.get(0)?,
                title: r.get(1)?,
                detail: r.get(2)?,
                warn: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Debug)]
struct Range {
    first: i64,
    last: i64,
    start: i64,
    end: i64,
    timed: bool,
}

impl Range {
    fn new(q: &Query) -> Result<Self> {
        ensure!(
            q.filter.len() <= 1024 && q.adapter.len() <= 128 && q.offset <= 100_000,
            "查询参数过长"
        );
        ensure!(
            q.start_ms >= 0 && q.end_ms >= 0 && (q.end_ms == 0 || q.start_ms < q.end_ms),
            "请选择有效的时间范围"
        );
        let date = |text: &str, at: i64| -> Result<i64> {
            if !text.is_empty() {
                return parse_date(text);
            }
            if at <= 0 {
                return Ok(date_key(Local::now().date_naive()));
            }
            Ok(date_key(
                Local
                    .timestamp_millis_opt(at)
                    .single()
                    .context("时间超出范围")?
                    .date_naive(),
            ))
        };
        let first = date(&q.from, q.start_ms)?;
        let last = date(&q.to, q.end_ms - 1)?;
        ensure!(
            first <= last && last - first < MAX_QUERY_DAYS * DAY,
            "查询范围须为 1 至 {MAX_QUERY_DAYS} 天"
        );
        Ok(Self {
            first,
            last,
            start: q.start_ms,
            end: if q.end_ms == 0 { i64::MAX } else { q.end_ms },
            timed: q.start_ms > 0 || q.end_ms > 0,
        })
    }

    fn want_minute(&self) -> bool {
        self.timed && (self.first == self.last || self.end - self.start <= DAY * 1000)
    }

    fn want_hour(&self) -> bool {
        self.first == self.last || (self.timed && self.last - self.first < 60 * DAY)
    }

    fn want_month_rollup(&self, step: i64) -> bool {
        step == DAY && self.last - self.first >= MONTH_ROLLUP_THRESHOLD_DAYS * DAY
    }
}

struct Floors {
    min_day: i64,
    hour_day: i64,
    daily_day: i64,
    event_day: i64,
}

impl Floors {
    fn load(db: &Connection) -> Result<Self> {
        Ok(db.query_row(
            "SELECT min_day,hour_day,daily_day,event_day FROM state",
            [],
            |r| {
                Ok(Self {
                    min_day: r.get(0)?,
                    hour_day: r.get(1)?,
                    daily_day: r.get(2)?,
                    event_day: r.get(3)?,
                })
            },
        )?)
    }

    fn for_step(&self, step: i64) -> i64 {
        match step {
            MINUTE => self.min_day,
            HOUR => self.hour_day,
            _ => self.daily_day,
        }
    }
}

fn fetch_events_slice(
    db: &Connection,
    q: &Query,
    first_day: i64,
    last_day: i64,
    start: i64,
    end: i64,
    limit: i64,
    offset: i64,
) -> Result<Vec<Value>> {
    let level = match q.level.as_str() {
        "" | "all" => -1,
        "info" => 0,
        "warn" => 1,
        _ => anyhow::bail!("事件级别无效"),
    };
    let mut stmt = db.prepare(
        "SELECT at,title,detail,warn,repeats FROM events
         WHERE day BETWEEN ?1 AND ?2 AND at>=?3 AND at<?4
           AND (?5=-1 OR warn=?5) AND instr(lower(title||' '||detail),?6)>0
         ORDER BY at DESC,id DESC LIMIT ?7 OFFSET ?8",
    )?;
    let rows = stmt
        .query_map(
            params![
                first_day,
                last_day,
                start,
                end,
                level,
                q.filter.trim().to_lowercase(),
                limit,
                offset
            ],
            |r| {
                Ok(json!({
                    "at": r.get::<_, i64>(0)?,
                    "title": r.get::<_, String>(1)?,
                    "detail": r.get::<_, String>(2)?,
                    "warn": r.get::<_, bool>(3)?,
                    "count": count(r, 4)?
                }))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn count_events_slice(
    db: &Connection,
    q: &Query,
    first_day: i64,
    last_day: i64,
    start: i64,
    end: i64,
) -> Result<usize> {
    let level = match q.level.as_str() {
        "" | "all" => -1,
        "info" => 0,
        "warn" => 1,
        _ => anyhow::bail!("事件级别无效"),
    };
    let n: i64 = db.query_row(
        "SELECT count(*) FROM events
         WHERE day BETWEEN ?1 AND ?2 AND at>=?3 AND at<?4
           AND (?5=-1 OR warn=?5) AND instr(lower(title||' '||detail),?6)>0",
        params![
            first_day,
            last_day,
            start,
            end,
            level,
            q.filter.trim().to_lowercase()
        ],
        |r| r.get(0),
    )?;
    Ok(n.max(0) as usize)
}

fn fetch_events_federated(
    hot: &Connection,
    floors: &Floors,
    archive: &ArchiveConfig,
    data_dir: &Path,
    q: &Query,
    span: &Range,
) -> Result<Value> {
    let hot_first = span.first.max(floors.event_day);
    let need_cold = span.first < floors.event_day
        && archive.enabled
        && archive::has_any_shard_in_range(
            archive,
            data_dir,
            span.first,
            (floors.event_day - DAY).min(span.last),
        );

    if !need_cold {
        let mut events = if hot_first <= span.last {
            fetch_events_slice(
                hot,
                q,
                hot_first,
                span.last,
                span.start,
                span.end,
                LIMIT,
                i64::from(q.offset),
            )?
        } else {
            Vec::new()
        };
        let more = events.len() > PAGE;
        events.truncate(PAGE);
        return Ok(json!({"events": events, "more": more, "cold": false, "cold_shards": 0}));
    }

    let target = PAGE + 1;
    let mut remaining_offset = q.offset as usize;
    let mut collected: Vec<Value> = Vec::with_capacity(target);
    let mut cold_shards = 0usize;

    // 1. Hot DB first (newest events: [hot_first, span.last]).
    if hot_first <= span.last {
        if remaining_offset > 0 {
            let n = count_events_slice(hot, q, hot_first, span.last, span.start, span.end)?;
            if n <= remaining_offset {
                remaining_offset -= n;
            } else {
                let mut rows = fetch_events_slice(
                    hot,
                    q,
                    hot_first,
                    span.last,
                    span.start,
                    span.end,
                    target as i64,
                    remaining_offset as i64,
                )?;
                remaining_offset = 0;
                collected.append(&mut rows);
            }
        } else {
            let mut rows = fetch_events_slice(
                hot,
                q,
                hot_first,
                span.last,
                span.start,
                span.end,
                target as i64,
                0,
            )?;
            collected.append(&mut rows);
        }
    }

    // 2. Walk cold monthly shards in reverse chronological order, stopping as soon as one page + 1 is filled.
    if collected.len() < target {
        let cold_last = (floors.event_day - DAY).min(span.last);
        if span.first <= cold_last {
            let mut months = archive::months_in_range(span.first, cold_last)?;
            months.reverse();
            for month in months {
                if collected.len() >= target {
                    break;
                }
                let (m_first, m_last) = archive::month_bounds(&month)?;
                let sub_first = span.first.max(m_first);
                let sub_last = cold_last.min(m_last);
                if sub_first > sub_last {
                    continue;
                }
                let Some(shard) =
                    archive::open_shard_readonly(archive, data_dir, &month, COLD_SHARD_TIMEOUT)?
                else {
                    continue;
                };
                cold_shards += 1;
                if remaining_offset > 0 {
                    let n =
                        count_events_slice(&shard, q, sub_first, sub_last, span.start, span.end)?;
                    if n <= remaining_offset {
                        remaining_offset -= n;
                        continue;
                    }
                }
                let need = (target - collected.len()) as i64;
                let mut rows = fetch_events_slice(
                    &shard,
                    q,
                    sub_first,
                    sub_last,
                    span.start,
                    span.end,
                    need,
                    remaining_offset as i64,
                )?;
                remaining_offset = 0;
                collected.append(&mut rows);
            }
        }
    }

    let more = collected.len() > PAGE;
    collected.truncate(PAGE);
    Ok(json!({
        "events": collected,
        "more": more,
        "cold": cold_shards > 0,
        "cold_shards": cold_shards
    }))
}

#[derive(Serialize, Default, Clone)]
struct Bucket {
    label: String,
    at: i64,
    end: i64,
    #[serde(flatten)]
    bytes: Bytes,
    covered_ms: u64,
    app_ms: u64,
    lost: u64,
}

#[derive(Serialize)]
struct App {
    name: String,
    #[serde(flatten)]
    bytes: Bytes,
}

fn app_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<App> {
    Ok(App {
        name: app_name(&r.get::<_, String>(0)?).to_string(),
        bytes: bytes(r, 1)?,
    })
}

fn host_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<App> {
    Ok(App {
        name: r.get::<_, String>(0)?,
        bytes: bytes(r, 1)?,
    })
}

fn rollup_buckets_monthly(buckets: Vec<Bucket>) -> Vec<Bucket> {
    let mut merged: Vec<Bucket> = Vec::new();
    for b in buckets {
        let month_label = if b.label.len() >= 7 {
            b.label[..7].to_owned()
        } else {
            b.label.clone()
        };
        if let Some(last) = merged.last_mut()
            && last.label == month_label
        {
            last.at = last.at.min(b.at);
            last.end = last.end.max(b.end);
            last.bytes.add(b.bytes);
            last.covered_ms = last.covered_ms.saturating_add(b.covered_ms);
            last.app_ms = last.app_ms.saturating_add(b.app_ms);
            last.lost = last.lost.saturating_add(b.lost);
            continue;
        }
        merged.push(Bucket {
            label: month_label,
            ..b
        });
    }
    merged
}

#[allow(clippy::too_many_arguments)]
fn report(
    buckets: Vec<Bucket>,
    mut apps: Vec<App>,
    mut hosts: Vec<App>,
    adapters: Vec<String>,
    granularity: &str,
    old: bool,
    cold_shards: usize,
) -> Value {
    let mut total = Bytes::default();
    let (mut covered_ms, mut app_ms, mut lost) = (0u64, 0u64, 0u64);
    for b in &buckets {
        total.add(b.bytes);
        covered_ms = covered_ms.saturating_add(b.covered_ms);
        app_ms = app_ms.saturating_add(b.app_ms);
        lost = lost.saturating_add(b.lost);
    }
    let more = apps.len() > PAGE || hosts.len() > PAGE;
    apps.truncate(PAGE);
    hosts.truncate(PAGE);
    json!({
        "buckets": buckets,
        "apps": apps,
        "hosts": hosts,
        "total": total,
        "granularity": granularity,
        "covered_ms": covered_ms,
        "app_ms": app_ms,
        "lost": lost,
        "more": more,
        "adapters": adapters,
        "legacy": old,
        "cold": cold_shards > 0,
        "cold_shards": cold_shards
    })
}

fn label(local: i64, step: i64) -> Result<String> {
    let time = DateTime::from_timestamp(local, 0).context("历史日期无效")?;
    Ok(time
        .format(if step == DAY { "%Y-%m-%d" } else { "%H:%M" })
        .to_string())
}

struct SliceData {
    buckets: Vec<Bucket>,
    dims: Vec<App>,
    adapters: Vec<String>,
}

/// Query one database (hot DB or one cold shard) for a specific `[first, last]` day range.
/// When `unbounded_dims` is true, returns all matching dimension sums for cross-shard merge.
#[allow(clippy::too_many_arguments)]
fn query_slice(
    db: &Connection,
    q: &Query,
    step: i64,
    first: i64,
    last: i64,
    start: i64,
    stop: i64,
    unbounded_dims: bool,
) -> Result<SliceData> {
    const SELECTED: &str = include_str!("selected.sql");
    if first > last {
        return Ok(SliceData {
            buckets: Vec::new(),
            dims: Vec::new(),
            adapters: Vec::new(),
        });
    }
    let adapters = db
        .prepare(&format!(
            "{SELECTED}
               SELECT name FROM names n WHERE kind='adapter' AND EXISTS(
                   SELECT 1 FROM selected c CROSS JOIN counters u
                   WHERE (u.step,u.day,u.at,u.off,u.dim)=(c.step,c.day,c.at,c.off,n.id)
               ) ORDER BY name LIMIT 256"
        ))?
        .query_map([step, first, last, start, stop], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut stmt = db.prepare(&format!(
        "{SELECTED}
         SELECT c.at,c.off,c.covered_ms,c.app_ms,c.lost,
            CASE WHEN ?6='' THEN c.rx ELSE u.rx END,
            CASE WHEN ?6='' THEN c.tx ELSE u.tx END,c.step
         FROM selected c LEFT JOIN counters u ON
            (u.step,u.day,u.at,u.off,u.dim)=(c.step,c.day,c.at,c.off,
                (SELECT id FROM names WHERE kind='adapter' AND folded=?6))
         WHERE ?6='' OR u.dim IS NOT NULL
         ORDER BY c.day,c.first_ms"
    ))?;
    let mut rows = stmt.query(params![
        step,
        first,
        last,
        start,
        stop,
        q.adapter.to_lowercase()
    ])?;
    let mut buckets: Vec<Bucket> = Vec::new();
    let mut last_key = None;
    while let Some(row) = rows.next()? {
        let at: i64 = row.get(0)?;
        let off: i64 = row.get(1)?;
        let source_step: i64 = row.get(7)?;
        let local = (at + off).div_euclid(step) * step;
        let key = (local, if step == DAY { 0 } else { off });
        // A local day may span two UTC offsets. Preserve both occurrences of
        // repeated hours, but combine them into a single daily total.
        if last_key != Some(key) {
            buckets.push(Bucket {
                label: label(at + off, step)?,
                at: at * 1000,
                ..Bucket::default()
            });
            last_key = Some(key);
        }
        let b = buckets.last_mut().context("历史时间桶缺失")?;
        b.end = (at + source_step) * 1000;
        b.covered_ms = b.covered_ms.saturating_add(count(row, 2)?);
        b.app_ms = b.app_ms.saturating_add(count(row, 3)?);
        b.lost = b.lost.saturating_add(count(row, 4)?);
        b.bytes.add(bytes(row, 5)?);
    }
    let by_host = q.kind == "hosts";
    let dims = if q.adapter.is_empty() {
        let dim_kind = if by_host { "host" } else { "app" };
        let limit = if unbounded_dims { 200_000i64 } else { LIMIT };
        let offset = if unbounded_dims { 0u32 } else { q.offset };
        let mut stmt = db.prepare(&format!(
            "{SELECTED}
             SELECT n.name,sum(c.rx),sum(c.tx)
             FROM selected s CROSS JOIN counters c
             JOIN names n ON n.id=c.dim
             WHERE (c.step,c.day,c.at,c.off)=(s.step,s.day,s.at,s.off)
               AND n.kind=?6 AND instr(n.folded,?7)>0
             GROUP BY c.dim ORDER BY sum(c.rx)+sum(c.tx) DESC,n.folded LIMIT ?8 OFFSET ?9"
        ))?;
        stmt.query_map(
            params![
                step,
                first,
                last,
                start,
                stop,
                dim_kind,
                q.filter.trim().to_lowercase(),
                limit,
                offset
            ],
            if by_host { host_row } else { app_row },
        )?
        .collect::<rusqlite::Result<_>>()?
    } else {
        Vec::new()
    };
    Ok(SliceData {
        buckets,
        dims,
        adapters,
    })
}

fn choose_step(
    span: &Range,
    floors: &Floors,
    archive: &ArchiveConfig,
    data_dir: &Path,
) -> (i64, bool) {
    let cold_covers = |floor: i64| -> bool {
        span.first < floor
            && archive.enabled
            && archive::has_any_shard_in_range(
                archive,
                data_dir,
                span.first,
                (floor - DAY).min(span.last),
            )
    };
    if span.want_minute() {
        if span.first >= floors.min_day {
            return (MINUTE, false);
        }
        if cold_covers(floors.min_day) {
            return (MINUTE, true);
        }
    }
    if span.want_hour() {
        if span.first >= floors.hour_day {
            return (HOUR, false);
        }
        if cold_covers(floors.hour_day) {
            return (HOUR, true);
        }
    }
    if span.first >= floors.daily_day {
        (DAY, false)
    } else if cold_covers(floors.daily_day) {
        (DAY, true)
    } else {
        (DAY, false)
    }
}

fn usage_federated(
    hot: &Connection,
    floors: &Floors,
    archive: &ArchiveConfig,
    data_dir: &Path,
    q: &Query,
    span: &Range,
) -> Result<Value> {
    let (step, use_cold) = choose_step(span, floors, archive, data_dir);
    let start = span.start.div_euclid(1000) + i64::from(span.start % 1000 != 0);
    let stop = span.end.div_euclid(1000);
    let floor = floors.for_step(step);
    let month_rollup = span.want_month_rollup(step);
    let granularity = if month_rollup {
        "month"
    } else {
        match step {
            MINUTE => "minute",
            HOUR => "hour",
            _ => "day",
        }
    };
    let by_host = q.kind == "hosts";

    if !use_cold {
        let first = span.first.max(floor);
        let slice = query_slice(hot, q, step, first, span.last, start, stop, false)?;
        let buckets = if month_rollup {
            rollup_buckets_monthly(slice.buckets)
        } else {
            slice.buckets
        };
        let (apps, hosts) = if by_host {
            (Vec::new(), slice.dims)
        } else {
            (slice.dims, Vec::new())
        };
        return Ok(report(
            buckets,
            apps,
            hosts,
            slice.adapters,
            granularity,
            false,
            0,
        ));
    }

    // Federated hot + cold query: each day belongs to strictly ONE source.
    // Cold range: [span.first, min(span.last, floor - DAY)]
    // Hot range:  [max(span.first, floor), span.last]
    let cold_last = (floor - DAY).min(span.last);
    let hot_first = span.first.max(floor);

    let mut all_buckets: Vec<Bucket> = Vec::new();
    let mut adapter_set: BTreeSet<String> = BTreeSet::new();
    let mut dim_totals: HashMap<String, (String, Bytes)> = HashMap::new();
    let mut cold_shards = 0usize;

    let mut absorb = |slice: SliceData| {
        all_buckets.extend(slice.buckets);
        adapter_set.extend(slice.adapters);
        for item in slice.dims {
            let key = item.name.to_lowercase();
            let entry = dim_totals
                .entry(key)
                .or_insert_with(|| (item.name, Bytes::default()));
            entry.1.add(item.bytes);
        }
    };

    if span.first <= cold_last {
        for month in archive::months_in_range(span.first, cold_last)? {
            let (m_first, m_last) = archive::month_bounds(&month)?;
            let sub_first = span.first.max(m_first);
            let sub_last = cold_last.min(m_last);
            if sub_first > sub_last {
                continue;
            }
            let Some(shard) =
                archive::open_shard_readonly(archive, data_dir, &month, COLD_SHARD_TIMEOUT)?
            else {
                continue;
            };
            cold_shards += 1;
            absorb(query_slice(
                &shard, q, step, sub_first, sub_last, start, stop, true,
            )?);
        }
    }

    if hot_first <= span.last {
        absorb(query_slice(
            hot, q, step, hot_first, span.last, start, stop, true,
        )?);
    }

    all_buckets.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.label.cmp(&b.label)));
    let buckets = if month_rollup {
        rollup_buckets_monthly(all_buckets)
    } else {
        all_buckets
    };

    let mut ranked: Vec<(String, String, Bytes)> = dim_totals
        .into_iter()
        .map(|(folded, (name, b))| (folded, name, b))
        .collect();
    ranked.sort_by(|a, b| {
        let ta = a.2.rx.saturating_add(a.2.tx);
        let tb = b.2.rx.saturating_add(b.2.tx);
        tb.cmp(&ta).then_with(|| a.0.cmp(&b.0))
    });
    let offset = q.offset as usize;
    let dims: Vec<App> = ranked
        .into_iter()
        .skip(offset)
        .take(PAGE + 1)
        .map(|(_, name, bytes)| App { name, bytes })
        .collect();
    let adapters: Vec<String> = adapter_set.into_iter().take(256).collect();
    let (apps, hosts) = if by_host {
        (Vec::new(), dims)
    } else {
        (dims, Vec::new())
    };
    Ok(report(
        buckets,
        apps,
        hosts,
        adapters,
        granularity,
        false,
        cold_shards,
    ))
}

pub fn query(path: &Path, q: &Query) -> Result<Value> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    query_with_archive(path, &ArchiveConfig::default(), dir, q)
}

pub fn query_with_archive(
    path: &Path,
    archive: &ArchiveConfig,
    data_dir: &Path,
    q: &Query,
) -> Result<Value> {
    let span = Range::new(q)?;
    let mut db = reader(path)?;
    let tx = db.transaction()?;
    let floors = Floors::load(&tx)?;
    let result = if q.kind == "events" {
        fetch_events_federated(&tx, &floors, archive, data_dir, q, &span)?
    } else {
        usage_federated(&tx, &floors, archive, data_dir, q, &span)?
    };
    tx.commit()?;
    Ok(result)
}

/// The per-user v0 database has local hour labels and app totals by day.
/// Preserve its original precision and keep it independent of the service.
pub fn legacy(path: &Path, q: &Query) -> Result<Value> {
    let span = Range::new(q)?;
    if q.kind == "events" {
        return Ok(json!({"events":[],"more":false,"legacy":true}));
    }
    let mut db = read_only(path, true)?;
    let tx = db.transaction()?;
    let first = label(span.first, DAY)?;
    let last = label(span.last, DAY)?;
    let step = if span.first == span.last || (span.timed && span.last - span.first < 60 * DAY) {
        HOUR
    } else {
        DAY
    };
    ensure!(q.adapter.is_empty(), "旧版历史仅含整机用量");
    let mut buckets: Vec<Bucket> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT day,hour,rx,tx FROM hourly
            WHERE day BETWEEN ?1 AND ?2 ORDER BY day,hour",
        )?;
        let mut rows = stmt.query([&first, &last])?;
        while let Some(r) = rows.next()? {
            let date = NaiveDate::parse_from_str(&r.get::<_, String>(0)?, "%Y-%m-%d")?;
            let hour = if step == DAY { 0 } else { r.get(1)? };
            let local = date.and_hms_opt(hour, 0, 0).context("旧库时间无效")?;
            let Some(t) = Local.from_local_datetime(&local).earliest() else {
                continue;
            };
            let at = t.timestamp_millis();
            let end = Local
                .from_local_datetime(&(local + chrono::Duration::seconds(step)))
                .earliest()
                .map_or(at + step * 1000, |x| x.timestamp_millis());
            if at < span.start || end > span.end {
                continue;
            }
            if buckets.last().is_none_or(|b| b.at != at) {
                buckets.push(Bucket {
                    label: label(local.and_utc().timestamp(), step)?,
                    at,
                    end,
                    ..Bucket::default()
                });
            }
            let b = buckets.last_mut().context("旧库时间桶缺失")?;
            b.bytes.add(bytes(r, 2)?);
        }
    }
    let apps = if span.timed {
        Vec::new()
    } else {
        let mut stmt = tx.prepare(
            "SELECT name,sum(rx),sum(tx) FROM app_daily
            WHERE day BETWEEN ?1 AND ?2 AND instr(lower(name),?3)>0 GROUP BY name COLLATE NOCASE
            ORDER BY sum(rx)+sum(tx) DESC,name LIMIT ?4 OFFSET ?5",
        )?;
        stmt.query_map(
            params![first, last, q.filter.trim().to_lowercase(), LIMIT, q.offset],
            app_row,
        )?
        .collect::<rusqlite::Result<_>>()?
    };
    tx.commit()?;
    let granularity = if step == HOUR { "hour" } else { "day" };
    Ok(report(
        buckets,
        apps,
        Vec::new(),
        Vec::new(),
        granularity,
        true,
        0,
    ))
}
