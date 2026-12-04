# -*- coding: utf-8 -*-
"""核心逻辑的单元测试，不碰网络，也不要求客户端在运行。

    python -m unittest discover -s tests -v
"""

import os
import shutil
import socket
import struct
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from leagueauto import lcu, worker  # noqa: E402


# ---------------------------------------------------------------- WS 帧

class FrameTest(unittest.TestCase):
    def setUp(self):
        self.a, self.b = socket.socketpair()
        self.addCleanup(self.a.close)
        self.addCleanup(self.b.close)
        self.inbox = [b""]

    def _roundtrip(self, text):
        lcu.send_text(self.a, text)
        fin, op, payload = lcu.read_frame(self.b, self.inbox)
        self.assertTrue(fin)
        self.assertEqual(op, 1)
        return payload

    def test_short_frame(self):
        self.assertEqual(self._roundtrip('{"x":1}'), b'{"x":1}')

    def test_medium_frame(self):
        text = "a" * 1000
        self.assertEqual(self._roundtrip(text), text.encode())

    def test_long_frame(self):
        text = "b" * 70000
        self.assertEqual(self._roundtrip(text), text.encode())

    def test_partial_frame_keeps_buffer(self):
        """半帧超时后，已收字节必须留在共享缓冲里，否则后面整条流错位。"""
        payload = b'{"uri":"/x"}'
        frame = bytes([0x81, len(payload)]) + payload
        inbox = [frame[:4]]
        self.b.settimeout(0.05)
        with self.assertRaises(socket.timeout):
            lcu.read_frame(self.b, inbox)
        self.assertEqual(inbox[0], frame[:4])
        inbox[0] += frame[4:]
        self.b.settimeout(2.0)
        self.assertEqual(lcu.read_frame(self.b, inbox), (True, 1, payload))

    def test_oversize_frame_rejected(self):
        inbox = [bytes([0x81, 0x7F]) + struct.pack(">Q", 32 * 1024 * 1024)]
        with self.assertRaises(ConnectionError):
            lcu.read_frame(self.b, inbox)

    def test_pong_echoes_ping_payload(self):
        lcu.send_pong(self.a, b"heartbeat")
        self.assertEqual(lcu.read_frame(self.b, self.inbox), (True, 10, b"heartbeat"))


class ParseEventsTest(unittest.TestCase):
    def test_single_object(self):
        self.assertEqual(len(lcu.parse_events(b'{"uri":"/x"}')), 1)

    def test_flat_batch(self):
        self.assertEqual(len(lcu.parse_events(b'[{"uri":"/a"},{"uri":"/b"}]')), 2)

    def test_wamp_shape(self):
        """国服客户端实际的推送形状。"""
        raw = b'[8,"OnJsonApiEvent",{"uri":"/a","eventType":"Update","data":{}}]'
        events = lcu.parse_events(raw)
        self.assertEqual([e["uri"] for e in events], ["/a"])

    def test_wamp_nested_batch(self):
        raw = b'[8,"OnJsonApiEvent",[{"uri":"/a"},{"uri":"/b"}]]'
        self.assertEqual([e["uri"] for e in lcu.parse_events(raw)], ["/a", "/b"])

    def test_garbage(self):
        for raw in (b"", b"<html>", b"{} {}"):
            self.assertEqual(lcu.parse_events(raw), [], raw)


# ---------------------------------------------------------------- 凭据发现

class CredsTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="lcu-creds-")
        self.addCleanup(shutil.rmtree, self.dir, True)
        self._write("a_LeagueClientUx.log",
                    '[Info] cmd: LeagueClientUx.exe "--app-port=51234" '
                    '"--remoting-auth-token=AbC-123_xyz"\n')

    def _write(self, name, text):
        d = os.path.join(self.dir, "LeagueClient")
        os.makedirs(d, exist_ok=True)
        path = os.path.join(d, name)
        with open(path, "w", encoding="utf-8") as f:
            f.write(text)
        return path

    def test_log(self):
        self.assertEqual(lcu.creds_from_logs(self.dir), (51234, "AbC-123_xyz"))

    def test_flag_order_does_not_matter(self):
        self._write("b.log", "--remoting-auth-token=tokEN42 --app-port=6001\n")
        self.assertEqual(lcu.creds_from_logs(self.dir), (6001, "tokEN42"))

    def test_newest_log_wins(self):
        old = self._write("z_old.log", "--app-port=1111 --remoting-auth-token=old\n")
        os.utime(old, (1, 1))
        self.assertEqual(lcu.creds_from_logs(self.dir), (51234, "AbC-123_xyz"))

    def test_large_log_still_scanned(self):
        """大日志不能因为体积被跳过，否则会退回上一次会话的 token。"""
        big = self._write("0_big.log",
                          "--app-port=7000 --remoting-auth-token=biggish\n" + "x" * 50000)
        os.utime(big, (9e9, 9e9))         # 明确让它在最新的位置
        self.assertEqual(lcu.creds_from_logs(self.dir), (7000, "biggish"))

    def test_lockfile(self):
        with open(os.path.join(self.dir, "LeagueClient", "lockfile"), "w") as f:
            f.write("LeagueClient:1234:45678:secret:https")
        self.assertEqual(lcu.creds_from_lockfile(self.dir), (45678, "secret"))

    def test_empty_lockfile(self):
        """国服客户端的 lockfile 是 0 字节。"""
        open(os.path.join(self.dir, "LeagueClient", "lockfile"), "w").close()
        self.assertIsNone(lcu.creds_from_lockfile(self.dir))

    def test_no_process_returns_none(self):
        """客户端进程未运行时直接返回 None，绝不扫历史日志造成僵尸端口重试。"""
        from leagueauto import win32
        old_find = win32.find_processes
        try:
            win32.find_processes = lambda names: []
            self.assertIsNone(lcu.discover())
        finally:
            win32.find_processes = old_find

    def test_creds_from_process_cmdline(self):
        """直接从进程命令行提取凭据，0 磁盘 IO。"""
        from leagueauto import win32
        old_find, old_cmd = win32.find_processes, win32.get_process_cmdline
        try:
            win32.find_processes = lambda names: [("leagueclientux.exe", 9999)]
            win32.get_process_cmdline = lambda pid: (
                'LeagueClientUx.exe "--app-port=32100" '
                '"--remoting-auth-token=procToken_99"')
            self.assertEqual(lcu.discover(), (32100, "procToken_99"))
        finally:
            win32.find_processes = old_find
            win32.get_process_cmdline = old_cmd


class DecodeTest(unittest.TestCase):
    def test_json(self):
        self.assertEqual(lcu.decode(b'{"a":1}'), {"a": 1})

    def test_empty(self):
        self.assertIsNone(lcu.decode(b""))

    def test_non_json_body(self):
        """错误页之类的响应不能冒充连接故障。"""
        self.assertIsNone(lcu.decode(b"<html>oops</html>"))


class RequestTest(unittest.TestCase):
    def test_post_response_loss_is_not_replayed(self):
        first = Mock()
        first.getresponse.side_effect = ConnectionResetError()
        client = lcu.LcuClient()
        with patch.object(lcu.http.client, "HTTPSConnection", return_value=first) as connect:
            with self.assertRaises(ConnectionResetError):
                client.request((1, "t"), "POST", lcu.ACCEPT)
        connect.assert_called_once()
        first.request.assert_called_once()
        self.assertIsNone(client.conn)

    def test_get_retries_after_stale_connection(self):
        first, second = Mock(), Mock()
        first.getresponse.side_effect = ConnectionResetError()
        second.getresponse.return_value = Mock(status=200, read=Mock(return_value=b"{}"))
        client = lcu.LcuClient()
        with patch.object(lcu.http.client, "HTTPSConnection", side_effect=[first, second]):
            self.assertEqual(client.request((1, "t"), "GET", lcu.READY_CHECK), (200, {}))
        first.request.assert_called_once()
        second.request.assert_called_once()


# ---------------------------------------------------------------- 接受逻辑

