# -*- coding: utf-8 -*-
"""和英雄联盟客户端打交道：找凭据、发 HTTP、收 WebSocket 帧。

连接限定在 127.0.0.1，以支持使用自签证书的客户端。
国服客户端的 lockfile 是 0 字节，端口和 token 优先从进程命令行直取。
"""

import base64
import glob
import hashlib
import http.client
import json
import os
import re
import socket
import ssl
import struct
import time
import winreg

READY_CHECK = "/lol-matchmaking/v1/ready-check"
ACCEPT = "/lol-matchmaking/v1/ready-check/accept"

POLL_ON = 0.3      # 轮询兜底的间隔
REQ_TIMEOUT = 1.5  # 单次请求超时；客户端卡顿时靠它尽快让位
TRANSPORT_ERRORS = (OSError, http.client.HTTPException)

# ---------------------------------------------------------------- 找凭据

_RE_PORT = re.compile(r"--app-port=(\d+)")
_RE_TOKEN = re.compile(r"--remoting-auth-token=([\w\-]+)")

LOG_HEAD_BYTES = 120_000   # 启动参数只在文件头，读整个日志纯属浪费
LOG_SCAN_FILES = 5         # 最新的几个日志里找：helper 日志常比 Ux 主日志更新
DIRS_TTL = 30.0

_dirs_cache = None


