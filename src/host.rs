//! Machine service lifecycle. Only the SCM callback owns the sampler's stop sender.
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    ffi::{OsString, c_void},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_SPECIFIC_ERROR,
            ERROR_SUCCESS, LocalFree,
        },
        Security::{
            ACCESS_ALLOWED_ACE,
            Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
            CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl,
            GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, IsWellKnownSid,
            OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
            SE_DACL_PROTECTED, WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{
            FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        },
        System::{Com::CoTaskMemFree, Services::*},
        UI::Shell::{FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
    },
    core::{GUID, PCWSTR, w},
};

const NAME: PCWSTR = w!("FlowLens");
type Worker = fn(PathBuf, mpsc::Receiver<()>) -> Result<()>;
static WORKER: OnceLock<Worker> = OnceLock::new();
static STATE: Mutex<Option<State>> = Mutex::new(None);

struct State {
    handle: usize,
    status: u32,
    stop: mpsc::Sender<()>,
}

impl State {
    fn report(&mut self, status: u32, failed: bool) -> Result<()> {
        let pending = matches!(status, SERVICE_START_PENDING | SERVICE_STOP_PENDING);
        let value = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: status,
            dwControlsAccepted: if status == SERVICE_RUNNING {
                SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
            } else {
                0
            },
            dwWin32ExitCode: if failed {
                ERROR_SERVICE_SPECIFIC_ERROR
            } else {
                0
            },
            dwServiceSpecificExitCode: u32::from(failed),
            dwCheckPoint: u32::from(pending),
            dwWaitHint: if pending { 30_000 } else { 0 },
        };
        // SAFETY: SCM owns this registration from ServiceMain until the single STOPPED report.
        if unsafe { SetServiceStatus(self.handle as SERVICE_STATUS_HANDLE, &value) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.status = status;
        Ok(())
    }
}

/// Called after successfully binding all production pipe instances.
pub(super) fn ready() -> Result<()> {
    let mut state = STATE.lock().map_err(|_| anyhow!("服务状态锁异常"))?;
    let value = state
        .as_mut()
        .context("请通过 Windows 服务管理器启动 FlowLens 服务")?;
    ensure!(value.status == SERVICE_START_PENDING, "服务已离开启动阶段");
    value.report(SERVICE_RUNNING, false)
}

unsafe extern "system" fn control_handler(
    code: u32,
    _: u32,
    _: *mut c_void,
    _: *mut c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Ok(mut state) = STATE.lock()
                && let Some(service) = state.as_mut()
                && service.status == SERVICE_RUNNING
            {
                let _ = service.report(SERVICE_STOP_PENDING, false);
                let _ = service.stop.send(());
            }
            ERROR_SUCCESS
        }
        SERVICE_CONTROL_INTERROGATE => ERROR_SUCCESS,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    // SAFETY: the service name and handler are static. No borrowed callback context.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(control_handler), null()) };
    if handle.is_null() {
        return;
    }
    let (stop, incoming) = mpsc::channel();
    let mut state = State {
        handle: handle as usize,
        status: SERVICE_START_PENDING,
        stop,
    };
    if state.report(SERVICE_START_PENDING, false).is_err() {
        let _ = state.report(SERVICE_STOPPED, true);
        return;
    }
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(state);
    let result = std::panic::catch_unwind(|| -> Result<()> {
        let worker = WORKER.get().context("缺少采集入口")?;
        worker(data_dir()?, incoming)
    });
    // Always report an unexpected exit as a failure, including an early Ok from the sampler.
    if let Some(mut state) = STATE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let failed = state.status != SERVICE_STOP_PENDING || !matches!(result, Ok(Ok(())));
        let _ = state.report(SERVICE_STOPPED, failed);
    }
}

pub fn run(worker: Worker) -> Result<()> {
    ensure!(WORKER.set(worker).is_ok(), "服务已经初始化");
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: NAME.cast_mut(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: terminated table and service name live throughout the blocking dispatcher.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error())
            .context("请通过 Windows 服务管理器启动 FlowLens 服务");
    }
    Ok(())
}

