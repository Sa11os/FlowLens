//! Local-only, bounded request/reply transport. The service and development
//! endpoint have disjoint names, identities and authorization rules.
mod security;
mod transport;

use anyhow::{Context, Result, ensure};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use transport::Stream;
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{SetEvent, WaitForSingleObject},
};

const WORKERS: usize = 4;
const REQUEST_MAX: usize = 16 * 1024;
const RESPONSE_MAX: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_TIMEOUT: Duration = Duration::from_secs(60);
type Handler = Arc<dyn Fn(Vec<u8>, bool) -> Vec<u8> + Send + Sync>;

struct Endpoint {
    name: Vec<u16>,
    viewer: String,
    dev: bool,
}

impl Endpoint {
    fn production(viewer: String) -> Self {
        Self {
            name: r"\\.\pipe\FlowLens.v1".encode_utf16().chain([0]).collect(),
            viewer,
            dev: false,
        }
    }

    fn development(dir: &Path) -> Result<Self> {
        let viewer = security::current_user()?;
        let mut namespace = DefaultHasher::new();
        viewer.hash(&mut namespace);
        dir.canonicalize()?.hash(&mut namespace);
        let name = format!(r"\\.\pipe\FlowLens.Dev.v1.{:016x}", namespace.finish());
        Ok(Self {
            name: name.encode_utf16().chain([0]).collect(),
            viewer,
            dev: true,
        })
    }
}

#[must_use = "keep this value until service shutdown"]
pub struct Server {
    stop: Arc<OwnedHandle>,
    workers: Vec<JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: one manual-reset event shared by all pending accept and I/O waits.
        unsafe {
            SetEvent(self.stop.as_raw_handle());
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn respond(stream: &Stream<'_>, endpoint: &Endpoint, handler: &Handler) -> Result<()> {
    let deadline = Instant::now() + SERVER_TIMEOUT;
    let body = stream.receive(REQUEST_MAX, deadline)?;
    let elevated = security::authorize_client(stream.pipe.as_raw_handle(), endpoint)?;
    let reply = handler(body, elevated);
    stream.send(&reply, RESPONSE_MAX, deadline)?;
    stream.read(&mut [0], deadline)
}

fn bind(endpoint: Endpoint, handler: Handler) -> Result<Server> {
    let endpoint = Arc::new(endpoint);
    let descriptor = security::Descriptor::new(&endpoint)?;
    let mut server = Server {
        stop: Arc::new(transport::event()?),
        workers: vec![],
    };
    for index in 0..WORKERS {
        let pipe = transport::listener(&endpoint, &descriptor, index == 0)?;
        let (stop, endpoint, handler) = (server.stop.clone(), endpoint.clone(), handler.clone());
        let worker = thread::Builder::new()
            .name(format!("flowlens-pipe-{index}"))
            .spawn(move || {
                let stream = Stream {
                    pipe: &pipe,
                    stop: Some(&stop),
                };
                // SAFETY: this worker holds a live reference to the manual-reset event.
                while unsafe { WaitForSingleObject(stop.as_raw_handle(), 0) } == WAIT_TIMEOUT {
                    if stream.accept().is_ok() {
                        // A malformed or disconnected client only loses its own connection.
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            respond(&stream, &endpoint, &handler)
                        }));
                    }
                    stream.disconnect();
                }
            })?;
        server.workers.push(worker);
    }
    Ok(server)
}

pub fn serve(dir: &Path, handler: Handler) -> Result<Server> {
    let config = dir.join("viewer.sid");
    ensure!(config.metadata()?.len() <= 256, "查看者账户配置过长");
    let text = std::fs::read_to_string(config).context("读取后台服务查看者账户失败")?;
    let viewer = text.trim();
    security::validate_user(viewer)?;
    let server = bind(Endpoint::production(viewer.to_owned()), handler)?;
    crate::host::ready()?;
    Ok(server)
}

pub fn serve_dev(dir: &Path, handler: Handler) -> Result<Server> {
    bind(Endpoint::development(dir)?, handler)
}

