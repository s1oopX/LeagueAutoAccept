use crate::win32;
use base64::Engine;
use schannel::schannel_cred::{Direction, SchannelCred};
use schannel::tls_stream::{Builder as TlsBuilder, TlsStream};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

pub const READY_CHECK: &str = "/lol-matchmaking/v1/ready-check";
pub const ACCEPT: &str = "/lol-matchmaking/v1/ready-check/accept";

pub const POLL_ON: Duration = Duration::from_millis(300);
pub const REQ_TIMEOUT: Duration = Duration::from_millis(1500);

const LOG_HEAD_BYTES: usize = 120_000;
const LOG_SCAN_FILES: usize = 5;
const DIRS_TTL: Duration = Duration::from_secs(30);

pub const SUBSCRIPTION: &str = "[5, \"OnJsonApiEvent\"]";
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
pub const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;
const MAX_HTTP_BODY: usize = 4 * 1024 * 1024;
const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

type DirCache = Option<(Vec<PathBuf>, Instant)>;

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(
        hAlgorithm: *mut std::ffi::c_void,
        pbBuffer: *mut u8,
        cbBuffer: u32,
        dwFlags: u32,
    ) -> i32;
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    unsafe {
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG = 0x00000002
        let status = BCryptGenRandom(std::ptr::null_mut(), out.as_mut_ptr(), N as u32, 2);
        if status != 0 {
            let seed = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64;
            for (i, b) in out.iter_mut().enumerate() {
                *b = ((seed >> ((i % 8) * 8)) ^ (i as u64 * 0x9E37)) as u8;
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creds {
    pub port: u16,
    pub token: String,
}

#[derive(Debug)]
pub enum LcuError {
    Unauthorized,
    Transport(io::Error),
    Protocol(String),
}

impl From<io::Error> for LcuError {
    fn from(e: io::Error) -> Self {
        Self::Transport(e)
    }
}

impl LcuError {
    pub fn is_timeout(&self) -> bool {
        matches!(
            self,
            LcuError::Transport(e)
                if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock
        )
    }

    pub fn is_refused(&self) -> bool {
        matches!(
            self,
            LcuError::Transport(e) if e.kind() == io::ErrorKind::ConnectionRefused
        )
    }
}

// ---------------------------------------------------------------- 凭据提取

pub fn extract_creds_from_text(text: &str) -> Option<Creds> {
    let port = text
        .match_indices("--app-port=")
        .find_map(|(idx, pfx)| {
            let rest = &text[idx + pfx.len()..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u16>().ok().filter(|&p| p > 0)
        })?;

    let token = text
        .match_indices("--remoting-auth-token=")
        .find_map(|(idx, pfx)| {
            let rest = &text[idx + pfx.len()..];
            let tok: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if tok.is_empty() {
                None
            } else {
                Some(tok)
            }
        })?;

    Some(Creds { port, token })
}

pub fn creds_from_lockfile(root: &Path) -> Option<Creds> {
    for rel in ["lockfile", "LeagueClient\\lockfile"] {
        let p = root.join(rel);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let parts: Vec<&str> = raw.trim().split(':').collect();
        if parts.len() >= 4 {
            if let Ok(port) = parts[2].parse::<u16>() {
                if port > 0 && !parts[3].is_empty() {
                    return Some(Creds {
                        port,
                        token: parts[3].to_string(),
                    });
                }
            }
        }
    }
    None
}

fn collect_logs_in_dir(dir: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    if let Ok(mtime) = meta.modified() {
                        out.push((mtime, path));
                    }
                }
            }
        }
    }
}

pub fn client_logs(root: &Path) -> Vec<PathBuf> {
    let mut stamped = Vec::new();
    for sub in ["LeagueClient", ".", "Logs", "Logs\\LeagueClient Logs"] {
        collect_logs_in_dir(&root.join(sub), &mut stamped);
    }
    stamped.sort_by_key(|a| Reverse(a.0));
    stamped.into_iter().map(|(_, p)| p).collect()
}

