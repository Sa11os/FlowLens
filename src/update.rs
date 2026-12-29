//! GitHub Releases update checker and installer downloader using Windows WinHTTP and BCrypt.
use crate::protection;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::UI::{
        Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
    core::{HSTRING, PCWSTR, w},
};
use windows_sys::Win32::{
    Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
        WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
        WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    },
    Security::Cryptography::{
        BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALGORITHM,
        BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
        BCryptHashData, BCryptOpenAlgorithmProvider,
    },
};

const REPO_URL_PREFIX: &str = "https://github.com/Sa11os/FlowLens/";
const LATEST_API_URL: &str = "https://api.github.com/repos/Sa11os/FlowLens/releases/latest";
const RELEASES_PAGE_URL: &str = "https://github.com/Sa11os/FlowLens/releases";
const MAX_METADATA_BYTES: u64 = 2 * 1024 * 1024;
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const RETRY_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: bool,
}

fn parse_version(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let body = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let body = body.split('+').next()?;
    let (core, prerelease) = match body.split_once('-') {
        Some((c, pre)) if !pre.is_empty() => (c, true),
        _ => (body, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let (Some(a), Some(b)) = (parse_version(latest), parse_version(current)) else {
        return false;
    };
    (a.major, a.minor, a.patch, !a.prerelease) > (b.major, b.minor, b.patch, !b.prerelease)
}

fn is_allowed_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "api.github.com" | "github.com" | "uploads.github.com"
    ) || (lower.ends_with(".githubusercontent.com") && lower.len() > ".githubusercontent.com".len())
}

fn parse_https_url(url: &str) -> Result<(String, u16, String)> {
    ensure!(
        !url.is_empty() && url.len() <= 4096 && !url.chars().any(char::is_control),
        "无效的下载地址"
    );
    let rest = url
        .strip_prefix("https://")
        .context("仅允许通过 HTTPS 访问 GitHub")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path) = match rest.find(['/', '?']) {
        Some(idx) => {
            let (a, p) = rest.split_at(idx);
            let normalized = if p.starts_with('/') {
                p.to_owned()
            } else {
                format!("/{p}")
            };
            (a, normalized)
        }
        None => (rest, "/".to_owned()),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@') && !authority.contains(' '),
        "无效的服务器地址"
    );
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse::<u16>().context("无效的端口号")?),
        None => (authority.to_owned(), 443),
    };
    ensure!(
        !host.is_empty() && is_allowed_host(&host),
        "拒绝访问非 GitHub 域名: {host}"
    );
    Ok((host, port, path))
}

fn safe_installer_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 160
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.contains("..")
        && !name.chars().any(char::is_control)
        && name.to_ascii_lowercase().ends_with(".exe")
}

fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && name.eq_ignore_ascii_case(filename)
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct WinHttpHandle(*mut core::ffi::c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn winhttp_error(action: &str) -> anyhow::Error {
    let err = std::io::Error::last_os_error();
    let code = err.raw_os_error().unwrap_or_default();
    let hint = match code {
        12002 => "请求超时",
        12007 => "无法解析 GitHub 域名，请检查网络或代理设置",
        12029 => "无法连接到 GitHub 服务器，请检查网络或代理设置",
        12030 => "与服务器连接中断",
        12175 => "TLS 安全连接失败",
        _ => "",
    };
    if hint.is_empty() {
        anyhow!("{action}失败 · {err}")
    } else {
        anyhow!("{action}失败 · {hint} ({code})")
    }
}

fn open_session(receive_timeout_ms: i32) -> Result<WinHttpHandle> {
    let agent = wide(&format!("FlowLens/{}", env!("CARGO_PKG_VERSION")));
    let mut handle = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if handle.is_null() {
        handle = unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
    }
    ensure!(!handle.is_null(), winhttp_error("初始化网络会话"));
    let session = WinHttpHandle(handle);
    unsafe {
        let protocols = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        let _ = WinHttpSetOption(
            session.0,
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&raw const protocols).cast(),
            size_of::<u32>() as u32,
        );
        let _ = WinHttpSetTimeouts(session.0, 10_000, 15_000, 15_000, receive_timeout_ms);
    }
    Ok(session)
}

fn query_header_string(request: *mut core::ffi::c_void, level: u32) -> Option<String> {
    let mut len: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            request,
            level,
            std::ptr::null(),
            std::ptr::null_mut(),
            &raw mut len,
            std::ptr::null_mut(),
        );
    }
    if len == 0 || len > 16384 {
        return None;
    }
    let mut buf = vec![0u16; (len as usize / 2) + 1];
    let mut buf_bytes = (buf.len() * size_of::<u16>()) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            level,
            std::ptr::null(),
            buf.as_mut_ptr().cast(),
            &raw mut buf_bytes,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let units = (buf_bytes as usize / 2).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..units]).trim().to_owned())
}

