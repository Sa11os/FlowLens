use super::*;
use rusqlite::OptionalExtension;
use std::collections::HashMap;

// Reclaim in small transactions. Readers also enforce the new floors from
// the first commit, while expired rows are still being physically removed.
const CHUNK: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrunePolicy {
    /// When `Some(day)`, never prune any day `>= day` (strict RAID-1 archive safety guard).
    pub archive_guard_day: Option<i64>,
    /// Keep daily rollups (`step = DAY`) permanently resident in the hot DB.
    pub keep_daily_hot: bool,
    /// Skip the 100k hard event truncation cap while cold archiving is active.
    pub archive_active: bool,
}

pub(super) fn discard_unused_names(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM names WHERE NOT EXISTS(SELECT 1 FROM counters WHERE dim=names.id)",
        [],
    )?;
    Ok(())
}

fn prune(db: &Connection, day: i64, keep: &Retention, policy: &PrunePolicy) -> Result<bool> {
    let bounded = |days: u32| {
        let raw = day - (i64::from(days) - 1) * DAY;
        match policy.archive_guard_day {
            Some(guard) => raw.min(guard),
            None => raw,
        }
    };
    let min_cut = bounded(keep.minutes);
    let hour_cut = bounded(keep.hours);
    let daily_cut = if policy.archive_active && policy.keep_daily_hot {
        0
    } else {
        bounded(keep.days)
    };
    let event_cut = bounded(keep.events);
    db.execute(
        "UPDATE state SET min_day=max(min_day,?1), hour_day=max(hour_day,?2),
             daily_day=max(daily_day,?3), event_day=max(event_day,?4)",
        [min_cut, hour_cut, daily_cut, event_cut],
    )?;
    let floors: [i64; 4] = db.query_row(
        "SELECT min_day,hour_day,daily_day,event_day FROM state",
        [],
        |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
    )?;
    let mut pending = false;
    for (step, floor) in [(MINUTE, floors[0]), (HOUR, floors[1]), (DAY, floors[2])] {
        if floor <= 0 {
            continue;
        }
        for sql in [
            "DELETE FROM counters WHERE (step,day,at,off,dim) IN (
                SELECT step,day,at,off,dim FROM counters WHERE step=?1 AND day<?2 LIMIT ?3)",
            "DELETE FROM coverage WHERE (step,day,at,off) IN (
                SELECT step,day,at,off FROM coverage WHERE step=?1 AND day<?2 LIMIT ?3)",
        ] {
            pending |= db.execute(sql, params![step, floor, CHUNK as i64])? == CHUNK;
        }
    }
    if floors[3] > 0 {
        pending |= db.execute(
            "DELETE FROM events WHERE id IN (
            SELECT id FROM events WHERE day<?1 LIMIT ?2)",
            params![floors[3], CHUNK as i64],
        )? == CHUNK;
    }
    if !pending {
        discard_unused_names(db)?;
    }
    Ok(pending)
}

fn event_detail(event: &Alert) -> Option<String> {
    let text = event.detail.trim();
    let count = |prefix: &str, suffix: &str| {
        text.strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(suffix))
            .is_some_and(|n| n.parse::<u64>().is_ok())
    };
    // Restrict persisted details to the collector's fixed vocabulary, numeric
    // counters and executable basenames. Unexpected runtime messages stay out.
    let safe = match event.title.as_str() {
        "新应用联网" | "已添加出站阻止规则" | "已移除出站阻止规则" => {
            return Some(app_name(text).to_owned());
        }
        "持续高上传" => count("上传速度连续 10 秒达到 ", " MiB/s"),
        "防火墙配置已关闭" | "防火墙配置已开启" => {
            matches!(text, "Domain" | "Private" | "Public")
        }
        "服务已启动" => text == "开始采集整机流量",
        "服务已停止" => text == "停止整机采集",
        "采集缺口" => {
            matches!(text, "暂无可用网卡采样" | "采样间隔或系统时间发生变化")
                || count("距上次写入 ", " 秒")
        }
        "网卡采集恢复" => text == "已重新建立计数基线",
        "应用计量中断" => text == "整机统计独立运行",
        "应用计量恢复" => text == "应用字节统计已恢复",
        "存储积压" => matches!(text, "正在重试历史写入" | "缓存达到上限，部分采样缺失"),
        "ETW 事件丢失" => count("本次丢失 ", " 条事件"),
        "网卡计数重置" => text == "已更新计数基线",
        _ => return None,
    };
    Some(if safe { text.to_owned() } else { String::new() })
}

