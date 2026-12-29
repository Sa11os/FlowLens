//! Desktop-side AI traffic analysis through any OpenAI-compatible
//! Chat Completions endpoint (OpenAI, DeepSeek, Qwen, Ollama, vLLM, ...).
//!
//! Runs only under the desktop user token, never in the collector service.
//! The API key is sealed with DPAPI (current user) and is never sent back to
//! the UI. Only aggregated statistics of the selected time range
//! (totals, time distribution, app / remote IP ranking, events) are uploaded.
use crate::{
    client::Endpoint,
    geoip::GeoIpManager,
    history::Query,
    monitor::{self, Call},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, LocalFree},
    Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
        WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
        WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    },
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

const CONFIG_FILE: &str = "ai.json";
const ENTROPY: &[u8] = b"FlowLens.AI.v1";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_BYTES: usize = 64 * 1024;
const MAX_TEXT_CHARS: usize = 200_000;
const MAX_RANGE_MS: i64 = 366 * 86_400_000;
const MAX_QUESTION_CHARS: usize = 2000;
const MAX_BUCKET_GROUPS: usize = 48;
const TOP_APPS: usize = 40;
const TOP_HOSTS: usize = 40;
const TOP_EVENTS: usize = 60;
const EMIT_INTERVAL: Duration = Duration::from_millis(150);

type Emit = Arc<dyn Fn(crate::Message) + Send + Sync>;

// ---------------------------------------------------------------------------
// Configuration and DPAPI sealed key
// ---------------------------------------------------------------------------

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct AiConfig {
    url: String,
    model: String,
    /// DPAPI (CurrentUser) sealed API key, base64 encoded.
    key: String,
    /// `None` keeps the provider default (some reasoning models reject it).
    temperature: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Form {
    url: String,
    model: String,
    key: String,
    clear_key: bool,
    temperature: Option<f64>,
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

fn seal(plain: &str) -> Result<String> {
    let input = blob(plain.as_bytes());
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: input/entropy point to live buffers; the output is freed with LocalFree.
    let ok = unsafe {
        CryptProtectData(
            &raw const input,
            std::ptr::null(),
            &raw const entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut out,
        )
    };
    ensure!(ok != 0 && !out.pbData.is_null(), "加密保存 API Key 失败");
    let sealed = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out.pbData.cast());
    }
    Ok(B64.encode(sealed))
}

fn unseal(sealed: &str) -> Result<String> {
    if sealed.is_empty() {
        return Ok(String::new());
    }
    let raw = B64
        .decode(sealed)
        .context("API Key 存储已损坏，请重新填写")?;
    let input = blob(&raw);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: see `seal`.
    let ok = unsafe {
        CryptUnprotectData(
            &raw const input,
            std::ptr::null_mut(),
            &raw const entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut out,
        )
    };
    ensure!(
        ok != 0 && !out.pbData.is_null(),
        "无法解密已保存的 API Key（可能来自其他 Windows 账户），请重新填写"
    );
    let plain = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out.pbData.cast());
    }
    String::from_utf8(plain).context("API Key 存储已损坏，请重新填写")
}

fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••{tail}")
}

fn valid_key(key: &str) -> bool {
    key.len() <= 8192 && !key.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn valid_model(model: &str) -> bool {
    !model.is_empty() && model.chars().count() <= 256 && !model.chars().any(char::is_control)
}

// ---------------------------------------------------------------------------
// Endpoint URL handling
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
struct Target {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

impl Target {
    fn loopback(&self) -> bool {
        let host = self.host.to_ascii_lowercase();
        host == "localhost"
            || host.ends_with(".localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

/// Accepts a base URL (`https://api.openai.com/v1`) or a full endpoint
/// (`.../chat/completions`, `.../models`) and returns the `leaf` endpoint.
fn parse_target(raw: &str, leaf: &str) -> Result<Target> {
    let raw = raw.trim();
    ensure!(
        !raw.is_empty(),
        "请先在「设置与诊断 › AI 分析」中填写 API 地址"
    );
    ensure!(
        raw.len() <= 2048 && !raw.chars().any(|c| c.is_control() || c.is_whitespace()),
        "API 地址无效"
    );
    let (secure, rest) = if let Some(rest) = strip_prefix_ci(raw, "https://") {
        (true, rest)
    } else if let Some(rest) = strip_prefix_ci(raw, "http://") {
        (false, rest)
    } else {
        bail!("API 地址须以 http:// 或 https:// 开头");
    };
    let rest = rest.split('#').next().unwrap_or_default();
    let (authority, tail) = match rest.find(['/', '?']) {
        Some(idx) => rest.split_at(idx),
        None => (rest, ""),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "API 地址无效"
    );
    let default_port = if secure { 443 } else { 80 };
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (host, after) = inner.split_once(']').context("API 地址无效")?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().context("API 地址端口无效")?,
            None if after.is_empty() => default_port,
            None => bail!("API 地址无效"),
        };
        (host.to_owned(), port)
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (
                host.to_owned(),
                port.parse::<u16>().context("API 地址端口无效")?,
            ),
            None => (authority.to_owned(), default_port),
        }
    };
    ensure!(!host.is_empty() && port != 0, "API 地址无效");
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (tail, None),
    };
    let mut path = path.trim_end_matches('/').to_owned();
    for suffix in ["/chat/completions", "/models"] {
        if path.to_ascii_lowercase().ends_with(suffix) {
            path.truncate(path.len() - suffix.len());
            break;
        }
    }
    path.push('/');
    path.push_str(leaf);
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        path.push('?');
        path.push_str(q);
    }
    Ok(Target {
        secure,
        host,
        port,
        path,
    })
}

