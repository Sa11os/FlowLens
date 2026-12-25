//! Per-PID traffic from a dedicated, real-time Windows system tracing session.
//! See https://learn.microsoft.com/windows/win32/etw/configuring-and-starting-a-systemtraceprovider-session
//! and the TcpIp / UdpIp MOF classes. No packet bodies or endpoints are retained.

use std::{
    collections::HashMap,
    mem::offset_of,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
    ptr::null,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_PRIVILEGE_NOT_HELD, ERROR_SUCCESS,
            GetLastError,
        },
        System::Diagnostics::Etw::*,
    },
    core::{GUID, PCWSTR, w},
};

// A fixed identity bounds the number of sessions even after a forced exit.
// Only the controller handle returned by our successful StartTraceW is stopped.
const NAME: PCWSTR = w!("FlowLens.NetworkTraffic");
const SESSION_GUID: GUID = GUID::from_u128(0xe83e4084_0178_4953_9d0e_7d28846925cb);

#[repr(C)]
struct Properties {
    props: EVENT_TRACE_PROPERTIES,
    logger_name: [u16; 128],
}

impl Properties {
    fn new() -> Self {
        Self {
            props: EVENT_TRACE_PROPERTIES {
                Wnode: WNODE_HEADER {
                    BufferSize: size_of::<Self>() as u32,
                    Flags: WNODE_FLAG_TRACED_GUID,
                    Guid: SESSION_GUID,
                    ClientContext: 1, // QueryPerformanceCounter
                    ..Default::default()
                },
                LoggerNameOffset: offset_of!(Self, logger_name) as u32,
                ..Default::default()
            },
            logger_name: [0; 128],
        }
    }
}

const MAX_PENDING_KEYS: usize = 8192;
type Counts = Mutex<HashMap<(u32, IpAddr), (u64, u64)>>;

pub struct AppStats {
    controller: CONTROLTRACE_HANDLE,
    owner: Option<PathBuf>,
    stopped: bool,
    consumer: Option<PROCESSTRACE_HANDLE>,
    reader: Option<JoinHandle<()>>,
    counts: Arc<Counts>,
}

impl AppStats {
    pub fn start(service_dir: Option<&Path>) -> Result<Self, String> {
        let owner = service_dir.map(|dir| dir.join("etw-owner.json"));
        if let Some(file) = &owner
            && let Some(previous) = crate::monitor::read::<u64>(file)
        {
            recover(previous);
        }
        let mut config = Properties::new();
        config.props.LogFileMode = EVENT_TRACE_SYSTEM_LOGGER_MODE | EVENT_TRACE_REAL_TIME_MODE;
        config.props.EnableFlags = EVENT_TRACE_FLAG_NETWORK_TCPIP | EVENT_TRACE_FLAG_NO_SYSCONFIG;
        config.props.BufferSize = 64;
        config.props.FlushTimer = 1;
        let mut controller = CONTROLTRACE_HANDLE::default();
        // SAFETY: the first field of the C-layout config is EVENT_TRACE_PROPERTIES.
        // The full allocation includes space for StartTraceW's UTF-16 name copy.
        let status = unsafe { StartTraceW(&mut controller, NAME, (&raw mut config).cast()) };
        if status != ERROR_SUCCESS {
            return Err(trace_error("启动", status));
        }

        // Install the cleanup guard before opening the consumer or spawning a thread.
        let mut stats = Self {
            controller,
            owner,
            stopped: false,
            consumer: None,
            reader: None,
            counts: Arc::default(),
        };
        if let Some(path) = &stats.owner {
            let _ = crate::monitor::save(path, &controller.Value);
        }
        let mut log = EVENT_TRACE_LOGFILEW {
            LoggerName: NAME.cast_mut(),
            Anonymous1: EVENT_TRACE_LOGFILEW_0 {
                ProcessTraceMode: PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD,
            },
            Anonymous2: EVENT_TRACE_LOGFILEW_1 {
                EventRecordCallback: Some(on_event),
            },
            Context: Arc::as_ptr(&stats.counts).cast_mut().cast(),
            ..Default::default()
        };
        // SAFETY: NAME is static input. The Context points into an Arc whose
        // allocation lives through the join in Drop, including startup failures.
        let consumer = unsafe { OpenTraceW(&mut log) };
        if consumer.Value == usize::MAX as u64 {
            return Err(trace_error("读取", unsafe { GetLastError() }));
        }
        stats.consumer = Some(consumer);
        stats.reader = Some(
            thread::Builder::new()
                .name("network-etw".into())
                .spawn(move || {
                    // SAFETY: one live consumer, with no time bounds. The owning
                    // thread requests cancellation via Stop / CloseTrace on exit.
                    unsafe { ProcessTrace(&consumer, 1, null(), null()) };
                })
                .map_err(|err| format!("应用流量采集线程启动失败（{err}）"))?,
        );
        Ok(stats)
    }

