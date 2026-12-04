"""Win32 borderless popup and message loop for the card."""

import ctypes
import traceback
from ctypes import wintypes

from .common import log
from .win32 import WS_EX_LAYERED, k32, u32


WM_CLOSE = 0x0010
WM_DISPLAYCHANGE = 0x007E
WM_MOUSEMOVE = 0x0200
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
WM_RBUTTONDOWN = 0x0204
WM_CAPTURECHANGED = 0x0215
WM_TIMER = 0x0113

WM_DESTROY = 0x0002
WM_SETCURSOR = 0x0020
HTCLIENT = 1
WS_POPUP = 0x80000000
WS_EX_TOPMOST = 0x00000008
WS_EX_TOOLWINDOW = 0x00000080
SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
SWP_SHOWWINDOW = 0x0040
ANIMATION_TIMER = 1
CURSOR_IDS = {"arrow": 32512, "move": 32646, "hand": 32649}

WNDPROC = ctypes.WINFUNCTYPE(
    ctypes.c_ssize_t, wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM
)


class WNDCLASSW(ctypes.Structure):
    _fields_ = [
        ("style", wintypes.UINT),
        ("lpfnWndProc", WNDPROC),
        ("cbClsExtra", ctypes.c_int),
        ("cbWndExtra", ctypes.c_int),
        ("hInstance", wintypes.HINSTANCE),
        ("hIcon", wintypes.HICON),
        ("hCursor", wintypes.HANDLE),
        ("hbrBackground", wintypes.HBRUSH),
        ("lpszMenuName", wintypes.LPCWSTR),
        ("lpszClassName", wintypes.LPCWSTR),
    ]


def _declare(dll, name, result, *args):
    function = getattr(dll, name)
    function.restype = result
    function.argtypes = args


_declare(k32, "GetModuleHandleW", wintypes.HMODULE, wintypes.LPCWSTR)
_declare(u32, "RegisterClassW", wintypes.ATOM, ctypes.POINTER(WNDCLASSW))
_declare(u32, "UnregisterClassW", wintypes.BOOL, wintypes.LPCWSTR, wintypes.HINSTANCE)
_declare(u32, "CreateWindowExW", wintypes.HWND, wintypes.DWORD, wintypes.LPCWSTR,
         wintypes.LPCWSTR, wintypes.DWORD, ctypes.c_int, ctypes.c_int, ctypes.c_int,
         ctypes.c_int, wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID)
_declare(u32, "DefWindowProcW", ctypes.c_ssize_t, wintypes.HWND, wintypes.UINT,
         wintypes.WPARAM, wintypes.LPARAM)
_declare(u32, "DestroyWindow", wintypes.BOOL, wintypes.HWND)
_declare(u32, "GetMessageW", wintypes.BOOL, ctypes.POINTER(wintypes.MSG), wintypes.HWND,
         wintypes.UINT, wintypes.UINT)
_declare(u32, "TranslateMessage", wintypes.BOOL, ctypes.POINTER(wintypes.MSG))
_declare(u32, "DispatchMessageW", ctypes.c_ssize_t, ctypes.POINTER(wintypes.MSG))
_declare(u32, "PostQuitMessage", None, ctypes.c_int)
_declare(u32, "LoadCursorW", wintypes.HANDLE, wintypes.HINSTANCE, ctypes.c_void_p)
_declare(u32, "SetCursor", wintypes.HANDLE, wintypes.HANDLE)
_declare(u32, "SetCapture", wintypes.HWND, wintypes.HWND)
_declare(u32, "ReleaseCapture", wintypes.BOOL)
_declare(u32, "ClientToScreen", wintypes.BOOL, wintypes.HWND, ctypes.POINTER(wintypes.POINT))
_declare(u32, "SetTimer", ctypes.c_size_t, wintypes.HWND, ctypes.c_size_t,
         wintypes.UINT, ctypes.c_void_p)
_declare(u32, "KillTimer", wintypes.BOOL, wintypes.HWND, ctypes.c_size_t)


class PopupWindow:
    CLASS_NAME = "LeagueAutoAcceptCard"

    def __init__(self, x, y, width, height, on_message):
        self.hwnd = None
        self._on_message = on_message
        self._instance = k32.GetModuleHandleW(None)
        self._cursors = {name: u32.LoadCursorW(None, value) for name, value in CURSOR_IDS.items()}
        self._cursor = self._cursors["arrow"]
        self._proc = WNDPROC(self._dispatch)
        window_class = WNDCLASSW(
            lpfnWndProc=self._proc, hInstance=self._instance, hCursor=self._cursor,
            lpszClassName=self.CLASS_NAME,
        )
        if not u32.RegisterClassW(ctypes.byref(window_class)):
            raise ctypes.WinError(ctypes.get_last_error())
        self.hwnd = u32.CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            self.CLASS_NAME, "自动接受对局", WS_POPUP, x, y, width, height,
            None, None, self._instance, None,
        )
        if not self.hwnd:
            error = ctypes.get_last_error()
            u32.UnregisterClassW(self.CLASS_NAME, self._instance)
            raise ctypes.WinError(error)

    def _dispatch(self, hwnd, message, wparam, lparam):
        if message == WM_DESTROY:
            self.hwnd = None
            u32.PostQuitMessage(0)
            return 0
        if message == WM_SETCURSOR and (lparam & 0xFFFF) == HTCLIENT:
            u32.SetCursor(self._cursor)
            return 1
        if self.hwnd:
            try:
                if self._on_message(message, wparam, lparam):
                    return 0
            except Exception:
                log("界面异常\n" + traceback.format_exc())
        return u32.DefWindowProcW(hwnd, message, wparam, lparam)

    def show(self):
        flags = SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW
        if not u32.SetWindowPos(self.hwnd, None, 0, 0, 0, 0, flags):
            raise ctypes.WinError(ctypes.get_last_error())

    def run(self):
        message = wintypes.MSG()
        while True:
            status = u32.GetMessageW(ctypes.byref(message), None, 0, 0)
            if status == 0:
                return
            if status == -1:
                raise ctypes.WinError(ctypes.get_last_error())
            u32.TranslateMessage(ctypes.byref(message))
            u32.DispatchMessageW(ctypes.byref(message))

    def close(self):
        if self.hwnd and not u32.DestroyWindow(self.hwnd):
            raise ctypes.WinError(ctypes.get_last_error())

    def dispose(self):
        self.close()
        u32.UnregisterClassW(self.CLASS_NAME, self._instance)

    def set_cursor(self, name):
        self._cursor = self._cursors[name]
        u32.SetCursor(self._cursor)

    def capture(self):
        u32.SetCapture(self.hwnd)

    def release_capture(self):
        u32.ReleaseCapture()

    def client_to_screen(self, x, y):
        point = wintypes.POINT(x, y)
        if not u32.ClientToScreen(self.hwnd, ctypes.byref(point)):
            raise ctypes.WinError(ctypes.get_last_error())
        return point.x, point.y

    def start_animation(self, interval):
        if not u32.SetTimer(self.hwnd, ANIMATION_TIMER, interval, None):
            raise ctypes.WinError(ctypes.get_last_error())

    def stop_animation(self):
        u32.KillTimer(self.hwnd, ANIMATION_TIMER)