// ---------------------------------------------------------------------------
// Minimal WinHTTP client
// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Handle(*mut core::ffi::c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn net_error(action: &str) -> anyhow::Error {
    let code = unsafe { GetLastError() };
    let hint = match code {
        12002 => "请求超时，",
        12007 => "无法解析服务器域名，",
        12029 => "无法连接到服务器，",
        12030 => "连接被中断，",
        12037 | 12038 | 12044 | 12045 | 12169 | 12175 => "TLS 证书或安全连接失败，",
        12152 => "服务器响应无效，",
        _ => "",
    };
    anyhow!("{action}（{hint}错误码 {code}）")
}

/// Fields drop in declaration order: request, connection, session.
struct Http {
    req: Handle,
    _conn: Handle,
    _session: Handle,
}

impl Http {
    fn send(
        target: &Target,
        method: &str,
        key: &str,
        body: &[u8],
        receive_timeout_ms: i32,
    ) -> Result<Self> {
        let agent = wide(&format!("FlowLens/{}", env!("CARGO_PKG_VERSION")));
        let open = |access| unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                access,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        let mut raw = if target.loopback() {
            open(WINHTTP_ACCESS_TYPE_NO_PROXY)
        } else {
            open(WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY)
        };
        if raw.is_null() {
            raw = open(WINHTTP_ACCESS_TYPE_DEFAULT_PROXY);
        }
        ensure!(!raw.is_null(), "初始化网络会话失败");
        let session = Handle(raw);
        unsafe {
            let protocols =
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            let _ = WinHttpSetOption(
                session.0,
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                (&raw const protocols).cast(),
                size_of::<u32>() as u32,
            );
            let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 60_000, receive_timeout_ms);
        }
        let host = wide(&target.host);
        let conn = unsafe { WinHttpConnect(session.0, host.as_ptr(), target.port, 0) };
        if conn.is_null() {
            return Err(net_error("无法连接 AI 服务"));
        }
        let conn = Handle(conn);
        let verb = wide(method);
        let path = wide(&target.path);
        let req = unsafe {
            WinHttpOpenRequest(
                conn.0,
                verb.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                if target.secure {
                    WINHTTP_FLAG_SECURE
                } else {
                    0
                },
            )
        };
        if req.is_null() {
            return Err(net_error("创建 AI 请求失败"));
        }
        let req = Handle(req);
        // Never replay the bearer token to a redirect target.
        let disable = WINHTTP_DISABLE_REDIRECTS;
        unsafe {
            let _ = WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const disable).cast(),
                size_of::<u32>() as u32,
            );
        }
        let mut headers = String::from("Accept: application/json, text/event-stream\r\n");
        if !body.is_empty() {
            headers.push_str("Content-Type: application/json\r\n");
        }
        if !key.is_empty() {
            let _ = write!(headers, "Authorization: Bearer {key}\r\n");
        }
        let headers = wide(&headers);
        let sent = unsafe {
            WinHttpSendRequest(
                req.0,
                headers.as_ptr(),
                (headers.len() - 1) as u32,
                if body.is_empty() {
                    std::ptr::null()
                } else {
                    body.as_ptr().cast()
                },
                body.len() as u32,
                body.len() as u32,
                0,
            )
        };
        if sent == 0 {
            return Err(net_error("发送 AI 请求失败，请检查地址、网络或代理"));
        }
        if unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
            return Err(net_error("等待 AI 服务响应失败"));
        }
        Ok(Self {
            req,
            _conn: conn,
            _session: session,
        })
    }

    fn status(&self) -> Result<u32> {
        let mut status: u32 = 0;
        let mut size = size_of::<u32>() as u32;
        let ok = unsafe {
            WinHttpQueryHeaders(
                self.req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut status).cast(),
                &raw mut size,
                std::ptr::null_mut(),
            )
        };
        ensure!(ok != 0, "读取 AI 响应状态失败");
        Ok(status)
    }

    fn read(&self, buf: &mut [u8]) -> Result<usize> {
        let mut read = 0u32;
        let ok = unsafe {
            WinHttpReadData(
                self.req.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &raw mut read,
            )
        };
        if ok == 0 {
            return Err(net_error("读取 AI 响应中断"));
        }
        Ok(read as usize)
    }

    fn read_capped(&self, cap: usize) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = self.read(&mut buf)?;
            if n == 0 || out.len() >= cap {
                break;
            }
            out.extend_from_slice(&buf[..n.min(cap - out.len())]);
        }
        Ok(out)
    }

    /// Maps a non-2xx response into a readable error with the provider's message.
    fn check(&self) -> Result<()> {
        let status = self.status()?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = self.read_capped(MAX_ERROR_BYTES).unwrap_or_default();
        let detail = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| api_error(&v))
            .unwrap_or_else(|| {
                String::from_utf8_lossy(&body)
                    .trim()
                    .chars()
                    .take(300)
                    .collect()
            });
        let hint = match status {
            301 | 302 | 303 | 307 | 308 => "接口发生重定向，请填写最终的 API 地址",
            400 => "请求被拒绝，请检查模型名称与参数",
            401 | 403 => "认证失败，请检查 API Key",
            404 => "接口不存在，请检查 API 地址与模型名称",
            408 | 504 => "AI 服务响应超时",
            413 => "请求过大，请缩短分析时段",
            429 => "请求过于频繁或额度不足",
            500..=599 => "AI 服务内部错误",
            _ => "AI 服务返回异常",
        };
        if detail.is_empty() {
            bail!("{hint}（HTTP {status}）")
        }
        bail!("{hint}（HTTP {status}）· {detail}")
    }
}

