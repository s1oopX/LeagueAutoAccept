# -*- coding: utf-8 -*-
"""配置、日志、DPI 感知——项目里唯一碰系统环境的地方。

DPI 感知在导入时立刻设置：必须在任何窗口创建之前生效。所以这个模块
要先于 tkinter 被导入（main.pyw 里已经排好顺序）。
"""

import ctypes
import json
import os
import threading
import time
import traceback

APP_NAME = "lcu-auto-accept"
CFG_DIR = os.path.join(os.environ.get("APPDATA") or os.path.expanduser("~"), APP_NAME)
CFG_PATH = os.path.join(CFG_DIR, "config.json")
LOG_PATH = os.path.join(CFG_DIR, "app.log")
LOG_MAX_BYTES = 512 * 1024

_log_lock = threading.Lock()      # 界面线程和后台线程都会写日志
_log_dir_ready = False


def log(msg):
    global _log_dir_ready
    with _log_lock:
        try:
            if not _log_dir_ready:
                os.makedirs(CFG_DIR, exist_ok=True)
                _log_dir_ready = True
            try:
                if os.path.exists(LOG_PATH) and os.path.getsize(LOG_PATH) > LOG_MAX_BYTES:
                    os.replace(LOG_PATH, LOG_PATH + ".1")
            except OSError:
                pass              # 轮转失败也要把这一条写进去
            with open(LOG_PATH, "a", encoding="utf-8") as f:
                f.write("%s %s\n" % (time.strftime("%Y-%m-%d %H:%M:%S"), msg))
        except Exception:
            pass                  # 日志都写不进去，没有更下层可兜


def load_cfg():
    try:
        with open(CFG_PATH, "r", encoding="utf-8") as f:
            cfg = json.load(f)
        return cfg if isinstance(cfg, dict) else {}
    except Exception:
        return {}


def save_cfg(cfg):
    """先写临时文件再替换：写到一半被杀也不会留下半截 JSON。"""
    tmp = CFG_PATH + ".tmp"
    try:
        os.makedirs(CFG_DIR, exist_ok=True)
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(cfg, f, ensure_ascii=False, indent=2)
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, CFG_PATH)
    except Exception:
        log("保存配置失败\n" + traceback.format_exc())
        try:
            os.remove(tmp)
        except OSError:
            pass


# ---------------------------------------------------------------- DPI

def _set_dpi_awareness():
    try:
        if ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4)):
            return "per-monitor-v2"
    except Exception:
        pass
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
        return "system"
    except Exception:
        pass
    try:
        ctypes.windll.user32.SetProcessDPIAware()
        return "legacy"
    except Exception:
        return "none"


DPI_MODE = _set_dpi_awareness()


def dpi_scale():
    try:
        d = ctypes.windll.user32.GetDpiForSystem()
        if d:
            return d / 96.0
    except Exception:
        pass
    return 1.0
