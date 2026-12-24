//! Byte-mode local transport. One deadline covers a whole exchange. A client ACK
//! lets the server safely disconnect without an unbounded FlushFileBuffers wait.
use super::{Endpoint, WORKERS, security};
use anyhow::{Result, bail, ensure};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_FAILED, WAIT_OBJECT_0,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS,
            WaitNamedPipeW,
        },
        Threading::{CreateEventW, INFINITE, WaitForMultipleObjects},
    },
};

pub(super) fn event() -> Result<OwnedHandle> {
    // SAFETY: private manual-reset event with a single owner.
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub(super) fn listener(
    endpoint: &Endpoint,
    descriptor: &security::Descriptor,
    first: bool,
) -> Result<OwnedHandle> {
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: endpoint is NUL-terminated and the ACL allocation outlives this call.
    let pipe = unsafe {
        CreateNamedPipeW(
            endpoint.name.as_ptr(),
            flags,
            PIPE_REJECT_REMOTE_CLIENTS,
            WORKERS as u32,
            64 * 1024,
            16 * 1024,
            500,
            &descriptor.attributes(),
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

pub(super) fn connect(endpoint: &Endpoint, deadline: Instant) -> Result<OwnedHandle> {
    loop {
        let millis = remaining(deadline)?;
        // SAFETY: fixed local pipe only. SQOS allows identification, never a reusable
        // impersonation token, even if the server process fails its subsequent check.
        let pipe = unsafe {
            CreateFileW(
                endpoint.name.as_ptr(),
                security::ACCESS,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if pipe != INVALID_HANDLE_VALUE {
            let handle = unsafe { OwnedHandle::from_raw_handle(pipe) };
            security::verify_server(pipe, endpoint)?;
            return Ok(handle);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
            return Err(error.into());
        }
        // SAFETY: same validated name, bounded by the request's deadline.
        if unsafe { WaitNamedPipeW(endpoint.name.as_ptr(), millis) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
    }
}

fn remaining(deadline: Instant) -> Result<u32> {
    let left = deadline.saturating_duration_since(Instant::now());
    ensure!(!left.is_zero(), "FlowLens 管道通信超时");
    Ok(left.as_millis().max(1) as u32)
}

pub(super) struct Stream<'a> {
    pub pipe: &'a OwnedHandle,
    pub stop: Option<&'a OwnedHandle>,
}

impl Stream<'_> {
    fn transfer(
        &self,
        deadline: Option<Instant>,
        issue: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> Result<usize> {
        let event = event()?;
        let waits = [
            event.as_raw_handle(),
            self.stop.map_or(null_mut(), |s| s.as_raw_handle()),
        ];
        let mut request = OVERLAPPED {
            hEvent: waits[0],
            ..Default::default()
        };
        let pipe = self.pipe.as_raw_handle();
        let timeout = deadline.map(remaining).transpose()?.unwrap_or(INFINITE);
        let mut count = 0;
        if issue(pipe, &mut request) == 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error().map(|x| x as u32) {
                Some(ERROR_PIPE_CONNECTED) if deadline.is_none() => return Ok(0),
                Some(ERROR_IO_PENDING) => {}
                _ => return Err(error.into()),
            }
            // SAFETY: the request, event and caller's buffer live until completion.
            // If interrupted, cancel this one operation and wait for kernel completion
            // before any of those values can go out of scope.
            let result = unsafe {
                WaitForMultipleObjects(
                    1 + u32::from(self.stop.is_some()),
                    waits.as_ptr(),
                    0,
                    timeout,
                )
            };
            if result != WAIT_OBJECT_0 {
                let error = io::Error::last_os_error();
                unsafe {
                    CancelIoEx(pipe, &request);
                    GetOverlappedResult(pipe, &request, &mut count, 1);
                }
                if result == WAIT_FAILED {
                    return Err(error.into());
                }
                bail!("FlowLens 管道通信超时或服务正在停止");
            }
        }
        // SAFETY: the operation has completed synchronously or signalled its event.
        if unsafe { GetOverlappedResult(pipe, &request, &mut count, 0) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(count as usize)
    }

    pub(super) fn accept(&self) -> Result<()> {
        // SAFETY: this worker owns its persistent server instance.
        self.transfer(None, |pipe, op| unsafe { ConnectNamedPipe(pipe, op) })?;
        Ok(())
    }

    pub(super) fn disconnect(&self) {
        // SAFETY: no operation still references this instance after transfer returns.
        unsafe {
            DisconnectNamedPipe(self.pipe.as_raw_handle());
        }
    }

    pub(super) fn read(&self, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
        while !bytes.is_empty() {
            // SAFETY: the mutable buffer is held throughout the overlapped operation.
            let n = self.transfer(Some(deadline), |pipe, op| unsafe {
                ReadFile(pipe, bytes.as_mut_ptr(), bytes.len() as u32, null_mut(), op)
            })?;
            ensure!(n > 0 && n <= bytes.len(), "管道读取中断");
            bytes = &mut bytes[n..];
        }
        Ok(())
    }

    pub(super) fn write(&self, mut bytes: &[u8], deadline: Instant) -> Result<()> {
        while !bytes.is_empty() {
            // SAFETY: the immutable buffer remains borrowed during transfer.
            let n = self.transfer(Some(deadline), |pipe, op| unsafe {
                WriteFile(pipe, bytes.as_ptr(), bytes.len() as u32, null_mut(), op)
            })?;
            ensure!(n > 0 && n <= bytes.len(), "管道写入中断");
            bytes = &bytes[n..];
        }
        Ok(())
    }

    pub(super) fn receive(&self, limit: usize, deadline: Instant) -> Result<Vec<u8>> {
        let mut header = [0; 8];
        self.read(&mut header, deadline)?;
        ensure!(&header[..4] == b"FLS\x01", "FlowLens 协议版本冲突");
        let n = u32::from_le_bytes(header[4..].try_into()?) as usize;
        ensure!(n <= limit, "管道消息过大");
        let mut body = vec![0; n];
        self.read(&mut body, deadline)?;
        Ok(body)
    }

    pub(super) fn send(&self, data: &[u8], limit: usize, deadline: Instant) -> Result<()> {
        ensure!(data.len() <= limit, "管道消息过大");
        let mut header = *b"FLS\x01\0\0\0\0";
        header[4..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        self.write(&header, deadline)?;
        self.write(data, deadline)
    }
}
