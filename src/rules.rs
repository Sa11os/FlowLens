//! User-confirmed outbound blocks. Only detached rule objects receive setters.
//! Existing firewall rules are read for identity checks and never edited in place.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    os::windows::{fs::MetadataExt, io::AsRawHandle},
    sync::Mutex,
};
use windows::{
    Win32::{
        Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, HANDLE, MAX_PATH},
        NetworkManagement::WindowsFirewall::{
            INetFwPolicy2, INetFwRule, INetFwRules, NET_FW_ACTION_BLOCK, NET_FW_IP_PROTOCOL_ANY,
            NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_OUT, NetFwPolicy2, NetFwRule,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
            GetFileInformationByHandle,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDispatch},
            Ole::IEnumVARIANT,
            SystemInformation::GetSystemWindowsDirectoryW,
            Variant::{VARIANT, VT_NULL, VT_UNKNOWN},
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::{BSTR, Error, HSTRING, IUnknown, Interface, Result as WinResult},
};

use crate::protection::with_com;

const PREFIX: &str = "FlowLens.Outbound.v1.";
const GROUP: &str = "FlowLens";
const DESCRIPTION: &str = "FlowLens / Per-application outbound block / v1";
const CONFLICT: &str = "防火墙规则重名、已被修改或归属存疑，已取消操作。请在高级防火墙中核对。";
static WRITER: Mutex<()> = Mutex::new(());

fn failure(action: &str, e: Error) -> String {
    if e.code() == E_ACCESSDENIED {
        format!("{action}权限受限，请检查管理员权限和组策略 · {e}")
    } else {
        format!("{action}失败 · {e}")
    }
}

// A stable, compact index for the Windows rule collection. The full path and rule
// properties are always checked separately, including on any name collision.
fn name_for(path: &str) -> String {
    let index = path
        .to_lowercase()
        .bytes()
        .fold(0xcbf29ce484222325_u64, |n, b| {
            (n ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    format!("{PREFIX}{index:016x}")
}

struct Exclusions {
    windows: String,
    own: String,
}

fn device_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "nul" | "aux" | "prn" | "con" | "conout$" | "conin$"
    ) || ["com", "lpt"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix))
    })
}

impl Exclusions {
    fn load() -> Result<Self, String> {
        let mut buf = [0u16; MAX_PATH as usize];
        let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
        if n == 0 || n >= buf.len() {
            return Err("读取 Windows 目录失败，已暂停规则管理".into());
        }
        let root = String::from_utf16(&buf[..n]).map_err(|e| e.to_string())?;
        let own = std::env::current_exe().map_err(|e| format!("读取当前程序路径失败 · {e}"))?;
        Ok(Self {
            windows: format!("{}\\", root.trim_end_matches('\\').to_lowercase()),
            own: own
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_lowercase(),
        })
    }

    // Also usable for uninstall cleanup: no file or network access here.
    fn validate(&self, path: &str) -> Result<(), String> {
        let b = path.as_bytes();
        if b.len() < 8
            || !b[0].is_ascii_alphabetic()
            || &b[1..3] != b":\\"
            || path[3..].contains(['/', ':', '%', '*', '?', '<', '>', '|', '"', '\u{fffd}'])
            || path.chars().any(char::is_control)
            || path[3..]
                .split('\\')
                .any(|s| s.is_empty() || s.ends_with(['.', ' ']) || device_name(s))
        {
            return Err("仅支持本机盘符下的完整程序路径".into());
        }
        let lower = path.to_lowercase();
        let exe = lower.rsplit('\\').next().unwrap_or_default();
        if exe.len() <= 4 || !exe.ends_with(".exe") {
            return Err("请选择 .exe 应用程序".into());
        }
        if lower == self.own
            || matches!(
                exe,
                "flowlens.exe"
                    | "flowlens.service.exe"
                    | "flowlens.admin.exe"
                    | "flowlens.worker.exe"
            )
            || lower.starts_with(&self.windows)
            || [
                "windows\\",
                "winnt\\",
                "system volume information\\",
                "$recycle.bin\\",
            ]
            .iter()
            .any(|dir| lower[3..].starts_with(dir))
        {
            return Err("已排除系统目录和 FlowLens自身".into());
        }
        Ok(())
    }
}

