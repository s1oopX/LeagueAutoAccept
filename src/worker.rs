use crate::common::log;
use crate::lcu::{self, Creds, HttpTransport, LcuClient, LcuError};
use serde_json::Value;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const WS_READ_TIMEOUT: Duration = Duration::from_secs(2);
const WS_RETRY_AFTER: Duration = Duration::from_secs(30);
const PING_EVERY: Duration = Duration::from_secs(15);
const PROBE_EVERY: Duration = Duration::from_secs(5);
pub const VERIFY_GAP: Duration = Duration::from_secs(2);
const DISCOVER_WAIT: Duration = Duration::from_secs(2);
const WS_IDLE_LIMIT: Duration = Duration::from_secs(30);
pub const SAFETY_TIMEOUT: Duration = Duration::from_secs(25);

const DEAD_STATES: &[&str] = &["StrangerDeliberated", "Invalid", "Error"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptOutcome {
    Ok,
    Done,
    Retry,
    Cool,
}

#[derive(Debug, Clone, Copy)]
pub struct EventMeta {
    pub snapshot: bool,
    pub created: bool,
    pub now: Instant,
}

#[derive(Default)]
struct ActiveSockets {
    ws: Option<TcpStream>,
    http: Option<TcpStream>,
}

pub struct SharedState {
    enabled: AtomicBool,
    stop: AtomicBool,
    pub accepted: AtomicUsize,
    wake_lock: Mutex<bool>,
    wake_cv: Condvar,
    active_sockets: Mutex<ActiveSockets>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedState {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            accepted: AtomicUsize::new(0),
            wake_lock: Mutex::new(false),
            wake_cv: Condvar::new(),
            active_sockets: Mutex::new(ActiveSockets::default()),
        }
    }

    pub fn set_ws_socket(&self, tcp: Option<TcpStream>) {
        if let Ok(mut guard) = self.active_sockets.lock() {
            guard.ws = tcp;
        }
    }

    pub fn set_http_socket(&self, tcp: Option<TcpStream>) {
        if let Ok(mut guard) = self.active_sockets.lock() {
            guard.http = tcp;
        }
    }

    pub fn abort_active_io(&self) {
        if let Ok(mut guard) = self.active_sockets.lock() {
            if let Some(s) = guard.ws.take() {
                let _ = s.shutdown(Shutdown::Both);
            }
            if let Some(s) = guard.http.take() {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::SeqCst);
        if !on {
            // 暂停开关时立即中断阻塞中的 WebSocket 读操作，瞬时释放连接
            self.abort_active_io();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub fn running(&self) -> bool {
        !self.is_stopped() && self.is_enabled()
    }

    pub fn wake(&self) {
        if let Ok(mut woken) = self.wake_lock.lock() {
            *woken = true;
            self.wake_cv.notify_all();
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.abort_active_io();
        self.wake();
    }

    pub fn take_wake(&self) -> bool {
        if let Ok(mut woken) = self.wake_lock.lock() {
            if *woken {
                *woken = false;
                return true;
            }
        }
        false
    }

    pub fn wait(&self, timeout: Option<Duration>) -> bool {
        let Ok(mut woken) = self.wake_lock.lock() else {
            return false;
        };
        if *woken {
            *woken = false;
            return true;
        }
        match timeout {
            None => {
                while !*woken && !self.is_stopped() {
                    let Ok(g) = self.wake_cv.wait(woken) else {
                        return false;
                    };
                    woken = g;
                }
                let res = *woken;
                *woken = false;
                res
            }
            Some(dur) => {
                let Ok((mut g, _)) = self.wake_cv.wait_timeout(woken, dur) else {
                    return false;
                };
                let res = *g;
                *g = false;
                res
            }
        }
    }
}

pub struct WindowState {
    pub last_sig: Option<(Option<String>, Option<String>)>,
    pub game_id: Option<String>,
    pub decided_at: Option<Instant>,
    pub verify_at: Option<Instant>,
    pub confirmed_answer: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowState {
    pub fn new() -> Self {
        Self {
            last_sig: None,
            game_id: None,
            decided_at: None,
            verify_at: None,
            confirmed_answer: false,
        }
    }

    pub fn reset(&mut self) {
        self.game_id = None;
        self.decided_at = None;
        self.verify_at = None;
        self.confirmed_answer = false;
    }

    pub fn note_game(&mut self, gid: Option<String>) {
        let Some(gid) = gid else {
            return;
        };
        if self.game_id.as_ref().is_some_and(|prev| prev != &gid) {
            self.reset();
        }
        self.game_id = Some(gid);
    }

    pub fn latched(&self, now: Instant) -> bool {
        self.decided_at
            .is_some_and(|t| now.saturating_duration_since(t) <= SAFETY_TIMEOUT)
    }

    pub fn mark(&mut self, now: Instant) {
        self.decided_at = Some(now);
        self.verify_at = None;
    }

    pub fn defer(&mut self, now: Instant) {
        self.verify_at = Some(now + VERIFY_GAP);
    }
}

// ---------------------------------------------------------------- 判据

pub fn actionable(state_val: Option<&str>) -> bool {
    match state_val {
        Some("EveryoneReady") => false,
        Some(s) if DEAD_STATES.contains(&s) => false,
        _ => true,
    }
}

pub fn unanswered(resp_val: Option<&str>) -> bool {
    matches!(resp_val, None | Some("None") | Some(""))
}

pub fn window_closed(state_val: Option<&str>) -> bool {
    state_val.is_some_and(|s| DEAD_STATES.contains(&s))
}

pub fn extract_game_id(info: &serde_json::Map<String, Value>) -> Option<String> {
    let val = info.get("gameId")?;
    let s = match val {
        Value::Number(n) => n
            .as_i64()
            .map(|i| i.to_string())
            .or_else(|| n.as_u64().map(|u| u.to_string()))?,
        Value::String(st) => st.clone(),
        _ => return None,
    };
    if s.is_empty() || s == "0" {
        None
    } else {
        Some(s)
    }
}

fn str_field<'a>(info: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    info.get(key)?.as_str()
}

pub fn accept<C: HttpTransport>(
    state: &SharedState,
    w: &mut WindowState,
    client: &mut C,
    creds: &Creds,
    now: Instant,
) -> Option<AcceptOutcome> {
    if !state.running() {
        return None;
    }
    let (code, _) = match client.request(creds, "POST", lcu::ACCEPT, lcu::REQ_TIMEOUT) {
        Ok(res) => res,
        Err(_) => {
            w.defer(now);
            log("接局响应中断，等待当前状态确认");
            return Some(AcceptOutcome::Cool);
        }
    };

    if (200..300).contains(&code) {
        let count = state.accepted.fetch_add(1, Ordering::SeqCst) + 1;
        w.mark(now);
        log(&format!("已接受对局（第 {count} 次）"));
        return Some(AcceptOutcome::Ok);
    }
    if code == 401 {
        return Some(AcceptOutcome::Retry);
    }
    if (400..500).contains(&code) && !matches!(code, 408 | 425 | 429) {
        w.mark(now);
        log(&format!("接受被拒绝或已结束 HTTP {code}，本局锁定"));
        return Some(AcceptOutcome::Done);
    }
    w.defer(now);
    log(&format!("接受失败 HTTP {code}，2 秒后核对状态"));
    Some(AcceptOutcome::Cool)
}

pub fn handle<C: HttpTransport>(
    state: &SharedState,
    w: &mut WindowState,
    client: &mut C,
    info_val: Option<&Value>,
    creds: &Creds,
    meta: EventMeta,
) -> Option<AcceptOutcome> {
    let EventMeta {
        snapshot,
        created,
        now,
    } = meta;

    let info = info_val?.as_object()?;
    if !info.contains_key("state") && !info.contains_key("playerResponse") {
        return None;
    }

    let st_opt = str_field(info, "state");
    let pr_opt = str_field(info, "playerResponse");
    let sig = (st_opt.map(String::from), pr_opt.map(String::from));
    if w.last_sig.as_ref() != Some(&sig) {
        w.last_sig = Some(sig);
        log(&format!("ready-check state={st_opt:?} playerResponse={pr_opt:?}"));
    }

    if window_closed(st_opt) {
        w.reset();
        return None;
    }

    let gid = extract_game_id(info);
    let known_id = w.game_id.clone();
    w.note_game(gid.clone());

    if matches!(pr_opt, Some("Accepted" | "Declined")) {
        if !w.latched(now) {
            w.decided_at = Some(now);
        }
        if snapshot {
            w.confirmed_answer = true;
            if w.verify_at.is_some_and(|va| now >= va) {
                w.verify_at = None;
            }
        }
    }

    if !actionable(st_opt) || !unanswered(pr_opt) {
        return None;
    }

    if snapshot && w.confirmed_answer && info.contains_key("playerResponse") {
        let current_id = w.game_id.clone();
        w.reset();
        w.note_game(current_id);
    }

    if created
        && (known_id.is_none() || gid.is_none())
        && w.latched(now)
        && w.verify_at.is_none()
    {
        if let Some(decided) = w.decided_at {
            w.verify_at = Some(now.max(decided + VERIFY_GAP));
        }
    }

    if let Some(va) = w.verify_at {
        if !snapshot || now < va {
            return Some(AcceptOutcome::Cool);
        }
        w.verify_at = None;
        w.decided_at = None;
    }

    if w.latched(now) {
        return Some(AcceptOutcome::Done);
    }
    if !snapshot && w.decided_at.is_some() {
        return Some(AcceptOutcome::Cool);
    }

    accept(state, w, client, creds, now)
}

pub fn probe<C: HttpTransport>(
    state: &SharedState,
    w: &mut WindowState,
    client: &mut C,
    creds: &Creds,
) -> Result<Option<AcceptOutcome>, LcuError> {
    if !state.running() {
        return Ok(None);
    }
    let (status, data) = client.request(creds, "GET", lcu::READY_CHECK, lcu::REQ_TIMEOUT)?;
    if status == 404 {
        w.reset();
        return Ok(None);
    }
    if status == 401 {
        return Ok(Some(AcceptOutcome::Retry));
    }
    if status == 200 {
        return Ok(handle(
            state,
            w,
            client,
            data.as_ref(),
            creds,
            EventMeta {
                snapshot: true,
                created: false,
                now: Instant::now(),
            },
        ));
    }
    Ok(None)
}

fn run_ws(
    state: &SharedState,
    w: &mut WindowState,
    client: &mut LcuClient,
    creds: &Creds,
) -> Result<Option<AcceptOutcome>, LcuError> {
    let (mut sock, mut inbox) = match lcu::ws_handshake(creds) {
        Ok(pair) => pair,
        Err(LcuError::Unauthorized) => return Ok(Some(AcceptOutcome::Retry)),
        Err(e) => return Err(e),
    };
    state.set_ws_socket(sock.get_ref().try_clone().ok());
    log("WebSocket 已连接，进入事件驱动模式");

    let res = (|| -> Result<Option<AcceptOutcome>, LcuError> {
        let mut last_frame = Instant::now();
        let mut ping_at = last_frame + PING_EVERY;
        let mut probe_at = last_frame;
        let mut message: Option<Vec<u8>> = None;

        while state.running() {
            let mut now = Instant::now();
            if now.saturating_duration_since(last_frame) >= WS_IDLE_LIMIT {
                return Err(LcuError::Protocol("WebSocket 长时间未收到帧".into()));
            }
            if now >= ping_at {
                lcu::send_ping(&mut sock)?;
                ping_at = now + PING_EVERY;
            }
            if state.take_wake() || now >= probe_at {
                let p_res = probe(state, w, client, creds);
                if let Ok(Some(AcceptOutcome::Retry)) = p_res {
                    return Ok(Some(AcceptOutcome::Retry));
                }
                now = Instant::now();
                probe_at = match w.verify_at {
                    None => now + PROBE_EVERY,
                    Some(va) if va > now => va,
                    Some(_) => now + VERIFY_GAP,
                };
            }

            if !state.running() {
                break;
            }

            let t1 = ping_at.saturating_duration_since(now);
            let t2 = probe_at.saturating_duration_since(now);
            let timeout = WS_READ_TIMEOUT.min(t1).min(t2).max(Duration::from_millis(10));
            let _ = sock.get_ref().set_read_timeout(Some(timeout));

            let (fin, opcode, payload) = match lcu::read_frame(&mut sock, &mut inbox) {
                Ok(frame) => frame,
                Err(e) if e.is_timeout() => continue,
                Err(e) => {
                    if !state.running() {
                        return Ok(None);
                    }
                    return Err(e);
                }
            };
            last_frame = Instant::now();

            match opcode {
                9 => {
                    lcu::send_pong(&mut sock, &payload)?;
                    continue;
                }
                8 => return Ok(None),
                1 => {
                    if payload.len() > lcu::MAX_MESSAGE {
                        return Err(LcuError::Protocol("WebSocket 消息过大".into()));
                    }
                    message = Some(payload);
                }
                2 => {
                    message = None;
                    continue;
                }
                0 => {
                    if let Some(buf) = &mut message {
                        if buf.len().saturating_add(payload.len()) > lcu::MAX_MESSAGE {
                            return Err(LcuError::Protocol("WebSocket 分片消息过大".into()));
                        }
                        buf.extend_from_slice(&payload);
                    } else {
                        continue;
                    }
                }
                _ => continue,
            }

            if !fin {
                continue;
            }
            let Some(data) = message.take() else {
                continue;
            };
            if !data.windows(b"ready-check".len()).any(|s| s == b"ready-check") {
                continue;
            }

            for ev in lcu::parse_events(&data) {
                if ev.get("uri").and_then(|v| v.as_str()) != Some(lcu::READY_CHECK) {
                    continue;
                }
                let ev_type = ev.get("eventType").and_then(|v| v.as_str());
                if ev_type == Some("Delete") {
                    w.reset();
                    continue;
                }
                let prev_verify = w.verify_at;
                let outcome = handle(
                    state,
                    w,
                    client,
                    ev.get("data"),
                    creds,
                    EventMeta {
                        snapshot: false,
                        created: ev_type == Some("Create"),
                        now: Instant::now(),
                    },
                );
                if outcome == Some(AcceptOutcome::Retry) {
                    return Ok(Some(AcceptOutcome::Retry));
                }
                if let Some(va) = w.verify_at {
                    if prev_verify != Some(va) && va < probe_at {
                        probe_at = va;
                    }
                }
            }
        }
        Ok(None)
    })();

    state.set_ws_socket(None);
    res
}

pub fn start_worker(state: Arc<SharedState>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut client = LcuClient::new();
        let state_for_hook = state.clone();
        client.set_socket_hook(move |tcp| {
            state_for_hook.set_http_socket(tcp);
        });
        let mut w = WindowState::new();
        let mut creds: Option<Creds> = None;
        let mut last_creds: Option<Creds> = None;
        let mut failures = 0u32;
        let mut backoff = DISCOVER_WAIT;
        let mut ws_deadline: Option<Instant> = None;

        while !state.is_stopped() {
            if !state.is_enabled() {
                client.close();
                state.set_ws_socket(None);
                creds = None;
                state.wait(None);
                continue;
            }

            if creds.is_none() {
                let Some(found) = lcu::discover() else {
                    state.wait(Some(DISCOVER_WAIT));
                    continue;
                };
                if last_creds.as_ref() != Some(&found) {
                    w.reset();
                    backoff = DISCOVER_WAIT;
                    log(&format!("检测到客户端（端口 {}），建立连接...", found.port));
                }
                last_creds = Some(found.clone());
                creds = Some(found);
                ws_deadline = None;
            }

            let cur_creds = creds.as_ref().unwrap().clone();
            let mut result = None;
            let now = Instant::now();
            if state.running() && ws_deadline.is_none_or(|dl| now >= dl) {
                match run_ws(&state, &mut w, &mut client, &cur_creds) {
                    Ok(out) => {
                        result = out;
                        failures = 0;
                    }
                    Err(e) => {
                        if state.running() {
                            log(&format!("WebSocket 不可用，退回轮询（{e:?}）"));
                        }
                    }
                }
                if state.running() {
                    ws_deadline = Some(Instant::now() + WS_RETRY_AFTER);
                }
            }

            if result != Some(AcceptOutcome::Retry) && state.running() {
                match probe(&state, &mut w, &mut client, &cur_creds) {
                    Ok(out) => {
                        result = out;
                    }
                    Err(err) => {
                        if !state.running() {
                            continue;
                        }
                        failures += 1;
                        if err.is_refused() || failures >= 3 {
                            creds = None;
                            failures = 0;
                            client.close();
                            log(&format!(
                                "端口 {} 无响应，{} 秒后再试",
                                cur_creds.port,
                                backoff.as_secs()
                            ));
                            state.wait(Some(backoff));
                            backoff = (backoff * 2).min(Duration::from_secs(10));
                        } else {
                            state.wait(Some(Duration::from_millis(500)));
                        }
                        continue;
                    }
                }
            }

            if result == Some(AcceptOutcome::Retry) {
                creds = None;
                client.close();
                state.wait(Some(Duration::from_millis(800)));
                continue;
            }

            failures = 0;
            backoff = DISCOVER_WAIT;
            if state.running() && state.wait(Some(lcu::POLL_ON)) {
                ws_deadline = None;
            }
        }
        client.close();
        state.set_ws_socket(None);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lcu;
    use base64::Engine as _;
    use schannel::cert_context::CertContext;
    use schannel::cert_store::CertStore;
    use schannel::schannel_cred::{Direction, SchannelCred};
    use schannel::tls_stream::Builder as TlsBuilder;
    use serde_json::json;
    use sha1::{Digest, Sha1};
    use std::io::{self, Read, Write};
    use std::net::TcpListener;

    struct FakeTransport {
        posts: Vec<String>,
        status: Result<u16, io::ErrorKind>,
    }

    impl FakeTransport {
        fn new(status: u16) -> Self {
            Self {
                posts: Vec::new(),
                status: Ok(status),
            }
        }
    }

    impl HttpTransport for FakeTransport {
        fn request(
            &mut self,
            _creds: &Creds,
            _method: &str,
            path: &str,
            _timeout: Duration,
        ) -> Result<(u16, Option<Value>), LcuError> {
            self.posts.push(path.to_string());
            match self.status {
                Ok(c) => Ok((c, None)),
                Err(k) => Err(LcuError::Transport(io::Error::new(k, "fake err"))),
            }
        }
        fn close(&mut self) {}
    }

    fn dummy_creds() -> Creds {
        Creds {
            port: 1234,
            token: "tok".into(),
        }
    }

    fn meta(snapshot: bool, created: bool, now: Instant) -> EventMeta {
        EventMeta {
            snapshot,
            created,
            now,
        }
    }

    #[test]
    fn test_accept_latch_expiry_and_game_ids() {
        let state = SharedState::new();
        state.set_enabled(true);
        let mut w = WindowState::new();
        let mut client = FakeTransport::new(204);
        let creds = dummy_creds();
        let t0 = Instant::now();

        let live1 = json!({"state": "InProgress", "playerResponse": "None", "gameId": 111});
        assert_eq!(
            handle(&state, &mut w, &mut client, Some(&live1), &creds, meta(true, false, t0)),
            Some(AcceptOutcome::Ok)
        );
        assert_eq!(state.accepted.load(Ordering::SeqCst), 1);

        // 同一局重复推送不能二次 POST；字符串/缺失/0 ID 不误解锁
        for v in [
            json!({"state": "InProgress", "playerResponse": "None", "gameId": "111"}),
            json!({"state": "InProgress", "playerResponse": "None", "gameId": 0}),
            json!({"state": "InProgress", "playerResponse": "None"}),
        ] {
            handle(&state, &mut w, &mut client, Some(&v), &creds, meta(false, false, t0));
        }
        assert_eq!(client.posts.len(), 1);

        // 超过 SAFETY_TIMEOUT 后：非 snapshot 仍保持冷却，snapshot 可重新接受
        let expired = t0 + SAFETY_TIMEOUT + Duration::from_secs(1);
        assert_eq!(
            handle(&state, &mut w, &mut client, Some(&live1), &creds, meta(false, false, expired)),
            Some(AcceptOutcome::Cool)
        );
        assert_eq!(
            handle(&state, &mut w, &mut client, Some(&live1), &creds, meta(true, false, expired)),
            Some(AcceptOutcome::Ok)
        );
        assert_eq!(client.posts.len(), 2);

        // 换新 gameId 立即解锁并接受
        let live2 = json!({"state": "InProgress", "playerResponse": "None", "gameId": 222});
        assert_eq!(
            handle(&state, &mut w, &mut client, Some(&live2), &creds, meta(false, false, expired)),
            Some(AcceptOutcome::Ok)
        );
        assert_eq!(client.posts.len(), 3);
    }

    #[test]
    fn test_dead_states_actionable_and_everyone_ready() {
        assert!(!actionable(Some("Invalid")));
        assert!(!actionable(Some("EveryoneReady")));
        assert!(!actionable(Some("StrangerDeliberated")));
        assert!(!actionable(Some("Error")));
        assert!(actionable(Some("StrangerNotReady")));
        assert!(actionable(Some("UnknownFutureState")));
        assert!(actionable(None));

        let state = SharedState::new();
        state.set_enabled(true);
        let mut w = WindowState::new();
        let mut client = FakeTransport::new(204);
        let creds = dummy_creds();
        let now = Instant::now();

        let live = json!({"state": "InProgress", "playerResponse": "None", "gameId": 111});
        handle(&state, &mut w, &mut client, Some(&live), &creds, meta(true, false, now));
        assert!(w.latched(now));

        // EveryoneReady 保持上锁
        let ready_all = json!({"state": "EveryoneReady", "playerResponse": "None", "gameId": 111});
        handle(&state, &mut w, &mut client, Some(&ready_all), &creds, meta(false, false, now));
        assert!(w.latched(now));

        // 队友拒绝 StrangerDeliberated 立即解锁
        let declined = json!({"state": "StrangerDeliberated", "playerResponse": "None", "gameId": 111});
        handle(&state, &mut w, &mut client, Some(&declined), &creds, meta(false, false, now));
        assert!(!w.latched(now));

        handle(&state, &mut w, &mut client, Some(&live), &creds, meta(false, false, now));
        assert_eq!(client.posts.len(), 2);
    }

    #[test]
    fn test_http_codes_and_snapshot_recovery_without_id() {
        let state = SharedState::new();
        state.set_enabled(true);
        let creds = dummy_creds();
        let t0 = Instant::now();
        let live = json!({"state": "InProgress", "playerResponse": "None", "gameId": 333});

        // 404 锁定本窗口
        let mut w = WindowState::new();
        let mut c404 = FakeTransport::new(404);
        assert_eq!(
            handle(&state, &mut w, &mut c404, Some(&live), &creds, meta(true, false, t0)),
            Some(AcceptOutcome::Done)
        );
        assert!(w.latched(t0));

        // 401 返回 Retry 且不上锁
        w.reset();
        let mut c401 = FakeTransport::new(401);
        assert_eq!(
            handle(&state, &mut w, &mut c401, Some(&live), &creds, meta(true, false, t0)),
            Some(AcceptOutcome::Retry)
        );
        assert!(!w.latched(t0));

        // 瞬态状态码全部冷却且不上锁
        for code in [302u16, 408, 425, 429, 503] {
            w.reset();
            let mut ct = FakeTransport::new(code);
            assert_eq!(
                handle(&state, &mut w, &mut ct, Some(&live), &creds, meta(true, false, t0)),
                Some(AcceptOutcome::Cool)
            );
            assert!(!w.latched(t0));
        }

        // 无 ID 且无 Delete 事件时：HTTP 快照从 Accepted 回到 None 可自动识别新一轮
        w.reset();
        let mut c204 = FakeTransport::new(204);
        let idless_none = json!({"state": "InProgress", "playerResponse": "None"});
        let idless_acc = json!({"state": "InProgress", "playerResponse": "Accepted"});
        handle(&state, &mut w, &mut c204, Some(&idless_none), &creds, meta(false, true, t0));
        handle(&state, &mut w, &mut c204, Some(&idless_acc), &creds, meta(true, false, t0));
        handle(&state, &mut w, &mut c204, Some(&idless_none), &creds, meta(true, false, t0));
        assert_eq!(c204.posts.len(), 2);

        // stop 后不再发起延迟 POST
        state.stop();
        w.reset();
        handle(&state, &mut w, &mut c204, Some(&live), &creds, meta(true, false, t0));
        assert_eq!(c204.posts.len(), 2);
    }

    // ------------------------------------------------------------ 本地 TLS mock（真实 Schannel 服务端）

    const MOCK_PFX: &[u8] = include_bytes!("../tests/lcu-mock.p12");
    const MOCK_PFX_PASSWORD: &str = "lcu-mock";
    const MOCK_WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    const MOCK_READY_CHECK_BODY: &str =
        r#"{"state":"InProgress","playerResponse":"None","gameId":900001}"#;
    const MOCK_EVENT: &str = r#"[8,"OnJsonApiEvent",{"uri":"/lol-matchmaking/v1/ready-check","eventType":"Update","data":{"state":"InProgress","playerResponse":"None","gameId":900001}}]"#;

    fn mock_cert() -> CertContext {
        // 仓库内的 p12 仅供测试（自签名 CN=127.0.0.1）。PFX 导入的私钥存放在临时密钥容器里，
        // 关闭 store 会连带释放私钥，所以测试进程内故意泄漏该句柄。
        let store = Box::leak(Box::new(
            CertStore::import_pkcs12(MOCK_PFX, Some(MOCK_PFX_PASSWORD)).expect("导入测试 PFX"),
        ));
        store.certs().next().expect("PFX 中没有证书")
    }

    fn read_http_head<S: Read>(stream: &mut S) -> Option<String> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                // 客户端不会流水线发送请求体，头部之后的字节不会属于下一个请求
                return Some(String::from_utf8_lossy(&buf).into_owned());
            }
            if buf.len() > 64 * 1024 {
                return None;
            }
            let n = stream.read(&mut tmp).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
    }

    fn header_value(head: &str, name: &str) -> Option<String> {
        head.split("\r\n").skip(1).find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_string())
        })
    }

    fn send_unmasked<S: Write>(stream: &mut S, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut out = Vec::with_capacity(10 + payload.len());
        out.push(0x80 | opcode);
        let n = payload.len();
        if n < 126 {
            out.push(n as u8);
        } else if n < 65536 {
            out.push(126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            out.push(127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
        out.extend_from_slice(payload);
        stream.write_all(&out)?;
        stream.flush()
    }

    fn mock_ws<S: Read + Write>(stream: &mut S, head: &str) {
        let key = header_value(head, "Sec-WebSocket-Key").unwrap_or_default();
        let mut hasher = Sha1::new();
        hasher.update(key.as_bytes());
        hasher.update(MOCK_WS_GUID);
        let accept = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if stream
            .write_all(resp.as_bytes())
            .and_then(|_| stream.flush())
            .is_err()
        {
            return;
        }

        let mut inbox = Vec::new();
        // 客户端的 OnJsonApiEvent 订阅帧
        if lcu::read_frame(stream, &mut inbox).is_err() {
            return;
        }
        if send_unmasked(stream, 1, MOCK_EVENT.as_bytes()).is_err() {
            return;
        }
        loop {
            match lcu::read_frame(stream, &mut inbox) {
                Ok((_, 9, payload)) => {
                    if send_unmasked(stream, 10, &payload).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn mock_http<S: Read + Write>(
        stream: &mut S,
        mut head: String,
        accepts: Arc<AtomicUsize>,
        probe_ready: bool,
    ) {
        loop {
            let mut parts = head.lines().next().unwrap_or("").split_whitespace();
            let method = parts.next().unwrap_or("");
            let path = parts.next().unwrap_or("");
            let (status, reason, body) = if method == "GET" && path == lcu::READY_CHECK {
                if probe_ready {
                    (200, "OK", MOCK_READY_CHECK_BODY)
                } else {
                    (404, "Not Found", "")
                }
            } else if method == "POST" && path == lcu::ACCEPT {
                accepts.fetch_add(1, Ordering::SeqCst);
                (204, "No Content", "")
            } else {
                (404, "Not Found", "")
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                body.len()
            );
            if stream
                .write_all(resp.as_bytes())
                .and_then(|_| stream.flush())
                .is_err()
            {
                return;
            }
            match read_http_head(stream) {
                Some(next) => head = next,
                None => return,
            }
        }
    }

    fn mock_handle_conn(
        cert: CertContext,
        sock: TcpStream,
        accepts: Arc<AtomicUsize>,
        probe_ready: bool,
    ) {
        // Windows 上 accept() 出来的 socket 会继承监听端的非阻塞模式，这里显式切回阻塞
        let _ = sock.set_nonblocking(false);
        let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = sock.set_write_timeout(Some(Duration::from_secs(5)));
        let Ok(cred) = SchannelCred::builder().cert(cert).acquire(Direction::Inbound) else {
            return;
        };
        let mut handshake = TlsBuilder::new().accept(cred, sock);
        let mut tls = loop {
            match handshake {
                Ok(tls) => break tls,
                Err(schannel::tls_stream::HandshakeError::Interrupted(mid)) => {
                    handshake = mid.handshake();
                }
                Err(_) => return,
            }
        };
        let Some(head) = read_http_head(&mut tls) else {
            return;
        };
        let is_ws = header_value(&head, "Upgrade")
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
        if is_ws {
            mock_ws(&mut tls, &head);
        } else {
            mock_http(&mut tls, head, accepts, probe_ready);
        }
    }

    struct MockServer {
        port: u16,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start(accepts: Arc<AtomicUsize>, probe_ready: bool) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("绑定 mock 端口");
            let port = listener.local_addr().expect("读取 mock 端口").port();
            listener.set_nonblocking(true).expect("设置非阻塞监听");
            let cert = mock_cert();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = stop.clone();
            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((sock, _)) => {
                            let cert = cert.clone();
                            let accepts = accepts.clone();
                            thread::spawn(move || {
                                mock_handle_conn(cert, sock, accepts, probe_ready)
                            });
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn run_accept_e2e(probe_ready: bool) {
        let accepts = Arc::new(AtomicUsize::new(0));
        let server = MockServer::start(accepts.clone(), probe_ready);
        let creds = Creds {
            port: server.port,
            token: "e2e_secret_tok".into(),
        };
        let state = Arc::new(SharedState::new());
        state.set_enabled(true);

        let st_clone = state.clone();
        let creds_clone = creds.clone();
        let t_worker = thread::spawn(move || {
            let mut client = LcuClient::new();
            let st_hook = st_clone.clone();
            client.set_socket_hook(move |tcp| st_hook.set_http_socket(tcp));
            let mut w = WindowState::new();
            run_ws(&st_clone, &mut w, &mut client, &creds_clone)
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        while state.accepted.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
            if t_worker.is_finished() {
                break;
            }
        }
        if state.accepted.load(Ordering::SeqCst) < 1 {
            state.stop();
            let out = t_worker.join();
            panic!("worker 提前结束: {out:?}");
        }
        assert_eq!(
            state.accepted.load(Ordering::SeqCst),
            1,
            "应通过真实 TLS + WebSocket/HTTP 自动接受对局"
        );

        // 等 WS 事件推完，验证同一局不会被二次提交
        thread::sleep(Duration::from_millis(200));
        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "同一 ready-check 不允许重复 POST"
        );

        // 验证 stop() 毫秒级唤醒阻塞中的 TLS WebSocket
        let stop_t0 = Instant::now();
        state.stop();
        let out = t_worker.join().expect("worker join");
        let stop_ms = stop_t0.elapsed().as_millis();
        assert!(out.is_ok(), "主动 stop 应平滑退出: {out:?}");
        assert!(
            stop_ms < 1000,
            "abort_active_io 应瞬时唤醒阻塞读（远早于 2s 读超时），实际 {stop_ms}ms"
        );
    }

    #[test]
    fn test_e2e_tls_ws_accept_against_local_mock() {
        run_accept_e2e(true);
    }

    #[test]
    fn test_e2e_ws_event_accepts_when_probe_is_empty() {
        // HTTP 探测保持 404，确保接受动作只能由 WebSocket 事件触发
        run_accept_e2e(false);
    }
}
