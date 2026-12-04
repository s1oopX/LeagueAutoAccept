# -*- coding: utf-8 -*-
"""优先监听 WebSocket 事件，定期查询状态，断线时轮询。"""

import socket
import threading
import time
import traceback

from . import common, lcu

log = common.log

# ---- 节拍与超时 ----
WS_READ_TIMEOUT = 2.0     # 单次读超时
WS_RETRY_AFTER = 30.0     # WS 断开后这么久内只走轮询
PING_EVERY = 15.0         # WS 心跳间隔
PROBE_EVERY = 5.0         # WS 已连接时的查询间隔
VERIFY_GAP = 2.0          # 等客户端更新状态后再确认
DISCOVER_WAIT = 2.0       # 客户端未运行时的重试间隔
WS_IDLE_LIMIT = 30.0      # 连接一直收不到任何帧时重连

ACCEPT_OK, ACCEPT_DONE, ACCEPT_RETRY, ACCEPT_COOL = "ok", "done", "retry", "cool"

# 对局作废的终态。客户端会立刻重开一个新的 ready-check，往往不发 Delete 事件，
# 看到这几个状态必须解锁，否则上一局的锁会把新窗口挡在门外，直接漏掉这一局。
_DEAD_STATES = ("StrangerDeliberated", "Invalid", "Error")


class State:
    """界面与后台共用的开关。接局计数由后台独占。"""

    def __init__(self):
        self._lock = threading.Lock()
        self._enabled = False
        self.accepted = 0

    def set(self, enabled):
        with self._lock:
            self._enabled = enabled

    def is_enabled(self):
        with self._lock:
            return self._enabled


class WindowState:
    """一轮 ready-check 的生命周期。

    终态锁定当前窗口。连续 25 秒没有结束信号时，以当前 HTTP 状态为准。
    """

    SAFETY_TIMEOUT = 25.0

    def __init__(self):
        self.last_sig = None
        self.reset()

    def reset(self):
        self.game_id = None
        self.decided_at = None
        self.verify_at = None
        self.confirmed_answer = False

    def note_game(self, game_id):
        if game_id is None:
            return
        if self.game_id is not None and self.game_id != game_id:
            self.reset()
        self.game_id = game_id

    def latched(self):
        return (self.decided_at is not None
                and time.monotonic() - self.decided_at <= self.SAFETY_TIMEOUT)

    def mark(self):
        self.decided_at = time.monotonic()
        self.verify_at = None

    def defer(self):
        self.verify_at = time.monotonic() + VERIFY_GAP


STATE = State()
W = WindowState()
CLIENT = lcu.LcuClient()

_stop = threading.Event()
_wake = threading.Event()


def start():
    threading.Thread(target=worker, daemon=True).start()


def stop():
    _stop.set()
    _wake.set()


def wake():
    _wake.set()


def _wait(seconds=None):
    if _wake.wait(seconds):
        _wake.clear()
        return True
    return False


def _running():
    return not _stop.is_set() and STATE.is_enabled()


# ---------------------------------------------------------------- 判据

def _actionable(info):
    """这个 ready-check 还值不值得发接受请求。

    白名单（要求必须是 InProgress）看着更严谨，但客户端版本一旦换掉 state 的
    取值就会永远不接受——沉默失效比多发一次 POST 可怕得多。未知值一律放行，
    最坏也只是拿到 4xx 后上锁。
    """
    state = info.get("state")
    return state != "EveryoneReady" and state not in _DEAD_STATES


def _unanswered(info):
    return info.get("playerResponse") in (None, "None", "")


def _window_closed(info):
    return info.get("state") in _DEAD_STATES


def _game_id(info):
    value = info.get("gameId")
    if type(value) is int:
        value = str(value)
    return value if isinstance(value, str) and value not in ("", "0") else None


# ---------------------------------------------------------------- 接受