fn query_status_code(request: *mut core::ffi::c_void) -> Result<u32> {
    let mut status: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &raw mut size,
            std::ptr::null_mut(),
        )
    };
    ensure!(ok != 0, winhttp_error("读取响应状态码"));
    Ok(status)
}

fn query_content_length(request: *mut core::ffi::c_void) -> Option<u64> {
    query_header_string(request, WINHTTP_QUERY_CONTENT_LENGTH)?
        .parse()
        .ok()
}

struct Response {
    // Close the request before its parent connection.
    request: WinHttpHandle,
    _connection: WinHttpHandle,
    status: u32,
    redirect: Option<String>,
}

fn send_get(session: &WinHttpHandle, url: &str, github_api: bool) -> Result<Response> {
    let (host, port, path) = parse_https_url(url)?;
    let get = wide("GET");
    let api_headers =
        wide("Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n");
    let host_w = wide(&host);
    let path_w = wide(&path);
    let conn_raw = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    ensure!(!conn_raw.is_null(), winhttp_error("连接服务器"));
    let connection = WinHttpHandle(conn_raw);

    let req_raw = unsafe {
        WinHttpOpenRequest(
            connection.0,
            get.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    ensure!(!req_raw.is_null(), winhttp_error("创建请求"));
    let req = WinHttpHandle(req_raw);

    // Enforce host validation on every redirect hop manually.
    let disable_redirects = WINHTTP_DISABLE_REDIRECTS;
    unsafe {
        let configured = WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disable_redirects).cast(),
            size_of::<u32>() as u32,
        );
        ensure!(configured != 0, winhttp_error("禁用自动重定向"));
    }

    let send_api_headers = github_api && host.eq_ignore_ascii_case("api.github.com");
    let (hdr_ptr, hdr_len) = if send_api_headers {
        (api_headers.as_ptr(), (api_headers.len() - 1) as u32)
    } else {
        (std::ptr::null(), 0)
    };
    let sent = unsafe { WinHttpSendRequest(req.0, hdr_ptr, hdr_len, std::ptr::null(), 0, 0, 0) };
    ensure!(sent != 0, winhttp_error("发送请求"));
    let received = unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) };
    ensure!(received != 0, winhttp_error("等待服务器响应"));

    let status = query_status_code(req.0)?;
    let redirect = if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let location =
            query_header_string(req.0, WINHTTP_QUERY_LOCATION).context("重定向缺少目标地址")?;
        Some(if location.starts_with('/') {
            format!("https://{host}{location}")
        } else {
            location
        })
    } else {
        None
    };
    Ok(Response {
        request: req,
        _connection: connection,
        status,
        redirect,
    })
}

fn http_get_stream<F>(
    initial_url: &str,
    github_api: bool,
    receive_timeout_ms: i32,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
    mut on_chunk: F,
) -> Result<u64>
where
    F: FnMut(&[u8], u64, Option<u64>) -> Result<()>,
{
    let session = open_session(receive_timeout_ms)?;
    let mut current_url = initial_url.to_owned();

    for _hop in 0..=MAX_REDIRECTS {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            bail!("下载已取消");
        }
        let response = send_get(&session, &current_url, github_api)?;
        if let Some(location) = response.redirect {
            current_url = location;
            continue;
        }
        let status = response.status;
        let req = &response.request;
        if status == 404 {
            bail!(if github_api {
                "GitHub 仓库暂无已发布的正式版本"
            } else {
                "安装包资源不存在 (HTTP 404)"
            });
        }
        if status == 403 || status == 429 {
            bail!("GitHub API 请求频率受限，请稍后再试 (HTTP {status})");
        }
        ensure!(status == 200, "服务器返回异常状态码 HTTP {status}");

        let content_length = query_content_length(req.0);
        if let Some(total) = content_length {
            ensure!(total <= max_bytes, "下载文件体积超出安全上限");
        }
        let mut buf = vec![0u8; 64 * 1024];
        let mut downloaded = 0u64;
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                bail!("下载已取消");
            }
            let mut read: u32 = 0;
            let ok = unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &raw mut read,
                )
            };
            ensure!(ok != 0, winhttp_error("读取响应数据"));
            if read == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(u64::from(read));
            ensure!(downloaded <= max_bytes, "下载文件体积超出安全上限");
            on_chunk(&buf[..read as usize], downloaded, content_length)?;
        }
        return Ok(downloaded);
    }
    bail!("重定向次数过多")
}

