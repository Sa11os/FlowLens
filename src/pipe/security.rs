use super::Endpoint;
use anyhow::{Result, ensure};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            ConvertStringSidToSidW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        CheckTokenMembership, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, RevertToSelf,
        SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    },
    Storage::FileSystem::{FILE_GENERIC_READ, FILE_WRITE_DATA},
    System::{
        Pipes::{GetNamedPipeServerProcessId, ImpersonateNamedPipeClient},
        Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken},
    },
};

// FILE_GENERIC_WRITE includes FILE_CREATE_PIPE_INSTANCE. Grant just the data bit.
pub(super) const ACCESS: u32 = FILE_GENERIC_READ | FILE_WRITE_DATA;
const SYSTEM: &str = "S-1-5-18";

struct Allocation(*mut std::ffi::c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: only allocations returned from the security APIs are wrapped here.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid_string(sid: PSID) -> Result<String> {
    let mut value = null_mut();
    // SAFETY: the caller holds a token buffer or security descriptor containing sid.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut value) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let _allocation = Allocation(value.cast());
        let mut len = 0;
        while *value.add(len) != 0 {
            len += 1;
        }
        Ok(String::from_utf16(std::slice::from_raw_parts(value, len))?)
    }
}

fn parse_sid(text: &str) -> Result<Allocation> {
    let mut sid = null_mut();
    let wide = text.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: the input is NUL-terminated, and the output is freed via LocalFree.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(Allocation(sid))
}

pub(super) fn validate_user(sid: &str) -> Result<()> {
    // Account SIDs (local/domain or Entra ID). Reject group aliases and SDDL fragments.
    ensure!(
        sid.len() <= 184
            && (sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-12-1-"))
            && sid.split('-').count() == 8
            && sid_string(parse_sid(sid)?.0)? == sid,
        "查看者账户 SID 异常"
    );
    Ok(())
}

fn user(token: &OwnedHandle) -> Result<String> {
    // TOKEN_USER includes a pointer into the returned buffer. A SID is at most 68 bytes.
    let mut buffer = [0usize; 32];
    let mut len = 0;
    // SAFETY: buffer is pointer-aligned and remains alive during the SID conversion.
    unsafe {
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut len,
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        sid_string((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub(super) fn current_user() -> Result<String> {
    let mut handle = null_mut();
    // SAFETY: acquire a private query handle and close it once.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        user(&OwnedHandle::from_raw_handle(handle))
    }
}

pub(super) struct Descriptor(Allocation);
impl Descriptor {
    pub(super) fn new(endpoint: &Endpoint) -> Result<Self> {
        let sid = &endpoint.viewer;
        let sddl = if endpoint.dev {
            // A development pipe only accepts requests from this user.
            format!("O:{sid}D:P(A;;GA;;;{sid})")
        } else {
            format!("O:SYD:P(A;;GA;;;SY)(A;;0x{ACCESS:x};;;BA)(A;;0x{ACCESS:x};;;{sid})")
        };
        let wide = sddl.encode_utf16().chain([0]).collect::<Vec<_>>();
        let mut p = null_mut();
        // SAFETY: SDDL contains a validated account SID. The descriptor outlives CreateNamedPipe.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut p,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self(Allocation(p)))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}

pub(super) fn verify_server(handle: HANDLE, endpoint: &Endpoint) -> Result<()> {
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: handle is the client's live pipe. GetSecurityInfo returns an owned descriptor.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32).into());
    }
    let _allocation = Allocation(descriptor);
    let expected = if endpoint.dev {
        endpoint.viewer.as_str()
    } else {
        SYSTEM
    };
    ensure!(
        !owner.is_null() && sid_string(owner)? == expected,
        "管道所属账户异常"
    );
    if !endpoint.dev {
        let mut pid = 0;
        // SAFETY: pid is written only for this connected local pipe.
        if unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            pid == crate::host::running_pid()?,
            "管道进程与 Windows 服务记录冲突"
        );
    }
    Ok(())
}

fn client_token(handle: HANDLE) -> Result<OwnedHandle> {
    // SAFETY: read the security context of the last request. Perform no application
    // work while impersonating. A failure to revert would contaminate this thread.
    unsafe {
        if ImpersonateNamedPipeClient(handle) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut token = null_mut();
        let ok = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
        let error = io::Error::last_os_error();
        if RevertToSelf() == 0 {
            std::process::abort();
        }
        if ok == 0 {
            return Err(error.into());
        }
        Ok(OwnedHandle::from_raw_handle(token))
    }
}

pub(super) fn authorize_client(handle: HANDLE, endpoint: &Endpoint) -> Result<bool> {
    let token = client_token(handle)?;
    let user_sid = user(&token)?;
    if endpoint.dev {
        ensure!(user_sid == endpoint.viewer, "开发管道账户异常");
        return Ok(false);
    }
    let admins = parse_sid("S-1-5-32-544")?;
    let (mut member, mut size) = (0, 0);
    let mut elevation = TOKEN_ELEVATION::default();
    // SAFETY: token is an impersonation token opened for TOKEN_QUERY. Checking both
    // membership and elevation excludes the user's filtered UAC token.
    unsafe {
        if CheckTokenMembership(token.as_raw_handle(), admins.0, &mut member) == 0
            || GetTokenInformation(
                token.as_raw_handle(),
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of_val(&elevation) as u32,
                &mut size,
            ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    let elevated = member != 0 && elevation.TokenIsElevated != 0;
    ensure!(
        user_sid == endpoint.viewer || user_sid == SYSTEM || elevated,
        "该账户未获查看权限"
    );
    Ok(elevated)
}
