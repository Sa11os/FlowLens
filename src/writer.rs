//! One SQLite writer plus a dedicated background cold-archive worker.
//! Sampling only holds an in-memory queue lock, even on disk failure.
use crate::{
    archive::{self, ArchiveConfig, ArchiveStatus},
    history::{self, History, PrunePolicy, Retention, Sample},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Local, NaiveDate};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(5);
const ARCHIVE_POLL: Duration = Duration::from_secs(1800);
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_ROWS: usize = 600;
pub const DATABASE: &str = "usage-v2.sqlite3";
const BACKUP: &str = "backup.sqlite3";

#[derive(Clone, Default)]
pub struct Status {
    pub revision: u64,
    pub maintenance: Option<(i64, &'static str)>,
    pub saved: i64,
    pub backlog: usize,
    pub error: Option<String>,
    pub db_bytes: u64,
    pub log_bytes: u64,
}

#[derive(Clone, Default)]
struct ArchiveRuntime {
    status: ArchiveStatus,
    safe_prune_before: Option<i64>,
}
#[derive(Default)]
struct Queue {
    rows: Vec<Sample>,
    bytes: usize,
    status: Status,
}
impl Queue {
    fn push(&mut self, row: Sample) -> bool {
        let bytes = size_of::<Sample>()
            + (row.apps.capacity() + row.adapters.capacity())
                * size_of::<(String, crate::traffic::Bytes)>()
            + row.alerts.capacity() * size_of::<crate::traffic::Alert>()
            + row
                .apps
                .iter()
                .chain(&row.adapters)
                .map(|(name, _)| name.capacity())
                .sum::<usize>()
            + row
                .alerts
                .iter()
                .map(|a| a.detail.capacity() + a.title.capacity())
                .sum::<usize>()
            + row.instance.capacity();
        if self.status.backlog >= MAX_ROWS || self.bytes + bytes > MAX_BYTES {
            return false;
        }
        self.bytes += bytes;
        self.status.backlog += 1;
        self.rows.push(row);
        true
    }
}

type Reply = SyncSender<Result<()>>;
type ArchiveReply = SyncSender<Result<ArchiveStatus>>;
enum Control {
    Backup(Reply),
    Clear(String, String, Reply),
    Stop,
}
enum ArchiveControl {
    Sync(Option<ArchiveReply>),
    Verify(ArchiveReply),
    ConfigChanged,
    Stop,
}
pub struct Writer {
    queue: Arc<Mutex<Queue>>,
    archive_state: Arc<Mutex<ArchiveRuntime>>,
    tx: SyncSender<Control>,
    archive_tx: SyncSender<ArchiveControl>,
    task: Mutex<Option<thread::JoinHandle<Result<()>>>>,
    archive_task: Mutex<Option<thread::JoinHandle<()>>>,
}
impl Writer {
    pub fn start(dir: PathBuf, config: Arc<Mutex<crate::monitor::Settings>>) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(4);
        let (archive_tx, archive_rx) = mpsc::sync_channel(4);
        let queue = Arc::new(Mutex::new(Queue::default()));
        let archive_state = Arc::new(Mutex::new(ArchiveRuntime::default()));
        let receiver = queue.clone();
        let writer_archive = archive_state.clone();
        let writer_config = config.clone();
        let writer_dir = dir.clone();
        let task = thread::Builder::new()
            .name("sqlite-writer".into())
            .spawn(move || run(writer_dir, receiver, writer_archive, rx, writer_config))?;
        let bg_archive = archive_state.clone();
        let bg_queue = queue.clone();
        let archive_task = thread::Builder::new()
            .name("archive-worker".into())
            .spawn(move || run_archive(dir, bg_queue, bg_archive, archive_rx, config))?;
        Ok(Self {
            queue,
            archive_state,
            tx,
            archive_tx,
            task: Mutex::new(Some(task)),
            archive_task: Mutex::new(Some(archive_task)),
        })
    }
    pub fn push(&self, row: Sample) -> bool {
        self.queue.lock().unwrap().push(row)
    }
    pub fn status(&self) -> Status {
        self.queue.lock().unwrap().status.clone()
    }
    pub fn archive_status(&self) -> ArchiveStatus {
        self.archive_state.lock().unwrap().status.clone()
    }
    pub fn notify_config_changed(&self) {
        let mut rt = self.archive_state.lock().unwrap();
        rt.safe_prune_before = None;
        drop(rt);
        let _ = self.archive_tx.try_send(ArchiveControl::ConfigChanged);
    }
    pub fn archive_sync(&self) -> Result<ArchiveStatus> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.archive_tx
            .try_send(ArchiveControl::Sync(Some(tx)))
            .map_err(|_| anyhow::anyhow!("归档任务正在进行中，请稍候"))?;
        rx.recv_timeout(Duration::from_secs(50))
            .map_err(|_| anyhow::anyhow!("归档同步仍在后台进行，请留意设置页状态"))?
    }
    pub fn archive_verify(&self) -> Result<ArchiveStatus> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.archive_tx
            .try_send(ArchiveControl::Verify(tx))
            .map_err(|_| anyhow::anyhow!("归档任务正在进行中，请稍候"))?;
        rx.recv_timeout(Duration::from_secs(50))
            .map_err(|_| anyhow::anyhow!("镜像校验仍在后台进行，请留意设置页状态"))?
    }
    pub fn maintain(&self, range: Option<(String, String)>) -> Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        let op = match range {
            None => Control::Backup(tx),
            Some((from, to)) => {
                let day = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d");
                ensure!(
                    day(&from)? <= day(&to)? && day(&to)? < Local::now().date_naive(),
                    "只支持清理已结束的自然日"
                );
                Control::Clear(from, to, tx)
            }
        };
        self.tx
            .try_send(op)
            .map_err(|_| anyhow::anyhow!("写入任务繁忙"))?;
        rx.recv_timeout(Duration::from_secs(4))
            .map_err(|_| anyhow::anyhow!("维护仍在进行，请留意设置页的完成提示"))?
    }
    pub fn stop(&self) -> Result<()> {
        let _ = self.archive_tx.send(ArchiveControl::Stop);
        let _ = self.tx.send(Control::Stop);
        if let Some(handle) = self.archive_task.lock().unwrap().take() {
            let _ = handle.join();
        }
        self.task
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("后台写入线程异常退出"))?
    }
}

