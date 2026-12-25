use super::*;
use chrono::TimeZone;
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

/// Each test owns its synthetic main database and optional snapshots.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "flowlens-history-{}-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    fn file(&self) -> PathBuf {
        self.0.join("synthetic.sqlite3")
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        for f in fs::read_dir(&self.0).unwrap().flatten() {
            let _ = fs::remove_file(f.path());
        }
        let _ = fs::remove_dir(&self.0);
    }
}

fn span(from: &str, to: &str) -> Query {
    Query {
        from: from.into(),
        to: to.into(),
        ..Query::default()
    }
}

fn sample(seq: u64, day: u32, hour: u32, rx: u64) -> Sample {
    let time = Local
        .with_ymd_and_hms(2025, 1, day, hour, 10, 1)
        .earliest()
        .unwrap();
    Sample {
        at: time.timestamp_millis(),
        offset_seconds: time.offset().local_minus_utc(),
        instance: "test".into(),
        seq,
        usage: Bytes { rx, tx: 11 },
        apps: vec![("应用.exe".into(), Bytes { rx: 7, tx: 5 })],
        adapters: vec![("nic-1".into(), Bytes { rx: 9, tx: 2 })],
        covered_ms: 1000,
        app_ms: 980,
        lost: 1,
        ..Sample::default()
    }
}

#[test]
fn durable_after_reopen_and_watermarks_per_instance() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let mut s = sample(1, 2, 12, 1 << 44);
    s.apps[0].1.rx = 1 << 35;
    let retention = Retention::default();
    History::open(&path)?.write(std::slice::from_ref(&s), &retention)?;
    let mut db = History::open(&path)?;
    db.write(std::slice::from_ref(&s), &retention)?;
    let q = span("2025-01-02", "2025-01-02");
    let data = query(&path, &q)?;
    assert_eq!(data["total"], json!({"rx":1u64<<44,"tx":11}));
    assert_eq!(data["apps"][0]["rx"], 1u64 << 35);
    assert_eq!(last_at(&path)?, s.at);
    s.instance = "next".into();
    db.write(&[s], &retention)?;
    assert_eq!(query(&path, &q)?["total"]["rx"], 1u64 << 45);
    Ok(())
}

#[test]
fn local_midnight_and_minute_hour_day_totals() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let samples = [
        sample(1, 1, 23, 100),
        sample(2, 2, 0, 50),
        sample(3, 2, 0, 31),
        sample(4, 2, 11, 19),
    ];
    History::open(&path)?.write(&samples, &Retention::default())?;
    let range = span("2025-01-01", "2025-01-02");
    let r = query(&path, &range)?;
    assert_eq!(r["granularity"], "day");
    assert_eq!(r["buckets"][1]["rx"], 100);
    assert_eq!(r["apps"][0]["rx"], 28);
    assert_eq!(r["covered_ms"], 4000);
    assert_eq!(r["app_ms"], 3920);
    assert_eq!(r["lost"], 4);
    let mut q = span("2025-01-02", "2025-01-02");
    let r = query(&path, &q)?;
    assert_eq!(r["granularity"], "hour");
    assert_eq!(r["buckets"][0]["rx"], 81);
    assert_eq!(r["buckets"][1]["label"], "11:00");
    q.start_ms = samples[1].at - 1000;
    q.end_ms = q.start_ms + 60_000;
    let r = query(&path, &q)?;
    assert_eq!(r["granularity"], "minute");
    assert_eq!(r["total"]["rx"], 81);
    assert_eq!(r["adapters"], json!(["nic-1"]));
    q.adapter = "nic-1".into();
    let r = query(&path, &q)?;
    assert_eq!(r["total"]["rx"], 18);
    assert_eq!(r["apps"], json!([]));
    q.end_ms -= 1;
    assert_eq!(query(&path, &q)?["buckets"], json!([]));
    Ok(())
}

