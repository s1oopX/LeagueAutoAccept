# -*- coding: utf-8 -*-
"""Win32 常量、结构体声明与分层窗口。

Tk 的 -transparentcolor 只能整格抠像素，做不出圆角和投影，所以窗口只当画板和
事件源，画面全部由 PIL 绘制后用 UpdateLayeredWindow 贴上去。

64 位下句柄必须显式声明 argtypes/restype，否则 ctypes 按 32 位 int 截断。
"""

import ctypes
from ctypes import wintypes

u32 = ctypes.WinDLL("user32", use_last_error=True)
g32 = ctypes.WinDLL("gdi32", use_last_error=True)
k32 = ctypes.WinDLL("kernel32", use_last_error=True)

u32.GetAncestor.argtypes = [wintypes.HWND, wintypes.UINT]
u32.GetAncestor.restype = wintypes.HWND
u32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
u32.GetWindowLongW.restype = wintypes.LONG
u32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.LONG]
u32.SetWindowLongW.restype = wintypes.LONG
u32.GetDC.argtypes = [wintypes.HWND]
u32.GetDC.restype = wintypes.HDC
u32.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND, ctypes.c_int,
                             ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT]
u32.SetWindowPos.restype = wintypes.BOOL
u32.GetSystemMetrics.argtypes = [ctypes.c_int]
u32.GetSystemMetrics.restype = ctypes.c_int
g32.CreateCompatibleDC.argtypes = [wintypes.HDC]
g32.CreateCompatibleDC.restype = wintypes.HDC
g32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
g32.SelectObject.restype = wintypes.HGDIOBJ
g32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
g32.DeleteObject.restype = wintypes.BOOL

WS_EX_LAYERED = 0x00080000
GWL_EXSTYLE = -20
GA_ROOT = 2
ULW_ALPHA = 2
AC_SRC_ALPHA = 1
SWP_NOSIZE = 0x0001
SWP_NOACTIVATE = 0x0010
HWND_TOPMOST = -1
ERROR_ALREADY_EXISTS = 183

SM_CXSCREEN, SM_CYSCREEN = 0, 1
SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN = 76, 77
SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN = 78, 79


def virtual_screen():
    """整个虚拟桌面的 (x, y, w, h)，物理像素。

    副屏可以排在主屏左右两侧，此时左上角是负坐标——只拿主屏尺寸夹取的话，
    卡片永远拖不到副屏上。
    """
    x = u32.GetSystemMetrics(SM_XVIRTUALSCREEN)
    y = u32.GetSystemMetrics(SM_YVIRTUALSCREEN)
    w = u32.GetSystemMetrics(SM_CXVIRTUALSCREEN)
    h = u32.GetSystemMetrics(SM_CYVIRTUALSCREEN)
    if w <= 0 or h <= 0:
        x = y = 0
        w = u32.GetSystemMetrics(SM_CXSCREEN)
        h = u32.GetSystemMetrics(SM_CYSCREEN)
    return x, y, w, h


class BLENDFUNCTION(ctypes.Structure):
    _fields_ = [("BlendOp", ctypes.c_ubyte), ("BlendFlags", ctypes.c_ubyte),
                ("SourceConstantAlpha", ctypes.c_ubyte), ("AlphaFormat", ctypes.c_ubyte)]


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG),
                ("biHeight", wintypes.LONG), ("biPlanes", wintypes.WORD),
                ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD),
                ("biSizeImage", wintypes.DWORD), ("biXPelsPerMeter", wintypes.LONG),
                ("biYPelsPerMeter", wintypes.LONG), ("biClrUsed", wintypes.DWORD),
                ("biClrImportant", wintypes.DWORD)]


class BITMAPINFO(ctypes.Structure):
    _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", wintypes.DWORD * 3)]


u32.UpdateLayeredWindow.argtypes = [
    wintypes.HWND, wintypes.HDC, ctypes.POINTER(wintypes.POINT),
    ctypes.POINTER(wintypes.SIZE), wintypes.HDC,
    ctypes.POINTER(wintypes.POINT), wintypes.COLORREF,
    ctypes.POINTER(BLENDFUNCTION), wintypes.DWORD]