fn log_path(dir: &Path, i: usize) -> PathBuf {
    dir.join(format!("service-{i}.log"))
}
fn bytes(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or_default()
}

const LOG_LIMIT: u64 = 10 * 1024 * 1024;
const LOG_COUNT: usize = 5;

// Measure from the oldest entry. A fresh append changes the file timestamp
// and must not extend the lifetime of data from an earlier service run.
fn log_age(path: &Path) -> Option<u64> {
    let file = fs::File::open(path).ok()?;
    let mut first = Vec::new();
    BufReader::new(file.take(64))
        .read_until(b' ', &mut first)
        .ok()?;
    let stamp =
        chrono::DateTime::parse_from_rfc3339(std::str::from_utf8(&first).ok()?.trim()).ok()?;
    Some(
        Local::now()
            .signed_duration_since(stamp)
            .num_seconds()
            .max(0) as u64,
    )
}

fn log_with_archive(dir: &Path, label: &str, archive_cfg: Option<&ArchiveConfig>) -> Result<()> {
    let path = log_path(dir, 0);
    let line = format!("{} {}\n", Local::now().to_rfc3339(), label);
    ensure!(line.len() <= 4096, "诊断记录过长");
    if bytes(&path) + line.len() as u64 > LOG_LIMIT
        || log_age(&path).is_some_and(|age| age >= 3 * 86400)
    {
        // Archive the oldest rotated log before rotation overwrites it.
        if let Some(cfg) = archive_cfg
            && cfg.enabled
            && cfg.archive_logs
        {
            let oldest = log_path(dir, LOG_COUNT - 1);
            if oldest.exists() {
                let _ = archive::archive_log_file(dir, &oldest, cfg);
            }
        }
        for i in (0..LOG_COUNT - 1).rev() {
            let old = log_path(dir, i);
            if old.exists() {
                fs::rename(old, log_path(dir, i + 1))?;
            }
        }
        log_size_with_archive(dir, archive_cfg);
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())?;
    Ok(())
}

