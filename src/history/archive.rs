use super::*;
use rusqlite::backup::{Backup, StepResult};

fn copy(source: &Connection, dest: &mut Connection) -> Result<()> {
    let job = Backup::new(source, dest)?;
    loop {
        match job.step(256)? {
            StepResult::Done => return Ok(()),
            StepResult::More => continue,
            _ => anyhow::bail!("历史库正忙，请稍后重试"),
        }
    }
}

fn check_integrity(db: &Connection) -> Result<()> {
    let ok: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    ensure!(ok == "ok", "备份完整性检查失败");
    Ok(())
}

fn verify(db: &Connection) -> Result<()> {
    require_schema(db)?;
    check_integrity(db)?;
    // Validate column names, constraints, indexes and foreign keys against
    // the schema shipped with this version, not only user_version.
    let schema = |conn: &Connection| -> Result<Vec<(String, String)>> {
        Ok(conn.prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY name")?
            .query_map([],|r|Ok((r.get(0)?,r.get::<_,String>(1)?.split_whitespace().collect::<Vec<_>>().join(" "))))?
            .collect::<rusqlite::Result<_>>()?)
    };
    let expected = Connection::open_in_memory()?;
    expected.execute_batch(include_str!("schema.sql"))?;
    ensure!(
        schema(db)? == schema(&expected)?,
        "备份表结构与当前版本有差异"
    );
    let valid: bool = db.query_row(
        "SELECT (SELECT count(*) FROM state WHERE id=1)=1
        AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)
        AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view'))
        AND (SELECT count(*) FROM sqlite_schema WHERE type='table' AND
          name IN ('watermarks','state','cleared','names','coverage','counters','events'))=7",
        [],
        |r| r.get(0),
    )?;
    ensure!(valid, "备份结构检查失败");
    Ok(())
}

// Caller supplies a fresh destination. Verify a self-contained file before
// reporting success. Source and destination never share a WAL.
fn snapshot(
    source: &Connection,
    dest: &Path,
    check: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    std::fs::File::create_new(dest).context("创建备份文件失败")?;
    let result = (|| -> Result<()> {
        let mut target = Connection::open_with_flags(
            dest,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        target.execute_batch("PRAGMA trusted_schema=OFF")?;
        copy(source, &mut target)?;
        target.execute_batch("PRAGMA journal_mode=DELETE")?;
        check(&target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

pub fn backup(path: &Path, dest: &Path) -> Result<()> {
    let mut source = read_only(path, false)?;
    let tx = source.transaction()?;
    require_schema(&tx)?;
    snapshot(&tx, dest, verify)
}

/// Only confirmed physical corruption permits the offline rescue path.
/// A locked, unsupported or inaccessible database must remain in place.
pub fn damaged(path: &Path) -> Result<bool> {
    if std::fs::metadata(path)?.len() == 0 {
        return Ok(true);
    }
    let result = read_only(path, false).and_then(|db| {
        Ok(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok")
    });
    match result {
        Err(ref e)
            if matches!(
                e.downcast_ref::<rusqlite::Error>()
                    .and_then(|e| e.sqlite_error_code()),
                Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
            ) =>
        {
            Ok(true)
        }
        other => other,
    }
}

#[derive(PartialEq)]
struct LegacyDay {
    table: i32,
    date: String,
    rows: i64,
    rx: i64,
    tx: i64,
}

fn legacy_totals(db: &Connection) -> Result<Vec<LegacyDay>> {
    let original: bool = db.query_row(
        "SELECT application_id=0 AND user_version=0 AND
            (SELECT count(*) FROM sqlite_schema WHERE type='table'
                AND name IN ('hourly','app_daily'))=2
            AND NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE type IN ('trigger','view'))
         FROM pragma_application_id,pragma_user_version",
        [],
        |r| r.get(0),
    )?;
    ensure!(original, "旧版历史库结构或版本有差异");
    Ok(db
        .prepare(
            "SELECT 1,day,count(hour),sum(rx),sum(tx) FROM hourly GROUP BY day
         UNION ALL
         SELECT 2,day,count(name),sum(rx),sum(tx) FROM app_daily GROUP BY day
         ORDER BY 1,2",
        )?
        .query_map([], |r| {
            Ok(LegacyDay {
                table: r.get(0)?,
                date: r.get(1)?,
                rows: r.get(2)?,
                rx: r.get(3)?,
                tx: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// Snapshot the per-user database in a single read transaction. Compare each
/// table by local date so a move across midnight also fails verification.
pub fn snapshot_legacy(path: &Path, dest: &Path) -> Result<()> {
    let mut source = read_only(path, true)?;
    let tx = source.transaction()?;
    let expected = legacy_totals(&tx)?;
    snapshot(&tx, dest, |copy| {
        check_integrity(copy)?;
        ensure!(legacy_totals(copy)? == expected, "旧版快照逐日汇总校验失败");
        Ok(())
    })
}

/// The service lock belongs to the caller. Verify inside the source read
/// transaction before SQLite atomically replaces the destination contents.
pub fn restore(path: &Path, source: &Path) -> Result<()> {
    let mut from = read_only(source, false)?;
    let tx = from.transaction()?;
    verify(&tx)?;
    let mut dest = History::open(path)?;
    copy(&tx, &mut dest.db)?;
    tx.commit()?;
    verify(&dest.db)
}