#[test]
fn long_interval_stitches_complete_minutes_at_both_edges() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let mut rows = vec![
        sample(1, 1, 1, 1),
        sample(2, 1, 1, 2),
        sample(3, 1, 2, 4),
        sample(4, 3, 3, 8),
        sample(5, 3, 3, 16),
    ];
    rows[0].at -= 60_000;
    rows[4].at += 60_000;
    let mut q = span("2025-01-01", "2025-01-03");
    q.start_ms = rows[1].at - 1000;
    q.end_ms = rows[4].at - 1000;
    History::open(&path)?.write(&rows, &Retention::default())?;
    let report = query(&path, &q)?;
    assert_eq!(report["granularity"], "hour");
    assert_eq!(report["total"]["rx"], 14);
    assert_eq!(report["apps"][0]["rx"], 21);
    assert_eq!(report["covered_ms"], 3000);
    assert_eq!(report["buckets"][0]["at"], q.start_ms);
    assert_eq!(report["buckets"][2]["end"], q.end_ms);
    q.adapter = "nic-1".into();
    assert_eq!(query(&path, &q)?["total"]["rx"], 27);
    Ok(())
}

#[test]
fn repeated_hour_has_two_utc_slots_and_one_local_day() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let mut first = sample(1, 1, 1, 15);
    first.at = (parse_date("2025-11-02")? + 5 * HOUR) * 1000;
    first.offset_seconds = -4 * 3600;
    let mut second = first.clone();
    second.at += HOUR * 1000;
    second.offset_seconds = -5 * 3600;
    second.seq += 1;
    History::open(&path)?.write(&[first, second], &Retention::default())?;
    let r = query(&path, &span("2025-11-02", "2025-11-02"))?;
    assert_eq!(r["buckets"][0]["label"], "01:00");
    assert_eq!(r["buckets"][1]["label"], "01:00");
    assert_ne!(r["buckets"][0]["at"], r["buckets"][1]["at"]);
    let r = query(&path, &span("2025-11-01", "2025-11-02"))?;
    let b = &r["buckets"][0];
    assert_eq!(b["rx"], 30);
    assert_eq!(
        b["end"].as_i64().unwrap() - b["at"].as_i64().unwrap(),
        25 * HOUR * 1000
    );
    Ok(())
}

#[test]
fn thirty_inclusive_dates_and_physical_pruning() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let mut db = History::open(&path)?;
    let keep = Retention {
        minutes: 1,
        hours: 7,
        days: 30,
        events: 2,
    };
    let rows: Vec<_> = (1..=31).map(|d| sample(d as u64, d, 12, 10)).collect();
    db.write(&rows, &keep)?;
    for (step, count) in [(MINUTE, 1), (HOUR, 7), (DAY, 30)] {
        assert_eq!(
            db.db
                .query_row("SELECT count(*) FROM coverage WHERE step=?1", [step], |r| r
                    .get::<_, i32>(0))?,
            count
        );
    }
    let r = query(&path, &span("2025-01-01", "2025-01-31"))?;
    assert_eq!(r["buckets"].as_array().unwrap().len(), 30);
    assert_eq!(r["total"]["rx"], 300);
    let mut q = span("2025-01-20", "2025-01-20");
    q.start_ms = rows[19].at - HOUR * 1000;
    q.end_ms = rows[19].at + HOUR * 1000;
    assert_eq!(query(&path, &q)?["granularity"], "day");
    assert!(!Retention { minutes: 8, ..keep }.valid());
    Ok(())
}