pub fn creds_from_logs(root: &Path) -> Option<Creds> {
    for path in client_logs(root).into_iter().take(LOG_SCAN_FILES) {
        let Ok(mut f) = File::open(&path) else {
            continue;
        };
        let mut buf = vec![0u8; LOG_HEAD_BYTES];
        let mut total = 0usize;
        while total < LOG_HEAD_BYTES {
            match f.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(_) => break,
            }
        }
        if total == 0 {
            continue;
        }
        let head = String::from_utf8_lossy(&buf[..total]);
        if let Some(c) = extract_creds_from_text(&head) {
            return Some(c);
        }
    }
    None
}

static DIRS_CACHE: OnceLock<Mutex<DirCache>> = OnceLock::new();

pub fn install_dirs() -> Vec<PathBuf> {
    let cache = DIRS_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((dirs, ts)) = &*guard {
            if ts.elapsed() < DIRS_TTL {
                return dirs.clone();
            }
        }
    }

    let mut out = Vec::new();
    let mut seen = Vec::<String>::new();
    let mut candidates = win32::reg_lol_install_paths();
    candidates.push(PathBuf::from(r"C:\Riot Games\League of Legends"));
    candidates.push(PathBuf::from(r"D:\Riot Games\League of Legends"));

    for p in candidates {
        if p.is_dir() {
            let key = p.to_string_lossy().to_lowercase();
            if !seen.contains(&key) {
                seen.push(key);
                out.push(p);
            }
        }
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((out.clone(), Instant::now()));
    }
    out
}

pub fn discover() -> Option<Creds> {
    let procs = win32::find_processes(&["leagueclientux.exe", "leagueclient.exe"]);
    if procs.is_empty() {
        return None;
    }

    // 1. 优先直接从 LeagueClientUx 内存命令行提取，0 磁盘 IO
    for (name, pid) in &procs {
        if name == "leagueclientux.exe" {
            if let Some(cmd) = win32::get_process_cmdline(*pid) {
                if let Some(c) = extract_creds_from_text(&cmd) {
                    return Some(c);
                }
            }
        }
    }

    // 2. 从进程实际目录查找 lockfile / 日志
    let mut roots = Vec::new();
    for (_, pid) in &procs {
        if let Some(exe_path) = win32::get_process_path(*pid) {
            if let Some(dir) = exe_path.parent() {
                roots.push(dir.to_path_buf());
                if let Some(parent) = dir.parent() {
                    roots.push(parent.to_path_buf());
                }
            }
        }
    }
    for r in roots {
        if r.is_dir() {
            if let Some(c) = creds_from_lockfile(&r).or_else(|| creds_from_logs(&r)) {
                return Some(c);
            }
        }
    }

    // 3. 注册表及常见安装路径兜底
    for root in install_dirs() {
        if let Some(c) = creds_from_lockfile(&root).or_else(|| creds_from_logs(&root)) {
            return Some(c);
        }
    }
    None
}

// ---------------------------------------------------------------- TLS + HTTP Keep-Alive

fn connect_tls(port: u16, timeout: Duration) -> Result<TlsStream<TcpStream>, LcuError> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let tcp = TcpStream::connect_timeout(&addr, timeout)?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let cred = SchannelCred::builder().acquire(Direction::Outbound)?;
    let mut builder = TlsBuilder::new();
    builder.domain("127.0.0.1");
    builder.verify_callback(|_| Ok(()));
    builder.connect(cred, tcp).map_err(|e| match e {
        schannel::tls_stream::HandshakeError::Failure(io_err) => LcuError::Transport(io_err),
        schannel::tls_stream::HandshakeError::Interrupted(_) => LcuError::Transport(
            io::Error::new(io::ErrorKind::TimedOut, "TLS handshake interrupted"),
        ),
    })
}

fn basic_auth(token: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("riot:{token}"))
}

pub fn decode_json(body: &[u8]) -> Option<Value> {
    if body.is_empty() {
        return None;
    }
    serde_json::from_slice(body).ok()
}

