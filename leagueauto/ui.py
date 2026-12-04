# -*- coding: utf-8 -*-
"""极简卡片界面。

Tk 只负责窗口和鼠标事件，画面全部由 PIL 绘制后用 UpdateLayeredWindow 贴上去。
静态底图只渲染一次，滑钮预生成 13 档帧，静止时 CPU 占用为 0。
"""

import os
import time
import traceback

from . import common, worker
from .win32 import LayeredWindow, virtual_screen

log = common.log

# ---- 布局（逻辑像素，绘制前乘 DPI 缩放比）----
CARD_W_L, CARD_H_L = 224, 46
RADIUS_L, SHADOW_PAD_L = 13, 14
TRACK_W_L, TRACK_H_L = 36, 20
TRACK_RIGHT_L = 16                # 滑钮到卡片右边缘
TITLE_LEFT_L = 18                 # 标题距左边缘
SNAP_L = 14                       # 拖到距屏幕边缘小于此值时贴边

# ---- 纯白极简配色 ----
CARD_BG = (255, 255, 255, 255)
BORDER_COLOR = (226, 226, 232, 255)
TITLE_COLOR = (24, 24, 27, 255)
GREEN = (34, 197, 94)
TRACK_OFF = (228, 228, 235)
TRACK_BORDER_OFF = (214, 214, 222)
TRACK_BORDER_ON = (28, 175, 80)

ANIM_MS = 160                     # 滑钮滑动动画时长
STEPS = 13                        # 滑钮档数
KNOB_SS = 4                       # 滑钮超采样倍数
TICK_ACTIVE_MS = 16               # 动画中的重绘间隔

FONT_PATH = r"C:\Windows\Fonts\msyh.ttc"
FONT_FALLBACK = r"C:\Windows\Fonts\msyh.ttf"


