//! Windows IP Helper snapshots. Counters refer to interfaces; TCP rows contain endpoints only.

use serde::Serialize;
use std::{
    io,
    mem::{offset_of, size_of_val},
    net::{SocketAddrV4, SocketAddrV6},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr, slice,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_NO_DATA, ERROR_NOT_SUPPORTED, ERROR_SUCCESS},
    NetworkManagement::{
        IpHelper::{
            FreeMibTable, GetExtendedTcpTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IF_ROW2,
            MIB_IF_TABLE2, MIB_TCP_STATE_ESTAB, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID,
            MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
};

#[derive(Debug, Clone, Serialize)]
pub struct Interface {
    pub id: String,
    pub name: String,
    pub physical: bool,
    pub rx: u64,
    pub tx: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Connection {
    pub pid: u32,
    pub local: String,
    pub remote: String,
}

fn win_error(action: &str, status: u32) -> String {
    format!(
        "{action}失败，{}",
        io::Error::from_raw_os_error(status as i32)
    )
}

fn wide_text(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn interface(row: &MIB_IF_ROW2) -> Option<Interface> {
    // netioapi.h declares HardwareInterface and FilterInterface as the two low bits.
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    if row.OperStatus != IfOperStatusUp || row.Type == IF_TYPE_SOFTWARE_LOOPBACK || flags & 2 != 0 {
        return None;
    }
    let g = row.InterfaceGuid;
    let tail = u64::from_be_bytes(g.data4);
    let id = format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        g.data1,
        g.data2,
        g.data3,
        tail >> 48,
        tail & 0xffff_ffff_ffff
    );
    let mut name = wide_text(&row.Alias);
    if name.is_empty() {
        name = wide_text(&row.Description);
    }
    Some(Interface {
        id,
        name,
        physical: flags & 1 != 0,
        rx: row.InOctets,
        tx: row.OutOctets,
    })
}

struct InterfaceTable(*mut MIB_IF_TABLE2);

impl Drop for InterfaceTable {
    fn drop(&mut self) {
        // SAFETY: this guard is the sole owner of the successful GetIfTable2 allocation.
        unsafe { FreeMibTable(self.0.cast()) }
    }
}

pub fn interfaces() -> Result<Vec<Interface>, String> {
    let mut ptr = ptr::null_mut();
    // SAFETY: the output pointer lives until the API returns.
    let status = unsafe { GetIfTable2(&mut ptr) };
    if status != ERROR_SUCCESS {
        return Err(win_error("读取网卡计数器", status));
    }
    if ptr.is_null() {
        return Err("网卡表指针为空".into());
    }
    let table = InterfaceTable(ptr);
    // SAFETY: Windows supplies NumEntries rows in this allocation. Use the C field's
    // offset to account for alignment and keep the guard alive through iteration.
    let rows = unsafe {
        let first = ptr::addr_of!((*table.0).Table).cast::<MIB_IF_ROW2>();
        slice::from_raw_parts(first, (*table.0).NumEntries as usize)
    };
    let mut list: Vec<_> = rows.iter().filter_map(interface).collect();
    list.sort_unstable_by(|a, b| b.physical.cmp(&a.physical).then(a.name.cmp(&b.name)));
    Ok(list)
}

fn tcp_table(family: u16) -> Result<Vec<u32>, String> {
    // DWORD storage meets both OWNER_PID table alignments. Leave headroom for
    // newly opened connections if the first call needs a larger buffer.
    let mut words = vec![0u32; 4096];
    for _ in 0..4 {
        let mut bytes = u32::try_from(size_of_val(words.as_slice())).map_err(|_| "TCP 表过大")?;
        // SAFETY: the byte count matches the writable buffer. The API returns
        // ERROR_INSUFFICIENT_BUFFER with an updated size when the table grows.
        let status = unsafe {
            GetExtendedTcpTable(
                words.as_mut_ptr().cast(),
                &mut bytes,
                0,
                family.into(),
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        match status {
            ERROR_SUCCESS => return Ok(words),
            ERROR_NO_DATA => return Ok(vec![0]),
            ERROR_NOT_SUPPORTED if family == AF_INET6 => return Ok(vec![0]),
            ERROR_INSUFFICIENT_BUFFER => {
                words.resize((bytes as usize).div_ceil(4) + 256, 0);
            }
            _ => return Err(win_error("读取 TCP 连接", status)),
        }
    }
    Err("TCP 连接数量快速变化，等待下次采样".into())
}

/// SAFETY: T must be the matching Windows OWNER_PID row type, consisting only of
/// integers with alignment at most 4. The table offset is taken from its C layout.
unsafe fn rows<T>(words: &[u32], offset: usize) -> Result<&[T], String> {
    let count = *words.first().ok_or("缺失 TCP 表头")? as usize;
    let available = size_of_val(words)
        .checked_sub(offset)
        .ok_or("TCP 表头截断")?;
    if count > available / size_of::<T>() {
        return Err("TCP 连接表截断".into());
    }
    // SAFETY: bounds checked above, alignment and valid integer fields per caller.
    unsafe {
        Ok(slice::from_raw_parts(
            words.as_ptr().byte_add(offset).cast(),
            count,
        ))
    }
}

fn endpoint4(ip: u32, port: u32) -> String {
    SocketAddrV4::new(ip.to_ne_bytes().into(), u16::from_be(port as u16)).to_string()
}

fn endpoint6(ip: [u8; 16], port: u32, scope: u32) -> String {
    SocketAddrV6::new(ip.into(), u16::from_be(port as u16), 0, u32::from_be(scope)).to_string()
}

pub fn connections() -> Result<Vec<Connection>, String> {
    let v4 = tcp_table(AF_INET)?;
    let v6 = tcp_table(AF_INET6)?;
    // SAFETY: the selected families match each OWNER_PID layout. Both have
    // DWORD alignment and contain only u32 values and byte arrays.
    let (rows4, rows6) = unsafe {
        (
            rows::<MIB_TCPROW_OWNER_PID>(&v4, offset_of!(MIB_TCPTABLE_OWNER_PID, table))?,
            rows::<MIB_TCP6ROW_OWNER_PID>(&v6, offset_of!(MIB_TCP6TABLE_OWNER_PID, table))?,
        )
    };
    let mut list = Vec::new();
    for row in rows4
        .iter()
        .filter(|r| r.dwState == MIB_TCP_STATE_ESTAB as u32)
    {
        list.push(Connection {
            pid: row.dwOwningPid,
            local: endpoint4(row.dwLocalAddr, row.dwLocalPort),
            remote: endpoint4(row.dwRemoteAddr, row.dwRemotePort),
        });
    }
    for row in rows6
        .iter()
        .filter(|r| r.dwState == MIB_TCP_STATE_ESTAB as u32)
    {
        list.push(Connection {
            pid: row.dwOwningPid,
            local: endpoint6(row.ucLocalAddr, row.dwLocalPort, row.dwLocalScopeId),
            remote: endpoint6(row.ucRemoteAddr, row.dwRemotePort, row.dwRemoteScopeId),
        });
    }
    Ok(list)
}

fn image_path(pid: u32) -> Option<String> {
    // SAFETY: request read-only metadata. A successful handle is owned by this function.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: OpenProcess returned a fresh handle that must be closed once.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut buffer = vec![0u16; 32_768];
    let mut len = buffer.len() as u32;
    // SAFETY: len is the buffer capacity in UTF-16 code units. Windows updates
    // it to the image name length, excluding the terminating zero, on success.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len)
    };
    if ok == 0 || len == 0 {
        return None;
    }
    String::from_utf16(buffer.get(..len as usize)?).ok()
}

pub fn process(pid: u32) -> (String, Option<String>) {
    let path = image_path(pid);
    let name = match path.as_deref().and_then(|p| Path::new(p).file_name()) {
        Some(name) => name.to_string_lossy().into_owned(),
        None if pid == 4 => "System".into(),
        None => format!("PID {pid}"),
    };
    (name, path)
}

/// Fill the desktop-only detail view for UDP-only applications too. Always
/// reopen the process with the caller's limited query rights before using it.
pub fn find_active(
    names: &std::collections::HashSet<String>,
    rows: &mut std::collections::HashMap<u32, (String, Option<String>)>,
) {
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, System::Diagnostics::ToolHelp::*};
    // SAFETY: snapshot contains process metadata only. The handle is closed once
    // by OwnedHandle, and the OS writes a PROCESSENTRY32W of the declared size.
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return;
        }
        let snapshot = OwnedHandle::from_raw_handle(handle);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while ok != 0 {
            if names.contains(&wide_text(&entry.szExeFile).to_lowercase()) {
                rows.entry(entry.th32ProcessID)
                    .or_insert_with(|| process(entry.th32ProcessID));
            }
            ok = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_guid_counters_and_flags() {
        let mut row = MIB_IF_ROW2 {
            OperStatus: IfOperStatusUp,
            InterfaceGuid: windows_sys::core::GUID::from_u128(
                0x01020304_0506_0708_090a_0b0c0d0e0f10,
            ),
            InOctets: 1 << 45,
            OutOctets: 1 << 46,
            ..Default::default()
        };
        row.Alias[..2].copy_from_slice(&['以' as u16, '太' as u16]);
        row.InterfaceAndOperStatusFlags._bitfield = 1;
        let nic = interface(&row).unwrap();
        assert_eq!(nic.id, "01020304-0506-0708-090a-0b0c0d0e0f10");
        assert_eq!(nic.name, "以太");
        assert!(nic.physical);
        assert_eq!((nic.rx, nic.tx), (1 << 45, 1 << 46));
        row.InterfaceAndOperStatusFlags._bitfield = 0;
        assert!(!interface(&row).unwrap().physical);
        row.InterfaceAndOperStatusFlags._bitfield = 2;
        assert!(interface(&row).is_none());
        row.InterfaceAndOperStatusFlags._bitfield = 0;
        row.Type = IF_TYPE_SOFTWARE_LOOPBACK;
        assert!(interface(&row).is_none());
        row.Type = 6;
        row.OperStatus = 2;
        assert!(interface(&row).is_none());
    }

    #[test]
    fn sockets_use_network_byte_order() {
        let port = 443u16.to_be() as u32;
        assert_eq!(
            endpoint4(u32::from_ne_bytes([10, 1, 2, 3]), port),
            "10.1.2.3:443"
        );
        let ip = "fe80::1".parse::<std::net::Ipv6Addr>().unwrap();
        assert_eq!(
            endpoint6(ip.octets(), port, 7u32.to_be()),
            "[fe80::1%7]:443"
        );
    }

    #[test]
    fn rejects_truncated_table() {
        let offset = offset_of!(MIB_TCPTABLE_OWNER_PID, table);
        // SAFETY: these buffers represent IPv4 OWNER_PID tables of length zero and one.
        unsafe {
            assert!(
                rows::<MIB_TCPROW_OWNER_PID>(&[0], offset)
                    .unwrap()
                    .is_empty()
            );
            assert!(rows::<MIB_TCPROW_OWNER_PID>(&[1], offset).is_err());
        }
    }

    #[test]
    fn current_process_matches_executable() {
        let (name, path) = process(std::process::id());
        let executable = std::env::current_exe().unwrap();
        assert_eq!(name, executable.file_name().unwrap().to_string_lossy());
        assert_eq!(Path::new(path.as_ref().unwrap()), executable);
    }
}