fn api_error(v: &Value) -> Option<String> {
    let err = v.get("error")?;
    let text = match err {
        Value::String(s) => s.clone(),
        Value::Object(_) => err["message"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| err.to_string()),
        Value::Null => return None,
        other => other.to_string(),
    };
    Some(text.chars().take(400).collect())
}

fn content_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let joined: String = parts
                .iter()
                .filter_map(|p| p["text"].as_str().or_else(|| p.as_str()))
                .collect();
            (!joined.is_empty()).then_some(joined)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Response parser: SSE stream or a single JSON body
// ---------------------------------------------------------------------------

#[derive(Default)]
struct StreamParser {
    sse: Option<bool>,
    pending: Vec<u8>,
    raw: Vec<u8>,
    text: String,
    chars: usize,
    reasoning: usize,
    usage: Value,
    finish: String,
    done: bool,
}

impl StreamParser {
    fn feed(&mut self, chunk: &[u8]) -> Result<()> {
        match self.sse {
            Some(true) => self.feed_sse(chunk),
            Some(false) => {
                ensure!(
                    self.raw.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                    "AI 响应体积超限"
                );
                self.raw.extend_from_slice(chunk);
                Ok(())
            }
            None => {
                self.raw.extend_from_slice(chunk);
                let Some(start) = self.raw.iter().position(|b| !b.is_ascii_whitespace()) else {
                    return Ok(());
                };
                let head = &self.raw[start..];
                let sse = [&b"data:"[..], b":", b"event:", b"id:", b"retry:"]
                    .iter()
                    .any(|p| head.starts_with(p));
                self.sse = Some(sse);
                if sse {
                    let raw = std::mem::take(&mut self.raw);
                    self.feed_sse(&raw)?;
                }
                Ok(())
            }
        }
    }

    fn feed_sse(&mut self, chunk: &[u8]) -> Result<()> {
        self.pending.extend_from_slice(chunk);
        ensure!(self.pending.len() <= MAX_RESPONSE_BYTES, "AI 响应体积超限");
        while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=pos).collect();
            self.line(&String::from_utf8_lossy(&line))?;
        }
        Ok(())
    }

    fn push(&mut self, text: &str) {
        if self.chars >= MAX_TEXT_CHARS {
            return;
        }
        self.chars += text.chars().count();
        self.text.push_str(text);
    }

    fn line(&mut self, line: &str) -> Result<()> {
        let line = line.trim();
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = data.trim();
        if data.is_empty() {
            return Ok(());
        }
        if data == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        if let Some(err) = api_error(&v) {
            bail!("AI 服务返回错误 · {err}");
        }
        if let Some(choice) = v["choices"].get(0) {
            let delta = &choice["delta"];
            if let Some(text) = content_text(&delta["content"]) {
                self.push(&text);
            }
            for key in ["reasoning_content", "reasoning"] {
                if let Some(r) = delta[key].as_str() {
                    self.reasoning += r.chars().count();
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.finish = reason.to_owned();
            }
        }
        if v["usage"].is_object() {
            self.usage = v["usage"].clone();
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.sse == Some(true) {
            let rest = std::mem::take(&mut self.pending);
            if !rest.is_empty() {
                self.line(&String::from_utf8_lossy(&rest))?;
            }
            return Ok(());
        }
        if self.raw.iter().all(u8::is_ascii_whitespace) {
            bail!("AI 服务返回了空响应");
        }
        let v: Value = serde_json::from_slice(&self.raw).context("无法解析 AI 服务响应")?;
        if let Some(err) = api_error(&v) {
            bail!("AI 服务返回错误 · {err}");
        }
        let choice = &v["choices"][0];
        if let Some(text) = content_text(&choice["message"]["content"]) {
            self.push(&text);
        }
        for key in ["reasoning_content", "reasoning"] {
            if let Some(r) = choice["message"][key].as_str() {
                self.reasoning += r.chars().count();
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            self.finish = reason.to_owned();
        }
        if v["usage"].is_object() {
            self.usage = v["usage"].clone();
        }
        self.done = true;
        Ok(())
    }
}

#[derive(Clone)]
struct Conn {
    url: String,
    model: String,
    key: String,
    temperature: Option<f64>,
}

fn chat(
    conn: &Conn,
    messages: Value,
    stream: bool,
    cancelled: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(&StreamParser),
) -> Result<StreamParser> {
    let target = parse_target(&conn.url, "chat/completions")?;
    let mut body = json!({"model": conn.model, "messages": messages, "stream": stream});
    if let Some(t) = conn.temperature {
        body["temperature"] = json!(t);
    }
    let body = serde_json::to_vec(&body)?;
    let http = Http::send(&target, "POST", &conn.key, &body, 180_000)?;
    http.check()?;
    let mut parser = StreamParser::default();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        if cancelled() {
            bail!("分析已取消");
        }
        let n = http.read(&mut buf)?;
        if n == 0 {
            break;
        }
        parser.feed(&buf[..n])?;
        on_progress(&parser);
        if parser.done {
            break;
        }
    }
    parser.finish()?;
    Ok(parser)
}

fn list_models(conn: &Conn) -> Result<Vec<String>> {
    let target = parse_target(&conn.url, "models")?;
    let http = Http::send(&target, "GET", &conn.key, &[], 30_000)?;
    http.check()?;
    let body = http.read_capped(MAX_RESPONSE_BYTES)?;
    let v: Value = serde_json::from_slice(&body).context("无法解析模型列表")?;
    let list = v["data"]
        .as_array()
        .or_else(|| v["models"].as_array())
        .context("该服务未返回模型列表")?;
    let mut ids: Vec<String> = list
        .iter()
        .filter_map(|m| {
            m["id"]
                .as_str()
                .or_else(|| m["name"].as_str())
                .or_else(|| m.as_str())
        })
        .filter(|id| valid_model(id))
        .map(str::to_owned)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(500);
    Ok(ids)
}

// ---------------------------------------------------------------------------
// Statistics summary (prompt)
// ---------------------------------------------------------------------------

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < UNITS.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.2} {}", UNITS[i])
    }
}

