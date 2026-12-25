//! Opt-in, current-user desktop launch. The machine collector remains managed
//! separately by SCM. No elevation, executable downloads, or hidden process.
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{io, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
            RegGetValueW, RegSetKeyValueW,
        },
    },
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APPROVED: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("FlowLens");

#[derive(Default, Serialize)]
pub struct State {
    pub available: bool,
    pub enabled: bool,
    pub silent: bool,
    pub error: Option<String>,
}

fn command(path: &Path, silent: bool) -> Result<Vec<u16>> {
    ensure!(path.is_absolute(), "启动程序路径无效");
    let text = path.as_os_str().encode_wide().collect::<Vec<_>>();
    ensure!(
        !text.contains(&0) && !text.contains(&(b'"' as u16)),
        "启动程序路径无效"
    );
    let mut value = vec![b'"' as u16];
    value.extend(text);
    value.extend(format!("\" --startup{}", if silent { " --silent" } else { "" }).encode_utf16());
    // Windows Run values are limited to a 260-character command line.
    ensure!(value.len() < 260, "启动路径过长");
    Ok(value)
}

fn installed() -> Result<std::path::PathBuf> {
    // The developer Cargo output may move or be deleted. Only allow the stable
    // installation next to the verified management helper.
    let installed = crate::host::admin_exe()?.with_file_name("FlowLens.exe");
    let exe = std::env::current_exe()?;
    ensure!(
        std::fs::canonicalize(&exe)? == std::fs::canonicalize(&installed)?,
        "请通过安装版设置开机自启"
    );
    Ok(installed)
}

fn read() -> Result<Option<Vec<u16>>> {
    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Ok(None);
    }
    ensure!(
        status == ERROR_SUCCESS,
        "读取自启设置失败：{}",
        io::Error::from_raw_os_error(status as i32)
    );
    let len = (size as usize / 2).min(buffer.len());
    buffer.truncate(len);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    Ok(Some(buffer))
}

fn approved_disabled(bytes: &[u8]) -> bool {
    // Windows StartupApproved\Run stores a 12-byte structure where an odd
    // leading byte (typically 0x03) marks the entry disabled by the user.
    bytes.first().is_some_and(|b| b & 1 == 1)
}

fn disabled_by_windows() -> bool {
    let mut buffer = [0u8; 32];
    let mut size = buffer.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            NAME,
            RRF_RT_REG_BINARY,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    status == ERROR_SUCCESS && approved_disabled(&buffer[..(size as usize).min(buffer.len())])
}

fn query() -> Result<State> {
    let path = installed()?;
    let normal = command(&path, false)?;
    let quiet = command(&path, true)?;
    let value = read()?;
    let silent = value.as_ref() == Some(&quiet);
    let enabled = silent || value.as_ref() == Some(&normal);
    let error = if value.is_some() && !enabled {
        Some("存在旧版或其他启动项，重新保存可更新为当前安装。".into())
    } else if enabled && disabled_by_windows() {
        Some("当前账户已写入自启项，但已在 Windows「启动应用」中禁用。".into())
    } else {
        None
    };
    Ok(State {
        available: true,
        enabled,
        silent,
        error,
    })
}

pub fn state() -> State {
    query().unwrap_or_else(|e| State {
        error: Some(e.to_string()),
        ..State::default()
    })
}

pub fn set(enabled: bool, silent: bool) -> Result<()> {
    let path = installed()?;
    if enabled {
        let mut value = command(&path, silent)?;
        value.push(0);
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        };
        ensure!(
            status == ERROR_SUCCESS,
            "保存自启设置失败：{}",
            io::Error::from_raw_os_error(status as i32)
        );
    } else {
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) };
        ensure!(
            matches!(
                status,
                ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
            ),
            "关闭自启失败：{}",
            io::Error::from_raw_os_error(status as i32)
        );
    }
    let actual = query().context("复核自启设置失败")?;
    ensure!(
        actual.enabled == enabled && (!enabled || actual.silent == silent),
        "自启设置复核不一致"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_quotes_spaces_and_unicode() -> Result<()> {
        let path = Path::new(r"C:\Program Files\流量工具\FlowLens.exe");
        assert_eq!(
            String::from_utf16(&command(path, true)?)?,
            r#""C:\Program Files\流量工具\FlowLens.exe" --startup --silent"#
        );
        assert_eq!(
            String::from_utf16(&command(path, false)?)?,
            r#""C:\Program Files\流量工具\FlowLens.exe" --startup"#
        );
        assert!(command(Path::new("FlowLens.exe"), false).is_err());
        Ok(())
    }
    #[test]
    fn startup_approved_flag_distinguishes_enabled_and_disabled() {
        assert!(!approved_disabled(&[]));
        assert!(!approved_disabled(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(approved_disabled(&[0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    }
}