pub trait HttpTransport {
    fn request(
        &mut self,
        creds: &Creds,
        method: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<(u16, Option<Value>), LcuError>;
    fn close(&mut self);
}

pub struct LcuClient {
    conn: Option<TlsStream<TcpStream>>,
    creds: Option<Creds>,
    buf: Vec<u8>,
    on_socket_change: Option<Box<dyn Fn(Option<TcpStream>) + Send>>,
}

impl Default for LcuClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LcuClient {
    pub fn new() -> Self {
        Self {
            conn: None,
            creds: None,
            buf: Vec::with_capacity(4096),
            on_socket_change: None,
        }
    }

    pub fn set_socket_hook(&mut self, hook: impl Fn(Option<TcpStream>) + Send + 'static) {
        self.on_socket_change = Some(Box::new(hook));
    }

    fn ensure_connected(&mut self, creds: &Creds) -> Result<(), LcuError> {
        if self.conn.is_none() || self.creds.as_ref() != Some(creds) {
            self.close();
            let tls = connect_tls(creds.port, Duration::from_secs(2))?;
            if let Some(hook) = &self.on_socket_change {
                hook(tls.get_ref().try_clone().ok());
            }
            self.conn = Some(tls);
            self.creds = Some(creds.clone());
            self.buf.clear();
        }
        Ok(())
    }

    fn send_once(
        &mut self,
        creds: &Creds,
        method: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<(u16, Option<Value>), LcuError> {
        self.ensure_connected(creds)?;
        let stream = self.conn.as_mut().unwrap();
        stream.get_ref().set_read_timeout(Some(timeout))?;
        stream.get_ref().set_write_timeout(Some(timeout))?;

        let auth = basic_auth(&creds.token);
        let req = format!(
            "{method} {path} HTTP/1.1\r\n\
             Host: 127.0.0.1:{}\r\n\
             Authorization: Basic {auth}\r\n\
             Accept: application/json\r\n\
             Connection: keep-alive\r\n\
             Content-Length: 0\r\n\r\n",
            creds.port
        );
        stream.write_all(req.as_bytes())?;
        stream.flush()?;

        // 读取响应头
        let hdr_end = loop {
            if let Some(pos) = find_subslice(&self.buf, b"\r\n\r\n") {
                break pos;
            }
            if self.buf.len() > MAX_HEADER {
                return Err(LcuError::Protocol("HTTP 响应头过大".into()));
            }
            let mut tmp = [0u8; 4096];
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "HTTP 连接已关闭",
                )));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        };

        let head_bytes = self.buf[..hdr_end].to_vec();
        self.buf.drain(..hdr_end + 4);

        let head_str = String::from_utf8_lossy(&head_bytes);
        let mut lines = head_str.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| LcuError::Protocol("无效 HTTP 状态行".into()))?;

        let mut content_len: Option<usize> = None;
        let mut chunked = false;
        let is_http10 = status_line.starts_with("HTTP/1.0");
        let mut conn_close = is_http10;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let k_low = k.trim().to_ascii_lowercase();
                let v_trim = v.trim();
                if k_low == "content-length" {
                    content_len = v_trim.parse::<usize>().ok();
                } else if k_low == "transfer-encoding"
                    && v_trim.to_ascii_lowercase().contains("chunked")
                {
                    chunked = true;
                } else if k_low == "connection" {
                    if v_trim.eq_ignore_ascii_case("close") {
                        conn_close = true;
                    } else if is_http10 && v_trim.eq_ignore_ascii_case("keep-alive") {
                        conn_close = false;
                    }
                }
            }
        }

        let body = if (100..200).contains(&status) || status == 204 || status == 304 {
            Vec::new()
        } else if chunked {
            read_chunked_body(stream, &mut self.buf)?
        } else if let Some(len) = content_len {
            if len > MAX_HTTP_BODY {
                return Err(LcuError::Protocol(format!("HTTP 响应体过大 ({len})")));
            }
            while self.buf.len() < len {
                let mut tmp = [0u8; 4096];
                let n = stream.read(&mut tmp)?;
                if n == 0 {
                    return Err(LcuError::Transport(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "HTTP 响应体中断",
                    )));
                }
                self.buf.extend_from_slice(&tmp[..n]);
            }
            self.buf.drain(..len).collect()
        } else if conn_close {
            // 仅在显式 Connection: close 或 HTTP/1.0 无长度头时读至 EOF；Keep-Alive 无长度头视为空体立即返回
            loop {
                if self.buf.len() > MAX_HTTP_BODY {
                    return Err(LcuError::Protocol("HTTP 无定长响应体超过上限".into()));
                }
                let mut tmp = [0u8; 4096];
                let n = stream.read(&mut tmp)?;
                if n == 0 {
                    break;
                }
                self.buf.extend_from_slice(&tmp[..n]);
            }
            std::mem::take(&mut self.buf)
        } else {
            Vec::new()
        };

        if conn_close {
            self.close();
        }
        Ok((status, decode_json(&body)))
    }
}