/// Resolve the real machine folder from the shell, ignoring the caller's environment.
fn machine_path(id: &GUID) -> Result<PathBuf> {
    let mut path = null_mut();
    // SAFETY: the shell supplies a NUL-terminated wide string on success.
    let result = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut path) };
    ensure!(
        result >= 0 && !path.is_null(),
        "读取 Windows 安装目录失败 ({result:#x})"
    );
    let root = unsafe {
        let mut len = 0;
        while *path.add(len) != 0 {
            len += 1;
        }
        let text = OsString::from_wide(std::slice::from_raw_parts(path, len));
        CoTaskMemFree(path.cast());
        PathBuf::from(text)
    };
    ensure!(root.is_absolute(), "Windows 安装目录无效");
    Ok(root.join("FlowLens"))
}

pub fn data_dir() -> Result<PathBuf> {
    let dir = machine_path(&FOLDERID_ProgramData)?;
    check_path(&dir, ProtectedPath::Data).context("请通过安装程序修复后台服务的数据目录权限")?;
    Ok(dir)
}

pub fn admin_exe() -> Result<PathBuf> {
    let dir = machine_path(&FOLDERID_ProgramFiles)?;
    check_path(&dir, ProtectedPath::Program).context("请通过安装程序修复 FlowLens 程序目录")?;
    let path = dir.join("FlowLens.Admin.exe");
    check_path(&path, ProtectedPath::Helper).context("请通过安装程序修复 FlowLens 管理助手")?;
    Ok(path)
}

#[derive(Clone, Copy, PartialEq)]
enum ProtectedPath {
    Data,
    Program,
    Helper,
}

// ProgramData allows standard users to create directories. Reject a pre-created
// folder before either the LocalSystem worker or the elevated restore opens it.
fn check_path(dir: &Path, kind: ProtectedPath) -> Result<()> {
    let metadata = std::fs::symlink_metadata(dir)?;
    let correct_type = if kind == ProtectedPath::Helper {
        metadata.is_file()
    } else {
        metadata.is_dir()
    };
    ensure!(
        correct_type && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "请使用本机安装的实体路径"
    );
    let path = dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut descriptor = null_mut();
    // SAFETY: GetNamedSecurityInfo allocates a validated self-relative descriptor.
    // The owner, DACL and ACE pointers remain valid until LocalFree below.
    unsafe {
        let error = GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if error != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(error as i32).into());
        }
        let valid = validate_descriptor(descriptor, kind);
        LocalFree(descriptor);
        ensure!(valid, "安装路径所有者或访问控制列表异常");
    }
    Ok(())
}

// SAFETY: descriptor must be a live security descriptor returned by Windows.
unsafe fn validate_descriptor(descriptor: PSECURITY_DESCRIPTOR, kind: ProtectedPath) -> bool {
    let (mut owner, mut dacl) = (null_mut(), null_mut());
    let (mut present, mut defaulted) = (0, 0);
    unsafe {
        if GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) == 0
            || GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) == 0
            || present == 0
        {
            return false;
        }
        let trusted = |sid: PSID| {
            !sid.is_null()
                && (IsWellKnownSid(sid, WinLocalSystemSid) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
        };
        let (mut flags, mut revision) = (0, 0);
        let count = if kind == ProtectedPath::Data { 2 } else { 3 };
        let inheritance = if kind == ProtectedPath::Helper {
            0
        } else {
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
        };
        let mut principals = 0;
        trusted(owner)
            && !dacl.is_null()
            && GetSecurityDescriptorControl(descriptor, &mut flags, &mut revision) != 0
            && flags & SE_DACL_PROTECTED != 0
            && u32::from((*dacl).AceCount) == count
            && (0..count).all(|i| {
                let mut ace = null_mut();
                if GetAce(dacl, i, &mut ace) == 0 {
                    return false;
                }
                let entry = ace.cast::<ACCESS_ALLOWED_ACE>();
                // ACCESS_ALLOWED_ACE_TYPE = 0, followed by a variable-length SID.
                if (*entry).Header.AceType != 0
                    || u32::from((*entry).Header.AceFlags) != inheritance
                {
                    return false;
                }
                let sid = (&raw mut (*entry).SidStart).cast();
                if IsWellKnownSid(sid, WinBuiltinUsersSid) != 0 {
                    principals |= 4;
                    return kind != ProtectedPath::Data
                        && (*entry).Mask == (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE);
                }
                if !trusted(sid) {
                    return false;
                }
                principals |= if IsWellKnownSid(sid, WinLocalSystemSid) != 0 {
                    1
                } else {
                    2
                };
                (*entry).Mask == FILE_ALL_ACCESS
            })
            && principals == (1 << count) - 1
    }
}