#[test]
fn names_only_no_zero_byte_apps_filter_paging_and_events() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let mut s = sample(1, 1, 10, 17);
    s.apps = [
        (r"C:\private\Bob's.exe", 3),
        ("bob's.EXE", 4),
        ("idle", 0),
        ("PID 321", 1),
        ("[::1]:443", 9),
    ]
    .into_iter()
    .map(|(n, rx)| (n.into(), Bytes { rx, tx: 0 }))
    .collect();
    s.alerts = vec![
        Alert {
            at: s.at,
            title: "新应用联网".into(),
            detail: r"C:\private\Bob's.exe".into(),
            warn: false,
        },
        Alert {
            at: s.at,
            title: "采集缺口".into(),
            detail: "[::1]:443".into(),
            warn: true,
        },
    ];
    s.alerts.push(s.alerts[1].clone());
    let mut db = History::open(&path)?;
    db.write(&[s], &Retention::default())?;
    let mut q = span("2025-01-01", "2025-01-01");
    let apps = query(&path, &q)?["apps"].clone();
    assert_eq!(
        apps,
        json!([{"name":"未知应用","rx":10,"tx":0},{"name":"Bob's.exe","rx":7,"tx":0}])
    );
    assert_eq!(seen(&path)?, vec!["Bob's.exe"]);
    assert_eq!(recent(&path)?.len(), 2);
    q.kind = "events".into();
    q.level = "warn".into();
    let e = query(&path, &q)?;
    assert_eq!(e["events"].as_array().unwrap().len(), 1);
    assert_eq!(e["events"][0]["count"], 2);
    assert_eq!(e["events"][0]["detail"], "");
    let mut s = sample(2, 1, 10, 18);
    s.apps = (0..103)
        .map(|n| (format!("A-{n}.exe"), Bytes { rx: 1, tx: n }))
        .collect();
    db.write(&[s], &Retention::default())?;
    q.kind.clear();
    q.filter = "a-".into();
    assert_eq!(query(&path, &q)?["more"], true);
    q.offset = 100;
    assert_eq!(query(&path, &q)?["apps"].as_array().unwrap().len(), 3);
    Ok(())
}

#[test]
fn rollback_replay_snapshot_restore_and_clear() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let snapshot = dir.0.join("backup.db");
    let mut db = History::open(&path)?;
    let a = sample(1, 1, 9, 10);
    let mut b = sample(2, 2, 9, 5);
    b.apps[0].1.rx = u64::MAX;
    let keep = Retention::default();
    assert!(db.write(&[a.clone(), b.clone()], &keep).is_err());
    assert_eq!(last_at(&path)?, 0);
    b.apps[0].1.rx = 2;
    db.write(&[a, b.clone()], &keep)?;
    let q = span("2025-01-01", "2025-01-02");
    let initial = query(&path, &q)?;
    assert_eq!(initial["total"]["rx"], 15);
    backup(&path, &snapshot)?;
    assert!(backup(&path, &snapshot).is_err());
    db.clear("2025-01-02", "2025-01-02")?;
    db.write(&[b, sample(3, 2, 9, 7)], &keep)?;
    assert_eq!(query(&path, &q)?["total"]["rx"], 10);
    drop(db);
    let corrupt = dir.0.join("invalid.db");
    fs::write(&corrupt, b"invalid")?;
    assert!(restore(&path, &corrupt).is_err());
    assert_eq!(query(&path, &q)?["total"]["rx"], 10);
    restore(&path, &snapshot)?;
    assert_eq!(query(&path, &q)?, initial);
    Connection::open(&snapshot)?
        .execute_batch("ALTER TABLE events RENAME COLUMN detail TO message")?;
    assert!(restore(&path, &snapshot).is_err());
    assert_eq!(query(&path, &q)?, initial);
    Ok(())
}

#[test]
fn isolated_legacy_read_and_bounded_input() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE hourly(day,hour,rx,tx);
         CREATE TABLE app_daily(day,name,rx,tx);
         INSERT INTO hourly VALUES('2025-01-02',3,10,9);
         INSERT INTO app_daily VALUES('2025-01-02','old.exe',8,7)",
    )?;
    let before = fs::read(&path)?;
    let q = span("2025-01-02", "2025-01-02");
    let r = legacy(&path, &q)?;
    let saved = dir.0.join("snapshot.sqlite3");
    snapshot_legacy(&path, &saved)?;
    assert_eq!(r, legacy(&saved, &q)?);
    assert!(snapshot_legacy(&path, &saved).is_err());
    assert_eq!(r["granularity"], "hour");
    assert_eq!(r["apps"][0]["rx"], 8);
    assert_eq!(r["total"]["tx"], 9);
    assert!(legacy(&path, &span("1920-01-01", "2025-01-02")).is_err());
    assert!(History::open(&path).is_err());
    assert_eq!(before, fs::read(&path)?);
    Ok(())
}