pub fn execute_with_retry_policy<F>(
    method: &str,
    mut send_once: F,
    mut on_drop: impl FnMut(),
) -> Result<(u16, Option<Value>), LcuError>
where
    F: FnMut() -> Result<(u16, Option<Value>), LcuError>,
{
    let attempts = if method == "GET" { 2 } else { 1 };
    for attempt in 0..attempts {
        match send_once() {
            Ok(res) => return Ok(res),
            Err(err) => {
                on_drop();
                if attempt + 1 == attempts {
                    return Err(err);
                }
            }
        }
    }
    unreachable!()
}

impl HttpTransport for LcuClient {
    fn request(
        &mut self,
        creds: &Creds,
        method: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<(u16, Option<Value>), LcuError> {
        let attempts = if method == "GET" { 2 } else { 1 };
        for attempt in 0..attempts {
            match self.send_once(creds, method, path, timeout) {
                Ok(res) => return Ok(res),
                Err(err) => {
                    self.close();
                    if attempt + 1 == attempts {
                        return Err(err);
                    }
                }
            }
        }
        unreachable!()
    }

    fn close(&mut self) {
        self.conn = None;
        self.creds = None;
        self.buf.clear();
        if let Some(hook) = &self.on_socket_change {
            hook(None);
        }
    }
}

fn read_chunked_body<R: Read>(stream: &mut R, buf: &mut Vec<u8>) -> Result<Vec<u8>, LcuError> {
    let mut out = Vec::new();
    loop {
        let line_end = loop {
            if let Some(pos) = find_subslice(buf, b"\r\n") {
                break pos;
            }
            if buf.len() > MAX_HEADER {
                return Err(LcuError::Protocol("chunk 行头过大".into()));
            }
            let mut tmp = [0u8; 4096];
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "chunked 流提前结束",
                )));
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let size_str = String::from_utf8_lossy(&buf[..line_end])
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        buf.drain(..line_end + 2);
        let chunk_sz = usize::from_str_radix(&size_str, 16)
            .map_err(|_| LcuError::Protocol("无效 chunk 长度".into()))?;
        if chunk_sz == 0 {
            // 正确消费 chunked 结尾（空行 `\r\n` 或带 Trailer 头的 `...\r\n\r\n`），防止残留污染下次复用
            loop {
                if buf.starts_with(b"\r\n") {
                    buf.drain(..2);
                    break;
                }
                if let Some(pos) = find_subslice(buf, b"\r\n\r\n") {
                    buf.drain(..pos + 4);
                    break;
                }
                if buf.len() > MAX_HEADER {
                    return Err(LcuError::Protocol("chunked trailer 过大".into()));
                }
                let mut tmp = [0u8; 256];
                let n = stream.read(&mut tmp)?;
                if n == 0 {
                    buf.clear();
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            break;
        }
        if out.len().saturating_add(chunk_sz) > MAX_HTTP_BODY {
            return Err(LcuError::Protocol("chunked 响应体超过上限".into()));
        }
        while buf.len() < chunk_sz + 2 {
            let mut tmp = [0u8; 4096];
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "chunk 数据中断",
                )));
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        out.extend_from_slice(&buf[..chunk_sz]);
        buf.drain(..chunk_sz + 2);
    }
    Ok(out)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------- WebSocket