u32.UpdateLayeredWindow.restype = wintypes.BOOL
g32.CreateDIBSection.argtypes = [wintypes.HDC, ctypes.POINTER(BITMAPINFO),
                                 wintypes.UINT, ctypes.POINTER(ctypes.c_void_p),
                                 wintypes.HANDLE, wintypes.DWORD]
g32.CreateDIBSection.restype = wintypes.HBITMAP


class LayeredWindow:
    """用 UpdateLayeredWindow 贴真 alpha 图，圆角边缘才是平滑的。

    Tk 在第一次 map 时会重建 toplevel 窗口，句柄会变、扩展样式会被重置，
    所以每次绘制都重新取一遍句柄并补上 WS_EX_LAYERED。
    """

    def __init__(self, get_hwnd):
        self.get_hwnd = get_hwnd
        self.hwnd = None
        self.hdc_screen = u32.GetDC(0)
        self.hdc_mem = g32.CreateCompatibleDC(self.hdc_screen)
        self.hbmp = None
        self.old_hbmp = None
        self.ppv = None
        self.size = (0, 0)

    def refresh(self):
        h = u32.GetAncestor(self.get_hwnd(), GA_ROOT)
        if h != self.hwnd:
            self.hwnd = h
        if not h:
            return None
        ex = u32.GetWindowLongW(h, GWL_EXSTYLE)
        if not ex & WS_EX_LAYERED:
            u32.SetWindowLongW(h, GWL_EXSTYLE, ex | WS_EX_LAYERED)
        return h

    def _ensure(self, w, h):
        if self.size == (w, h) and self.hbmp:
            return
        if self.hbmp:
            # 位图还选在 DC 里时 DeleteObject 会被拒绝，必须先把旧对象换下来
            if self.old_hbmp:
                g32.SelectObject(self.hdc_mem, self.old_hbmp)
            g32.DeleteObject(self.hbmp)
        bi = BITMAPINFO()
        bi.bmiHeader.biSize = ctypes.sizeof(BITMAPINFOHEADER)
        bi.bmiHeader.biWidth = w
        bi.bmiHeader.biHeight = -h  # 负数 = top-down
        bi.bmiHeader.biPlanes = 1
        bi.bmiHeader.biBitCount = 32
        bi.bmiHeader.biCompression = 0
        self.ppv = ctypes.c_void_p()
        self.hbmp = g32.CreateDIBSection(self.hdc_mem, ctypes.byref(bi), 0,
                                         ctypes.byref(self.ppv), None, 0)
        self.old_hbmp = g32.SelectObject(self.hdc_mem, self.hbmp)
        self.size = (w, h)

    def update(self, image, x, y):
        h = self.refresh()
        if not h:
            return False
        w, hh = image.size
        self._ensure(w, hh)
        data = premultiplied_bgra(image)
        ctypes.memmove(self.ppv, data, len(data))
        blend = BLENDFUNCTION(0, 0, 255, AC_SRC_ALPHA)
        pt_dst = wintypes.POINT(x, y)
        size = wintypes.SIZE(w, hh)
        pt_src = wintypes.POINT(0, 0)
        return bool(u32.UpdateLayeredWindow(
            h, self.hdc_screen, ctypes.byref(pt_dst), ctypes.byref(size),
            self.hdc_mem, ctypes.byref(pt_src), 0, ctypes.byref(blend), ULW_ALPHA))

    def move(self, x, y):
        h = self.refresh()
        if h:
            u32.SetWindowPos(h, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)


def premultiplied_bgra(image):
    """PIL → UpdateLayeredWindow 要的 BGRA（已乘 alpha）。

    PIL 的 "RGBa" 模式就是预乘过 alpha 的 RGBA，正好是 UpdateLayeredWindow 要的格式，
    这里只是把通道顺序从 RGBA 换成 BGRA。纯 PIL 实现，省掉 numpy 那一大坨依赖。
    """
    from PIL import Image
    r, g, b, a = image.convert("RGBa").split()
    return Image.merge("RGBA", (b, g, r, a)).tobytes()