class AcceptTest(unittest.TestCase):
    def setUp(self):
        self.posts = []
        self.status = 204
        self.old_request, self.old_log = worker.CLIENT.request, worker.log
        worker.CLIENT.request = self._fake_request
        worker.log = lambda msg: None
        worker.W.reset()
        worker.STATE.set(enabled=True)
        worker.STATE.accepted = 0
        self.addCleanup(self._restore)

    def _restore(self):
        worker.CLIENT.request = self.old_request
        worker.log = self.old_log
        worker.W.reset()

    def _fake_request(self, creds, method, path, timeout=2.0):
        self.posts.append(path)
        if isinstance(self.status, Exception):
            raise self.status
        return self.status, None

    def _handle(self, *, snapshot=True):
        ready = {"state": "InProgress", "playerResponse": "None", "gameId": 123}
        return worker.handle(ready, (1, "t"), snapshot=snapshot)

    def test_success_then_latched(self):
        self.assertEqual(self._handle(), worker.ACCEPT_OK)
        self.assertEqual(worker.STATE.accepted, 1)
        self.assertEqual(self._handle(), worker.ACCEPT_DONE)
        self.assertEqual(len(self.posts), 1, "同一局不能重复 POST")

    def test_reset_allows_next_game(self):
        self._handle()
        worker.W.reset()
        self.assertEqual(self._handle(), worker.ACCEPT_OK)

    def test_latch_expires(self):
        self._handle()
        worker.W.decided_at -= worker.WindowState.SAFETY_TIMEOUT + 1
        self.assertEqual(self._handle(snapshot=False), worker.ACCEPT_COOL)
        self.assertEqual(self._handle(), worker.ACCEPT_OK)

    def test_client_rejection_latches(self):
        self.status = 404
        self.assertEqual(self._handle(), worker.ACCEPT_DONE)
        self.assertEqual(self._handle(), worker.ACCEPT_DONE)
        self.assertEqual(len(self.posts), 1)

    def test_server_error_cools_then_retries(self):
        self.status = 503
        self.assertEqual(self._handle(), worker.ACCEPT_COOL)
        self.assertFalse(worker.W.latched(), "5xx 不该上锁")
        self.assertEqual(self._handle(), worker.ACCEPT_COOL)
        self.assertEqual(len(self.posts), 1)
        worker.W.verify_at = 0.0
        self.assertEqual(self._handle(), worker.ACCEPT_COOL)
        self.assertEqual(len(self.posts), 2)

    def test_unauthorized(self):
        self.status = 401
        self.assertEqual(self._handle(), worker.ACCEPT_RETRY)
        self.assertFalse(worker.W.latched())

    def test_connection_error(self):
        self.status = ConnectionResetError("boom")
        self.assertEqual(self._handle(), worker.ACCEPT_COOL)
        self.assertIsNotNone(worker.W.verify_at)

    def test_uncertain_post_requires_current_snapshot_before_retry(self):
        self.status = ConnectionResetError()
        self.assertEqual(self._handle(snapshot=False), worker.ACCEPT_COOL)
        worker.W.verify_at = 0.0
        self.status = 204
        self.assertEqual(self._handle(snapshot=False), worker.ACCEPT_COOL)
        self.assertEqual(len(self.posts), 1)
        self.assertEqual(self._handle(), worker.ACCEPT_OK)
        self.assertEqual(len(self.posts), 2)

    def test_transient_status_does_not_latch(self):
        for status in (302, 408, 425, 429, 503):
            with self.subTest(status=status):
                worker.W.reset()
                self.status = status
                self.assertEqual(self._handle(), worker.ACCEPT_COOL)
                self.assertFalse(worker.W.latched())


# ---------------------------------------------------------------- 判据

