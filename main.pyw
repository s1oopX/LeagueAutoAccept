# -*- coding: utf-8 -*-
"""自动接受对局 —— 程序入口。

单实例检查 → 读配置并先设好开关 → 起后台线程 → 开界面。
开关必须在起线程之前落定：worker 一启动就会去找客户端，
若等界面建好再恢复开关，启动瞬间正好弹出的对局会被漏掉。
"""

import sys
import traceback

from leagueauto import common   # 导入即设置 DPI 感知，必须早于任何窗口
from leagueauto import ui, worker
from leagueauto.win32 import acquire_single_instance


def main():
    if not acquire_single_instance():
        return 0
    cfg = common.load_cfg()
    worker.STATE.set(enabled=bool(cfg.get("enabled", True)))
    worker.start()
    try:
        ui.run(cfg)
    except Exception:
        common.log("崩溃\n" + traceback.format_exc())
        raise
    finally:
        worker.stop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