// Called only after validate(). Refuse aliases and reparse points before following
// them, then verify the final path to reject short names and substituted drives.
fn check_executable(path: &str) -> Result<(), String> {
    if unsafe { GetDriveTypeW(&HSTRING::from(&path[..3])) } != DRIVE_FIXED {
        return Err("仅支持本机固定磁盘上的应用".into());
    }
    for end in path
        .match_indices('\\')
        .skip(1)
        .map(|(i, _)| i)
        .chain([path.len()])
    {
        let info =
            fs::symlink_metadata(&path[..end]).map_err(|e| format!("读取应用路径失败 · {e}"))?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err("应用路径包含链接或重解析点，已取消操作".into());
        }
        if end == path.len() && !info.is_file() {
            return Err("请选择已安装的应用程序文件".into());
        }
    }
    let real = fs::canonicalize(path).map_err(|e| format!("核对程序路径失败 · {e}"))?;
    if real
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_lowercase()
        != path.to_lowercase()
    {
        return Err("程序路径与实际文件路径存在差异，已取消操作".into());
    }
    let file = File::open(path).map_err(|e| format!("访问程序文件失败 · {e}"))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| failure("校验程序文件", e))?;
    if info.nNumberOfLinks != 1 {
        return Err("程序文件包含硬链接，已取消操作".into());
    }
    Ok(())
}

fn collection() -> WinResult<INetFwRules> {
    let policy: INetFwPolicy2 =
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)? };
    unsafe { policy.Rules() }
}

fn owned(rule: &INetFwRule, name: &str, exclusions: &Exclusions) -> WinResult<Option<String>> {
    // All getters are on live COM objects in the caller's apartment. A property
    // read error aborts the operation, even if the name alone would match.
    unsafe {
        if rule.Grouping()? != GROUP || rule.Description()? != DESCRIPTION {
            return Ok(None);
        }
        let Ok(path) = String::try_from(rule.ApplicationName()?) else {
            return Ok(None);
        };
        if exclusions.validate(&path).is_err()
            || name_for(&path) != name
            || rule.Direction()? != NET_FW_RULE_DIR_OUT
            || rule.Action()? != NET_FW_ACTION_BLOCK
            || !rule.Enabled()?.as_bool()
            || rule.Protocol()? != NET_FW_IP_PROTOCOL_ANY.0
            || rule.Profiles()? != NET_FW_PROFILE2_ALL.0
            || !rule.ServiceName()?.is_empty()
            || rule.LocalAddresses()? != "*"
            || rule.RemoteAddresses()? != "*"
            || !rule
                .InterfaceTypes()?
                .to_string()
                .eq_ignore_ascii_case("All")
            || rule.EdgeTraversal()?.as_bool()
        {
            return Ok(None);
        }
        let interfaces = rule.Interfaces()?;
        if !interfaces.is_empty() && interfaces.vt() != VT_NULL {
            return Ok(None);
        }
        Ok(Some(path))
    }
}

// A reserved but ambiguous or modified rule name maps to None. Never choose
// between duplicate display names because Remove only accepts a name.
#[derive(Default)]
struct Inventory(BTreeMap<String, Option<String>>);

impl Inventory {
    fn insert(&mut self, name: &str, path: Option<String>) {
        self.0
            .entry(name.to_ascii_lowercase())
            .and_modify(|slot| *slot = None)
            .or_insert(path);
    }

    fn contains(&self, name: &str, path: &str) -> Result<bool, String> {
        match self.0.get(&name.to_ascii_lowercase()) {
            None => Ok(false),
            Some(Some(p)) if p.to_lowercase() == path.to_lowercase() => Ok(true),
            _ => Err(CONFLICT.into()),
        }
    }