class ActionableTest(unittest.TestCase):
    def test_invalid_is_dead(self):
        self.assertFalse(worker._actionable({"state": "Invalid"}))

    def test_terminal_states_are_dead(self):
        """已全员确认或有人拒绝等终态窗口不能发起接受，防止引发 500。"""
        for state in ("EveryoneReady", "StrangerDeliberated", "Error"):
            self.assertFalse(worker._actionable({"state": state}))

    def test_stranger_not_ready_is_live(self):
        """队友还没点接受 ≠ 窗口结束，这时仍必须接受。"""
        for state in ("StrangerNotReady", "InProgress"):
            self.assertTrue(worker._actionable({"state": state}))

    def test_unknown_state_passes(self):
        for state in ("InProgress", "Whatever", None):
            self.assertTrue(worker._actionable({"state": state}))

    def test_unanswered(self):
        for value in (None, "None", ""):
            self.assertTrue(worker._unanswered({"playerResponse": value}))
        for value in ("Accepted", "Declined"):
            self.assertFalse(worker._unanswered({"playerResponse": value}))

    def test_only_dead_states_reset(self):
        """只有作废状态才解锁。EveryoneReady 是正常通关，解锁会让重播事件二次 POST。"""
        for state in ("StrangerDeliberated", "Invalid", "Error"):
            self.assertTrue(worker._window_closed({"state": state}))
        for state in ("EveryoneReady", "StrangerNotReady", "InProgress"):
            self.assertFalse(worker._window_closed({"state": state}))


# ---------------------------------------------------------------- 窗口生命周期

