//! 筛选值得接管的顶层应用窗口，过滤系统窗口、工具窗口、后台 UWP 窗口等噪音。

use crate::win32::*;
use std::ffi::c_void;

const BLOCKED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "ApplicationManager_DesktopShellWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "XamlExplorerHostIslandWindow",
    "TaskListThumbnailWnd",
    "Tooltips_class32",
    "#32768",
    "IME",
    "MSCTFIME UI",
    "SysShadow",
    "Base_PowerMessageWindow",
    "NarratorHelperWindow",
    "Shell_InputSwitchTopLevelWindow",
    "EdgeUiInputTopWndClass",
];

pub fn is_eligible_top_level_window(window: isize, own_pid: u32) -> bool {
    unsafe {
        let hwnd = window as HWND;
        if window == 0 || IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == own_pid {
            return false;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return false;
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return false;
        }
        if is_cloaked(hwnd) {
            return false;
        }
        if is_blocked_class(hwnd) {
            return false;
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return false;
        }
        if rc.width() < 60 || rc.height() < 40 {
            return false;
        }
        true
    }
}

unsafe fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    );
    hr >= 0 && cloaked != 0
}

unsafe fn is_blocked_class(hwnd: HWND) -> bool {
    let mut buf = [0u16; 128];
    let len = GetClassNameW(hwnd, buf.as_mut_ptr(), 128);
    if len <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&buf[..len as usize]);
    BLOCKED_CLASSES.iter().any(|c| c.eq_ignore_ascii_case(&name))
}