fn log(dir: &Path, label: &str) -> Result<()> {
    log_with_archive(dir, label, None)
}

fn log_size_with_archive(dir: &Path, archive_cfg: Option<&ArchiveConfig>) -> u64 {
    (0..LOG_COUNT)
        .map(|i| {
            let p = log_path(dir, i);
            if let Ok(m) = fs::metadata(&p) {
                let age =
                    log_age(&p).or_else(|| m.modified().ok()?.elapsed().ok().map(|d| d.as_secs()));
                if age.is_some_and(|d| d >= 14 * 86400) {
                    let can_delete = match archive_cfg {
                        Some(cfg) if cfg.enabled && cfg.archive_logs && i > 0 => {
                            archive::archive_log_file(dir, &p, cfg).unwrap_or(false)
                        }
                        _ => true,
                    };
                    if can_delete && fs::remove_file(&p).is_ok() {
                        return 0;
                    }
                }
                return m.len();
            }
            0
        })
        .sum()
}

pub fn exclusive(dir: &Path) -> Result<fs::File> {
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("collector.lock"))?;
    lock.try_lock()
        .map_err(|_| anyhow::anyhow!("数据目录正在采集或维护中"))?;
    Ok(lock)
}

fn create_backup(dir: &Path, file: &str) -> Result<()> {
    let temp = dir.join(format!(
        "snapshot-{}-{}.tmp",
        std::process::id(),
        Local::now().timestamp_micros()
    ));
    history::backup(&dir.join(DATABASE), &temp)?;
    if let Err(e) = fs::rename(&temp, dir.join(file)) {
        let _ = fs::remove_file(temp);
        return Err(e.into());
    }
    Ok(())
}

// The damaged file may have unreadable SQLite pages. Keep its exact bytes
// and its sidecars together for manual recovery. The old main file stays
// in place until the prepared image is atomically published.
fn rescue(dir: &Path, prepared: &Path, raw: &Path) -> Result<()> {
    let main = dir.join(DATABASE);
    let mut sidecars = Vec::new();
    for suffix in ["-wal", "-shm", "-journal"] {
        let name = format!("{DATABASE}{suffix}");
        let original = dir.join(&name);
        if original.try_exists()? {
            ensure!(
                fs::symlink_metadata(&original)?.is_file(),
                "数据库附属文件类型异常"
            );
            sidecars.push((original, raw.join(name)));
        }
    }
    if main.try_exists()? || !sidecars.is_empty() {
        fs::create_dir(raw)?;
    }
    if main.try_exists()? {
        ensure!(fs::symlink_metadata(&main)?.is_file(), "历史库文件类型异常");
        let mut source = fs::File::open(&main)?;
        let mut saved = fs::File::create_new(raw.join(DATABASE))?;
        let len = std::io::copy(&mut source, &mut saved)?;
        ensure!(len == source.metadata()?.len(), "原始数据副本长度异常");
        saved.sync_all()?;
    }
    let mut moved = 0;
    let publish = (|| -> std::io::Result<()> {
        for (old, saved) in &sidecars {
            fs::rename(old, saved)?;
            moved += 1;
        }
        fs::rename(prepared, main)
    })();
    if let Err(error) = publish {
        for (old, saved) in sidecars[..moved].iter().rev() {
            fs::rename(saved, old)
                .with_context(|| format!("恢复中止，原始文件已保存在 {}", raw.display()))?;
        }
        return Err(error.into());
    }
    Ok(())
}