struct ServiceHandle(SC_HANDLE);
impl Drop for ServiceHandle {
    fn drop(&mut self) {
        // SAFETY: unique valid handle returned by OpenService or OpenSCManager.
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}

impl ServiceHandle {
    fn open(access: u32) -> io::Result<Self> {
        // SAFETY: fixed local service name and minimal requested access.
        unsafe {
            let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if scm.is_null() {
                return Err(io::Error::last_os_error());
            }
            let manager = Self(scm);
            let handle = OpenServiceW(manager.0, NAME, SERVICE_QUERY_STATUS | access);
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }
    }
    fn query(&self) -> io::Result<SERVICE_STATUS_PROCESS> {
        let mut value = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: SC_STATUS_PROCESS_INFO requires exactly this output structure.
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut value).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(value)
    }
}

pub fn status() -> String {
    match ServiceHandle::open(0).and_then(|service| service.query()) {
        Ok(info) => match info.dwCurrentState {
            SERVICE_RUNNING => "running",
            SERVICE_START_PENDING => "starting",
            SERVICE_STOPPED => "stopped",
            _ => "unknown",
        },
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => "missing",
        Err(_) => "unknown",
    }
    .to_owned()
}

pub(super) fn running_pid() -> Result<u32> {
    let state = ServiceHandle::open(0)?.query()?;
    ensure!(
        state.dwCurrentState == SERVICE_RUNNING && state.dwProcessId != 0,
        "FlowLens 服务尚未就绪"
    );
    Ok(state.dwProcessId)
}

pub fn control(start: bool) -> Result<()> {
    let service = ServiceHandle::open(if start { SERVICE_START } else { SERVICE_STOP })?;
    let desired = if start {
        SERVICE_RUNNING
    } else {
        SERVICE_STOPPED
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut sent = false;
    loop {
        let state = service.query()?;
        if state.dwCurrentState == desired {
            return Ok(());
        }
        if !matches!(
            state.dwCurrentState,
            SERVICE_START_PENDING | SERVICE_STOP_PENDING
        ) {
            if sent {
                bail!("服务状态转换失败（Windows {}）", state.dwWin32ExitCode);
            }
            // SAFETY: the handle is opened for exactly the operation requested.
            let ok = unsafe {
                if start {
                    StartServiceW(service.0, 0, null())
                } else {
                    ControlService(
                        service.0,
                        SERVICE_CONTROL_STOP,
                        &mut SERVICE_STATUS::default(),
                    )
                }
            };
            if ok == 0 {
                return Err(io::Error::last_os_error().into());
            }
            sent = true;
        }
        ensure!(Instant::now() < deadline, "等待 FlowLens 服务切换状态超时");
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };

    fn accepted(sddl: &str, kind: ProtectedPath) -> bool {
        let mut descriptor = null_mut();
        let wide = sddl.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: parse installer ACLs in memory. No SCM or filesystem changes.
        unsafe {
            assert!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut()
                ) != 0
            );
            let valid = validate_descriptor(descriptor, kind);
            LocalFree(descriptor);
            valid
        }
    }

    #[test]
    fn installer_and_runtime_agree_on_protected_paths() {
        let script = include_str!("../packaging/Common.ps1");
        let data = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
        let readers = "(A;OICI;0x1200a9;;;BU)";
        let program = format!("{data}{readers}");
        let helper = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";
        for part in [data, readers, helper] {
            assert!(script.contains(part));
        }
        assert!(accepted(data, ProtectedPath::Data));
        assert!(accepted(&data.replace("O:BA", "O:SY"), ProtectedPath::Data));
        assert!(accepted(&program, ProtectedPath::Program));
        assert!(accepted(helper, ProtectedPath::Helper));
        assert!(!accepted(&program, ProtectedPath::Data));
        assert!(!accepted(
            &data.replace("O:BA", "O:BU"),
            ProtectedPath::Data
        ));
        assert!(!accepted(
            &helper.replace("0x1200a9", "FA"),
            ProtectedPath::Helper
        ));
        assert!(!accepted(
            &program.replace("D:P", "D:"),
            ProtectedPath::Program
        ));
    }
}