fn http_get_bytes(url: &str, github_api: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    http_get_stream(
        url,
        github_api,
        20_000,
        MAX_METADATA_BYTES,
        None,
        |chunk, _, _| {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )?;
    Ok(out)
}

struct Sha256 {
    alg: BCRYPT_ALG_HANDLE,
    hash: BCRYPT_HASH_HANDLE,
}
impl Sha256 {
    fn new() -> Result<Self> {
        let mut alg: BCRYPT_ALG_HANDLE = std::ptr::null_mut();
        let status = unsafe {
            BCryptOpenAlgorithmProvider(&raw mut alg, BCRYPT_SHA256_ALGORITHM, std::ptr::null(), 0)
        };
        ensure!(status >= 0 && !alg.is_null(), "初始化 SHA-256 失败");
        let mut hash: BCRYPT_HASH_HANDLE = std::ptr::null_mut();
        let status = unsafe {
            BCryptCreateHash(
                alg,
                &raw mut hash,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                0,
                0,
            )
        };
        if status < 0 || hash.is_null() {
            unsafe {
                BCryptCloseAlgorithmProvider(alg, 0);
            }
            bail!("创建 SHA-256 哈希句柄失败");
        }
        Ok(Self { alg, hash })
    }
    fn update(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let status = unsafe { BCryptHashData(self.hash, data.as_ptr(), data.len() as u32, 0) };
        ensure!(status >= 0, "计算 SHA-256 失败");
        Ok(())
    }
    fn finish(self) -> Result<String> {
        let mut digest = [0u8; 32];
        let status =
            unsafe { BCryptFinishHash(self.hash, digest.as_mut_ptr(), digest.len() as u32, 0) };
        ensure!(status >= 0, "完成 SHA-256 计算失败");
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }
}
impl Drop for Sha256 {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.is_null() {
                BCryptDestroyHash(self.hash);
            }
            if !self.alg.is_null() {
                BCryptCloseAlgorithmProvider(self.alg, 0);
            }
        }
    }
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new()?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n])?;
    }
    hasher.finish()
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published_at: String,
    pub html_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateState {
    pub status: String,
    pub current_version: String,
    pub release: Option<ReleaseInfo>,
    pub downloaded: u64,
    pub total: u64,
    pub speed_bps: u64,
    pub file_path: Option<String>,
    pub sha256: Option<String>,
    pub verified: bool,
    pub error: Option<String>,
    pub checked_at: Option<i64>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            status: "idle".into(),
            current_version: env!("CARGO_PKG_VERSION").into(),
            release: None,
            downloaded: 0,
            total: 0,
            speed_bps: 0,
            file_path: None,
            sha256: None,
            verified: false,
            error: None,
            checked_at: None,
        }
    }
}

impl UpdateState {
    fn finish_check(&mut self, result: Result<ReleaseInfo>, updates_dir: &Path) {
        self.checked_at = Some(chrono::Utc::now().timestamp_millis());
        let release = match result {
            Ok(release) => release,
            Err(e) => {
                // A failed refresh must leave a previously found upgrade usable.
                self.status = if self.file_path.is_some() {
                    "downloaded"
                } else if self.release.is_some() {
                    "available"
                } else {
                    "error"
                }
                .into();
                self.error = Some(e.to_string());
                return;
            }
        };
        self.error = None;
        let newer = is_newer(&release.version, &self.current_version);
        let path = updates_dir.join(&release.asset_name);
        // The release-page fallback has no Content-Length for the installer.
        let asset_size = if release.asset_size > 0 {
            release.asset_size
        } else {
            self.downloaded
        };
        if newer
            && self.verified
            && self.release.as_ref().is_some_and(|previous| {
                previous.version == release.version && previous.asset_url == release.asset_url
            })
            && asset_size > 0
            && self.file_path.as_deref() == Some(path.to_string_lossy().as_ref())
            && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == asset_size)
        {
            self.status = "downloaded".into();
        } else {
            self.status = if newer { "available" } else { "up_to_date" }.into();
            self.downloaded = 0;
            self.total = 0;
            self.speed_bps = 0;
            self.file_path = None;
            self.sha256 = None;
            self.verified = false;
        }
        self.release = newer.then_some(release);
    }
}

fn latest_release() -> Result<ReleaseInfo> {
    let body = match http_get_bytes(LATEST_API_URL, true) {
        Ok(body) => body,
        // Public API quotas are shared by clients behind the same proxy.
        Err(api_error) => {
            return latest_from_page()
                .map_err(|page_error| anyhow!("{api_error} · 备用发布页检查失败 · {page_error}"));
        }
    };
    let json: Value = serde_json::from_slice(&body).context("解析 GitHub Release 信息失败")?;
    parse_release(&json)
}

fn latest_from_page() -> Result<ReleaseInfo> {
    let session = open_session(15_000)?;
    let response = send_get(&session, &format!("{RELEASES_PAGE_URL}/latest"), false)?;
    let location = response.redirect.context("发布页缺少正式版本链接")?;
    release_from_redirect(&location)
}

