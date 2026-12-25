//! One-shot actions: never pass shell commands, SQL or arbitrary file destinations
//! across the privilege boundary. A native confirmation is shown by the actor.
use crate::{client::Endpoint, host, monitor::Call, network, protection, rules, writer};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::core::{HSTRING, PCWSTR, w};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW,
    },
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    Service(bool),
    Restore,
    Manage(Call),
    Rule { path: String, pid: u32, block: bool },
}
pub fn dialog(message: &str, ask: bool) -> bool {
    let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let flags = if ask {
        MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING
    } else {
        MB_OK | MB_ICONERROR
    };
    // SAFETY: strings are NUL-terminated and live through the synchronous dialog.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            windows_sys::core::w!("FlowLens"),
            flags,
        ) == IDYES
    }
}
fn confirm(message: &str) -> Result<()> {
    ensure!(dialog(message, true), "操作已取消");
    Ok(())
}

impl Action {
    fn execute(self, target: &Endpoint) -> Result<()> {
        match self {
            Self::Service(start) => {
                if !start {
                    confirm("停止后台采集？停采期间的流量会显示为缺口。")?;
                }
                if target.machine() {
                    host::control(start)?;
                } else if start {
                    target.spawn_worker()?;
                } else {
                    target.request(Call::Stop)?;
                }
            }
            Self::Restore => {
                confirm(
                    "将历史恢复至上次手动备份？原库会先另存为 before-restore.sqlite3，若原库损坏则留在 recovery-* 目录。恢复完成后请启动采集。",
                )?;
                match target {
                    Endpoint::Service => {
                        ensure!(host::status() == "stopped", "请先停止系统服务");
                        writer::restore(&host::data_dir()?)?;
                    }
                    Endpoint::Portable(dir) => writer::restore(dir)?,
                    Endpoint::Smoke(_) => bail!("隔离自检已关闭管理操作"),
                }
            }
            Self::Manage(call) => {
                match &call {
                    Call::Configure { settings } => {
                        ensure!(settings.valid(), "监测参数或归档路径超出范围");
                        let r = &settings.retention;
                        let a = &settings.archive;
                        let archive_desc = if a.enabled {
                            format!(
                                "已启用（{} 个镜像目录）\n{}",
                                a.targets.len(),
                                a.targets
                                    .iter()
                                    .map(|p| format!("  · {p}"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            )
                        } else {
                            "未启用".to_owned()
                        };
                        confirm(&format!(
                            "保存后台监测与归档设置？\n\n持续上传提醒　{} MiB/s\n分钟统计　{} 天\n小时统计　{} 天\n每日统计　{} 天\n事件　{} 天\n长期冷归档　{}\n\n缩短保留期会清理过期数据（已启用冷归档时会先确保镜像盘落盘校验通过）。",
                            settings.limit, r.minutes, r.hours, r.days, r.events, archive_desc
                        ))?;
                    }
                    Call::Clear { from, to } => {
                        for day in [from, to] {
                            chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")?;
                        }
                        confirm(&format!(
                            "清除 {from} 至 {to} 的本机热库历史、网卡和应用统计及事件？\n\n此操作永久生效（已封存的冷归档分片不受影响）。"
                        ))?;
                    }
                    Call::Backup => confirm("创建历史快照并替换上次手动备份？")?,
                    Call::ArchiveSync => {
                        confirm("立即扫描已完结自然月并同步归档镜像到全部归档目录？")?
                    }
                    Call::ArchiveVerify => confirm(
                        "逐一校验所有在线归档目录中的分片 SHA-256 完整性，并从健康副本自动修复损坏分片？",
                    )?,
                    _ => bail!("无效管理动作"),
                }
                target.request(call)?;
            }
            Self::Rule { path, pid, block } => {
                ensure!(
                    !path.chars().any(char::is_control) && path.len() <= 4096,
                    "无效的程序路径"
                );
                let question = if block {
                    "在所有网络配置中阻止以下应用出站？关闭 FlowLens 后规则仍生效。"
                } else {
                    "移除以下应用的 FlowLens 出站阻止规则？"
                };
                confirm(&format!("{question}\n\n{path}"))?;
                if block {
                    ensure!(
                        network::process(pid).1.as_deref() == Some(path.as_str()),
                        "应用状态已改变，请刷新后重试"
                    );
                } else {
                    ensure!(
                        rules::list().map_err(anyhow::Error::msg)?.contains(&path),
                        "规则归属已改变，请刷新后重试"
                    );
                }
                rules::set(&path, block).map_err(anyhow::Error::msg)?;
                if target.machine() {
                    let name = Path::new(&path)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    let _ = target.request(Call::RuleEvent { name, block });
                }
            }
        }
        Ok(())
    }
    pub fn launch(self, target: &Endpoint) -> Result<()> {
        ensure!(
            !matches!(target, Endpoint::Smoke(_)),
            "隔离自检已关闭管理操作"
        );
        if !target.machine() && !matches!(self, Self::Rule { .. }) {
            return self.execute(target);
        }
        let helper = if target.machine() {
            host::admin_exe()?
        } else {
            std::env::current_exe()?
        };
        let exe = HSTRING::from(helper.as_path());
        let cwd = HSTRING::from(helper.parent().context("程序目录缺失")?);
        let action = serde_json::to_vec(&self)?;
        let args = HSTRING::from(format!(
            "--admin {} {}",
            if target.machine() { "service" } else { "local" },
            hex(&action)
        ));
        ensure!(args.len() < 32000, "管理请求过长");
        protection::with_com(|| {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
                lpVerb: w!("runas"),
                lpFile: PCWSTR(exe.as_ptr()),
                lpDirectory: PCWSTR(cwd.as_ptr()),
                lpParameters: PCWSTR(args.as_ptr()),
                ..Default::default()
            };
            // SAFETY: synchronous launch uses live UTF-16 buffers, returning an owned process handle.
            unsafe { ShellExecuteExW(&mut info) }
                .map_err(|e| format!("提权操作已取消或失败 · {e}"))?;
            if info.hProcess.is_invalid() {
                return Err("管理助手启动失败".into());
            }
            let handle = unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) };
            let mut code = 1;
            // SAFETY: the handle remains valid until both calls have completed.
            let ok = unsafe {
                WaitForSingleObject(handle.as_raw_handle(), INFINITE) == WAIT_OBJECT_0
                    && GetExitCodeProcess(handle.as_raw_handle(), &mut code) != 0
            };
            if !ok || code != 0 {
                return Err("管理操作已取消或执行失败".into());
            }
            Ok(())
        })
        .map_err(anyhow::Error::msg)?;
        if !target.machine()
            && let Self::Rule { path, block, .. } = self
        {
            let name = Path::new(&path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let _ = target.request(Call::RuleEvent { name, block });
        }
        Ok(())
    }
}
fn hex(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(TABLE[(b >> 4) as usize] as char);
        s.push(TABLE[(b & 15) as usize] as char);
    }
    s
}
pub fn run(mode: &str, encoded: &str) -> Result<()> {
    ensure!(
        encoded.len() <= 32000 && encoded.len().is_multiple_of(2) && encoded.is_ascii(),
        "管理参数无效"
    );
    let bytes = encoded
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16))
        .collect::<Result<Vec<_>, _>>()?;
    let action = serde_json::from_slice::<Action>(&bytes)?;
    match mode {
        "service" => action.execute(&Endpoint::Service),
        "local" if matches!(action, Action::Rule { .. }) => {
            action.execute(&Endpoint::Portable(Default::default()))
        }
        _ => bail!("管理模式无效"),
    }
}