def _create_mutex(name):
    k32.CreateMutexW.argtypes = [wintypes.LPVOID, wintypes.BOOL, wintypes.LPCWSTR]
    k32.CreateMutexW.restype = wintypes.HANDLE
    # use_last_error=True + ctypes.get_last_error()：调用一返回就取错误码，
    # 中间夹的任何 Python 调用都不会把它冲掉。
    return k32.CreateMutexW(None, False, name), ctypes.get_last_error()


_mutex = None


def acquire_single_instance(name="Local\\lcu-auto-accept-single"):
    """拿不到单实例锁时返回 False。句柄保存在模块级，进程活多久就持有多久。"""
    global _mutex
    h, err = _create_mutex(name)
    _mutex = h
    if not h:
        return True          # 建互斥体都失败，宁可让用户启动也不静默退出
    return err != ERROR_ALREADY_EXISTS


# ---------------------------------------------------------------- 进程与命令行

TH32CS_SNAPPROCESS = 0x00000002
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000

ntdll = ctypes.WinDLL("ntdll", use_last_error=True)


class PROCESSENTRY32(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", wintypes.LONG),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", ctypes.c_char * 260),
    ]


class UNICODE_STRING(ctypes.Structure):
    _fields_ = [
        ("Length", wintypes.USHORT),
        ("MaximumLength", wintypes.USHORT),
        ("Buffer", ctypes.c_wchar_p),
    ]


k32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
k32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
k32.Process32First.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32)]
k32.Process32First.restype = wintypes.BOOL
k32.Process32Next.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32)]
k32.Process32Next.restype = wintypes.BOOL
k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
k32.OpenProcess.restype = wintypes.HANDLE
k32.CloseHandle.argtypes = [wintypes.HANDLE]
k32.CloseHandle.restype = wintypes.BOOL
k32.QueryFullProcessImageNameW.argtypes = [
    wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)
]
k32.QueryFullProcessImageNameW.restype = wintypes.BOOL

ntdll.NtQueryInformationProcess.argtypes = [
    wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.ULONG, ctypes.POINTER(wintypes.ULONG)
]
ntdll.NtQueryInformationProcess.restype = wintypes.LONG


def find_processes(names):
    """根据 exe 名称（不区分大小写）查找运行中进程，返回 [(exe_name, pid), ...]"""
    targets = {n.lower() for n in names}
    h = k32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if h == wintypes.HANDLE(-1).value or not h:
        return []
    pe = PROCESSENTRY32()
    pe.dwSize = ctypes.sizeof(PROCESSENTRY32)
    found = []
    try:
        if k32.Process32First(h, ctypes.byref(pe)):
            while True:
                name = pe.szExeFile.decode("gbk", "ignore").lower()
                if name in targets:
                    found.append((name, pe.th32ProcessID))
                if not k32.Process32Next(h, ctypes.byref(pe)):
                    break
    finally:
        k32.CloseHandle(h)
    return found


def get_process_cmdline(pid):
    """读取指定进程的完整启动命令行。纯内存操作，耗时 < 0.2ms。"""
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not h:
        return None
    try:
        ret_len = wintypes.ULONG()
        size = 65536
        buf = ctypes.create_string_buffer(size)
        status = ntdll.NtQueryInformationProcess(h, 60, buf, size, ctypes.byref(ret_len))
        if status != 0:
            return None
        us = UNICODE_STRING.from_buffer_copy(buf)
        if not us.Buffer or us.Length == 0:
            return None
        return us.Buffer[: us.Length // 2]
    except Exception:
        return None
    finally:
        k32.CloseHandle(h)


def get_process_path(pid):
    """获取指定进程的完整 exe 路径。"""
    h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not h:
        return None
    try:
        buf = ctypes.create_unicode_buffer(1024)
        size = wintypes.DWORD(1024)
        if k32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(size)):
            return buf.value
    except Exception:
        pass
    finally:
        k32.CloseHandle(h)
    return None