fn fmt_duration(ms: i64) -> String {
    let mins = ms / 60_000;
    let (d, h, m) = (mins / 1440, mins / 60 % 24, mins % 60);
    match (d, h, m) {
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h{m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d{h}h"),
    }
}

fn local(ms: i64, pattern: &str) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format(pattern).to_string())
        .unwrap_or_default()
}

fn num(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
struct Group {
    at: i64,
    end: i64,
    rx: u64,
    tx: u64,
}

fn group_buckets(buckets: &[Value], max: usize) -> Vec<Group> {
    if buckets.is_empty() || max == 0 {
        return Vec::new();
    }
    let size = buckets.len().div_ceil(max);
    buckets
        .chunks(size)
        .map(|chunk| Group {
            at: chunk[0]["at"].as_i64().unwrap_or_default(),
            end: chunk[chunk.len() - 1]["end"].as_i64().unwrap_or_default(),
            rx: chunk.iter().map(|b| num(&b["rx"])).sum(),
            tx: chunk.iter().map(|b| num(&b["tx"])).sum(),
        })
        .collect()
}

#[derive(Deserialize)]
struct RunRequest {
    start_ms: i64,
    end_ms: i64,
    #[serde(default)]
    question: String,
    #[serde(default)]
    lang: String,
    #[serde(default = "yes")]
    hosts: bool,
    #[serde(default = "yes")]
    events: bool,
}
fn yes() -> bool {
    true
}

fn system_prompt(english: bool) -> &'static str {
    if english {
        "You are the network traffic analyst built into FlowLens, a Windows traffic monitor. \
The user provides an aggregated traffic summary of this PC for a selected time range \
(totals, time distribution, app ranking, remote IPs with geolocation and monitoring events). \
Write a well-structured Markdown report in English with these sections:\n\
1. **Overview** - totals, download/upload ratio and capture coverage.\n\
2. **Traffic composition** - main apps and remote destinations; call out dominant items.\n\
3. **Time pattern** - peaks, bursts or unusual timing.\n\
4. **Anomalies & risks** - e.g. unusual upload share, unfamiliar or suspicious processes, \
rare countries/regions, off-hours activity, frequent alerts; give likely causes.\n\
5. **Recommendations** - concrete next steps (e.g. block an app's outbound traffic in FlowLens).\n\
Rules: rely only on the provided data and never invent facts; say so when data is insufficient; \
use human-readable units; be concise. If the user asks a specific question, answer it first."
    } else {
        "你是 FlowLens（Windows 网络流量监控软件）内置的网络流量分析专家。\
用户会提供本机在指定时段内的流量统计摘要（整机收发总量、时间分布、应用排行、远端 IP 及归属地、监测事件）。\
请基于这些数据，用简体中文输出结构清晰的 Markdown 报告，包含：\n\
1. **总体概况**：总量、上下行比例、采集覆盖情况。\n\
2. **流量构成**：主要应用与远端目标，指出占比突出的项目。\n\
3. **时间特征**：峰值时段、突发或异常的时间分布。\n\
4. **异常与风险**：如上传占比异常、陌生或可疑进程、少见国家/地区的连接、非工作时段活动、频繁告警等，并给出可能原因。\n\
5. **建议**：可执行的优化或排查步骤（例如在 FlowLens 中阻止某应用出站）。\n\
要求：只依据提供的数据，不要编造；数据不足时直接说明；数字使用易读单位；结论简洁，避免空话。\
若用户提出了具体问题，请优先回答该问题。"
    }
}