    /// Downloaded and uploaded bytes since the previous call, by (PID, remote IP).
    pub fn take(&self) -> Result<Vec<(u32, IpAddr, u64, u64)>, String> {
        if self.reader.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err("应用流量 ETW 会话已结束，请重新启动程序".into());
        }
        drain(&self.counts)
    }

    pub fn lost(&self) -> Option<u64> {
        let mut props = Properties::new();
        // SAFETY: query only this live controller into our own sized properties buffer.
        let result = unsafe {
            ControlTraceW(
                self.controller,
                null(),
                (&raw mut props).cast(),
                EVENT_TRACE_CONTROL_QUERY,
            )
        };
        (result == ERROR_SUCCESS).then_some(u64::from(props.props.EventsLost))
    }

    pub fn finish(&mut self) -> Result<Vec<(u32, IpAddr, u64, u64)>, String> {
        self.shutdown();
        drain(&self.counts)
    }

    fn shutdown(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        let mut config = Properties::new();
        // SAFETY: only stop the live controller this process acquired.
        let status = unsafe {
            ControlTraceW(
                self.controller,
                null(),
                (&raw mut config).cast(),
                EVENT_TRACE_CONTROL_STOP,
            )
        };
        if status == ERROR_SUCCESS {
            if let Some(path) = &self.owner {
                let _ = std::fs::remove_file(path);
            }
            // ProcessTrace finishes delivering buffered events on a normal stop.
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
        }
        if let Some(consumer) = self.consumer.take() {
            // SAFETY: unique consumer. Also cancels processing if STOP failed.
            unsafe {
                CloseTrace(consumer);
            }
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for AppStats {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// Only the SCM service holding the exclusive protected data-directory lock
// may recover a prior service epoch. Never stop another session by name.
fn recover(previous: u64) {
    if previous == 0 {
        return;
    }
    let mut info = Properties::new();
    info.props.Wnode.Guid = GUID::default();
    // SAFETY: Query the fixed name into a sized buffer. Require an exact match
    // to the controller recorded before a crash, plus the session's identity.
    let status = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            NAME,
            (&raw mut info).cast(),
            EVENT_TRACE_CONTROL_QUERY,
        )
    };
    if status != ERROR_SUCCESS
        || !same_guid(info.props.Wnode.Guid, SESSION_GUID)
        || unsafe { info.props.Wnode.Anonymous1.HistoricalContext } != previous
        || info.props.LogFileMode & EVENT_TRACE_REAL_TIME_MODE == 0
        || info.props.EnableFlags & EVENT_TRACE_FLAG_NETWORK_TCPIP == 0
    {
        return;
    }
    let mut stop = Properties::new();
    // SAFETY: this controller is owned by the terminated service instance.
    unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE { Value: previous },
            null(),
            (&raw mut stop).cast(),
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

fn trace_error(action: &str, status: u32) -> String {
    match status {
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => {
            "ETW 权限受限，建议安装系统服务。整机统计仍在运行".into()
        }
        ERROR_ALREADY_EXISTS => "应用流量 ETW 会话已存在，请先关闭其他实例".into(),
        _ => format!("{action}应用流量 ETW 会话失败（Windows {status}）"),
    }
}

fn drain(counts: &Counts) -> Result<Vec<(u32, IpAddr, u64, u64)>, String> {
    let mut map = counts.lock().map_err(|_| "应用流量统计已中断")?;
    Ok(map
        .drain()
        .map(|((pid, ip), (rx, tx))| (pid, ip, rx, tx))
        .collect())
}

unsafe extern "system" fn on_event(record: *mut EVENT_RECORD) {
    // SAFETY: ETW owns this record and its payload until this callback returns.
    let Some(record) = (unsafe { record.as_ref() }) else {
        return;
    };
    if record.UserData.is_null() || record.UserContext.is_null() {
        return;
    }
    let data = unsafe {
        std::slice::from_raw_parts(record.UserData.cast::<u8>(), record.UserDataLength.into())
    };
    let Some((pid, ip, rx, tx)) = decode(&record.EventHeader, data) else {
        return;
    };
    // SAFETY: OpenTraceW received Arc::as_ptr for this exact type. Drop joins
    // ProcessTrace before releasing the Arc. Nothing may unwind into Windows.
    let counts = unsafe { &*record.UserContext.cast::<Counts>() };
    if let Ok(mut map) = counts.lock() {
        let key = if map.len() >= MAX_PENDING_KEYS && !map.contains_key(&(pid, ip)) {
            // Keep per-PID totals intact even if a scan touches thousands of IPs in 1s.
            (pid, IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        } else {
            (pid, ip)
        };
        let entry = map.entry(key).or_default();
        entry.0 = entry.0.saturating_add(rx);
        entry.1 = entry.1.saturating_add(tx);
    }
}

fn same_guid(a: GUID, b: GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn decode(header: &EVENT_HEADER, data: &[u8]) -> Option<(u32, IpAddr, u64, u64)> {
    let event = header.EventDescriptor;
    if event.Version != 2
        || !(same_guid(header.ProviderId, TcpIpGuid) || same_guid(header.ProviderId, UdpIpGuid))
    {
        return None;
    }
    // MOF v2 uses the same leading fields on x86 and x64 for both protocols.
    // The header's PID can refer to a kernel worker. Use the payload PID.
    let pid = u32::from_le_bytes(*data.first_chunk()?);
    let size = u64::from(u32::from_le_bytes(*data.get(4..)?.first_chunk()?));
    if size == 0 || matches!(pid, 0 | u32::MAX) {
        return None;
    }
    let (daddr, saddr) = match event.Opcode {
        10 | 11 => (
            IpAddr::V4(Ipv4Addr::from(*data.get(8..)?.first_chunk::<4>()?)),
            IpAddr::V4(Ipv4Addr::from(*data.get(12..)?.first_chunk::<4>()?)),
        ),
        26 | 27 => (
            Ipv6Addr::from(*data.get(8..)?.first_chunk::<16>()?).to_canonical(),
            Ipv6Addr::from(*data.get(24..)?.first_chunk::<16>()?).to_canonical(),
        ),
        _ => return None, // Exclude lifecycle, retransmit, copy and failure events.
    };
    if daddr.is_loopback() || saddr.is_loopback() {
        return None;
    }
    // Send: daddr is remote, saddr is local. Recv: saddr is remote, daddr is local.
    let (remote, rx, tx) = if matches!(event.Opcode, 11 | 27) {
        (saddr, size, 0)
    } else {
        (daddr, 0, size)
    };
    if remote.is_unspecified() {
        return None;
    }
    Some((pid, remote, rx, tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(provider: GUID, opcode: u8) -> EVENT_HEADER {
        EVENT_HEADER {
            ProviderId: provider,
            ProcessId: 4, // Simulate delivery by a separate kernel worker.
            EventDescriptor: EVENT_DESCRIPTOR {
                Version: 2,
                Opcode: opcode,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn payload(pid: u32, size: u32) -> [u8; 64] {
        let mut bytes = [0; 64];
        bytes[..4].copy_from_slice(&pid.to_le_bytes());
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes[8..12].copy_from_slice(&[192, 0, 2, 1]);
        bytes[12..16].copy_from_slice(&[10, 0, 0, 1]);
        bytes[24..28].copy_from_slice(&[0x20, 1, 0x0d, 0xb8]);
        bytes
    }

    #[test]
    fn tcp_and_udp_directions_use_the_payload_pid() {
        let data = payload(70007, 65536);
        let v4_dst: IpAddr = "192.0.2.1".parse().unwrap();
        let v4_src: IpAddr = "10.0.0.1".parse().unwrap();
        let v6_dst: IpAddr =
            Ipv6Addr::from(*data[8..24].first_chunk::<16>().unwrap()).to_canonical();
        let v6_src: IpAddr = "2001:db8::".parse().unwrap();
        for protocol in [TcpIpGuid, UdpIpGuid] {
            assert_eq!(
                decode(&header(protocol, 10), &data),
                Some((70007, v4_dst, 0, 65536))
            );
            assert_eq!(
                decode(&header(protocol, 11), &data),
                Some((70007, v4_src, 65536, 0))
            );
            assert_eq!(
                decode(&header(protocol, 26), &data),
                Some((70007, v6_dst, 0, 65536))
            );
            assert_eq!(
                decode(&header(protocol, 27), &data),
                Some((70007, v6_src, 65536, 0))
            );
        }
    }

    #[test]
    fn rejects_truncated_unrelated_and_retransmit_events() {
        let data = payload(17, 200);
        for (opcode, len) in [(10, 16), (27, 40)] {
            let mut event = header(TcpIpGuid, opcode);
            for n in 0..len {
                assert_eq!(decode(&event, &data[..n]), None);
            }
            event.EventDescriptor.Version = 0;
            assert_eq!(decode(&event, &data), None);
        }
        for opcode in [12, 13, 14, 18, 30] {
            assert_eq!(decode(&header(TcpIpGuid, opcode), &data), None);
        }
        assert_eq!(decode(&header(SESSION_GUID, 10), &data), None);
        assert_eq!(
            decode(&header(UdpIpGuid, 27), &payload(u32::MAX, 128)),
            None
        );
    }

    #[test]
    fn excludes_localhost_on_either_side() {
        let mut data = payload(8, 10);
        data[12] = 127;
        assert_eq!(decode(&header(TcpIpGuid, 11), &data), None);
        data[8..24].copy_from_slice(&Ipv6Addr::LOCALHOST.octets());
        assert_eq!(decode(&header(UdpIpGuid, 26), &data), None);
        data[8..24].fill(0);
        data[24..40].copy_from_slice(&std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped().octets());
        assert_eq!(decode(&header(TcpIpGuid, 27), &data), None);
    }

    #[test]
    fn callback_aggregates_by_pid_and_drains_once() {
        let counts = Counts::default();
        for (pid, size, opcode) in [(8, 32, 11), (8, 7, 10), (8, 6, 27), (9, 16, 26)] {
            let mut bytes = payload(pid, size);
            let mut record = EVENT_RECORD {
                EventHeader: header(TcpIpGuid, opcode),
                UserContext: (&raw const counts).cast_mut().cast(),
                UserData: bytes.as_mut_ptr().cast(),
                UserDataLength: bytes.len() as u16,
                ..Default::default()
            };
            // SAFETY: the test owns all pointers for the duration of the call.
            unsafe { on_event(&mut record) };
        }
        let rows = drain(&counts).unwrap();
        let mut by_pid = HashMap::<u32, (u64, u64)>::new();
        for (pid, _ip, rx, tx) in rows {
            let e = by_pid.entry(pid).or_default();
            e.0 += rx;
            e.1 += tx;
        }
        assert_eq!(by_pid.get(&8), Some(&(38, 7)));
        assert_eq!(by_pid.get(&9), Some(&(0, 16)));
        assert!(drain(&counts).unwrap().is_empty());
    }
}