fn cleared(db: &Connection, day: i64) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM cleared WHERE ?1 BETWEEN first AND last)")?
        .query_row([day], |r| r.get(0))?)
}

fn write_events(db: &Connection, sample: &Sample, sample_day: i64) -> Result<bool> {
    let mut changed = false;
    for event in &sample.alerts {
        let Some(detail) = event_detail(event) else {
            continue;
        };
        // A rule or health event may have been queued just before midnight.
        let day =
            (event.at.div_euclid(1000) + i64::from(sample.offset_seconds)).div_euclid(DAY) * DAY;
        if day != sample_day && cleared(db, day)? {
            continue;
        }
        // A minute is the coalescing window for identical alerts.
        db.prepare_cached(
            "INSERT INTO events(at,day,minute,title,detail,warn,repeats)
            VALUES(?1,?2,?3,?4,?5,?6,1) ON CONFLICT(minute,title,detail,warn)
            DO UPDATE SET at=max(at,excluded.at),repeats=repeats+1",
        )?
        .execute(params![
            event.at,
            day,
            event.at.div_euclid(60_000),
            event.title,
            detail,
            event.warn
        ])?;
        changed = true;
    }
    Ok(changed)
}

fn dimensions(db: &Connection, sample: &Sample) -> Result<Vec<(i64, Bytes)>> {
    let mut values =
        Vec::with_capacity(sample.apps.len() + sample.adapters.len() + sample.hosts.len());
    let mut lookup = db.prepare_cached("SELECT id FROM names WHERE kind=?1 AND folded=?2")?;
    let mut insert = db.prepare_cached("INSERT INTO names(kind,folded,name) VALUES(?1,?2,?3)")?;
    for (kind, rows) in [
        ("app", &sample.apps),
        ("adapter", &sample.adapters),
        ("host", &sample.hosts),
    ] {
        for (raw, bytes) in rows {
            let owned: String;
            let name = if kind == "app" {
                if *bytes == Bytes::default() {
                    continue;
                }
                app_name(raw)
            } else if kind == "host" {
                if *bytes == Bytes::default() {
                    continue;
                }
                let Ok(parsed) = raw.trim().parse::<IpAddr>() else {
                    continue;
                };
                let canonical = match parsed {
                    IpAddr::V6(v6) => v6.to_canonical(),
                    IpAddr::V4(v4) => IpAddr::V4(v4),
                };
                if canonical.is_loopback() || canonical.is_unspecified() {
                    continue;
                }
                owned = canonical.to_string();
                owned.as_str()
            } else {
                // Only internal adapter identifiers, never alias, path or address.
                if raw.len() > 128
                    || raw.is_empty()
                    || !raw
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '{' | '}'))
                {
                    continue;
                }
                raw.as_str()
            };
            let folded = name.to_lowercase();
            let id = match lookup.query_row([kind, &folded], |r| r.get(0)).optional()? {
                Some(id) => id,
                None => insert.insert([kind, &folded, name])?,
            };
            values.push((id, *bytes));
        }
    }
    Ok(values)
}

fn add_sample(db: &Connection, sample: &Sample, day: i64) -> Result<()> {
    let values = dimensions(db, sample)?;
    let mut totals = db.prepare_cached(
        "INSERT INTO coverage VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(step,day,at,off) DO UPDATE SET rx=rx+excluded.rx, tx=tx+excluded.tx,
         covered_ms=covered_ms+excluded.covered_ms, app_ms=app_ms+excluded.app_ms,
         lost=lost+excluded.lost,first_ms=min(first_ms,excluded.first_ms)",
    )?;
    let mut counter = db.prepare_cached(
        "INSERT INTO counters VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(step,day,at,off,dim) DO UPDATE SET rx=rx+excluded.rx,tx=tx+excluded.tx",
    )?;
    let off = i64::from(sample.offset_seconds);
    let local = sample.at.div_euclid(1000) + off;
    for step in [MINUTE, HOUR, DAY] {
        let at = local.div_euclid(step) * step - off;
        totals.execute(params![
            step,
            day,
            at,
            off,
            i64::try_from(sample.usage.rx)?,
            i64::try_from(sample.usage.tx)?,
            i64::try_from(sample.covered_ms)?,
            i64::try_from(sample.app_ms)?,
            i64::try_from(sample.lost)?,
            sample.at
        ])?;
        for (id, bytes) in &values {
            counter.execute(params![
                step,
                day,
                at,
                off,
                id,
                i64::try_from(bytes.rx)?,
                i64::try_from(bytes.tx)?
            ])?;
        }
    }
    Ok(())
}