fn release_from_redirect(location: &str) -> Result<ReleaseInfo> {
    // Accept only this repository's canonical release tag. Never follow a login
    // redirect or use arbitrary redirect content as a download URL.
    let tag = location
        .strip_prefix(&format!("{RELEASES_PAGE_URL}/tag/"))
        .context("发布页链接无效")?;
    let v = parse_version(tag).context("发布页版本号无效")?;
    ensure!(
        tag == format!("v{}.{}.{}", v.major, v.minor, v.patch),
        "发布页缺少正式版本号"
    );
    let mut release = parse_release(&serde_json::json!({"tag_name":tag, "html_url":location}))?;
    // The release workflow publishes these exact filenames for every vX.Y.Z.
    let base = format!("{RELEASES_PAGE_URL}/download/{tag}");
    release.asset_name = format!("FlowLens-Setup-{}-x64.exe", release.version);
    release.asset_url = format!("{base}/{}", release.asset_name);
    release.checksums_url = Some(format!("{base}/SHA256SUMS.txt"));
    Ok(release)
}

fn parse_release(json: &Value) -> Result<ReleaseInfo> {
    let tag = json["tag_name"]
        .as_str()
        .context("发布信息缺少版本号")?
        .trim()
        .to_owned();
    let version = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(&tag)
        .to_owned();
    let parsed = parse_version(&tag).with_context(|| format!("无法解析远端版本号: {tag}"))?;
    ensure!(
        json["draft"] != true && json["prerelease"] != true && !parsed.prerelease,
        "GitHub 返回的版本尚未正式发布"
    );

    let name = json["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&tag)
        .trim()
        .to_owned();
    let notes = json["body"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(4000)
        .collect::<String>();
    let published_at = json["published_at"].as_str().unwrap_or_default().to_owned();
    let html_url = json["html_url"]
        .as_str()
        .filter(|u| u.starts_with(REPO_URL_PREFIX))
        .unwrap_or(RELEASES_PAGE_URL)
        .to_owned();

    let assets = json["assets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();

    let mut preferred: Option<(&str, &str, u64)> = None;
    let mut fallback: Option<(&str, &str, u64)> = None;
    let mut checksums_url: Option<String> = None;

    for asset in assets {
        let Some(aname) = asset["name"].as_str() else {
            continue;
        };
        let Some(url) = asset["browser_download_url"].as_str() else {
            continue;
        };
        if parse_https_url(url).is_err() {
            continue;
        }
        let size = asset["size"].as_u64().unwrap_or_default();
        if aname.eq_ignore_ascii_case("SHA256SUMS.txt") {
            checksums_url = Some(url.to_owned());
            continue;
        }
        if !safe_installer_name(aname) {
            continue;
        }
        let lower = aname.to_ascii_lowercase();
        if lower.contains("setup") && lower.contains("x64") {
            preferred = Some((aname, url, size));
        } else if fallback.is_none() {
            fallback = Some((aname, url, size));
        }
    }

    let (asset_name, asset_url, asset_size) = preferred
        .or(fallback)
        .map(|(n, u, s)| (n.to_owned(), u.to_owned(), s))
        .unwrap_or_default();

    Ok(ReleaseInfo {
        version,
        tag,
        name,
        notes,
        published_at,
        html_url,
        asset_name,
        asset_url,
        asset_size,
        checksums_url,
    })
}

/// Driven by the desktop event loop, including when WebView timers are throttled.
#[derive(Default)]
pub struct UpdateSchedule {
    next: Option<Instant>,
    checked_at: Option<i64>,
    announced: Option<String>,
}

impl UpdateSchedule {
    pub fn set_enabled(&mut self, enabled: bool, now: Instant) {
        if enabled != self.next.is_some() {
            self.next = enabled.then_some(now);
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    pub fn take_due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|due| now >= due) {
            self.next = Some(now + CHECK_INTERVAL);
            return true;
        }
        false
    }

    pub fn observe(&mut self, state: &UpdateState, now: Instant) -> bool {
        // Replayed state, download progress and cancellation share the last check timestamp.
        if state.checked_at == self.checked_at {
            return false;
        }
        self.checked_at = state.checked_at;
        if self.next.is_none() {
            return false;
        }
        if state.error.is_some() {
            self.next = Some(now + RETRY_INTERVAL);
            return false;
        }
        self.next = Some(now + CHECK_INTERVAL);
        if state.status == "available"
            && let Some(release) = &state.release
            && self.announced.as_ref() != Some(&release.version)
        {
            self.announced = Some(release.version.clone());
            return true;
        }
        false
    }
}

pub struct UpdateManager {
    updates_dir: PathBuf,
    state: Arc<Mutex<UpdateState>>,
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    emit: Arc<dyn Fn(UpdateState) + Send + Sync>,
}

impl UpdateManager {
    pub fn new(root_dir: &Path, emit: Arc<dyn Fn(UpdateState) + Send + Sync>) -> Self {
        Self {
            updates_dir: root_dir.join("Updates"),
            state: Arc::new(Mutex::new(UpdateState::default())),
            busy: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
            emit,
        }
    }

    pub fn emit_current(&self) {
        if let Ok(guard) = self.state.lock() {
            (self.emit)(guard.clone());
        }
    }

    pub fn check(&self) {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            self.emit_current();
            return;
        }
        let state = Arc::clone(&self.state);
        let busy = Arc::clone(&self.busy);
        let emit = Arc::clone(&self.emit);
        let updates_dir = self.updates_dir.clone();

        if let Ok(mut guard) = state.lock() {
            guard.status = "checking".into();
            guard.error = None;
            emit(guard.clone());
        }

        let worker = thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                let result = latest_release();
                if let Ok(mut guard) = state.lock() {
                    guard.finish_check(result, &updates_dir);
                    emit(guard.clone());
                }
                busy.store(false, Ordering::SeqCst);
            });
        if let Err(err) = worker {
            self.worker_error(err);
        }
    }

    fn worker_error(&self, err: std::io::Error) {
        self.busy.store(false, Ordering::SeqCst);
        if let Ok(mut state) = self.state.lock() {
            let message = format!("启动更新任务失败 · {err}");
            if state.status == "checking" {
                state.finish_check(Err(anyhow!(message)), &self.updates_dir);
            } else {
                state.status = "error".into();
                state.error = Some(message);
            }
            (self.emit)(state.clone());
        }
    }

    pub fn download(&self) -> Result<()> {
        let release = {
            let guard = self.state.lock().map_err(|_| anyhow!("更新状态锁异常"))?;
            guard.release.clone().context("请先检查更新")?
        };
        ensure!(
            !release.asset_url.is_empty() && safe_installer_name(&release.asset_name),
            "当前发布版本未包含可用的 Windows x64 安装包"
        );
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }
        self.cancel.store(false, Ordering::SeqCst);
        let state = Arc::clone(&self.state);
        let busy = Arc::clone(&self.busy);
        let cancel = Arc::clone(&self.cancel);
        let emit = Arc::clone(&self.emit);
        let updates_dir = self.updates_dir.clone();

        if let Ok(mut guard) = state.lock() {
            guard.status = "downloading".into();
            guard.downloaded = 0;
            guard.total = release.asset_size;
            guard.speed_bps = 0;
            guard.error = None;
            guard.file_path = None;
            guard.sha256 = None;
            guard.verified = false;
            emit(guard.clone());
        }

        let worker = thread::Builder::new()
            .name("update-download".into())
            .spawn(move || {
                let outcome = (|| -> Result<(PathBuf, String, bool)> {
                    fs::create_dir_all(&updates_dir).context("创建更新下载目录失败")?;
                    let expected_sha = if let Some(url) = &release.checksums_url {
                        let sums = http_get_bytes(url, false)
                            .context("获取安装包校验清单失败，请重试或前往 GitHub 发布页")?;
                        let text = std::str::from_utf8(&sums).context("安装包校验清单无效")?;
                        Some(
                            parse_sha256sums(text, &release.asset_name)
                                .context("校验清单缺少该安装包")?,
                        )
                    } else {
                        None
                    };

                    let final_path = updates_dir.join(&release.asset_name);
                    if let Some(expected) = &expected_sha
                        && final_path.is_file()
                        && let Ok(existing_hash) = sha256_file(&final_path)
                        && existing_hash == *expected
                    {
                        return Ok((final_path, existing_hash, true));
                    }

                    let part_path = updates_dir.join(format!("{}.part", release.asset_name));
                    let _ = fs::remove_file(&part_path);
                    let mut file = File::create(&part_path).context("创建安装包临时文件失败")?;
                    let mut hasher = Sha256::new()?;
                    let started = Instant::now();
                    let mut last_emit = Instant::now() - Duration::from_secs(1);

                    let download_res = http_get_stream(
                        &release.asset_url,
                        false,
                        60_000,
                        MAX_INSTALLER_BYTES,
                        Some(&cancel),
                        |chunk, downloaded, content_len| {
                            file.write_all(chunk).context("写入安装包数据失败")?;
                            hasher.update(chunk)?;
                            let elapsed = started.elapsed().as_secs_f64().max(0.05);
                            let speed = (downloaded as f64 / elapsed) as u64;
                            let total = content_len.unwrap_or(release.asset_size);
                            if last_emit.elapsed() >= Duration::from_millis(120)
                                || (total > 0 && downloaded >= total)
                            {
                                last_emit = Instant::now();
                                if let Ok(mut guard) = state.lock() {
                                    guard.downloaded = downloaded;
                                    guard.total = total;
                                    guard.speed_bps = speed;
                                    emit(guard.clone());
                                }
                            }
                            Ok(())
                        },
                    );

                    drop(file);
                    if let Err(err) = download_res {
                        let _ = fs::remove_file(&part_path);
                        return Err(err);
                    }

                    let actual_sha = hasher.finish()?;
                    let verified = if let Some(expected) = &expected_sha {
                        if actual_sha != *expected {
                            let _ = fs::remove_file(&part_path);
                            bail!("安装包 SHA-256 校验失败，已自动清理损坏文件");
                        }
                        true
                    } else {
                        false
                    };

                    if final_path.exists() {
                        let _ = fs::remove_file(&final_path);
                    }
                    fs::rename(&part_path, &final_path).context("保存安装包文件失败")?;
                    Ok((final_path, actual_sha, verified))
                })();

                if let Ok(mut guard) = state.lock() {
                    match outcome {
                        Ok((path, hash, verified)) => {
                            let final_len =
                                fs::metadata(&path).map_or(guard.downloaded, |m| m.len());
                            guard.status = "downloaded".into();
                            guard.downloaded = final_len;
                            guard.total = final_len;
                            guard.speed_bps = 0;
                            guard.file_path = Some(path.to_string_lossy().into_owned());
                            guard.sha256 = Some(hash);
                            guard.verified = verified;
                            guard.error = None;
                        }
                        Err(err) => {
                            let cancelled = cancel.load(Ordering::Relaxed);
                            guard.status = if cancelled { "available" } else { "error" }.into();
                            guard.speed_bps = 0;
                            guard.error = (!cancelled).then(|| err.to_string());
                        }
                    }
                    emit(guard.clone());
                }
                busy.store(false, Ordering::SeqCst);
            });
        if let Err(err) = worker {
            self.worker_error(err);
        }
        Ok(())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn validated_downloaded_path(&self) -> Result<PathBuf> {
        let guard = self.state.lock().map_err(|_| anyhow!("更新状态锁异常"))?;
        ensure!(guard.status == "downloaded", "安装包尚未下载完成");
        let path_str = guard.file_path.as_deref().context("缺少安装包路径")?;
        let path = PathBuf::from(path_str);
        ensure!(
            path.parent() == Some(self.updates_dir.as_path())
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(safe_installer_name)
                && path.is_file(),
            "安装包路径校验失败，请重新下载"
        );
        Ok(path)
    }

    pub fn install(&self) -> Result<()> {
        let path = self.validated_downloaded_path()?;
        let exe = HSTRING::from(path.as_path());
        let cwd = HSTRING::from(self.updates_dir.as_path());
        protection::with_com(|| {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC,
                lpVerb: w!("open"),
                lpFile: PCWSTR(exe.as_ptr()),
                lpDirectory: PCWSTR(cwd.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("启动安装程序失败 · {e}"))
        })
        .map_err(anyhow::Error::msg)
    }

    pub fn open_folder(&self) -> Result<()> {
        let path = self.validated_downloaded_path()?;
        let mut arg = OsString::from("/select,\"");
        arg.push(path.as_os_str());
        arg.push("\"");
        let params = HSTRING::from(arg);
        protection::with_com(|| {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: w!("open"),
                lpFile: w!("explorer.exe"),
                lpParameters: PCWSTR(params.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("打开下载目录失败 · {e}"))
        })
        .map_err(anyhow::Error::msg)
    }

    pub fn open_release_page(&self) -> Result<()> {
        let url = self
            .state
            .lock()
            .ok()
            .and_then(|g| g.release.as_ref().map(|r| r.html_url.clone()))
            .filter(|u| u.starts_with(REPO_URL_PREFIX))
            .unwrap_or_else(|| RELEASES_PAGE_URL.to_owned());
        ensure!(url.starts_with(REPO_URL_PREFIX), "无效的发布页地址");
        let target = HSTRING::from(url.as_str());
        protection::with_com(|| {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpVerb: w!("open"),
                lpFile: PCWSTR(target.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("打开 GitHub 页面失败 · {e}"))
        })
        .map_err(anyhow::Error::msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_checks_run_on_enable_daily_and_retry_after_failure() {
        let mut schedule = UpdateSchedule::default();
        let now = Instant::now();
        assert!(!schedule.take_due(now));
        schedule.set_enabled(true, now);
        assert!(schedule.take_due(now));
        schedule.set_enabled(true, now);
        assert!(!schedule.take_due(now));
        let mut state = UpdateState {
            status: "error".into(),
            checked_at: Some(1),
            error: Some("offline".into()),
            ..UpdateState::default()
        };
        assert!(!schedule.observe(&state, now));
        assert!(!schedule.take_due(now + Duration::from_secs(3599)));
        let retry = now + Duration::from_secs(3600);
        assert!(schedule.take_due(retry));
        state.status = "up_to_date".into();
        state.checked_at = Some(2);
        state.error = None;
        assert!(!schedule.observe(&state, retry));
        assert!(!schedule.take_due(retry + Duration::from_secs(86_399)));
        assert!(schedule.take_due(retry + Duration::from_secs(86_400)));
        schedule.set_enabled(false, now);
        assert_eq!(schedule.deadline(), None);
    }

    #[test]
    fn only_new_stable_releases_prompt_once_and_obey_opt_out() {
        let now = Instant::now();
        let mut schedule = UpdateSchedule::default();
        schedule.set_enabled(true, now);
        let mut state = UpdateState {
            current_version: "1.9.0".into(),
            ..UpdateState::default()
        };
        for (id, tag, expected) in [
            (1, "v1.8.0", false),
            (2, "v1.9.0", false),
            (3, "v1.10.0", true),
            (4, "v1.10.0", false),
            (5, "v2.0.0", true),
        ] {
            state.finish_check(
                parse_release(&serde_json::json!({"tag_name":tag})),
                Path::new(""),
            );
            state.checked_at = Some(id);
            assert_eq!(state.release.is_some(), id >= 3);
            assert_eq!(schedule.observe(&state, now), expected);
            assert!(!schedule.observe(&state, now));
        }
        let deadline = schedule.deadline();
        state.status = "error".into();
        state.error = Some("download failed".into());
        assert!(!schedule.observe(&state, now));
        assert_eq!(schedule.deadline(), deadline);
        state.finish_check(Err(anyhow!("offline")), Path::new(""));
        assert_eq!(state.status, "available");
        assert_eq!(state.release.as_ref().unwrap().version, "2.0.0");
        assert!(!schedule.observe(&state, now));
        schedule.set_enabled(false, now);
        state.finish_check(
            parse_release(&serde_json::json!({"tag_name":"v3.0.0"})),
            Path::new(""),
        );
        state.checked_at = Some(6);
        assert!(!schedule.observe(&state, now));
        assert_eq!(schedule.deadline(), None);
    }

    #[test]
    fn draft_and_preview_builds_are_ignored() {
        for metadata in [
            serde_json::json!({"tag_name":"v2.0.0","draft":true}),
            serde_json::json!({"tag_name":"v2.0.0","prerelease":true}),
            serde_json::json!({"tag_name":"v2.0.0-rc.1"}),
            serde_json::json!({"tag_name":"nightly"}),
        ] {
            assert!(parse_release(&metadata).is_err());
        }
    }

    #[test]
    fn rechecking_preserves_a_verified_download_until_a_new_release_arrives() -> Result<()> {
        // Use the existing test executable as a read-only stand-in for a local file.
        let file = std::env::current_exe()?;
        let dir = file.parent().unwrap();
        let mut release =
            release_from_redirect("https://github.com/Sa11os/FlowLens/releases/tag/v1.2.3")?;
        release.asset_name = file.file_name().unwrap().to_string_lossy().into_owned();
        let mut state = UpdateState {
            current_version: "1.0.0".into(),
            status: "checking".into(),
            release: Some(release.clone()),
            downloaded: fs::metadata(&file)?.len(),
            file_path: Some(file.to_string_lossy().into_owned()),
            verified: true,
            ..UpdateState::default()
        };
        state.finish_check(Ok(release), dir);
        assert_eq!(state.status, "downloaded");
        state.finish_check(Err(anyhow!("offline")), dir);
        assert_eq!(state.status, "downloaded");
        assert!(state.verified);
        let next = release_from_redirect("https://github.com/Sa11os/FlowLens/releases/tag/v1.2.4")?;
        state.finish_check(Ok(next), dir);
        assert_eq!(state.status, "available");
        assert!(state.file_path.is_none() && !state.verified);
        Ok(())
    }

    #[test]
    fn fallback_accepts_only_official_stable_release_redirects() {
        let release =
            release_from_redirect("https://github.com/Sa11os/FlowLens/releases/tag/v1.2.3")
                .unwrap();
        assert_eq!(release.version, "1.2.3");
        assert_eq!(
            release.asset_url,
            "https://github.com/Sa11os/FlowLens/releases/download/v1.2.3/FlowLens-Setup-1.2.3-x64.exe"
        );
        assert_eq!(
            release.checksums_url.as_deref(),
            Some("https://github.com/Sa11os/FlowLens/releases/download/v1.2.3/SHA256SUMS.txt")
        );
        for location in [
            "https://github.com/another/FlowLens/releases/tag/v1.2.3",
            "https://github.com/login",
            "https://github.com/Sa11os/FlowLens/releases/tag/v2.0.0-rc.1",
            "https://github.com/Sa11os/FlowLens/releases/tag/v2.0.0+../../file",
        ] {
            assert!(release_from_redirect(location).is_err());
        }
    }

    #[test]
    #[ignore = "reads live GitHub Releases metadata"]
    fn live_release_check() -> Result<()> {
        // Simulate an older client in memory. Only request release metadata.
        let (tx, rx) = std::sync::mpsc::channel();
        let manager = UpdateManager::new(
            Path::new(""),
            Arc::new(move |state| {
                let _ = tx.send(state);
            }),
        );
        manager.state.lock().unwrap().current_version = "0.0.0".into();
        let mut schedule = UpdateSchedule::default();
        let now = Instant::now();
        schedule.set_enabled(true, now);
        assert!(schedule.take_due(now));
        manager.check();
        let start = rx.recv_timeout(Duration::from_secs(1))?;
        assert_eq!(start.status, "checking");
        assert!(!schedule.observe(&start, now));
        let result = rx.recv_timeout(Duration::from_secs(90))?;
        if let Some(error) = &result.error {
            bail!("{error}");
        }
        assert_eq!(result.status, "available");
        assert!(schedule.observe(&result, Instant::now()));
        assert!(!schedule.observe(&result, Instant::now()));
        let release = result.release.unwrap();
        println!("FlowLens {} | {}", release.tag, release.asset_name);
        Ok(())
    }

    #[test]
    fn semver_comparison_handles_v_prefix_and_prerelease() {
        assert!(is_newer("v0.4.1", "0.4.0"));
        assert!(is_newer("0.5.0", "0.4.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(is_newer("0.4.0", "0.4.0-rc.1"));
        assert!(!is_newer("v0.4.0", "0.4.0"));
        assert!(!is_newer("0.3.9", "0.4.0"));
        assert!(!is_newer("0.4.0-rc.1", "0.4.0"));
        assert!(!is_newer("invalid", "0.4.0"));
    }

    #[test]
    fn https_url_validation_restricts_to_github_hosts() {
        let (host, port, path) =
            parse_https_url("https://api.github.com/repos/Sa11os/FlowLens/releases/latest")
                .unwrap();
        assert_eq!(host, "api.github.com");
        assert_eq!(port, 443);
        assert_eq!(path, "/repos/Sa11os/FlowLens/releases/latest");

        let (host2, _, path2) = parse_https_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/123?sig=abc",
        )
        .unwrap();
        assert_eq!(host2, "release-assets.githubusercontent.com");
        assert!(path2.starts_with("/github-production-release-asset/123?sig=abc"));

        assert!(parse_https_url("http://github.com/Sa11os/FlowLens").is_err());
        assert!(parse_https_url("https://evil.example.com/a.exe").is_err());
        assert!(parse_https_url("https://github.com.evil.com/a.exe").is_err());
        assert!(parse_https_url("https://user@github.com/Sa11os/FlowLens").is_err());
    }

    #[test]
    fn sha256sums_and_bcrypt_hash_match_standard_vectors() {
        let empty = Sha256::new().unwrap().finish().unwrap();
        assert_eq!(
            empty,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut h = Sha256::new().unwrap();
        h.update(b"abc").unwrap();
        assert_eq!(
            h.finish().unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  FlowLens-Setup-0.5.0-x64.exe\n\
                    e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *FlowLens-0.5.0-win-x64.zip\n";
        assert_eq!(
            parse_sha256sums(sums, "FlowLens-Setup-0.5.0-x64.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(parse_sha256sums(sums, "other.exe").is_none());
    }

    #[test]
    fn parse_release_selects_x64_setup_and_checksums() {
        let sample = serde_json::json!({
            "tag_name": "v0.5.0",
            "name": "FlowLens v0.5.0",
            "body": "### Added\n- Auto update",
            "published_at": "2026-12-26T00:00:00Z",
            "html_url": "https://github.com/Sa11os/FlowLens/releases/tag/v0.5.0",
            "assets": [
                {
                    "name": "FlowLens-0.5.0-win-x64.zip",
                    "browser_download_url": "https://github.com/Sa11os/FlowLens/releases/download/v0.5.0/FlowLens-0.5.0-win-x64.zip",
                    "size": 3000000
                },
                {
                    "name": "FlowLens-Setup-0.5.0-x64.exe",
                    "browser_download_url": "https://github.com/Sa11os/FlowLens/releases/download/v0.5.0/FlowLens-Setup-0.5.0-x64.exe",
                    "size": 2500000
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/Sa11os/FlowLens/releases/download/v0.5.0/SHA256SUMS.txt",
                    "size": 190
                }
            ]
        });
        let info = parse_release(&sample).unwrap();
        assert_eq!(info.version, "0.5.0");
        assert_eq!(info.asset_name, "FlowLens-Setup-0.5.0-x64.exe");
        assert_eq!(info.asset_size, 2_500_000);
        assert!(info.checksums_url.is_some());
    }
}