def _accept(creds):
    """发送一次接局请求，按结果决定锁定、刷新凭据或核对状态。"""
    if not _running():
        return None
    try:
        code, _ = CLIENT.request(creds, "POST", lcu.ACCEPT)
    except lcu.TRANSPORT_ERRORS:
        W.defer()
        log("接局响应中断，等待当前状态确认")
        return ACCEPT_COOL
    if 200 <= code < 300:
        STATE.accepted += 1
        W.mark()
        log("已接受对局（第 %d 次）" % STATE.accepted)
        return ACCEPT_OK
    if code == 401:
        return ACCEPT_RETRY
    if 400 <= code < 500 and code not in (408, 425, 429):
        W.mark()                       # 本局已了结，锁定本窗口
        log("接受被拒绝或已结束 HTTP %s，本局锁定" % code)
        return ACCEPT_DONE
    W.defer()
    log("接受失败 HTTP %s，%.0f 秒后核对状态" % (code, VERIFY_GAP))
    return ACCEPT_COOL


def handle(info, creds, *, snapshot=False, created=False):
    """按对局状态、玩家响应和开关决定是否接局。"""
    if not isinstance(info, dict) or ("state" not in info and "playerResponse" not in info):
        return None

    sig = (info.get("state"), info.get("playerResponse"))
    if sig != W.last_sig:              # 客户端每秒推一次同值，只记变化
        W.last_sig = sig
        log("ready-check state=%r playerResponse=%r" % sig)

    if _window_closed(info):
        W.reset()
        return None

    game_id = _game_id(info)
    known_id = W.game_id
    W.note_game(game_id)
    now = time.monotonic()
    if sig[1] in ("Accepted", "Declined"):
        if not W.latched():
            W.decided_at = now
        if snapshot:
            W.confirmed_answer = True
            if W.verify_at is not None and now >= W.verify_at:
                W.verify_at = None

    if not _actionable(info) or not _unanswered(info):
        return None

    if snapshot and W.confirmed_answer and "playerResponse" in info:
        # 同一 ID 或无 ID 的窗口，HTTP 从已响应回到待响应表示新一轮。
        current_id = W.game_id
        W.reset()
        W.note_game(current_id)

    if created and None in (known_id, game_id) and W.latched() and W.verify_at is None:
        # 任一轮缺少 ID 时，用当前状态区分新一轮和重复推送。
        W.verify_at = max(now, W.decided_at + VERIFY_GAP)

    if W.verify_at is not None:
        if not snapshot or now < W.verify_at:
            return ACCEPT_COOL
        W.verify_at = None
        W.decided_at = None
    if W.latched():
        return ACCEPT_DONE
    if not snapshot and W.decided_at is not None:
        return ACCEPT_COOL

    return _accept(creds)


# ---------------------------------------------------------------- WS 主路径

def _probe(creds):
    """查询客户端当前的确认窗口。"""
    if not _running():
        return None
    status, data = CLIENT.request(creds, "GET", lcu.READY_CHECK)
    if status == 404:
        W.reset()                      # 不在对局确认环节，解锁
        return None
    if status == 401:
        return ACCEPT_RETRY
    if status == 200:
        return handle(data, creds, snapshot=True)
    return None