fn build_summary(
    req: &RunRequest,
    usage: &Value,
    hosts: Option<Result<&Value, String>>,
    events: Option<Result<&Value, String>>,
    geo: &dyn Fn(&[&str]) -> std::collections::HashMap<String, crate::geoip::GeoInfo>,
) -> String {
    let span = req.end_ms - req.start_ms;
    let mut s = String::new();
    let offset = Local::now().format("%:z");
    let _ = writeln!(
        s,
        "## Range\n{} ~ {} (local time, UTC{offset}), duration {}",
        local(req.start_ms, "%Y-%m-%d %H:%M"),
        local(req.end_ms, "%Y-%m-%d %H:%M"),
        fmt_duration(span)
    );
    let _ = writeln!(
        s,
        "Generated at {}",
        Local::now().format("%Y-%m-%d %H:%M (%A)")
    );

    let rx = num(&usage["total"]["rx"]);
    let tx = num(&usage["total"]["tx"]);
    let covered = num(&usage["covered_ms"]);
    let app_ms = num(&usage["app_ms"]);
    let _ = writeln!(
        s,
        "\n## Totals (whole machine)\nDownload {} | Upload {} | Total {} | Upload share {:.1}%",
        fmt_bytes(rx),
        fmt_bytes(tx),
        fmt_bytes(rx + tx),
        if rx + tx == 0 {
            0.
        } else {
            tx as f64 * 100. / (rx + tx) as f64
        }
    );
    let _ = writeln!(
        s,
        "Granularity: {} | NIC capture coverage {} | Per-app capture coverage {} | ETW lost events {}",
        usage["granularity"].as_str().unwrap_or("-"),
        fmt_duration(covered as i64),
        fmt_duration(app_ms as i64),
        num(&usage["lost"])
    );

    let buckets = usage["buckets"].as_array().cloned().unwrap_or_default();
    if !buckets.is_empty() {
        let pattern = if span <= 3 * 86_400_000 {
            "%m-%d %H:%M"
        } else {
            "%Y-%m-%d"
        };
        let _ = writeln!(s, "\n## Time distribution (start | download | upload)");
        for g in group_buckets(&buckets, MAX_BUCKET_GROUPS) {
            let _ = writeln!(
                s,
                "{} | {} | {}",
                local(g.at, pattern),
                fmt_bytes(g.rx),
                fmt_bytes(g.tx)
            );
        }
        if let Some(peak) = buckets
            .iter()
            .max_by_key(|b| num(&b["rx"]).saturating_add(num(&b["tx"])))
        {
            let at = peak["at"].as_i64().unwrap_or_default();
            let end = peak["end"].as_i64().unwrap_or_default();
            let secs = ((end - at) / 1000).max(1) as u64;
            let _ = writeln!(
                s,
                "Peak bucket: {} ~ {}, download {} ({}/s avg), upload {} ({}/s avg)",
                local(at, "%Y-%m-%d %H:%M"),
                local(end, "%H:%M"),
                fmt_bytes(num(&peak["rx"])),
                fmt_bytes(num(&peak["rx"]) / secs),
                fmt_bytes(num(&peak["tx"])),
                fmt_bytes(num(&peak["tx"]) / secs)
            );
        }
    }

    let apps = usage["apps"].as_array().cloned().unwrap_or_default();
    let _ = writeln!(
        s,
        "\n## Top apps by total ({} shown, app | download | upload | share)",
        apps.len().min(TOP_APPS)
    );
    if apps.is_empty() {
        let _ = writeln!(s, "(no per-app data)");
    }
    let app_total: u64 = apps
        .iter()
        .map(|a| num(&a["rx"]) + num(&a["tx"]))
        .sum::<u64>()
        .max(1);
    for a in apps.iter().take(TOP_APPS) {
        let (arx, atx) = (num(&a["rx"]), num(&a["tx"]));
        let _ = writeln!(
            s,
            "{} | {} | {} | {:.1}%",
            a["name"].as_str().unwrap_or("?"),
            fmt_bytes(arx),
            fmt_bytes(atx),
            (arx + atx) as f64 * 100. / app_total as f64
        );
    }

    match hosts {
        None => {}
        Some(Err(e)) => {
            let _ = writeln!(s, "\n## Remote IPs\n(unavailable: {e})");
        }
        Some(Ok(data)) => {
            let rows = data["hosts"].as_array().cloned().unwrap_or_default();
            let ips: Vec<&str> = rows
                .iter()
                .take(TOP_HOSTS)
                .filter_map(|r| r["name"].as_str())
                .collect();
            let resolved = geo(&ips);
            let _ = writeln!(
                s,
                "\n## Top remote IPs ({} shown, ip | country | region/city | ISP | download | upload)",
                ips.len()
            );
            if rows.is_empty() {
                let _ = writeln!(s, "(no remote IP data)");
            }
            for r in rows.iter().take(TOP_HOSTS) {
                let ip = r["name"].as_str().unwrap_or("?");
                let info = resolved.get(ip);
                let _ = writeln!(
                    s,
                    "{ip} | {} | {} | {} | {} | {}",
                    info.map_or("-", |g| g.en.as_str()),
                    info.map(|g| g.location_summary(true))
                        .filter(|l| !l.is_empty())
                        .unwrap_or_else(|| "-".into()),
                    info.map(|g| g.isp.as_str())
                        .filter(|l| !l.is_empty())
                        .unwrap_or("-"),
                    fmt_bytes(num(&r["rx"])),
                    fmt_bytes(num(&r["tx"]))
                );
            }
        }
    }

    match events {
        None => {}
        Some(Err(e)) => {
            let _ = writeln!(s, "\n## Monitoring events\n(unavailable: {e})");
        }
        Some(Ok(data)) => {
            let rows = data["events"].as_array().cloned().unwrap_or_default();
            let _ = writeln!(
                s,
                "\n## Monitoring events (newest first, {} shown{})",
                rows.len().min(TOP_EVENTS),
                if data["more"] == true || rows.len() > TOP_EVENTS {
                    ", more omitted"
                } else {
                    ""
                }
            );
            if rows.is_empty() {
                let _ = writeln!(s, "(none)");
            }
            for e in rows.iter().take(TOP_EVENTS) {
                let detail: String = e["detail"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect();
                let _ = writeln!(
                    s,
                    "{} [{}] {} - {} x{}",
                    local(e["at"].as_i64().unwrap_or_default(), "%m-%d %H:%M"),
                    if e["warn"] == true { "warn" } else { "info" },
                    e["title"].as_str().unwrap_or_default(),
                    detail,
                    num(&e["count"]).max(1)
                );
            }
        }
    }

    let question = req.question.trim();
    if !question.is_empty() {
        let _ = writeln!(s, "\n## User question\n{question}");
    }
    s
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

#[derive(Clone, Default, Serialize)]
struct AiState {
    /// idle | collecting | thinking | streaming | done | error | cancelled
    status: String,
    text: String,
    error: String,
    start_ms: i64,
    end_ms: i64,
    model: String,
    question: String,
    started: i64,
    finished: i64,
    reasoning: usize,
    usage: Value,
    finish: String,
}

impl AiState {
    fn active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "collecting" | "thinking" | "streaming"
        )
    }
}

