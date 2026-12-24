//! Read local Windows Firewall profile settings. Group policy may override these settings.
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{MAX_PATH, RPC_E_CHANGED_MODE},
        NetworkManagement::WindowsFirewall::{
            INetFwPolicy2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
            NetFwPolicy2,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
            SystemInformation::GetSystemDirectoryW,
        },
        UI::{
            Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

#[derive(serde::Serialize, Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub enabled: bool,
}

pub(crate) fn with_com<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // Balance both S_OK and S_FALSE on this thread after releasing the interfaces.
            unsafe { CoUninitialize() };
        }
    }

    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let _guard = if result == RPC_E_CHANGED_MODE {
        // The caller owns an existing COM apartment with another threading model.
        None
    } else {
        result.ok().map_err(|e| format!("初始化 COM 失败 · {e}"))?;
        Some(Apartment)
    };
    work()
}

pub fn profiles() -> Result<Vec<Profile>, String> {
    with_com(|| {
        let policy: INetFwPolicy2 =
            unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("访问 Windows 防火墙失败 · {e}"))?;
        [
            ("Domain", NET_FW_PROFILE2_DOMAIN),
            ("Private", NET_FW_PROFILE2_PRIVATE),
            ("Public", NET_FW_PROFILE2_PUBLIC),
        ]
        .into_iter()
        .map(|(name, kind)| {
            // The API expects a single profile per call.
            let enabled = unsafe { policy.get_FirewallEnabled(kind) }
                .map_err(|e| format!("读取防火墙配置 {name} 失败 · {e}"))?;
            Ok(Profile {
                name: name.into(),
                enabled: enabled.as_bool(),
            })
        })
        .collect()
    })
}

fn system_directory() -> Result<PathBuf, String> {
    let mut buffer = vec![0; MAX_PATH as usize];
    loop {
        let size = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
        if size == 0 {
            return Err(format!(
                "读取系统目录失败 · {}",
                std::io::Error::last_os_error()
            ));
        }
        if size < buffer.len() {
            return Ok(OsString::from_wide(&buffer[..size]).into());
        }
        buffer.resize(size + 1, 0);
    }
}

// Only these two built-in tools are reachable from the UI. Resolve both the
// executable and MMC console via the system API, independently of PATH and cwd.
fn launch(program: &str, console: Option<&str>) -> Result<(), String> {
    let dir = system_directory()?;
    let exe = HSTRING::from(dir.join(program).as_path());
    let args = console.map(|name| {
        let mut quoted = OsString::from("\"");
        quoted.push(dir.join(name));
        quoted.push("\"");
        HSTRING::from(quoted)
    });
    let cwd = HSTRING::from(dir.as_path());
    with_com(|| {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(exe.as_ptr()),
            lpParameters: args.as_ref().map_or(PCWSTR::null(), |a| PCWSTR(a.as_ptr())),
            lpDirectory: PCWSTR(cwd.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // The UTF-16 strings remain alive for the entire synchronous shell call.
        unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("打开 {program} 失败 · {e}"))
    })
}

pub fn open_firewall() -> Result<(), String> {
    launch("mmc.exe", Some("WF.msc"))
}

pub fn open_monitor() -> Result<(), String> {
    launch("resmon.exe", None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_system_directory() {
        assert!(system_directory().unwrap().is_absolute());
    }

    #[test]
    #[ignore = "requires access to the local Windows Firewall service"]
    fn read_local_profiles_twice() {
        with_com(|| {
            for _ in 0..2 {
                let profiles = profiles()?;
                let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
                assert_eq!(names, ["Domain", "Private", "Public"]);
            }
            Ok(())
        })
        .unwrap();
    }
}