pub fn read_frame<R: Read>(sock: &mut R, inbox: &mut Vec<u8>) -> Result<(bool, u8, Vec<u8>), LcuError> {
    let mut scratch = [0u8; 16384];
    while inbox.len() < 2 {
        let n = sock.read(&mut scratch)?;
        if n == 0 {
            return Err(LcuError::Transport(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "ws 已断开",
            )));
        }
        inbox.extend_from_slice(&scratch[..n]);
    }
    let b1 = inbox[0];
    let b2 = inbox[1];
    let fin = (b1 & 0x80) != 0;
    let op = b1 & 0x0F;
    let mut ln = (b2 & 0x7F) as usize;
    let mut off = 2usize;

    if ln == 126 {
        while inbox.len() < 4 {
            let n = sock.read(&mut scratch)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "ws 已断开",
                )));
            }
            inbox.extend_from_slice(&scratch[..n]);
        }
        ln = u16::from_be_bytes([inbox[2], inbox[3]]) as usize;
        off = 4;
    } else if ln == 127 {
        while inbox.len() < 10 {
            let n = sock.read(&mut scratch)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "ws 已断开",
                )));
            }
            inbox.extend_from_slice(&scratch[..n]);
        }
        let raw_len = u64::from_be_bytes([
            inbox[2], inbox[3], inbox[4], inbox[5], inbox[6], inbox[7], inbox[8], inbox[9],
        ]);
        if raw_len > MAX_FRAME as u64 {
            return Err(LcuError::Protocol(format!("ws 帧过大 ({raw_len})")));
        }
        ln = raw_len as usize;
        off = 10;
    }

    if ln > MAX_FRAME {
        return Err(LcuError::Protocol(format!("ws 帧过大 ({ln})")));
    }

    let mask = if (b2 & 0x80) != 0 {
        while inbox.len() < off + 4 {
            let n = sock.read(&mut scratch)?;
            if n == 0 {
                return Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "ws 已断开",
                )));
            }
            inbox.extend_from_slice(&scratch[..n]);
        }
        let m = [inbox[off], inbox[off + 1], inbox[off + 2], inbox[off + 3]];
        off += 4;
        Some(m)
    } else {
        None
    };

    let end = off + ln;
    while inbox.len() < end {
        let n = sock.read(&mut scratch)?;
        if n == 0 {
            return Err(LcuError::Transport(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "ws 已断开",
            )));
        }
        inbox.extend_from_slice(&scratch[..n]);
    }

    let mut payload = inbox[off..end].to_vec();
    inbox.drain(..end); // 整帧收齐才消费缓冲，超时发生在半帧时已收字节保留

    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    Ok((fin, op, payload))
}

pub fn send_frame<W: Write>(sock: &mut W, opcode: u8, payload: &[u8]) -> Result<(), LcuError> {
    let mask = random_bytes::<4>();
    let first = 0x80 | opcode;
    let n = payload.len();
    let mut out = Vec::with_capacity(14 + n);
    out.push(first);
    if n < 126 {
        out.push(0x80 | (n as u8));
    } else if n < 65536 {
        out.push(0x80 | 126);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(n as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask[i & 3]);
    }
    sock.write_all(&out)?;
    sock.flush()?;
    Ok(())
}

pub fn send_text<W: Write>(sock: &mut W, text: &str) -> Result<(), LcuError> {
    send_frame(sock, 1, text.as_bytes())
}

pub fn send_ping<W: Write>(sock: &mut W) -> Result<(), LcuError> {
    send_frame(sock, 9, b"")
}

pub fn send_pong<W: Write>(sock: &mut W, payload: &[u8]) -> Result<(), LcuError> {
    send_frame(sock, 10, payload)
}