impl History {
    #[cfg(test)]
    pub fn write(&mut self, rows: &[Sample], retention: &Retention) -> Result<()> {
        self.write_with_policy(rows, retention, &PrunePolicy::default())
    }

    pub fn write_with_policy(
        &mut self,
        rows: &[Sample],
        retention: &Retention,
        policy: &PrunePolicy,
    ) -> Result<()> {
        ensure!(retention.valid(), "请检查数据保留天数");
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        let mut newest = 0;
        let mut changed_events = false;
        // Watermarks require ordered delivery per instance. Reject an out-of-order
        // batch before it can silently advance past an unprocessed sample.
        let mut order = HashMap::new();
        for row in rows {
            ensure!(
                !row.instance.is_empty() && row.at > 0 && row.offset_seconds.unsigned_abs() < 86400,
                "无效的采样来源或时间"
            );
            let prev = order.insert(row.instance.as_str(), row.seq);
            ensure!(
                prev.is_none_or(|seq| seq <= row.seq),
                "同一服务实例的采样序号必须递增"
            );
            let day =
                (row.at.div_euclid(1000) + i64::from(row.offset_seconds)).div_euclid(DAY) * DAY;
            newest = newest.max(day);
            let accepted = tx
                .prepare_cached(
                    "INSERT INTO watermarks VALUES(?1,?2) ON CONFLICT(instance)
                 DO UPDATE SET seq=excluded.seq WHERE seq<excluded.seq",
                )?
                .execute(params![row.instance, i64::try_from(row.seq)?])?;
            if accepted == 0 {
                continue;
            }
            tx.execute("UPDATE state SET last_at=?1", [row.at])?;
            if cleared(&tx, day)? {
                continue;
            }
            add_sample(&tx, row, day)?;
            changed_events |= write_events(&tx, row, day)?;
        }
        if changed_events && !policy.archive_active {
            tx.execute(
                "DELETE FROM events WHERE id < (
                SELECT id FROM events ORDER BY id DESC LIMIT 1 OFFSET 99999)",
                [],
            )?;
        }
        let needs_prune = self
            .pruned
            .as_ref()
            .is_none_or(|(day, keep, pol)| *day != newest || keep != retention || pol != policy);
        let pending = needs_prune && prune(&tx, newest, retention, policy)?;
        tx.commit()?;
        if needs_prune {
            self.pruned = (!pending).then(|| (newest, retention.clone(), policy.clone()));
            if !pending {
                let _ = self.reclaim_space();
            }
        }
        Ok(())
    }

    /// Run a chunk of retention pruning immediately (e.g., right after cold mirroring unlocks
    /// a newly completed month) even if no new sample batch arrived in this cycle.
    pub fn apply_prune(
        &mut self,
        today_day: i64,
        retention: &Retention,
        policy: &PrunePolicy,
    ) -> Result<bool> {
        ensure!(retention.valid(), "请检查数据保留天数");
        let needs_prune = self
            .pruned
            .as_ref()
            .is_none_or(|(day, keep, pol)| *day != today_day || keep != retention || pol != policy);
        if !needs_prune {
            return Ok(false);
        }
        let tx = self.db.transaction()?;
        let pending = prune(&tx, today_day, retention, policy)?;
        tx.commit()?;
        self.pruned = (!pending).then(|| (today_day, retention.clone(), policy.clone()));
        if !pending {
            let _ = self.reclaim_space();
        }
        Ok(pending)
    }
}
