use super::*;
use chrono::{DateTime, TimeZone};
use serde_json::{Value, json};

const PAGE: usize = 100;
const LIMIT: i64 = PAGE as i64 + 1;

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
            first <= last && last - first < 1095 * DAY,
            "查询范围须为 1 至 1095 天"
        );
        Ok(Self {
            first,
            last,
            start: q.start_ms,
            end: if q.end_ms == 0 { i64::MAX } else { q.end_ms },
            timed: q.start_ms > 0 || q.end_ms > 0,
        })
    }

    fn resolution(&self, db: &Connection) -> Result<i64> {
        let (m, h): (i64, i64) = db.query_row("SELECT min_day,hour_day FROM state", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        // Bound the response to about 1,500 points, even on long selections.
        Ok(
            if self.timed
                && self.first >= m
                && (self.first == self.last || self.end - self.start <= DAY * 1000)
            {
                MINUTE
            } else if self.first >= h
                && (self.first == self.last || (self.timed && self.last - self.first < 60 * DAY))
            {
                HOUR
            } else {
                DAY
            },
        )
    }
}

fn fetch_events(db: &Connection, q: &Query, span: &Range) -> Result<Value> {
    let level = match q.level.as_str() {
        "" | "all" => -1,
        "info" => 0,
        "warn" => 1,
        _ => anyhow::bail!("事件级别无效"),
    };
    let mut stmt = db.prepare(
        "SELECT at,title,detail,warn,repeats FROM events
         WHERE day BETWEEN max(?1,(SELECT event_day FROM state)) AND ?2 AND at>=?3 AND at<?4
           AND (?5=-1 OR warn=?5) AND instr(lower(title||' '||detail),?6)>0
         ORDER BY at DESC,id DESC LIMIT ?7 OFFSET ?8",
    )?;
    let mut events=stmt.query_map(params![span.first,span.last,span.start,span.end,level,
        q.filter.trim().to_lowercase(),LIMIT,q.offset],|r|Ok(json!({
            "at":r.get::<_,i64>(0)?,"title":r.get::<_,String>(1)?,"detail":r.get::<_,String>(2)?,
            "warn":r.get::<_,bool>(3)?,"count":count(r,4)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = events.len() > PAGE;
    events.truncate(PAGE);
    Ok(json!({"events":events,"more":more}))
}

#[derive(Serialize, Default)]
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

fn report(
    buckets: Vec<Bucket>,
    mut apps: Vec<App>,
    mut hosts: Vec<App>,
    adapters: Vec<String>,
    step: i64,
    old: bool,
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
    let granularity = match step {
        MINUTE => "minute",
        HOUR => "hour",
        _ => "day",
    };
    json!({"buckets":buckets,"apps":apps,"hosts":hosts,"total":total,"granularity":granularity,
        "covered_ms":covered_ms,"app_ms":app_ms,"lost":lost,"more":more,
        "adapters":adapters,"legacy":old})
}

fn label(local: i64, step: i64) -> Result<String> {
    let time = DateTime::from_timestamp(local, 0).context("历史日期无效")?;
    Ok(time
        .format(if step == DAY { "%Y-%m-%d" } else { "%H:%M" })
        .to_string())
}

fn usage(db: &Connection, q: &Query, span: &Range) -> Result<Value> {
    let step = span.resolution(db)?;
    // The shared selection includes finer complete buckets at the two edges
    // when an explicit interval starts or ends inside a display bucket.
    const SELECTED: &str = include_str!("selected.sql");
    let start = span.start.div_euclid(1000) + i64::from(span.start % 1000 != 0);
    let stop = span.end.div_euclid(1000);
    let floor: i64 = db.query_row("SELECT daily_day FROM state", [], |r| r.get(0))?;
    let first = span.first.max(floor);
    let adapters = db
        .prepare(&format!(
            "{SELECTED}
               SELECT name FROM names n WHERE kind='adapter' AND EXISTS(
                   SELECT 1 FROM selected c CROSS JOIN counters u
                   WHERE (u.step,u.day,u.at,u.off,u.dim)=(c.step,c.day,c.at,c.off,n.id)
               ) ORDER BY name LIMIT 256"
        ))?
        .query_map([step, first, span.last, start, stop], |r| r.get(0))?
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
        span.last,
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
    let (apps, hosts) = if q.adapter.is_empty() {
        let dim_kind = if by_host { "host" } else { "app" };
        let mut stmt = db.prepare(&format!(
            "{SELECTED}
             SELECT n.name,sum(c.rx),sum(c.tx)
             FROM selected s CROSS JOIN counters c
             JOIN names n ON n.id=c.dim
             WHERE (c.step,c.day,c.at,c.off)=(s.step,s.day,s.at,s.off)
               AND n.kind=?6 AND instr(n.folded,?7)>0
             GROUP BY c.dim ORDER BY sum(c.rx)+sum(c.tx) DESC,n.folded LIMIT ?8 OFFSET ?9"
        ))?;
        let rows: Vec<App> = stmt
            .query_map(
                params![
                    step,
                    first,
                    span.last,
                    start,
                    stop,
                    dim_kind,
                    q.filter.trim().to_lowercase(),
                    LIMIT,
                    q.offset
                ],
                if by_host { host_row } else { app_row },
            )?
            .collect::<rusqlite::Result<_>>()?;
        if by_host {
            (Vec::new(), rows)
        } else {
            (rows, Vec::new())
        }
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(report(buckets, apps, hosts, adapters, step, false))
}

pub fn query(path: &Path, q: &Query) -> Result<Value> {
    let span = Range::new(q)?;
    let mut db = reader(path)?;
    let tx = db.transaction()?;
    let result = if q.kind == "events" {
        fetch_events(&tx, q, &span)?
    } else {
        usage(&tx, q, &span)?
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
    Ok(report(buckets, apps, Vec::new(), Vec::new(), step, true))
}