pub fn ws_handshake(creds: &Creds) -> Result<(TlsStream<TcpStream>, Vec<u8>), LcuError> {
    let mut sock = connect_tls(creds.port, Duration::from_secs(5))?;
    let key = base64::engine::general_purpose::STANDARD.encode(random_bytes::<16>());
    let auth = basic_auth(&creds.token);
    let req = format!(
        "GET / HTTP/1.1\r\n\
         Host: 127.0.0.1:{}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         Authorization: Basic {auth}\r\n\r\n",
        creds.port
    );
    sock.write_all(req.as_bytes())?;
    sock.flush()?;

    let mut resp = Vec::with_capacity(1024);
    let hdr_end = loop {
        if let Some(pos) = find_subslice(&resp, b"\r\n\r\n") {
            break pos;
        }
        if resp.len() > MAX_HEADER {
            return Err(LcuError::Protocol("ws 握手响应头过大".into()));
        }
        let mut tmp = [0u8; 4096];
        let n = sock.read(&mut tmp)?;
        if n == 0 {
            return Err(LcuError::Protocol("ws 握手被断开".into()));
        }
        resp.extend_from_slice(&tmp[..n]);
    };

    let head_str = String::from_utf8_lossy(&resp[..hdr_end]).to_string();
    let leftover = resp[hdr_end + 4..].to_vec();

    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let code = status_line.split_whitespace().nth(1).unwrap_or("");
    if code == "401" {
        return Err(LcuError::Unauthorized);
    }
    if code != "101" {
        return Err(LcuError::Protocol(format!("WebSocket 握手被拒绝: {code}")));
    }

    let mut accept_val = String::new();
    let mut upgrade_ok = false;
    let mut conn_ok = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vt = v.trim();
            if kl == "sec-websocket-accept" {
                accept_val = vt.to_string();
            } else if kl == "upgrade" && vt.eq_ignore_ascii_case("websocket") {
                upgrade_ok = true;
            } else if kl == "connection"
                && vt
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
            {
                conn_ok = true;
            }
        }
    }

    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    hasher.update(WS_GUID);
    let expected = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());

    if accept_val != expected || !upgrade_ok || !conn_ok {
        return Err(LcuError::Protocol("WebSocket 握手校验失败".into()));
    }

    send_text(&mut sock, SUBSCRIPTION)?;
    Ok((sock, leftover))
}

fn flatten_events(node: Value, out: &mut Vec<serde_json::Map<String, Value>>) {
    match node {
        Value::Object(map) => out.push(map),
        Value::Array(items) => {
            for item in items {
                flatten_events(item, out);
            }
        }
        _ => {}
    }
}