class WindowTest(unittest.TestCase):
    """一轮 ready-check 的解锁时机。锁太松会重复 POST 吃 500，太紧会漏接下一局。"""

    def setUp(self):
        worker.W.reset()
        worker.STATE.set(enabled=True)
        self.old_request, self.old_log = worker.CLIENT.request, worker.log
        worker.log = lambda msg: None
        self.posts = []
        worker.CLIENT.request = self._fake_request
        self.addCleanup(self._restore)

    def _restore(self):
        worker.CLIENT.request = self.old_request
        worker.log = self.old_log
        worker.W.reset()

    def _fake_request(self, creds, method, path, timeout=2.0):
        self.posts.append(path)
        return 204, None

    def _live(self, **kw):
        info = {"state": "InProgress", "playerResponse": "None", "gameId": 111}
        info.update(kw)
        return info

    def test_handle_accepts_unanswered(self):
        self.assertEqual(worker.handle(self._live(), (1, "t")), worker.ACCEPT_OK)
        self.assertEqual(len(self.posts), 1)

    def test_handle_skips_answered(self):
        """自己手点过就不再抢。"""
        worker.handle(self._live(playerResponse="Accepted"), (1, "t"))
        self.assertEqual(self.posts, [])

    def test_handle_skips_dead_states(self):
        for state in ("EveryoneReady", "StrangerDeliberated", "Invalid", "Error"):
            worker.handle(self._live(state=state), (1, "t"))
        self.assertEqual(self.posts, [], "作废窗口不该发 POST")

    def test_handle_respects_switch(self):
        worker.STATE.set(enabled=False)
        worker.handle(self._live(), (1, "t"))
        self.assertEqual(self.posts, [], "开关关着就不接受")

    def test_new_game_id_unlocks(self):
        """换 gameId = 新对局，必须立刻解锁；没有 Delete 事件也不能漏接。"""
        worker.handle(self._live(gameId=111), (1, "t"))
        self.assertTrue(worker.W.latched())

        worker.handle(self._live(gameId=222), (1, "t"))
        self.assertEqual(len(self.posts), 2, "gameId 变了就必须接受新一局")

    def test_same_game_id_keeps_latch(self):
        """同一局的重复推送不能把锁冲掉，否则会重复 POST。"""
        worker.handle(self._live(gameId=777), (1, "t"))
        for _ in range(5):
            worker.handle(self._live(gameId=777), (1, "t"))
        self.assertEqual(len(self.posts), 1)

    def test_missing_game_id_is_harmless(self):
        worker.handle(self._live(), (1, "t"))
        worker.handle({"state": "InProgress", "playerResponse": "None"}, (1, "t"))
        self.assertEqual(len(self.posts), 1, "字段缺失时不该误解锁")

    def test_numeric_and_string_game_ids_refer_to_same_window(self):
        worker.handle(self._live(gameId=111), (1, "t"))
        worker.handle(self._live(gameId="111"), (1, "t"))
        worker.handle(self._live(gameId=0), (1, "t"))
        self.assertEqual(len(self.posts), 1)

    def test_empty_update_is_ignored(self):
        worker.handle({}, (1, "t"))
        self.assertEqual(self.posts, [])

    def test_http_response_recovers_new_window_without_delete_or_id(self):
        worker.handle(self._live(gameId=None), (1, "t"))
        worker.handle(self._live(gameId=None, playerResponse="Accepted"), (1, "t"), snapshot=True)
        worker.handle(self._live(gameId=None), (1, "t"), snapshot=True)
        self.assertEqual(len(self.posts), 2)

    def test_duplicate_create_with_same_id_keeps_latch(self):
        worker.handle(self._live(), (1, "t"), created=True)
        worker.handle(self._live(), (1, "t"), created=True)
        self.assertIsNone(worker.W.verify_at)
        self.assertEqual(len(self.posts), 1)

    def test_duplicate_create_without_id_confirms_existing_answer(self):
        ready = self._live(gameId=None)
        worker.handle(ready, (1, "t"), created=True)
        worker.handle(ready, (1, "t"), created=True)
        self.assertIsNotNone(worker.W.verify_at)
        worker.W.verify_at = 0.0
        worker.handle(self._live(gameId=None, playerResponse="Accepted"), (1, "t"), snapshot=True)
        self.assertIsNone(worker.W.verify_at)
        self.assertEqual(len(self.posts), 1)

    def test_create_without_id_or_delete_checks_for_new_window(self):
        ready = self._live(gameId=None)
        worker.handle(ready, (1, "t"), created=True)
        worker.handle(ready, (1, "t"), created=True)
        verify_at = worker.W.verify_at
        worker.handle(ready, (1, "t"), created=True)
        self.assertEqual(worker.W.verify_at, verify_at)
        self.assertEqual(len(self.posts), 1)
        worker.W.verify_at = 0.0
        worker.handle(ready, (1, "t"), snapshot=True)
        self.assertEqual(len(self.posts), 2)

    def test_create_with_first_id_checks_for_new_window(self):
        worker.handle(self._live(gameId=None), (1, "t"), created=True)
        worker.handle(self._live(), (1, "t"), created=True)
        self.assertEqual(len(self.posts), 1)
        self.assertIsNotNone(worker.W.verify_at)
        worker.W.verify_at = 0.0
        worker.handle(self._live(), (1, "t"), snapshot=True)
        self.assertEqual(len(self.posts), 2)

    def test_stop_suppresses_a_late_ready_event(self):
        old_stop = worker._stop
        with patch.object(worker, "_stop") as stop:
            stop.is_set.return_value = True
            worker.handle(self._live(), (1, "t"))
        self.assertIs(worker._stop, old_stop)
        self.assertEqual(self.posts, [])

    def test_dead_state_unlocks_immediately(self):
        """有人拒绝后客户端会立刻重开窗口，此时必须已经解锁。"""
        worker.handle(self._live(gameId=111), (1, "t"))
        self.assertTrue(worker.W.latched())

        worker.handle(self._live(state="StrangerDeliberated", gameId=111), (1, "t"))
        self.assertFalse(worker.W.latched())

        worker.handle(self._live(gameId=111), (1, "t"))   # 重开且 gameId 未变
        self.assertEqual(len(self.posts), 2)

    def test_everyone_ready_keeps_latch(self):
        """全员就绪是正常通关，不解锁，避免残留事件触发第二次 POST。"""
        worker.handle(self._live(gameId=111), (1, "t"))
        worker.handle(self._live(state="EveryoneReady", gameId=111), (1, "t"))
        self.assertTrue(worker.W.latched())

    def test_reset_clears_cooldown(self):
        worker.W.defer()
        worker.W.reset()
        self.assertIsNone(worker.W.verify_at, "上一局的核对不能带进下一局")