class Card:
    def __init__(self, cfg):
        import tkinter as tk
        from PIL import Image, ImageDraw, ImageFilter, ImageFont

        self.tk, self.Image, self.ImageDraw = tk, Image, ImageDraw
        self.ImageFilter, self.ImageFont = ImageFilter, ImageFont
        self.cfg = cfg

        self.S = common.dpi_scale()
        self.vx, self.vy, self.vw, self.vh = virtual_screen()

        self.root = tk.Tk()
        self.root.overrideredirect(True)
        self.root.attributes("-topmost", True)
        self.root.configure(bg="#010203")   # ULW 会盖满整块，这个颜色不可见
        # 进程已是 PMv2 感知，Tk 默认还会按 1.25 再缩一次，坐标就和物理像素对不上
        try:
            self.root.tk.call("tk", "scaling", 1.0)
        except Exception:
            pass
        self.root.withdraw()
        self.win = LayeredWindow(lambda: self.root.winfo_id())

        self._layout()

        x, y = cfg.get("x"), cfg.get("y")
        if isinstance(x, int) and isinstance(y, int):
            self.pos = [x, y]
        else:
            self.pos = [self.vx + self.vw - self.WIN_W - self._px(20),
                        self.vy + self.vh - self.WIN_H - self._px(96)]
        self._clamp_into_desktop()

        position = float(worker.STATE.is_enabled())
        self.state = {"pos": position, "from": position, "to": position, "t0": 0.0}
        self._animation = None
        self.press = {"x": 0, "y": 0, "wx": 0, "wy": 0, "moved": False, "on_knob": False}

    # ------------------------------------------------------------ 布局
    def _px(self, v):
        return int(round(v * self.S))

    def _layout(self):
        px = self._px
        self.CARD_W, self.CARD_H = px(CARD_W_L), px(CARD_H_L)
        self.RAD = px(RADIUS_L)
        self.PAD = px(SHADOW_PAD_L)
        self.WIN_W = self.CARD_W + self.PAD * 2
        self.WIN_H = self.CARD_H + self.PAD * 2
        self.TRACK_W, self.TRACK_H = px(TRACK_W_L), px(TRACK_H_L)
        self.TX = self.CARD_W - px(TRACK_RIGHT_L) - self.TRACK_W
        self.TY = (self.CARD_H - self.TRACK_H) // 2
        self.F_TITLE = self._font(12.5)
        self.CHROME = self._build_chrome()
        self.KNOB = self._build_knob_frames()

    def _font(self, size):
        path = FONT_PATH if os.path.exists(FONT_PATH) else FONT_FALLBACK
        try:
            return self.ImageFont.truetype(path, self._px(size), index=1)  # 粗体
        except Exception:
            try:
                return self.ImageFont.truetype(path, self._px(size), index=0)
            except Exception:
                return self.ImageFont.load_default()

    def _build_chrome(self):
        """投影 + 卡片底 + 标题。只渲染一次，之后每帧 copy()。"""
        Image, ImageDraw, ImageFilter = self.Image, self.ImageDraw, self.ImageFilter
        px, CARD_W, CARD_H, RAD = self._px, self.CARD_W, self.CARD_H, self.RAD
        im = Image.new("RGBA", (self.WIN_W, self.WIN_H), (0, 0, 0, 0))

        # 三层阴影：接触层勾轮廓，延展层做柔和，远层做环境光
        for blur, offset, alpha in ((px(2), px(1), 20),
                                    (px(8), px(3), 26),
                                    (px(16), px(5), 18)):
            pad = blur * 2
            w, h = CARD_W + pad * 2, CARD_H + pad * 2
            mask = Image.new("L", (w, h), 0)
            ImageDraw.Draw(mask).rounded_rectangle(
                [pad, pad, w - pad - 1, h - pad - 1], radius=RAD, fill=255)
            layer = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            layer.putalpha(mask.filter(ImageFilter.GaussianBlur(blur))
                           .point(lambda v, a=alpha: int(v * a / 255)))
            im.alpha_composite(layer, ((self.WIN_W - w) // 2,
                                       (self.WIN_H - h) // 2 + offset))

        card = Image.new("RGBA", (CARD_W, CARD_H), (0, 0, 0, 0))
        d = ImageDraw.Draw(card)
        d.rounded_rectangle([0, 0, CARD_W - 1, CARD_H - 1], radius=RAD,
                            fill=CARD_BG, outline=BORDER_COLOR, width=max(1, px(1)))
        d.text((px(TITLE_LEFT_L), CARD_H // 2), "自动接受对局",
               font=self.F_TITLE, fill=TITLE_COLOR, anchor="lm")
        im.alpha_composite(card, (self.PAD, self.PAD))
        return im

    def _build_knob_frames(self):
        """4x 超采样抗锯齿滑钮，预生成全部档位后 LANCZOS 缩回。"""
        Image, ImageDraw = self.Image, self.ImageDraw
        px = self._px
        w, h = self.TRACK_W * KNOB_SS, self.TRACK_H * KNOB_SS
        frames = []
        for i in range(STEPS):
            t = i / (STEPS - 1)
            im = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            d = ImageDraw.Draw(im)
            fill = tuple(int(TRACK_OFF[k] + (GREEN[k] - TRACK_OFF[k]) * t) for k in range(3))
            border = tuple(int(TRACK_BORDER_OFF[k]
                               + (TRACK_BORDER_ON[k] - TRACK_BORDER_OFF[k]) * t)
                           for k in range(3))
            d.rounded_rectangle([0, 0, w - 1, h - 1], radius=h // 2,
                                fill=fill + (255,), outline=border + (255,), width=KNOB_SS)

            # 滑块：白玉圆片 + 落盘阴影，滑到位有实体感
            r = h / 2 - px(2.2) * KNOB_SS
            pad = h / 2
            cx = pad + t * (w - 2 * pad)
            d.ellipse([cx - r, h / 2 - r + KNOB_SS, cx + r, h / 2 + r + KNOB_SS],
                      fill=(0, 0, 0, 28))
            d.ellipse([cx - r, h / 2 - r, cx + r, h / 2 + r],
                      fill=(255, 255, 255, 255), outline=(0, 0, 0, 16), width=KNOB_SS)
            frames.append(im.resize((self.TRACK_W, self.TRACK_H), Image.LANCZOS))
        return frames

    # ------------------------------------------------------------ 位置
    def _clamp_into_desktop(self):
        """夹进整个虚拟桌面。副屏在左侧时左上角是负坐标，必须用虚拟桌面边界。"""
        self.vx, self.vy, self.vw, self.vh = virtual_screen()
        self.pos[0] = max(self.vx, min(self.pos[0], self.vx + self.vw - self.WIN_W))
        self.pos[1] = max(self.vy, min(self.pos[1], self.vy + self.vh - self.WIN_H))

    def _apply_geometry(self):
        """尺寸交给 Tk，位置尽量也给出。

        Tk 把负的 X/Y 解释成「距右/下边缘的距离」，副屏在左侧时坐标就是负的，
        这时只给尺寸，位置交给随后的 UpdateLayeredWindow（绝对坐标）。
        """
        x, y = self.pos
        if x >= 0 and y >= 0:
            self.root.geometry("%dx%d+%d+%d" % (self.WIN_W, self.WIN_H, x, y))
        else:
            self.root.geometry("%dx%d" % (self.WIN_W, self.WIN_H))

    # ------------------------------------------------------------ 渲染
    def render(self):
        im = self.CHROME.copy()
        idx = max(0, min(STEPS - 1, int(round(self.state["pos"] * (STEPS - 1)))))
        im.alpha_composite(self.KNOB[idx], (self.PAD + self.TX, self.PAD + self.TY))
        return im

    def present(self):
        self.win.update(self.render(), self.pos[0], self.pos[1])

    def _tick(self):
        self._animation = None
        progress = min(1.0, (time.monotonic() * 1000 - self.state["t0"]) / ANIM_MS)
        span = self.state["to"] - self.state["from"]
        self.state["pos"] = self.state["from"] + span * (1.0 - (1.0 - progress) ** 3)
        try:
            self.present()
        finally:
            if progress < 1.0:
                self._animation = self.root.after(TICK_ACTIVE_MS, self._tick)

    # ------------------------------------------------------------ 交互
    def _in_toggle_zone(self, x, y):
        """只有右侧滑钮区响应开关，左侧纯拖拽手柄——杜绝挪位置时误关。"""
        return x - self.PAD >= self.TX - self._px(8)

    def _set_cursor(self, name):
        try:
            self.root.configure(cursor=name)
        except Exception:
            pass

    def _toggle(self):
        on = not worker.STATE.is_enabled()
        worker.STATE.set(enabled=on)
        worker.wake()
        self.cfg["enabled"] = on
        common.save_cfg(self.cfg)
        log("开关 -> %s" % ("开" if on else "关"))
        self.state["from"] = self.state["pos"]
        self.state["to"] = float(on)
        self.state["t0"] = time.monotonic() * 1000
        if self._animation is None:
            self._animation = self.root.after_idle(self._tick)

    def _save_pos(self):
        self.cfg["x"], self.cfg["y"] = self.pos[0], self.pos[1]
        common.save_cfg(self.cfg)

    def _quit(self):
        worker.stop()
        self._save_pos()
        self.root.destroy()

    def _on_press(self, e):
        self.press.update(x=e.x_root, y=e.y_root, wx=self.pos[0], wy=self.pos[1],
                          moved=False, on_knob=self._in_toggle_zone(e.x, e.y))

    def _on_drag(self, e):
        dx, dy = e.x_root - self.press["x"], e.y_root - self.press["y"]
        if not self.press["moved"] and abs(dx) <= 4 and abs(dy) <= 4:
            return
        if not self.press["moved"]:
            self.press["moved"] = True
            self._set_cursor("fleur")     # 只有真拖起来了才换移动光标

        self.vx, self.vy, self.vw, self.vh = virtual_screen()
        nx, ny = self.press["wx"] + dx, self.press["wy"] + dy

        snap = self._px(SNAP_L)           # 靠近屏幕边缘时磁吸贴合
        if abs(nx - self.vx) < snap:
            nx = self.vx
        elif abs(nx + self.WIN_W - (self.vx + self.vw)) < snap:
            nx = self.vx + self.vw - self.WIN_W
        if abs(ny - self.vy) < snap:
            ny = self.vy
        elif abs(ny + self.WIN_H - (self.vy + self.vh)) < snap:
            ny = self.vy + self.vh - self.WIN_H

        self.pos[0] = max(self.vx, min(nx, self.vx + self.vw - self.WIN_W))
        self.pos[1] = max(self.vy, min(ny, self.vy + self.vh - self.WIN_H))
        self.win.move(self.pos[0], self.pos[1])

    def _on_release(self, e):
        if self.press["moved"]:
            self._save_pos()
            self._set_cursor("arrow")
            return
        # 按下与松手都要在滑钮上才算点击：从左侧拖到滑钮上松手不该误切换
        if self.press["on_knob"] and self._in_toggle_zone(e.x, e.y):
            self._toggle()

    def _on_motion(self, e):
        if not self.press["moved"]:
            self._set_cursor("hand2" if self._in_toggle_zone(e.x, e.y) else "arrow")

    # ------------------------------------------------------------ 启动
    def run(self):
        root = self.root
        root.bind("<ButtonPress-1>", self._on_press)
        root.bind("<B1-Motion>", self._on_drag)
        root.bind("<ButtonRelease-1>", self._on_release)
        root.bind("<Motion>", self._on_motion)
        root.bind("<Button-3>", lambda e: self._quit())   # 右键直接退出

        self._apply_geometry()
        root.deiconify()
        root.update()                 # Tk 在这步会重建窗口，句柄变了
        self.present()

        # 打包后没有控制台，Tk 回调里的异常必须落日志
        root.report_callback_exception = (
            lambda *a: log("界面异常\n" + "".join(traceback.format_exception(*a))))
        log("界面启动 dpi=%s scale=%.2f 开关=%s"
            % (common.DPI_MODE, self.S, worker.STATE.is_enabled()))
        root.protocol("WM_DELETE_WINDOW", self._quit)
        root.mainloop()


def run(cfg):
    """显示卡片并进入消息循环。cfg 由入口读好传入，位置和开关都会写回它。"""
    Card(cfg).run()