def run_ws(creds):
    """订阅事件，定期核对当前状态。断开后由主循环继续轮询。"""
    try:
        sock, inbox = lcu.handshake(creds)
    except lcu.WebSocketUnauthorized:
        return ACCEPT_RETRY
    log("WebSocket 已连接，进入事件驱动模式")
    try:
        last_frame = time.monotonic()
        ping_at = last_frame + PING_EVERY
        probe_at = last_frame
        message = None
        while _running():
            now = time.monotonic()
            if now - last_frame >= WS_IDLE_LIMIT:
                raise ConnectionError("WebSocket 长时间未收到帧")
            if now >= ping_at:
                lcu.send_ping(sock)
                ping_at = now + PING_EVERY
            if _wake.is_set() or now >= probe_at:
                _wake.clear()
                try:
                    if _probe(creds) == ACCEPT_RETRY:
                        return ACCEPT_RETRY
                except lcu.TRANSPORT_ERRORS:
                    pass
                now = time.monotonic()
                if W.verify_at is None:
                    probe_at = now + PROBE_EVERY
                else:
                    probe_at = W.verify_at if W.verify_at > now else now + VERIFY_GAP

            if not _running():
                break
            try:
                timeout = min(WS_READ_TIMEOUT, ping_at - now, probe_at - now)
                sock.settimeout(max(0.001, timeout))
                fin, opcode, payload = lcu.read_frame(sock, inbox)
            except socket.timeout:
                continue
            last_frame = time.monotonic()

            if opcode == 9:
                lcu.send_pong(sock, payload)
                continue
            if opcode == 8:
                return
            if opcode == 1:
                message = bytearray(payload)
            elif opcode == 0 and message is not None:
                message.extend(payload)
            else:
                continue
            if len(message) > lcu.MAX_MESSAGE:
                raise ConnectionError("WebSocket 消息过大")
            if not fin:
                continue
            data, message = message, None

            if b"ready-check" not in data:
                continue

            for event in lcu.parse_events(data):
                if event.get("uri") != lcu.READY_CHECK:
                    continue
                event_type = event.get("eventType")
                if event_type == "Delete":
                    W.reset()
                    continue
                previous_verify_at = W.verify_at
                if handle(event.get("data"), creds, created=event_type == "Create") == ACCEPT_RETRY:
                    return ACCEPT_RETRY
                if W.verify_at is not None and W.verify_at != previous_verify_at:
                    probe_at = min(probe_at, W.verify_at)
    finally:
        try:
            sock.close()
        except Exception:
            pass


# ---------------------------------------------------------------- 主循环

def worker():
    try:
        _run()
    except Exception:
        log("后台异常\n" + traceback.format_exc())
    finally:
        CLIENT.close()


def _run():
    creds = None
    failures = 0
    backoff = DISCOVER_WAIT
    ws_deadline = 0.0
    last_creds = None

    while not _stop.is_set():
        if not STATE.is_enabled():
            CLIENT.close()
            creds = None
            _wait()
            continue

        if creds is None:
            try:
                creds = lcu.discover()
            except Exception:
                log("发现凭据异常\n" + traceback.format_exc())
                _wait(DISCOVER_WAIT)
                continue

            if creds is None:
                _wait(DISCOVER_WAIT)
                continue

            if creds != last_creds:
                W.reset()
                backoff = DISCOVER_WAIT
                log("检测到客户端（端口 %s），建立连接..." % creds[0])
            last_creds = creds
            ws_deadline = 0.0

        try:
            result = None
            if _running() and time.monotonic() >= ws_deadline:
                try:
                    result = run_ws(creds)
                    failures = 0
                except lcu.TRANSPORT_ERRORS as exc:
                    log("WebSocket 不可用，退回轮询（%s）" % type(exc).__name__)
                ws_deadline = time.monotonic() + WS_RETRY_AFTER
            if result != ACCEPT_RETRY and _running():
                result = _probe(creds)
        except lcu.TRANSPORT_ERRORS as exc:
            failures += 1
            if isinstance(exc, ConnectionRefusedError) or failures >= 3:
                creds = None
                failures = 0
                CLIENT.close()
                log("端口 %s 无响应，%.0f 秒后再试" % (last_creds[0], backoff))
                _wait(backoff)
                backoff = min(backoff * 2, 10.0)
            else:
                _wait(0.5)
            continue
        if result == ACCEPT_RETRY:
            creds = None
            CLIENT.close()
            _wait(0.8)
            continue
        failures = 0
        backoff = DISCOVER_WAIT
        if _running() and _wait(lcu.POLL_ON):
            ws_deadline = 0.0