def _reg_install_path():
    for hive, key in (
        (winreg.HKEY_CURRENT_USER, r"Software\Tencent\LOL"),
        (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Tencent\LOL"),
        (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Tencent\LOL"),
    ):
        try:
            with winreg.OpenKey(hive, key) as k:
                p = winreg.QueryValueEx(k, "InstallPath")[0]
                if p and os.path.isdir(p):
                    yield p
        except OSError:
            pass


def install_dirs():
    global _dirs_cache
    now = time.monotonic()
    if _dirs_cache and now - _dirs_cache[1] < DIRS_TTL:
        return _dirs_cache[0]
    out, seen = [], set()
    for p in list(_reg_install_path()) + [
        r"C:\Riot Games\League of Legends",
        r"D:\Riot Games\League of Legends",
    ]:
        k = os.path.normcase(os.path.abspath(p))
        if k not in seen and os.path.isdir(p):
            seen.add(k)
            out.append(p)
    _dirs_cache = (out, now)
    return out


def client_logs(root):
    """安装目录下的候选日志，新到旧。

    不按体积过滤：参数在文件头 120KB 里，日志再大也读得到；一旦把长会话的
    日志排除掉，就会拿上一次会话的旧 token 去连，永远连不上。
    """
    files = []
    for pat in ("LeagueClient/*.log", "*.log", "Logs/*.log", "Logs/LeagueClient Logs/*.log"):
        files.extend(glob.glob(os.path.join(root, pat)))
    stamped = []
    for f in files:
        try:
            stamped.append((os.path.getmtime(f), f))
        except OSError:
            continue          # 扫描瞬间被轮转删掉了
    stamped.sort(reverse=True)
    return [f for _, f in stamped]


def creds_from_logs(root):
    for f in client_logs(root)[:LOG_SCAN_FILES]:
        try:
            with open(f, "r", encoding="utf-8", errors="ignore") as fh:
                head = fh.read(LOG_HEAD_BYTES)
        except OSError:
            continue
        mp, mt = _RE_PORT.search(head), _RE_TOKEN.search(head)
        if mp and mt:
            return int(mp.group(1)), mt.group(1)
    return None


def creds_from_lockfile(root):
    for p in (os.path.join(root, "lockfile"),
              os.path.join(root, "LeagueClient", "lockfile")):
        try:
            with open(p, "r", encoding="utf-8", errors="ignore") as f:
                parts = f.read().strip().split(":")
            if len(parts) >= 4 and parts[2].isdigit():
                return int(parts[2]), parts[3]
        except OSError:
            pass
    return None


def creds_from_process(procs):
    """从运行中的 LeagueClientUx 命令行直接取 (port, token)。

    零磁盘 IO、零注册表依赖，也永远不会读到已关闭会话的历史端口。
    """
    from . import win32
    for name, pid in procs:
        if name != "leagueclientux.exe":
            continue
        cmd = win32.get_process_cmdline(pid)
        if not cmd:
            continue
        mp, mt = _RE_PORT.search(cmd), _RE_TOKEN.search(cmd)
        if mp and mt:
            return int(mp.group(1)), mt.group(1)
    return None


def discover():
    """返回 (port, token)；客户端未运行或找不到凭据时返回 None。

    层级递进，每层都比上一层贵：
    1. 进程快照（纯内存，< 0.2ms）：没有 LeagueClient 进程就直接返回 None，
       不碰磁盘也不开网络——游戏没开时这里就是 0 开销。
    2. 命令行直取：拿到端口和 token，最准也最快。
    3. 命令行读不到（如客户端提权运行）：从进程实际目录找 lockfile / 活跃日志。
    4. 再兜底：注册表里的安装目录。
    """
    from . import win32
    procs = win32.find_processes(("leagueclientux.exe", "leagueclient.exe"))
    if not procs:
        return None

    c = creds_from_process(procs)
    if c:
        return c

    roots = []
    for _, pid in procs:
        p = win32.get_process_path(pid)
        if p:
            d = os.path.dirname(p)
            roots.extend([d, os.path.dirname(d)])

    for r in roots:
        if os.path.isdir(r):
            c = creds_from_lockfile(r) or creds_from_logs(r)
            if c:
                return c

    for root in install_dirs():
        c = creds_from_lockfile(root) or creds_from_logs(root)
        if c:
            return c
    return None


# ---------------------------------------------------------------- HTTP

SSL_CONTEXT = ssl.create_default_context()
SSL_CONTEXT.check_hostname = False
SSL_CONTEXT.verify_mode = ssl.CERT_NONE


def decode(body):
    """响应体解析。空体或非 JSON（错误页之类）当作没有数据，
    不能让它冒充连接故障——那会白白重连一次并把异常抛给上层。"""
    if not body:
        return None
    try:
        return json.loads(body)
    except ValueError:
        return None


class LcuClient:
    """和客户端保持一条 keep-alive 连接：握手一次要几十毫秒，轮询时很浪费。"""

    def __init__(self, connect_timeout=2.0):
        self.connect_timeout = connect_timeout
        self.conn = None
        self.creds = None

    def _connect(self, creds):
        self.conn = http.client.HTTPSConnection(
            "127.0.0.1", creds[0], timeout=self.connect_timeout, context=SSL_CONTEXT)
        self.creds = creds

    def close(self):
        if self.conn:
            try:
                self.conn.close()
            except Exception:
                pass
            self.conn = None
            self.creds = None

    def _apply_timeout(self, timeout):
        """改已建好长连接的超时。

        只设 conn.timeout 是无效的——它只在建 socket 时被读一次，
        复用中的连接必须直接改 socket。
        """
        self.conn.timeout = timeout
        sock = self.conn.sock
        if sock is not None:
            sock.settimeout(timeout)

    def request(self, creds, method, path, timeout=REQ_TIMEOUT):
        """返回 (http_status, json)。只对可以安全重发的 GET 自动重试。"""
        if self.creds != creds or self.conn is None:
            self.close()
            self._connect(creds)
        auth = base64.b64encode(("riot:%s" % creds[1]).encode()).decode()
        headers = {"Authorization": "Basic " + auth, "Accept": "application/json"}
        attempts = 2 if method == "GET" else 1
        for attempt in range(attempts):
            try:
                self._apply_timeout(timeout)
                self.conn.request(method, path, headers=headers)
                r = self.conn.getresponse()
                return r.status, decode(r.read())
            except TRANSPORT_ERRORS:
                self.close()
                if attempt + 1 == attempts:
                    raise
                self._connect(creds)


# ---------------------------------------------------------------- WebSocket

SUBSCRIPTION = '[5, "OnJsonApiEvent"]'
MAX_FRAME = 16 * 1024 * 1024      # 坏帧头里的长度不能把进程拖死
MAX_MESSAGE = 32 * 1024 * 1024    # 分片拼起来的上限
MAX_HEADER = 64 * 1024            # 握手响应头上限
WS_GUID = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class WebSocketUnauthorized(ConnectionError):
    pass


def _recv(sock):
    chunk = sock.recv(65536)
    if not chunk:
        raise ConnectionError("ws 已断开")
    return chunk


def read_frame(sock, inbox):
    """从共享缓冲 inbox（单元素列表）解析一帧，返回 (fin, opcode, payload)。

    收到的字节实时存进 inbox：recv 超时发生在半帧中间时，已收字节留在缓冲里，
    下次从正确位置接着解析。当成局部变量丢掉的话，后面的帧尾会被当成本帧头，
    整条连接永久错位。
    """
    while len(inbox[0]) < 2:
        inbox[0] += _recv(sock)
    b1, b2 = inbox[0][0], inbox[0][1]
    fin, op = bool(b1 & 0x80), b1 & 0x0F
    ln, off = b2 & 0x7F, 2
    if ln == 126:
        while len(inbox[0]) < 4:
            inbox[0] += _recv(sock)
        ln, off = struct.unpack(">H", inbox[0][2:4])[0], 4
    elif ln == 127:
        while len(inbox[0]) < 10:
            inbox[0] += _recv(sock)
        ln, off = struct.unpack(">Q", inbox[0][2:10])[0], 10
    if ln > MAX_FRAME:
        raise ConnectionError("ws 帧过大（%d 字节）" % ln)
    mask = None
    if b2 & 0x80:                 # 服务端帧一般不掩码，保险处理
        while len(inbox[0]) < off + 4:
            inbox[0] += _recv(sock)
        mask, off = inbox[0][off:off + 4], off + 4
    end = off + ln
    while len(inbox[0]) < end:
        inbox[0] += _recv(sock)
    payload = inbox[0][off:end]
    inbox[0] = inbox[0][end:]     # 整帧收完才消费缓冲
    if mask:
        payload = bytes(c ^ mask[i % 4] for i, c in enumerate(payload))
    return fin, op, payload


def _send_frame(sock, opcode, payload):
    """客户端帧必须带掩码。"""
    mask = os.urandom(4)
    first = 0x80 | opcode
    n = len(payload)
    if n < 126:
        hdr = bytes([first, 0x80 | n])
    elif n < 65536:
        hdr = bytes([first, 0x80 | 126]) + struct.pack(">H", n)
    else:
        hdr = bytes([first, 0x80 | 127]) + struct.pack(">Q", n)
    sock.sendall(hdr + mask + bytes(c ^ mask[i % 4] for i, c in enumerate(payload)))


def send_text(sock, text):
    _send_frame(sock, 1, text.encode())


def send_ping(sock):
    _send_frame(sock, 9, b"")


def send_pong(sock, payload):
    _send_frame(sock, 10, payload)


def handshake(creds):
    """建 wss 连接并订阅事件。LCU 不需要 Sec-WebSocket-Protocol。

    LCU 的 WS 底层是 WAMP：101 只代表连上了，还必须显式订阅 OnJsonApiEvent
    才会开始推事件。少了这一条，连接看起来一切正常，却永远收不到东西。
    返回 (sock, inbox)。
    """
    port, token = creds
    raw = socket.create_connection(("127.0.0.1", port), timeout=5.0)
    sock = None
    try:
        sock = SSL_CONTEXT.wrap_socket(raw)
        key = base64.b64encode(os.urandom(16)).decode()
        auth = base64.b64encode(("riot:%s" % token).encode()).decode()
        sock.sendall((
            "GET / HTTP/1.1\r\n"
            "Host: 127.0.0.1:%d\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            "Sec-WebSocket-Key: %s\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            "Authorization: Basic %s\r\n\r\n" % (port, key, auth)
        ).encode())
        resp = b""
        while b"\r\n\r\n" not in resp:
            chunk = sock.recv(4096)
            if not chunk:
                raise ConnectionError("ws 握手被断开")
            resp += chunk
            if len(resp) > MAX_HEADER:
                raise ConnectionError("ws 握手响应头过大")
        head, buf = resp.split(b"\r\n\r\n", 1)
        status_line, *header_lines = head.split(b"\r\n")
        status = status_line.split(maxsplit=2)[1:2]
        if status == [b"401"]:
            raise WebSocketUnauthorized("WebSocket 认证失败 (HTTP 401)")
        if status != [b"101"]:
            raise ConnectionError("WebSocket 握手被拒绝")
        headers = {}
        for line in header_lines:
            name, sep, value = line.partition(b":")
            if sep:
                headers[name.lower()] = value.strip()
        expected = base64.b64encode(hashlib.sha1(key.encode() + WS_GUID).digest())
        connection = headers.get(b"connection", b"").lower().split(b",")
        if (headers.get(b"sec-websocket-accept") != expected
                or headers.get(b"upgrade", b"").lower() != b"websocket"
                or b"upgrade" not in [part.strip() for part in connection]):
            raise ConnectionError("WebSocket 握手校验失败")
        send_text(sock, SUBSCRIPTION)
        return sock, [buf]
    except Exception:
        (sock or raw).close()
        raise


def _flatten(node, out):
    """递归展平事件数组。

    LCU 根订阅的推送有三种形状，全都要认：
        单个事件对象
        扁平批量数组 [{...}, {...}]
        WAMP 形 [8, "OnJsonApiEvent", {...}]，以及数组嵌数组的变体
    只认前两种的话，第三种会被整条丢弃，事件模式等于没开。
    """
    if isinstance(node, dict):
        out.append(node)
    elif isinstance(node, list):
        for item in node:
            _flatten(item, out)


def parse_events(raw):
    """把一帧 payload 解析成事件 dict 列表，坏数据返回空列表。"""
    try:
        data = json.loads(raw)
    except Exception:
        return []
    out = []
    _flatten(data, out)
    return out