pub fn restore(dir: &Path) -> Result<()> {
    let _guard = exclusive(dir)?;
    let path = dir.join(DATABASE);
    let source = dir.join(BACKUP);
    ensure!(source.is_file(), "尚无手动备份");
    let tag = format!("{}-{}", Local::now().timestamp_micros(), std::process::id());
    let prepared = dir.join(format!("restore-{tag}.tmp"));
    // Validate a private, standalone copy before changing either the current
    // history or the previous pre-restore snapshot.
    history::backup(&source, &prepared).context("手动备份校验失败")?;
    let result = (|| -> Result<()> {
        if path.try_exists()? {
            ensure!(fs::symlink_metadata(&path)?.is_file(), "历史库文件类型异常");
            match create_backup(dir, "before-restore.sqlite3") {
                Ok(()) => return history::restore(&path, &prepared),
                Err(e) if !history::damaged(&path)? => return Err(e),
                Err(_) => {}
            }
        }
        rescue(dir, &prepared, &dir.join(format!("recovery-{tag}")))
    })();
    let _ = fs::remove_file(&prepared);
    result?;
    let _ = log(dir, "restore complete");
    Ok(())
}

fn flush(
    db: &mut Option<History>,
    path: &Path,
    rows: &[Sample],
    retention: &Retention,
    policy: &PrunePolicy,
) -> Result<()> {
    if db.is_none() {
        *db = Some(History::open(path)?);
    }
    if !rows.is_empty() {
        db.as_mut()
            .unwrap()
            .write_with_policy(rows, retention, policy)?;
    } else {
        let today = archive::date_key(Local::now().date_naive());
        let _ = db.as_mut().unwrap().apply_prune(today, retention, policy);
    }
    Ok(())
}