pub struct AiManager {
    dir: PathBuf,
    endpoint: Endpoint,
    geoip: Arc<GeoIpManager>,
    emit: Emit,
    config: Mutex<AiConfig>,
    generation: AtomicU64,
    state: Mutex<AiState>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl AiManager {
    pub fn new(dir: &Path, endpoint: Endpoint, geoip: Arc<GeoIpManager>, emit: Emit) -> Arc<Self> {
        let config = monitor::read::<AiConfig>(&dir.join(CONFIG_FILE)).unwrap_or_default();
        Arc::new(Self {
            dir: dir.to_owned(),
            endpoint,
            geoip,
            emit,
            config: Mutex::new(config),
            generation: AtomicU64::new(0),
            state: Mutex::new(AiState {
                status: "idle".into(),
                ..Default::default()
            }),
        })
    }

    fn publish(&self, event: fn(Value) -> crate::Message, value: &impl Serialize) {
        (self.emit)(event(json!(value)));
    }

    pub fn emit_config(&self) {
        let cfg = self.config.lock().unwrap().clone();
        let key = unseal(&cfg.key);
        self.publish(
            crate::Message::AiConfig,
            &json!({
                "url": cfg.url,
                "model": cfg.model,
                "temperature": cfg.temperature,
                "has_key": key.as_ref().is_ok_and(|k| !k.is_empty()),
                "key_hint": key.as_ref().map(|k| if k.is_empty() { String::new() } else { mask_key(k) }).unwrap_or_default(),
                "key_error": key.err().map(|e| e.to_string()),
                "configured": !cfg.url.trim().is_empty() && !cfg.model.trim().is_empty(),
            }),
        );
    }

    pub fn emit_state(&self) {
        let state = self.state.lock().unwrap().clone();
        self.publish(crate::Message::AiState, &state);
    }

    fn validate_form(form: &Form) -> Result<()> {
        if !form.url.trim().is_empty() {
            parse_target(&form.url, "chat/completions")?;
        }
        ensure!(
            form.model.trim().is_empty() || valid_model(form.model.trim()),
            "模型名称无效"
        );
        ensure!(valid_key(form.key.trim()), "API Key 含有无效字符");
        if let Some(t) = form.temperature {
            ensure!((0.0..=2.0).contains(&t), "温度须在 0 到 2 之间");
        }
        Ok(())
    }

    /// Unsaved form values from the settings page; an empty key reuses the saved one.
    fn form_conn(&self, raw: &str) -> Result<Conn> {
        let form: Form = serde_json::from_str(raw).context("AI 设置参数无效")?;
        Self::validate_form(&form)?;
        let key = if form.clear_key {
            String::new()
        } else if form.key.trim().is_empty() {
            unseal(&self.config.lock().unwrap().key)?
        } else {
            form.key.trim().to_owned()
        };
        Ok(Conn {
            url: form.url.trim().to_owned(),
            model: form.model.trim().to_owned(),
            key,
            temperature: form.temperature,
        })
    }

    fn saved_conn(&self) -> Result<Conn> {
        let cfg = self.config.lock().unwrap().clone();
        ensure!(
            !cfg.url.trim().is_empty() && !cfg.model.trim().is_empty(),
            "请先在「设置与诊断 › AI 分析」中配置 API 地址与模型"
        );
        Ok(Conn {
            url: cfg.url,
            model: cfg.model,
            key: unseal(&cfg.key)?,
            temperature: cfg.temperature,
        })
    }

    pub fn save(&self, raw: &str) -> Result<()> {
        let form: Form = serde_json::from_str(raw).context("AI 设置参数无效")?;
        Self::validate_form(&form)?;
        let mut cfg = self.config.lock().unwrap();
        let mut next = AiConfig {
            url: form.url.trim().to_owned(),
            model: form.model.trim().to_owned(),
            key: cfg.key.clone(),
            temperature: form.temperature,
        };
        if form.clear_key {
            next.key.clear();
        } else if !form.key.trim().is_empty() {
            next.key = seal(form.key.trim())?;
        }
        std::fs::create_dir_all(&self.dir)?;
        monitor::save(&self.dir.join(CONFIG_FILE), &next)?;
        *cfg = next;
        drop(cfg);
        self.emit_config();
        (self.emit)(crate::Message::Toast("AI 设置已保存".into()));
        Ok(())
    }

    pub fn test(self: &Arc<Self>, raw: &str) -> Result<()> {
        let conn = match self.form_conn(raw).and_then(|conn| {
            ensure!(!conn.url.is_empty(), "请填写 API 地址");
            ensure!(!conn.model.is_empty(), "请填写模型名称");
            Ok(conn)
        }) {
            Ok(conn) => conn,
            Err(e) => {
                self.publish(
                    crate::Message::AiTestResult,
                    &json!({"ok": false, "error": format!("{e:#}")}),
                );
                return Ok(());
            }
        };
        let me = Arc::clone(self);
        thread::spawn(move || {
            let started = Instant::now();
            let messages = json!([{"role": "user", "content": "Reply with the single word: OK"}]);
            let result = chat(&conn, messages, false, &|| false, &mut |_| {});
            let ms = started.elapsed().as_millis() as u64;
            let payload = match result {
                Ok(p) => {
                    let reply: String = p.text.trim().chars().take(80).collect();
                    json!({"ok": true, "ms": ms, "reply": reply, "model": conn.model})
                }
                Err(e) => json!({"ok": false, "ms": ms, "error": format!("{e:#}")}),
            };
            me.publish(crate::Message::AiTestResult, &payload);
        });
        Ok(())
    }

    pub fn models(self: &Arc<Self>, raw: &str) -> Result<()> {
        let conn = match self.form_conn(raw).and_then(|conn| {
            ensure!(!conn.url.is_empty(), "请填写 API 地址");
            Ok(conn)
        }) {
            Ok(conn) => conn,
            Err(e) => {
                self.publish(
                    crate::Message::AiModels,
                    &json!({"ok": false, "error": format!("{e:#}")}),
                );
                return Ok(());
            }
        };
        let me = Arc::clone(self);
        thread::spawn(move || {
            let payload = match list_models(&conn) {
                Ok(models) => json!({"ok": true, "models": models}),
                Err(e) => json!({"ok": false, "error": format!("{e:#}")}),
            };
            me.publish(crate::Message::AiModels, &payload);
        });
        Ok(())
    }

    pub fn cancel(&self) {
        let mut st = self.state.lock().unwrap();
        if st.active() {
            self.generation.fetch_add(1, Ordering::SeqCst);
            st.status = "cancelled".into();
            st.finished = now_ms();
        }
        let snapshot = st.clone();
        drop(st);
        self.publish(crate::Message::AiState, &snapshot);
    }

    /// Applies `f` only while generation `id` is still current. Returns false once superseded.
    fn update(&self, id: u64, f: impl FnOnce(&mut AiState)) -> bool {
        let mut st = self.state.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) != id {
            return false;
        }
        f(&mut st);
        let snapshot = st.clone();
        drop(st);
        self.publish(crate::Message::AiState, &snapshot);
        true
    }