#[test]
fn year_view_uses_daily_totals_without_filling_missing_days() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let first = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
    let rows = (0..365)
        .filter(|&d| d != 100)
        .map(|d| {
            let date = first + chrono::Days::new(d);
            let local = Local
                .from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
                .earliest()
                .unwrap();
            Sample {
                at: local.timestamp_millis(),
                offset_seconds: local.offset().local_minus_utc(),
                instance: "year".into(),
                seq: d + 1,
                usage: Bytes { rx: 100, tx: 25 },
                apps: vec![("fixture.exe".into(), Bytes { rx: 60, tx: 20 })],
                adapters: vec![("nic-1".into(), Bytes { rx: 90, tx: 10 })],
                covered_ms: 1000,
                app_ms: 1000,
                ..Sample::default()
            }
        })
        .collect::<Vec<_>>();
    History::open(&path)?.write(&rows, &Retention::default())?;
    let mut q = span("2025-01-01", "2025-12-31");
    let result = query(&path, &q)?;
    assert_eq!(result["granularity"], "day");
    assert_eq!(result["buckets"].as_array().unwrap().len(), 364);
    assert_eq!(result["total"], json!({"rx":36400,"tx":9100}));
    assert_eq!(result["covered_ms"], 364000);
    assert_eq!(result["apps"][0]["rx"], 21840);
    let missing = (first + chrono::Days::new(100)).to_string();
    assert!(
        !result["buckets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["label"] == missing)
    );
    q.adapter = "nic-1".into();
    let adapter = query(&path, &q)?;
    assert_eq!(adapter["total"], json!({"rx":32760,"tx":3640}));
    assert!(adapter["apps"].as_array().unwrap().is_empty());
    Ok(())
}

#[test]
fn host_ip_traffic_persists_queries_filters_and_rejects_invalid() -> Result<()> {
    let dir = Scratch::new()?;
    let path = dir.file();
    let at = Local
        .with_ymd_and_hms(2025, 6, 15, 10, 30, 0)
        .earliest()
        .unwrap();
    let sample = Sample {
        at: at.timestamp_millis(),
        offset_seconds: at.offset().local_minus_utc(),
        instance: "hosts".into(),
        seq: 1,
        usage: Bytes { rx: 5000, tx: 2000 },
        apps: vec![("chrome.exe".into(), Bytes { rx: 5000, tx: 2000 })],
        hosts: vec![
            ("93.184.216.34".into(), Bytes { rx: 4000, tx: 500 }),
            ("::ffff:198.51.100.8".into(), Bytes { rx: 1000, tx: 1500 }),
            ("127.0.0.1".into(), Bytes { rx: 999, tx: 999 }),
            ("not-an-ip".into(), Bytes { rx: 999, tx: 999 }),
            ("0.0.0.0".into(), Bytes { rx: 999, tx: 999 }),
        ],
        covered_ms: 1000,
        app_ms: 1000,
        ..Sample::default()
    };
    History::open(&path)?.write(&[sample], &Retention::default())?;
    let mut q = span("2025-06-15", "2025-06-15");
    q.kind = "hosts".into();
    let result = query(&path, &q)?;
    let hosts = result["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[0], json!({"name":"93.184.216.34","rx":4000,"tx":500}));
    assert_eq!(hosts[1], json!({"name":"198.51.100.8","rx":1000,"tx":1500}));
    assert!(result["apps"].as_array().unwrap().is_empty());
    q.filter = "198.51".into();
    let filtered = query(&path, &q)?;
    assert_eq!(filtered["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["hosts"][0]["name"], "198.51.100.8");
    Ok(())
}