class WebSocketLoopTest(unittest.TestCase):
    def test_continuous_unrelated_frames_do_not_delay_probes(self):
        now = 100.0
        probes = []
        stream = Mock()
        worker.STATE.set(True)

        def probe(_):
            probes.append(now)

        def read_frame(*_):
            nonlocal now
            now += 1.0
            return True, (8 if now == 116.0 else 1), b'{"uri":"/unrelated"}'

        with (patch.object(worker, "W", worker.WindowState()),
              patch.object(worker, "_wake", threading.Event()),
              patch.object(worker, "_probe", side_effect=probe),
              patch.object(worker.time, "monotonic", side_effect=lambda: now),
              patch.object(lcu, "handshake", return_value=(stream, [b""])),
              patch.object(lcu, "read_frame", side_effect=read_frame),
              patch.object(lcu, "send_ping") as ping):
            worker.run_ws((1, "t"))
        self.assertEqual(probes, [100.0, 105.0, 110.0, 115.0])
        ping.assert_called_once_with(stream)
        stream.close.assert_called_once()


class ReconnectTest(unittest.TestCase):
    """客户端重启换了端口之后，应该立刻重连 WS，而不是等满 30 秒。"""

    def test_new_port_retries_ws_immediately(self):
        calls = []
        current = [("1111", "a")]
        old = (worker.run_ws, worker.CLIENT.request, lcu.discover,
               worker.log, worker._stop)
        worker.run_ws = lambda creds: calls.append(creds[0])
        worker.CLIENT.request = self._fail
        lcu.discover = lambda: current[0]
        worker.log = lambda msg: None
        worker._stop = threading.Event()
        worker.STATE.set(enabled=True)   # 关着时主循环不轮询，这里验证开着的行为
        thread = threading.Thread(target=worker.worker, daemon=True)
        try:
            thread.start()
            deadline = time.time() + 10
            while len(calls) < 1 and time.time() < deadline:
                time.sleep(0.05)
            current[0] = ("2222", "b")          # 客户端重启，端口变了
            while len(calls) < 2 and time.time() < deadline:
                time.sleep(0.05)
        finally:
            worker.stop()
            thread.join(2)
            (worker.run_ws, worker.CLIENT.request, lcu.discover,
             worker.log, worker._stop) = old

        self.assertEqual(calls[:2], ["1111", "2222"], "换端口后应立刻重连 WS")
        self.assertFalse(thread.is_alive())

    @staticmethod
    def _fail(*args, **kwargs):
        raise ConnectionRefusedError("no client")

    def test_unauthorized_http_refreshes_credentials_before_retry(self):
        first, second = (1, "old"), (1, "new")
        stop = threading.Event()
        client = Mock()
        client.request.side_effect = [(401, None), (200, {"state": "InProgress"}), (204, None)]

        def wait(seconds=None):
            if seconds == lcu.POLL_ON:
                stop.set()

        worker.STATE.set(True)
        with (patch.object(worker, "W", worker.WindowState()),
              patch.object(worker, "CLIENT", client),
              patch.object(worker, "_stop", stop),
              patch.object(worker, "_wait", side_effect=wait),
              patch.object(worker, "run_ws") as ws,
              patch.object(lcu, "discover", side_effect=[first, second])):
            ws.return_value = None
            worker._run()
        self.assertEqual([c.args[0] for c in ws.call_args_list], [first, second])
        self.assertEqual([c.args for c in client.request.call_args_list], [
            (first, "GET", lcu.READY_CHECK),
            (second, "GET", lcu.READY_CHECK),
            (second, "POST", lcu.ACCEPT),
        ])

    def test_pause_waits_and_wake_reconnects(self):
        client = Mock()
        stop = threading.Event()
        worker.STATE.set(False)

        def wait(seconds=None):
            self.assertIsNone(seconds)
            client.close.assert_called_once()
            worker.STATE.set(True)

        def connect(_):
            stop.set()

        with (patch.object(worker, "CLIENT", client),
              patch.object(worker, "W", worker.WindowState()),
              patch.object(worker, "_stop", stop),
              patch.object(worker, "_wait", side_effect=wait) as sleeper,
              patch.object(worker, "run_ws", side_effect=connect) as ws,
              patch.object(lcu, "discover", return_value=(1, "t")) as discover):
            worker._run()
        sleeper.assert_called_once_with()
        discover.assert_called_once_with()
        ws.assert_called_once_with((1, "t"))
        client.request.assert_not_called()


if __name__ == "__main__":
    unittest.main()