    pub fn run(self: &Arc<Self>, raw: &str) -> Result<()> {
        let req: RunRequest = serde_json::from_str(raw).context("分析参数无效")?;
        ensure!(
            req.start_ms > 0 && req.end_ms > req.start_ms,
            "请选择有效的分析时段"
        );
        ensure!(
            req.end_ms - req.start_ms <= MAX_RANGE_MS,
            "分析时段最长 366 天"
        );
        ensure!(
            req.end_ms <= now_ms() + 86_400_000,
            "分析时段不能晚于当前时间"
        );
        ensure!(
            req.question.chars().count() <= MAX_QUESTION_CHARS,
            "问题最多 {MAX_QUESTION_CHARS} 字"
        );
        let conn = self.saved_conn()?;
        let id = {
            let mut st = self.state.lock().unwrap();
            ensure!(!st.active(), "已有分析正在进行，请稍候或先停止");
            let id = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            *st = AiState {
                status: "collecting".into(),
                start_ms: req.start_ms,
                end_ms: req.end_ms,
                model: conn.model.clone(),
                question: req.question.trim().to_owned(),
                started: now_ms(),
                ..Default::default()
            };
            id
        };
        self.emit_state();
        let me = Arc::clone(self);
        thread::Builder::new()
            .name("ai-analysis".into())
            .spawn(move || {
                let result = me.execute(id, &req, &conn);
                me.update(id, |st| {
                    st.finished = now_ms();
                    match result {
                        Ok(p) => {
                            st.status = "done".into();
                            st.text = p.text;
                            st.reasoning = p.reasoning;
                            st.usage = p.usage;
                            st.finish = p.finish;
                        }
                        Err(e) => {
                            st.status = "error".into();
                            st.error = format!("{e:#}");
                        }
                    }
                });
            })?;
        Ok(())
    }

    fn query(&self, req: &RunRequest, kind: &str) -> Result<Value> {
        self.endpoint.request(Call::Query {
            query: Query {
                kind: kind.into(),
                start_ms: req.start_ms,
                end_ms: req.end_ms,
                ..Default::default()
            },
        })
    }