fn run_archive(
    dir: PathBuf,
    queue: Arc<Mutex<Queue>>,
    runtime: Arc<Mutex<ArchiveRuntime>>,
    rx: Receiver<ArchiveControl>,
    config: Arc<Mutex<crate::monitor::Settings>>,
) {
    let hot_db = dir.join(DATABASE);
    // Short initial delay so service startup completes instantly before touching HDDs.
    let mut next_sync = Instant::now() + Duration::from_secs(4);
    let mut last_month = archive::current_local_month();
    loop {
        let now_month = archive::current_local_month();
        if now_month != last_month {
            last_month = now_month;
            next_sync = Instant::now();
        }
        let wait = next_sync.saturating_duration_since(Instant::now());
        let cmd = match rx.recv_timeout(wait) {
            Ok(op) => Some(op),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(ArchiveControl::Stop),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        match cmd {
            Some(ArchiveControl::Stop) => return,
            Some(ArchiveControl::Verify(reply)) => {
                let cfg = config.lock().unwrap().archive.clone();
                runtime.lock().unwrap().status.syncing = true;
                let month = archive::current_local_month();
                let res = archive::verify_and_repair(&dir, &hot_db, &cfg, &month);
                match res {
                    Ok(outcome) => {
                        let status = outcome.status.clone();
                        runtime.lock().unwrap().status = outcome.status;
                        queue.lock().unwrap().status.maintenance = Some((
                            Local::now().timestamp_millis(),
                            if outcome.corrupted > 0 {
                                "归档校验发现异常"
                            } else if outcome.repaired > 0 {
                                "归档镜像已修复"
                            } else {
                                "归档镜像校验通过"
                            },
                        ));
                        let _ = log_with_archive(&dir, "archive verify complete", Some(&cfg));
                        let _ = reply.send(Ok(status));
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        {
                            let mut rt = runtime.lock().unwrap();
                            rt.status.syncing = false;
                            rt.status.error = Some(msg);
                        }
                        let _ = log_with_archive(&dir, "archive verify failed", Some(&cfg));
                        let _ = reply.send(Err(e));
                    }
                }
                next_sync = Instant::now() + ARCHIVE_POLL;
            }
            Some(ArchiveControl::Sync(reply)) => {
                let cfg = config.lock().unwrap().archive.clone();
                runtime.lock().unwrap().status.syncing = true;
                let month = archive::current_local_month();
                let res = archive::sync_all(&dir, &hot_db, &cfg, &month);
                match res {
                    Ok(outcome) => {
                        let status = outcome.status.clone();
                        {
                            let mut rt = runtime.lock().unwrap();
                            rt.status = outcome.status;
                            rt.safe_prune_before = outcome.safe_prune_before;
                        }
                        if reply.is_some() {
                            queue.lock().unwrap().status.maintenance =
                                Some((Local::now().timestamp_millis(), "冷归档同步完成"));
                        }
                        if outcome.newly_archived > 0 || outcome.healed > 0 {
                            let _ = log_with_archive(
                                &dir,
                                &format!(
                                    "archive sync: shards={} healed={}",
                                    outcome.newly_archived, outcome.healed
                                ),
                                Some(&cfg),
                            );
                        }
                        if let Some(ch) = reply {
                            let _ = ch.send(Ok(status));
                        }
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        {
                            let mut rt = runtime.lock().unwrap();
                            rt.status.syncing = false;
                            rt.status.error = Some(msg);
                            rt.safe_prune_before = None;
                        }
                        let _ = log_with_archive(&dir, "archive sync failed", Some(&cfg));
                        if let Some(ch) = reply {
                            let _ = ch.send(Err(e));
                        }
                    }
                }
                next_sync = Instant::now() + ARCHIVE_POLL;
            }
            Some(ArchiveControl::ConfigChanged) | None => {
                let cfg = config.lock().unwrap().archive.clone();
                if !cfg.enabled || cfg.targets.is_empty() {
                    let mut rt = runtime.lock().unwrap();
                    rt.status = ArchiveStatus {
                        enabled: false,
                        ..Default::default()
                    };
                    rt.safe_prune_before = None;
                    next_sync = Instant::now() + ARCHIVE_POLL;
                    continue;
                }
                runtime.lock().unwrap().status.syncing = true;
                let month = archive::current_local_month();
                match archive::sync_all(&dir, &hot_db, &cfg, &month) {
                    Ok(outcome) => {
                        let mut rt = runtime.lock().unwrap();
                        rt.status = outcome.status;
                        rt.safe_prune_before = outcome.safe_prune_before;
                        if outcome.newly_archived > 0 || outcome.healed > 0 {
                            let _ = log_with_archive(
                                &dir,
                                &format!(
                                    "archive sync: shards={} healed={}",
                                    outcome.newly_archived, outcome.healed
                                ),
                                Some(&cfg),
                            );
                        }
                    }
                    Err(e) => {
                        let mut rt = runtime.lock().unwrap();
                        rt.status.syncing = false;
                        rt.status.error = Some(format!("{e:#}"));
                        rt.safe_prune_before = None;
                    }
                }
                next_sync = Instant::now() + ARCHIVE_POLL;
            }
        }
    }
}

fn run(
    dir: PathBuf,
    queue: Arc<Mutex<Queue>>,
    archive_state: Arc<Mutex<ArchiveRuntime>>,
    rx: Receiver<Control>,
    config: Arc<Mutex<crate::monitor::Settings>>,
) -> Result<()> {
    let mut db = None;
    let path = dir.join(DATABASE);
    let mut deadline = Instant::now();
    let mut batch = Vec::new();
    let mut failed = false;
    let _ = log(&dir, "collector started");
    loop {
        let command = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(op) => Some(op),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Control::Stop),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        let count_bytes = {
            let mut q = queue.lock().unwrap();
            batch.append(&mut q.rows);
            q.bytes
        };
        let (retention, archive_cfg) = {
            let cfg = config.lock().unwrap();
            (cfg.retention.clone(), cfg.archive.clone())
        };
        let policy = if archive_cfg.enabled && !archive_cfg.targets.is_empty() {
            // Until the initial archive sync verifies mirror state, guard at day 0 so
            // no hot rows can ever be pruned ahead of mirror verification.
            let guard = archive_state.lock().unwrap().safe_prune_before.unwrap_or(0);
            PrunePolicy {
                archive_guard_day: Some(guard),
                keep_daily_hot: archive_cfg.keep_daily_hot,
                archive_active: true,
            }
        } else {
            PrunePolicy::default()
        };
        let result = flush(&mut db, &path, &batch, &retention, &policy);
        let success = result.is_ok();
        let logs = log_size_with_archive(&dir, Some(&archive_cfg));
        let used = bytes(&path)
            + bytes(&dir.join(format!("{DATABASE}-wal")))
            + bytes(&dir.join(format!("{DATABASE}-shm")));
        {
            let mut q = queue.lock().unwrap();
            q.status.db_bytes = used;
            q.status.log_bytes = logs;
            q.status.error = result.as_ref().err().map(|err| format!("{err:#}"));
            if success {
                if let Some(s) = batch.last() {
                    q.status.saved = s.at;
                }
                q.bytes -= count_bytes;
                q.status.backlog -= batch.len();
            }
        }
        if success {
            for row in &batch {
                for event in &row.alerts {
                    if event.warn {
                        // No process metadata or untrusted free-form details in diagnostics.
                        let _ = log_with_archive(
                            &dir,
                            &format!("warning: {} lost={}", event.title, row.lost),
                            Some(&archive_cfg),
                        );
                    }
                }
            }
            batch.clear();
            if failed {
                let _ = log_with_archive(&dir, "persistence recovered", Some(&archive_cfg));
            }
        } else {
            db = None;
            if !failed {
                let _ = log_with_archive(&dir, "persistence delayed", Some(&archive_cfg));
            }
        }
        failed = !success;
        match command {
            Some(Control::Stop) => {
                let _ = log_with_archive(
                    &dir,
                    if success {
                        "collector stopped"
                    } else {
                        "shutdown with pending samples"
                    },
                    Some(&archive_cfg),
                );
                return result;
            }
            Some(Control::Backup(reply)) => {
                let answer = result.and_then(|_| create_backup(&dir, BACKUP));
                queue.lock().unwrap().status.maintenance = Some((
                    Local::now().timestamp_millis(),
                    if answer.is_ok() {
                        "手动备份已保存"
                    } else {
                        "手动备份失败"
                    },
                ));
                let _ = log_with_archive(
                    &dir,
                    if answer.is_ok() {
                        "backup complete"
                    } else {
                        "backup failed"
                    },
                    Some(&archive_cfg),
                );
                let _ = reply.send(answer);
            }
            Some(Control::Clear(from, to, reply)) => {
                let answer = result.and_then(|_| {
                    let Some(db) = db.as_mut() else {
                        bail!("数据库暂时离线")
                    };
                    db.clear(&from, &to)
                });
                {
                    let mut state = queue.lock().unwrap();
                    if answer.is_ok() {
                        state.status.revision += 1;
                    }
                    state.status.maintenance = Some((
                        Local::now().timestamp_millis(),
                        if answer.is_ok() {
                            "指定范围已清理"
                        } else {
                            "清理失败"
                        },
                    ));
                }
                let _ = log_with_archive(
                    &dir,
                    if answer.is_ok() {
                        "cleanup complete"
                    } else {
                        "cleanup failed"
                    },
                    Some(&archive_cfg),
                );
                let _ = reply.send(answer);
            }
            None => {}
        }
        deadline = Instant::now() + INTERVAL;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn isolated(test: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        static INDEX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().canonicalize()?;
        let dir = root.join(format!(
            "flowlens-writer-{}-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros(),
            INDEX.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        let result = test(&dir);
        ensure!(
            dir.canonicalize()?.parent() == Some(root.as_path()),
            "测试临时目录已变化"
        );
        fs::remove_dir_all(dir)?;
        result
    }
    #[test]
    fn bounds_queue_during_disk_failure() {
        let mut q = Queue::default();
        for _ in 0..MAX_ROWS {
            assert!(q.push(Sample::default()));
        }
        assert!(!q.push(Sample::default()));
        assert_eq!(q.status.backlog, MAX_ROWS);
        let mut full = Queue {
            bytes: MAX_BYTES,
            ..Default::default()
        };
        assert!(!full.push(Sample::default()));
        let mut limited = Queue {
            bytes: MAX_BYTES - size_of::<Sample>(),
            ..Default::default()
        };
        assert!(!limited.push(Sample {
            apps: Vec::with_capacity(8),
            ..Sample::default()
        }));
    }

    #[test]
    fn rotate_by_oldest_record_and_real_byte_count() -> Result<()> {
        isolated(|dir| {
            let path = log_path(dir, 0);
            fs::write(
                &path,
                format!(
                    "{} old\n{} recent\n",
                    (Local::now() - chrono::Duration::days(15)).to_rfc3339(),
                    Local::now().to_rfc3339()
                ),
            )?;
            log(dir, "new run")?;
            assert!(!log_path(dir, 1).exists());
            assert!(fs::read_to_string(&path)?.contains("new run"));
            OpenOptions::new()
                .write(true)
                .open(&path)?
                .set_len(LOG_LIMIT - 1)?;
            log(dir, "rotate")?;
            assert_eq!(bytes(&log_path(dir, 1)), LOG_LIMIT - 1);
            assert!(fs::read_to_string(&path)?.contains("rotate"));
            Ok(())
        })
    }

    #[test]
    fn restore_validates_first_and_preserves_damaged_files() -> Result<()> {
        isolated(|dir| {
            let path = dir.join(DATABASE);
            let previous = dir.join("before-restore.sqlite3");
            let row = |seq| Sample {
                seq,
                at: 1_740_000_000_000 + seq as i64 * 1000,
                instance: "test".into(),
                ..Default::default()
            };
            History::open(&path)?.write(&[row(1)], &Retention::default())?;
            create_backup(dir, BACKUP)?;
            History::open(&path)?.write(&[row(2)], &Retention::default())?;
            restore(dir)?;
            assert_eq!(history::last_at(&path)?, row(1).at);
            assert_eq!(history::last_at(&previous)?, row(2).at);
            let valid = fs::read(dir.join(BACKUP))?;
            fs::write(dir.join(BACKUP), b"invalid source")?;
            assert!(restore(dir).is_err());
            assert_eq!(history::last_at(&path)?, row(1).at);
            assert_eq!(history::last_at(&previous)?, row(2).at);
            fs::write(dir.join(BACKUP), valid)?;
            fs::write(&path, b"damaged database")?;
            restore(dir)?;
            assert_eq!(history::last_at(&path)?, row(1).at);
            assert_eq!(history::last_at(&previous)?, row(2).at);
            let saved = fs::read_dir(dir)?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().starts_with("recovery-"))
                .context("原始数据库副本缺失")?;
            assert_eq!(fs::read(saved.path().join(DATABASE))?, b"damaged database");
            Ok(())
        })
    }

    #[test]
    fn rescue_rolls_back_sidecars_if_publish_fails() -> Result<()> {
        isolated(|dir| {
            let main = dir.join(DATABASE);
            let wal = dir.join(format!("{DATABASE}-wal"));
            let shm = dir.join(format!("{DATABASE}-shm"));
            fs::write(&main, b"original")?;
            fs::write(&wal, b"journal")?;
            fs::write(&shm, b"index")?;
            assert!(rescue(dir, &dir.join("missing"), &dir.join("raw")).is_err());
            assert_eq!(fs::read(&main)?, b"original");
            assert_eq!(fs::read(&wal)?, b"journal");
            assert_eq!(fs::read(&shm)?, b"index");
            let staged = dir.join("ready");
            fs::write(&staged, b"restored")?;
            let saved = dir.join("raw-success");
            rescue(dir, &staged, &saved)?;
            assert_eq!(fs::read(main)?, b"restored");
            assert_eq!(fs::read(saved.join(DATABASE))?, b"original");
            assert_eq!(fs::read(saved.join(format!("{DATABASE}-wal")))?, b"journal");
            assert_eq!(fs::read(saved.join(format!("{DATABASE}-shm")))?, b"index");
            assert!(!wal.exists() && !shm.exists());
            Ok(())
        })
    }
}
