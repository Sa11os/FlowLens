//! Isolated end-to-end checks. No SCM changes, firewall edits, or production ETW sessions.
use crate::{
    client::Endpoint,
    history::{self, Query},
    monitor::{self, Call},
    writer::DATABASE,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

fn directory(id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit()),
        "无效的测试标识"
    );
    Ok(std::env::temp_dir()
        .join("FlowLens-probe")
        .join(format!("smoke-{id}")))
}
pub fn worker(id: &str) -> Result<()> {
    monitor::portable(directory(id)?, true)
}
pub fn hidden(id: &str) -> Result<()> {
    let dir = directory(id)?;
    crate::window(dir.clone(), Endpoint::Smoke(dir), false)
}
struct TestHost {
    child: Child,
    endpoint: Endpoint,
    dir: PathBuf,
}
impl TestHost {
    fn start() -> Result<Self> {
        let id = chrono::Local::now().timestamp_micros().to_string();
        let dir = directory(&id)?;
        fs::create_dir_all(&dir)?;
        let endpoint = Endpoint::Smoke(dir.clone());
        let child = Command::new(std::env::current_exe()?)
            .args(["--probe-worker", &id])
            .spawn()?;
        let mut test = Self {
            child,
            endpoint,
            dir,
        };
        let start = Instant::now();
        loop {
            if let Err(e) = test.snapshot() {
                if start.elapsed() > Duration::from_secs(8) || test.child.try_wait()?.is_some() {
                    return Err(e.context("等待隔离后台超时"));
                }
                thread::sleep(Duration::from_millis(150));
            } else {
                return Ok(test);
            }
        }
    }
    fn run_ui(&self) -> Result<std::process::ExitStatus> {
        let id = self
            .dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("smoke-"))
            .context("自检目录异常")?;
        Ok(Command::new(std::env::current_exe()?)
            .args(["--probe-ui", id])
            .status()?)
    }
    fn snapshot(&self) -> Result<serde_json::Value> {
        self.endpoint.request(Call::Snapshot {
            instance: String::new(),
            after: 0,
        })
    }
    fn stop(&mut self) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        let _ = self.endpoint.request(Call::Stop);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(8) {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "后台进程异常退出 ({status})");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        bail!("后台未及时退出")
    }
}
impl Drop for TestHost {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}
pub fn smoke() -> Result<()> {
    let mut host = TestHost::start()?;
    // Keep ownership of the temporary worker in the parent even when a
    // graphics driver or native UI callback terminates the window process.
    let status = host.run_ui()?;
    host.stop()?;
    ensure!(status.success(), "GPUI 自检失败 ({status})");
    Ok(())
}

/// Exercise two independent desktop lifecycles. The sampler runs in a third
/// process. Both desktop processes must exit fully, including the GPUI event loop.
pub fn cycle() -> Result<()> {
    let mut host = TestHost::start()?;
    for pass in 0..2 {
        let status = host.run_ui()?;
        ensure!(status.success(), "第 {} 次窗口自检失败", pass + 1);
        if pass == 0 {
            ensure!(
                host.dir.join("last-smoke.json").is_file(),
                "界面退出时缺少断开记录"
            );
            thread::sleep(Duration::from_secs(7));
        }
    }
    host.stop()?;
    println!("PASS two full GPUI client lifecycles, persisted bookmark and ring replay");
    Ok(())
}
pub fn run(seconds: u64) -> Result<()> {
    let mut host = TestHost::start()?;
    let first = host.snapshot()?;
    let seq = first["seq"].as_u64().context("缺少采样序号")?;
    let instance = first["instance"].as_str().context("缺少实例ID")?;
    // Both requests have disconnected now. No open UI or pipe while data is collected.
    println!("Detached for {seconds}s, directory {}", host.dir.display());
    thread::sleep(Duration::from_secs(seconds));
    let second = host.snapshot()?;
    ensure!(
        second["instance"] == instance
            && second["seq"].as_u64().unwrap_or_default() >= seq + seconds * 9 / 10,
        "关闭界面后采样中断"
    );
    ensure!(
        second["saved"].as_i64().unwrap_or_default() > first["at"].as_i64().unwrap(),
        "后台缺少已提交数据"
    );
    let delta = host.endpoint.request(Call::Snapshot {
        instance: instance.into(),
        after: seq,
    })?;
    ensure!(delta["samples"][0]["seq"] == seq + 1, "增量回填错误");
    let q = Query::default();
    let usage = host.endpoint.request(Call::Query { query: q.clone() })?;
    ensure!(
        !usage["buckets"].as_array().context("历史为空")?.is_empty(),
        "历史时间桶缺失"
    );
    let _ = crate::reports::respond(
        &host.endpoint,
        &host.dir,
        None,
        r#"export:{"kind":"usage"}"#,
    );
    let exported = fs::read_dir(host.dir.join("Exports"))?
        .next()
        .context("未生成 CSV")??
        .path();
    ensure!(
        exported.extension().is_some_and(|ext| ext == "csv")
            && fs::read_to_string(exported)?.contains("下载字节"),
        "导出数据校验失败"
    );
    host.endpoint.request(Call::Backup)?;
    let backup = history::query(&host.dir.join("backup.sqlite3"), &q)?;
    ensure!(
        backup["covered_ms"].as_u64() >= usage["covered_ms"].as_u64(),
        "备份覆盖信息丢失"
    );
    host.stop()?;
    let last = history::last_at(&host.dir.join(DATABASE))?;
    ensure!(last >= second["at"].as_i64().unwrap(), "最终提交失败");
    println!(
        "PASS independent collector, {} samples, {} captured bytes, persisted while disconnected, delta replay, backup, graceful shutdown",
        delta["seq"],
        second["session"]["rx"].as_u64().unwrap() + second["session"]["tx"].as_u64().unwrap()
    );
    Ok(())
}