    fn execute(&self, id: u64, req: &RunRequest, conn: &Conn) -> Result<StreamParser> {
        let usage = self.query(req, "").context("读取流量历史失败")?;
        let hosts = req
            .hosts
            .then(|| self.query(req, "hosts").map_err(|e| e.to_string()));
        let events = req
            .events
            .then(|| self.query(req, "events").map_err(|e| e.to_string()));
        let geo = |ips: &[&str]| self.geoip.resolve_many(ips.iter().copied());
        let summary = build_summary(
            req,
            &usage,
            hosts.as_ref().map(|r| r.as_ref().map_err(Clone::clone)),
            events.as_ref().map(|r| r.as_ref().map_err(Clone::clone)),
            &geo,
        );
        let english = req.lang == "en";
        let messages = json!([
            {"role": "system", "content": system_prompt(english)},
            {"role": "user", "content": summary},
        ]);
        if !self.update(id, |st| st.status = "thinking".into()) {
            bail!("分析已取消");
        }
        let mut last = Instant::now() - EMIT_INTERVAL;
        let cancelled = || self.generation.load(Ordering::SeqCst) != id;
        chat(conn, messages, true, &cancelled, &mut |p| {
            if last.elapsed() < EMIT_INTERVAL {
                return;
            }
            last = Instant::now();
            self.update(id, |st| {
                st.status = if p.text.is_empty() {
                    "thinking"
                } else {
                    "streaming"
                }
                .into();
                st.text.clone_from(&p.text);
                st.reasoning = p.reasoning;
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_accepts_base_and_full_endpoints() {
        let t = parse_target("https://api.openai.com/v1", "chat/completions").unwrap();
        assert_eq!(
            t,
            Target {
                secure: true,
                host: "api.openai.com".into(),
                port: 443,
                path: "/v1/chat/completions".into()
            }
        );
        let t = parse_target("https://api.deepseek.com/", "chat/completions").unwrap();
        assert_eq!(t.path, "/chat/completions");
        let t = parse_target("http://127.0.0.1:11434/v1/chat/completions", "models").unwrap();
        assert_eq!(
            (t.secure, t.port, t.path.as_str()),
            (false, 11434, "/v1/models")
        );
        assert!(t.loopback());
        let t = parse_target(
            "https://x.openai.azure.com/openai/deployments/d?api-version=2024-06-01",
            "chat/completions",
        )
        .unwrap();
        assert_eq!(
            t.path,
            "/openai/deployments/d/chat/completions?api-version=2024-06-01"
        );
        let t = parse_target("http://[::1]:8000/v1", "models").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 8000));
        assert!(t.loopback());
        assert!(parse_target("ftp://a", "models").is_err());
        assert!(parse_target("https://user@host/v1", "models").is_err());
        assert!(parse_target("https://host:0/v1", "models").is_err());
        assert!(parse_target("https://ho st/v1", "models").is_err());
        assert!(parse_target("", "models").is_err());
    }

    #[test]
    fn parses_sse_stream_split_across_chunks() {
        let mut p = StreamParser::default();
        let body = concat!(
            ": keep-alive\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"abc\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"，世界\"},\"finish_reason\":\"stop\"}],\"usage\":{\"total_tokens\":9}}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes();
        for chunk in body.chunks(7) {
            p.feed(chunk).unwrap();
        }
        p.finish().unwrap();
        assert_eq!(p.text, "你好，世界");
        assert_eq!(p.reasoning, 3);
        assert_eq!(p.finish, "stop");
        assert_eq!(p.usage["total_tokens"], 9);
        assert!(p.done);
    }

    #[test]
    fn parses_plain_json_and_errors() {
        let mut p = StreamParser::default();
        p.feed(br#"  {"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}]}"#)
            .unwrap();
        p.finish().unwrap();
        assert_eq!(p.text, "OK");

        let mut p = StreamParser::default();
        p.feed(br#"{"error":{"message":"bad key"}}"#).unwrap();
        assert!(p.finish().unwrap_err().to_string().contains("bad key"));

        let mut p = StreamParser::default();
        let err = p
            .feed(b"data: {\"error\":{\"message\":\"quota\"}}\n")
            .unwrap_err();
        assert!(err.to_string().contains("quota"));
    }

    #[test]
    fn groups_buckets_and_formats() {
        let buckets: Vec<Value> = (0..100)
            .map(|i| json!({"at": i * 60_000, "end": (i + 1) * 60_000, "rx": 10, "tx": 1}))
            .collect();
        let groups = group_buckets(&buckets, 48);
        assert!(groups.len() <= 48);
        assert_eq!(groups.iter().map(|g| g.rx).sum::<u64>(), 1000);
        assert_eq!(groups[0].at, 0);
        assert_eq!(groups.last().unwrap().end, 6_000_000);
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1.50 KiB");
        assert_eq!(fmt_duration(30 * 60_000), "30m");
        assert_eq!(fmt_duration(86_400_000 * 7), "7d");
        assert_eq!(mask_key("sk-1234567890abcd"), "sk-••••abcd");
    }

    #[test]
    fn summary_contains_sections() {
        let req = RunRequest {
            start_ms: 1_700_000_000_000,
            end_ms: 1_700_003_600_000,
            question: "谁在上传？".into(),
            lang: "zh".into(),
            hosts: true,
            events: true,
        };
        let usage = json!({
            "total": {"rx": 2048, "tx": 1024}, "granularity": "minute", "covered_ms": 3_600_000,
            "app_ms": 3_600_000, "lost": 0,
            "buckets": [{"at": 1_700_000_000_000i64, "end": 1_700_000_060_000i64, "rx": 2048, "tx": 1024}],
            "apps": [{"name": "chrome.exe", "rx": 2048, "tx": 1024}]
        });
        let hosts = json!({"hosts": [{"name": "1.1.1.1", "rx": 10, "tx": 5}]});
        let events = json!({"events": [{"at": 1_700_000_000_000i64, "title": "新应用联网", "detail": "a.exe", "warn": false, "count": 1}]});
        let geo = |_: &[&str]| std::collections::HashMap::new();
        let s = build_summary(&req, &usage, Some(Ok(&hosts)), Some(Ok(&events)), &geo);
        for needle in [
            "## Totals",
            "chrome.exe",
            "1.1.1.1",
            "新应用联网",
            "谁在上传？",
            "Upload share 33.3%",
        ] {
            assert!(s.contains(needle), "{needle} missing in {s}");
        }
    }

    #[test]
    fn dpapi_roundtrip() {
        let sealed = seal("sk-test-key").unwrap();
        assert_ne!(sealed, "sk-test-key");
        assert_eq!(unseal(&sealed).unwrap(), "sk-test-key");
        assert_eq!(unseal("").unwrap(), "");
    }
}
