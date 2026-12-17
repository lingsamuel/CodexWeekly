"""在当前 Windows 桌面通过 Codex Weekly 自己的托盘菜单退出，恢复面板位置。"""
import ctypes as c
from ctypes import wintypes as w
import json
import subprocess
import time


user = c.WinDLL("user32", use_last_error=True)
kernel = c.WinDLL("kernel32", use_last_error=True)
kernel.OpenProcess.restype = w.HANDLE
user.SendMessageW.restype = c.c_ssize_t
enum_callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
# tray-icon 的通知消息与窗口类名，菜单项编号由当前运行的程序动态分配。
WM_USER_TRAYICON = 6002


def installed_process(executable):
    """只允许操作目标路径下的单实例，避免误关其他目录里的便携程序。"""
    command = """
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $instances = @(Get-Process -Name CodexWeekly -ErrorAction SilentlyContinue |
        Select-Object Id, Path, Responding)
    ConvertTo-Json -InputObject $instances -Compress
    """
    output = subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive",
                                      "-Command", command], encoding="utf-8")
    instances = json.loads(output)
    if not instances:
        return None
    if len(instances) != 1 or str(executable).casefold() != (instances[0]["Path"] or "").casefold():
        raise RuntimeError("存在其他路径或多个 Codex Weekly 实例，无法安全替换。")
    if not instances[0]["Responding"]:
        raise RuntimeError("已安装的 Codex Weekly 暂时无响应。")
    return instances[0]["Id"]


def windows(pid):
    found = {}
    owner = w.DWORD()
    text = c.create_unicode_buffer(256)

    @enum_callback
    def visit(handle, _):
        hwnd = w.HWND(handle)
        user.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == pid:
            user.GetClassNameW(hwnd, text, len(text))
            if text.value in ("tray_icon_app", "#32768"):
                found[text.value] = hwnd
            user.GetWindowTextW(hwnd, text, len(text))
            if text.value == "Codex Weekly Overlay":
                found["overlay"] = hwnd
            elif text.value.startswith("Codex Weekly ·") and user.IsWindowVisible(hwnd):
                found["dashboard"] = hwnd
        return True

    if not user.EnumWindows(visit, 0):
        raise c.WinError(c.get_last_error())
    return found


def wait_window(pid, name, visible=None, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        hwnd = windows(pid).get(name)
        if hwnd and (visible is None or bool(user.IsWindowVisible(hwnd)) == visible):
            return hwnd
        time.sleep(.05)
    raise RuntimeError(f"等待 Codex Weekly 窗口超时，{name}")


def post(hwnd, message, wp=0, lp=0):
    if not user.PostMessageW(hwnd, message, wp, lp):
        raise c.WinError(c.get_last_error())


def quit_app(pid):
    """解析当前托盘的退出菜单项，不依赖会随菜单顺序改变的命令编号。"""
    tray = windows(pid)["tray_icon_app"]
    process = w.HANDLE(kernel.OpenProcess(0x100000, False, pid))  # SYNCHRONIZE
    if not process:
        raise c.WinError(c.get_last_error())
    try:
        post(tray, WM_USER_TRAYICON, 0, 0x205)  # WM_RBUTTONUP
        popup = wait_window(pid, "#32768", timeout=4)
        try:
            menu = w.HMENU(user.SendMessageW(popup, 0x1E1, 0, 0))  # MN_GETHMENU
            label = c.create_unicode_buffer(128)
            for index in range(user.GetMenuItemCount(menu)):
                user.GetMenuStringW(menu, index, label, len(label), 0x400)
                if label.value.replace("&", "") == "退出 Codex Weekly":
                    command = user.GetMenuItemID(menu, index)
                    break
            else:
                raise RuntimeError("未找到托盘退出命令，已取消替换。")
        finally:
            post(popup, 0x100, 27)  # VK_ESCAPE
        post(tray, 0x111, command)  # WM_COMMAND
        if kernel.WaitForSingleObject(process, 15000) != 0:
            raise RuntimeError("托盘退出超时，请检查运行状态。")
    finally:
        kernel.CloseHandle(process)


class Placement(c.Structure):
    """Win32 WINDOWPLACEMENT 同时保存正常位置、最小化和最大化状态。"""
    _fields_ = [("length", w.UINT), ("flags", w.UINT), ("show", w.UINT),
                ("minimum", w.POINT), ("maximum", w.POINT), ("normal", w.RECT)]


def capture(pid):
    user.SetThreadDpiAwarenessContext(c.c_void_p(-4))
    handles = windows(pid)
    placement = None
    if "dashboard" in handles:
        placement = Placement(c.sizeof(Placement))
        if not user.GetWindowPlacement(handles["dashboard"], c.byref(placement)):
            raise c.WinError(c.get_last_error())
    return bool(user.IsWindowVisible(handles["overlay"])), placement


def restart(executable, overlay_visible, placement):
    """沿用应用保存的悬浮窗位置和锁定设置，仅手工还原未持久化的主面板。"""
    app = subprocess.Popen([str(executable)], cwd=executable.parent, close_fds=True)
    tray = wait_window(app.pid, "tray_icon_app")
    wait_window(app.pid, "overlay", overlay_visible)
    if placement is not None:
        post(tray, WM_USER_TRAYICON, 0, 0x202)  # WM_LBUTTONUP
        dashboard = wait_window(app.pid, "dashboard")
        if not user.SetWindowPlacement(dashboard, c.byref(placement)):
            raise c.WinError(c.get_last_error())
    if installed_process(executable) != app.pid:
        raise RuntimeError("重启后未找到预期的单实例。")
    return app.pid