pub fn parse_events(raw: &[u8]) -> Vec<serde_json::Map<String, Value>> {
    let Ok(val) = serde_json::from_slice::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    flatten_events(val, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn test_frame_sizes_pong_and_partial_buffer() {
        for len in [8usize, 1000usize, 70_000usize] {
            let msg = "x".repeat(len);
            let mut wire = Vec::new();
            send_text(&mut wire, &msg).unwrap();
            let mut inbox = Vec::new();
            let mut cur = Cursor::new(&wire);
            let (fin, op, payload) = read_frame(&mut cur, &mut inbox).unwrap();
            assert!(fin);
            assert_eq!(op, 1);
            assert_eq!(payload, msg.as_bytes());
        }

        let mut pong_wire = Vec::new();
        send_pong(&mut pong_wire, b"heartbeat").unwrap();
        let mut inbox = Vec::new();
        let (fin, op, payload) = read_frame(&mut Cursor::new(&pong_wire), &mut inbox).unwrap();
        assert!(fin);
        assert_eq!(op, 10);
        assert_eq!(payload, b"heartbeat");

        // 半帧超时后缓冲不丢失
        let mut wire = Vec::new();
        send_text(&mut wire, "{\"uri\":\"/x\"}").unwrap();

        struct PartialReader<'a> {
            chunks: Vec<&'a [u8]>,
            idx: usize,
        }
        impl<'a> Read for PartialReader<'a> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.idx >= self.chunks.len() {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "timeout"));
                }
                let c = self.chunks[self.idx];
                self.idx += 1;
                buf[..c.len()].copy_from_slice(c);
                Ok(c.len())
            }
        }

        let mut inbox = Vec::new();
        let mut r1 = PartialReader {
            chunks: vec![&wire[..4]],
            idx: 0,
        };
        let err = read_frame(&mut r1, &mut inbox).unwrap_err();
        assert!(err.is_timeout());
        assert_eq!(inbox, &wire[..4]);

        let mut r2 = Cursor::new(&wire[4..]);
        let (fin, op, payload) = read_frame(&mut r2, &mut inbox).unwrap();
        assert!(fin);
        assert_eq!(op, 1);
        assert_eq!(payload, b"{\"uri\":\"/x\"}");
    }

    #[test]
    fn test_oversize_frame_rejected() {
        let mut hdr = vec![0x81u8, 0x7Fu8];
        hdr.extend_from_slice(&(32u64 * 1024 * 1024).to_be_bytes());
        let mut inbox = hdr;
        let mut empty = Cursor::new(&[][..]);
        assert!(read_frame(&mut empty, &mut inbox).is_err());
    }

    #[test]
    fn test_parse_events_all_shapes_and_decode_non_json() {
        assert_eq!(parse_events(b"{\"uri\":\"/x\"}").len(), 1);
        assert_eq!(parse_events(b"[{\"uri\":\"/a\"},{\"uri\":\"/b\"}]").len(), 2);
        let wamp = b"[8,\"OnJsonApiEvent\",{\"uri\":\"/a\",\"eventType\":\"Update\",\"data\":{}}]";
        let evs = parse_events(wamp);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].get("uri").and_then(|v| v.as_str()), Some("/a"));

        let nested = b"[8,\"OnJsonApiEvent\",[{\"uri\":\"/a\"},{\"uri\":\"/b\"}]]";
        assert_eq!(parse_events(nested).len(), 2);
        assert!(parse_events(b"<html>").is_empty());

        assert_eq!(decode_json(b""), None);
        assert_eq!(decode_json(b"<html>oops</html>"), None);
    }

    #[test]
    fn test_lockfile_and_logs_discovery() {
        let tmp = std::env::temp_dir().join(format!("lcu-rs-test-{}", std::process::id()));
        let lc = tmp.join("LeagueClient");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&lc).unwrap();

        // 国服 0 字节 lockfile 应返回 None
        fs::write(lc.join("lockfile"), b"").unwrap();
        assert_eq!(creds_from_lockfile(&tmp), None);

        // 有效 lockfile
        fs::write(lc.join("lockfile"), b"LeagueClient:1234:45678:secret:https").unwrap();
        assert_eq!(
            creds_from_lockfile(&tmp),
            Some(Creds {
                port: 45678,
                token: "secret".into()
            })
        );

        // 大日志文件头部凭据仍可扫描
        let big = format!(
            "--remoting-auth-token=biggish --app-port=7000\n{}",
            "x".repeat(150_000)
        );
        fs::write(lc.join("0_big.log"), big).unwrap();
        assert_eq!(
            creds_from_logs(&tmp),
            Some(Creds {
                port: 7000,
                token: "biggish".into()
            })
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_get_retries_once_but_post_never_replays() {
        let mut get_calls = 0;
        let mut drops = 0;
        let res_get = execute_with_retry_policy(
            "GET",
            || {
                get_calls += 1;
                if get_calls == 1 {
                    Err(LcuError::Transport(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "stale",
                    )))
                } else {
                    Ok((200, None))
                }
            },
            || drops += 1,
        );
        assert!(res_get.is_ok());
        assert_eq!(get_calls, 2);
        assert_eq!(drops, 1);

        let mut post_calls = 0;
        let res_post = execute_with_retry_policy(
            "POST",
            || {
                post_calls += 1;
                Err(LcuError::Transport(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "lost",
                )))
            },
            || {},
        );
        assert!(res_post.is_err());
        assert_eq!(post_calls, 1, "POST 响应中断绝不能自动重放");
    }

    #[test]
    fn test_chunked_body_with_trailers_leaves_clean_buffer() {
        let raw = b"4\r\n{\"a\"\r\n4\r\n: 1}\r\n0\r\nServer-Timing: lcu;dur=1\r\n\r\nHTTP/1.1 204";
        let mut cur = Cursor::new(&raw[..]);
        let mut buf = Vec::new();
        let body = read_chunked_body(&mut cur, &mut buf).unwrap();
        assert_eq!(body, b"{\"a\": 1}");
        // Trailer 之后的下一次响应字节必须完好留在 buf 起始处
        let mut rem = buf;
        cur.read_to_end(&mut rem).unwrap();
        assert_eq!(rem, b"HTTP/1.1 204");
    }
}