fn exchange(endpoint: &Endpoint, payload: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    ensure!(payload.len() <= REQUEST_MAX, "请求上限为 16 KiB");
    let deadline = Instant::now() + timeout;
    let handle = transport::connect(endpoint, deadline)?;
    let stream = Stream {
        pipe: &handle,
        stop: None,
    };
    stream.send(payload, REQUEST_MAX, deadline)?;
    let result = stream.receive(RESPONSE_MAX, deadline)?;
    stream.write(&[1], deadline)?;
    Ok(result)
}

#[allow(dead_code)]
pub fn request(payload: &[u8]) -> Result<Vec<u8>> {
    request_with_timeout(payload, TIMEOUT)
}

pub fn request_with_timeout(payload: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    exchange(&Endpoint::production(String::new()), payload, timeout)
}

#[cfg(test)]
pub fn request_dev(dir: &Path, payload: &[u8]) -> Result<Vec<u8>> {
    request_dev_with_timeout(dir, payload, TIMEOUT)
}

pub fn request_dev_with_timeout(dir: &Path, payload: &[u8], timeout: Duration) -> Result<Vec<u8>> {
    exchange(&Endpoint::development(dir)?, payload, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_sid_and_descriptor_reject_untrusted_fragments() {
        let sid = "S-1-5-21-1-2-3-1001";
        security::validate_user(sid).unwrap();
        security::Descriptor::new(&Endpoint::production(sid.into())).unwrap();
        for bad in [
            "",
            "WD",
            "S-1-1-0",
            "S-1-5-21-1-2-3",
            "S-1-5-32-544",
            "S-1-5-21-1-2-3-1001)(A;;GA;;;WD",
        ] {
            assert!(security::validate_user(bad).is_err());
        }
    }

    #[test]
    fn identifies_requester_before_dispatch() -> Result<()> {
        // Exercise the production access decision on a temporary, user-owned
        // pipe. Keep the actual system endpoint and service registration untouched.
        let dir = std::env::temp_dir().join(format!("flowlens-token-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let dev = Endpoint::development(&dir)?;
        let server = transport::listener(&dev, &security::Descriptor::new(&dev)?, true)?;
        let channel = Stream {
            pipe: &server,
            stop: None,
        };
        let deadline = Instant::now() + TIMEOUT;
        let client = transport::connect(&dev, deadline)?;
        channel.accept()?;
        let sender = Stream {
            pipe: &client,
            stop: None,
        };
        sender.write(b"token", deadline)?;
        channel.read(&mut [0; 5], deadline)?;
        let viewer = Endpoint::production(dev.viewer.clone());
        let elevated = security::authorize_client(server.as_raw_handle(), &viewer)?;
        if !elevated {
            let other = Endpoint::production("S-1-5-21-1-2-3-1002".into());
            assert!(security::authorize_client(server.as_raw_handle(), &other).is_err());
        }
        assert!(!security::authorize_client(server.as_raw_handle(), &dev)?);
        channel.disconnect();
        std::fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn isolated_round_trips_and_shutdown() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("flowlens-pipe-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let handler: Handler = Arc::new(|msg, admin| {
            assert!(!admin);
            match msg.as_slice() {
                b"large" => vec![75; RESPONSE_MAX],
                b"over" => vec![75; RESPONSE_MAX + 1],
                _ => msg,
            }
        });
        let server = serve_dev(&dir, handler.clone())?;
        assert!(serve_dev(&dir, handler).is_err());
        assert!(request_dev(&dir, &vec![0; REQUEST_MAX + 1]).is_err());
        assert_eq!(
            request_dev(&dir, &vec![7; REQUEST_MAX])?,
            vec![7; REQUEST_MAX]
        );
        assert_eq!(request_dev(&dir, b"large")?, vec![75; RESPONSE_MAX]);
        assert!(request_dev(&dir, b"over").is_err());
        let endpoint = Endpoint::development(&dir)?;
        let waiting = transport::connect(&endpoint, Instant::now() + TIMEOUT)?;
        let slow = Stream {
            pipe: &waiting,
            stop: None,
        };
        assert!(
            slow.read(&mut [0], Instant::now() + Duration::from_millis(25))
                .is_err()
        );
        assert_eq!(request_dev(&dir, b"other client")?, b"other client");
        let started = Instant::now();
        drop(server);
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(waiting);
        assert!(request_dev(&dir, b"after shutdown").is_err());
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}