    fn read(rules: &INetFwRules, exclusions: &Exclusions) -> WinResult<Self> {
        let mut found = Self::default();
        let iter: IEnumVARIANT = unsafe { rules._NewEnum()? }.cast()?;
        loop {
            let mut batch: [VARIANT; 32] = std::array::from_fn(|_| VARIANT::default());
            let mut count = 0;
            // VARIANT drops its COM references after every batch, even on error.
            unsafe { iter.Next(&mut batch, &mut count).ok()? };
            for value in &batch[..count as usize] {
                let rule: INetFwRule = if value.vt() == VT_UNKNOWN {
                    IUnknown::try_from(value)?.cast()?
                } else {
                    IDispatch::try_from(value)?.cast()?
                };
                let name = unsafe { rule.Name()? }.to_string();
                if name
                    .get(..PREFIX.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(PREFIX))
                {
                    found.insert(&name, owned(&rule, &name, exclusions)?);
                }
            }
            if count == 0 {
                return Ok(found);
            }
        }
    }
}

pub fn list() -> Result<Vec<String>, String> {
    let exclusions = Exclusions::load()?;
    with_com(|| {
        let rules = collection().map_err(|e| failure("访问防火墙规则", e))?;
        let inventory =
            Inventory::read(&rules, &exclusions).map_err(|e| failure("枚举防火墙规则", e))?;
        let mut paths: Vec<_> = inventory.0.into_values().flatten().collect();
        paths.sort();
        Ok(paths)
    })
}

fn new_block(name: &BSTR, path: &str) -> WinResult<INetFwRule> {
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        rule.SetName(name)?;
        rule.SetGrouping(&GROUP.into())?;
        rule.SetDescription(&DESCRIPTION.into())?;
        rule.SetApplicationName(&path.into())?;
        rule.SetDirection(NET_FW_RULE_DIR_OUT)?;
        rule.SetProtocol(NET_FW_IP_PROTOCOL_ANY.0)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetInterfaceTypes(&"All".into())?;
        rule.SetLocalAddresses(&"*".into())?;
        rule.SetRemoteAddresses(&"*".into())?;
        rule.SetAction(NET_FW_ACTION_BLOCK)?;
        rule.SetEnabled(true.into())?;
        Ok(rule)
    }
}

// Item returns HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) for a missing rule.
// Other errors, including access denied, must never be treated as absence.
fn lookup(rules: &INetFwRules, name: &BSTR) -> Result<Option<INetFwRule>, String> {
    match unsafe { rules.Item(name) } {
        Ok(rule) => Ok(Some(rule)),
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
        Err(e) => Err(failure("核对防火墙规则", e)),
    }
}

fn matches_target(
    rule: &INetFwRule,
    key: &str,
    path: &str,
    exclusions: &Exclusions,
) -> Result<bool, String> {
    let name = unsafe { rule.Name() }.map_err(|e| failure("核对规则名称", e))?;
    let target = owned(rule, key, exclusions).map_err(|e| failure("核对规则归属", e))?;
    Ok(name == key && target.is_some_and(|p| p.to_lowercase() == path.to_lowercase()))
}

