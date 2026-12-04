# -*- coding: utf-8 -*-
"""自动接受对局：走 LCU 本地接口，外加一张只有开关的小卡片。

    common   配置 / 日志 / DPI
    lcu      找凭据、HTTP、WebSocket 帧
    worker   后台线程：事件驱动 + 轮询兜底
    win32    Win32 声明、分层窗口、单实例
    ui       卡片界面
"""

__version__ = "2.0.0"