/// Call only after confirming the specific path and action with the user.
pub fn set(path: &str, blocked: bool) -> Result<(), String> {
    let exclusions = Exclusions::load()?;
    exclusions.validate(path)?;
    if blocked {
        check_executable(path)?;
    }
    let _lock = WRITER
        .lock()
        .map_err(|_| "防火墙规则管理异常，请重启 FlowLens")?;
    with_com(|| {
        let rules = collection().map_err(|e| failure("访问防火墙规则", e))?;
        let key = name_for(path);
        let name = BSTR::from(&key);
        let inventory =
            Inventory::read(&rules, &exclusions).map_err(|e| failure("枚举防火墙规则", e))?;
        let exists = inventory.contains(&key, path)?;
        if exists == blocked {
            return Ok(());
        }
        // Re-check immediately before writing. Add can overwrite a namesake.
        if blocked {
            let rule = new_block(&name, path).map_err(|e| failure("构造出站阻止规则", e))?;
            if lookup(&rules, &name)?.is_some() {
                return Err(CONFLICT.into());
            }
            unsafe { rules.Add(&rule) }.map_err(|e| failure("添加出站阻止规则", e))?;
        } else {
            let current = lookup(&rules, &name)?.ok_or(CONFLICT)?;
            if !matches_target(&current, &key, path, &exclusions)? {
                return Err(CONFLICT.into());
            }
            unsafe { rules.Remove(&name) }.map_err(|e| failure("移除出站阻止规则", e))?;
        }
        // A successful COM call only confirms that Windows accepted the request.
        match lookup(&rules, &name)? {
            None if !blocked => Ok(()),
            Some(rule) if blocked && matches_target(&rule, &key, path, &exclusions)? => Ok(()),
            _ => Err(format!(
                "规则操作已提交，请在高级防火墙中核对 {key} 的实际状态"
            )),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn excluded() -> Exclusions {
        Exclusions {
            windows: r"d:\custom-os\".into(),
            own: r"c:\tools\renamed.exe".into(),
        }
    }

    #[test]
    fn validation_works_even_after_uninstall() {
        assert!(excluded().validate(r"Z:\旧程序\卸载后仍可解除.EXE").is_ok());
        assert!(
            excluded()
                .validate(r"C:\Program Files\Company\demo.exe")
                .is_ok()
        );
        assert!(excluded().validate(r"D:\custom-os-helper\x.exe").is_ok());
    }

    #[test]
    fn reject_devices_wildcards_and_ambiguous_paths() {
        for path in [
            "",
            "x.exe",
            "C:relative.exe",
            r"C:\*.exe",
            r"C:\a?.exe",
            r"\\server\apps\share.exe",
            r"\\?\C:\a.exe",
            r"\\.\C:\a.exe",
            r"C:\%APPDATA%\x.exe",
            r"C:\..\x.exe",
            r"C:\a.\x.exe",
            r"C:\a \x.exe",
            r"C:\a\\x.exe",
            r"C:\a/b.exe",
            r"C:\a.exe:x.exe",
            "C:\\file\0.exe",
            r"C:\a.exe\",
            r"C:\x.dll",
            r"C:\AUX.exe",
            r"C:\com1.exe",
            r"C:\lpt²\x.exe",
        ] {
            assert!(excluded().validate(path).is_err(), "{path:?}");
        }
    }

    #[test]
    fn reject_custom_windows_root_and_current_binary() {
        for path in [
            r"C:\Windows\System32\svchost.exe",
            r"D:\Custom-OS\something.exe",
            r"E:\apps\FLOWLENS.exe",
            r"C:\Tools\ReNamed.exe",
        ] {
            assert!(excluded().validate(path).is_err(), "{path}");
        }
    }

    #[test]
    fn inventory_rejects_duplicate_names_foreign_rules_and_path_collisions() {
        let path = r"C:\Apps\Browser.exe";
        let other = r"D:\Apps\Browser.exe";
        let key = name_for(path);
        assert_eq!(key, name_for(&path.to_lowercase()));
        assert_ne!(key, name_for(other));
        let mut inventory = Inventory::default();
        assert_eq!(inventory.contains(&key, path), Ok(false));
        inventory.insert(&key, Some(path.into()));
        assert_eq!(inventory.contains(&key, &path.to_lowercase()), Ok(true));
        assert!(inventory.contains(&key, other).is_err());
        inventory.insert(&key.to_uppercase(), Some(path.into()));
        assert!(inventory.contains(&key, path).is_err());
        inventory.insert(&name_for(other), None);
        assert!(inventory.contains(&name_for(other), other).is_err());
    }
}
