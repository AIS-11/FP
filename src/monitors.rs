//! 显示器枚举、光标定位与拓扑缓存。

use crate::win32::*;
use std::ptr::null_mut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Debug)]
pub struct MonitorSnapshot {
    pub handle: isize,
    pub bounds: ScreenRect,
    pub work: ScreenRect,
    pub is_primary: bool,
    pub dpi: u32,
    pub index: usize,
}

impl MonitorSnapshot {
    pub fn width(&self) -> i32 {
        self.bounds.width()
    }
    pub fn height(&self) -> i32 {
        self.bounds.height()
    }
    pub fn work_left(&self) -> i32 {
        self.work.left
    }
    pub fn work_top(&self) -> i32 {
        self.work.top
    }
    pub fn work_width(&self) -> i32 {
        self.work.width()
    }
    pub fn work_height(&self) -> i32 {
        self.work.height()
    }
    pub fn scale(&self) -> f64 {
        self.dpi as f64 / 96.0
    }
    pub fn display_name(&self) -> String {
        if self.is_primary {
            format!("屏幕 {}（主屏）", self.index)
        } else {
            format!("屏幕 {}", self.index)
        }
    }
    pub fn short_name(&self) -> String {
        if self.is_primary {
            format!("屏 {} · 主", self.index)
        } else {
            format!("屏 {}", self.index)
        }
    }
}

struct RawMonitor {
    handle: isize,
    bounds: ScreenRect,
    work: ScreenRect,
    is_primary: bool,
    dpi: u32,
}

unsafe extern "system" fn enum_monitor_proc(hmon: HMONITOR, _hdc: HDC, _clip: *mut RECT, lp: LPARAM) -> BOOL {
    let out = &mut *(lp as *mut Vec<RawMonitor>);
    let mut info = MONITORINFO {
        cb_size: std::mem::size_of::<MONITORINFO>() as u32,
        rc_monitor: RECT::default(),
        rc_work: RECT::default(),
        dw_flags: 0,
    };
    if GetMonitorInfoW(hmon, &mut info) != 0 {
        let mut dx: u32 = 96;
        let mut dy: u32 = 96;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 || dx == 0 {
            dx = 96;
        }
        out.push(RawMonitor {
            handle: hmon as isize,
            bounds: ScreenRect {
                left: info.rc_monitor.left,
                top: info.rc_monitor.top,
                right: info.rc_monitor.right,
                bottom: info.rc_monitor.bottom,
            },
            work: ScreenRect {
                left: info.rc_work.left,
                top: info.rc_work.top,
                right: info.rc_work.right,
                bottom: info.rc_work.bottom,
            },
            is_primary: (info.dw_flags & MONITORINFOF_PRIMARY) != 0,
            dpi: dx,
        });
    }
    1
}

/// 显示器服务：拓扑做了缓存，仅在拓扑/工作区变化时调用 `invalidate`。
pub struct MonitorService {
    cache: Option<Vec<MonitorSnapshot>>,
    pub version: u32,
}

impl MonitorService {
    pub fn new() -> Self {
        Self { cache: None, version: 0 }
    }

    pub fn invalidate(&mut self) {
        self.cache = None;
        self.version = self.version.wrapping_add(1);
    }

    pub fn get_all(&mut self) -> &[MonitorSnapshot] {
        if self.cache.is_none() {
            let mut raw: Vec<RawMonitor> = Vec::new();
            unsafe {
                EnumDisplayMonitors(
                    null_mut(),
                    null_mut(),
                    enum_monitor_proc,
                    &mut raw as *mut Vec<RawMonitor> as isize,
                );
            }
            raw.sort_by(|a, b| {
                b.is_primary
                    .cmp(&a.is_primary)
                    .then(a.bounds.left.cmp(&b.bounds.left))
                    .then(a.bounds.top.cmp(&b.bounds.top))
            });
            let list: Vec<MonitorSnapshot> = raw
                .into_iter()
                .enumerate()
                .map(|(i, r)| MonitorSnapshot {
                    handle: r.handle,
                    bounds: r.bounds,
                    work: r.work,
                    is_primary: r.is_primary,
                    dpi: r.dpi,
                    index: i + 1,
                })
                .collect();
            self.cache = Some(list);
        }
        self.cache.as_deref().unwrap_or(&[])
    }

    pub fn cursor_position() -> ScreenPoint {
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            ScreenPoint { x: pt.x, y: pt.y }
        }
    }

    pub fn get_monitor_at(&mut self, point: ScreenPoint) -> MonitorSnapshot {
        let hmon = unsafe {
            MonitorFromPoint(
                POINT { x: point.x, y: point.y },
                MONITOR_DEFAULTTONEAREST,
            )
        } as isize;
        let all = self.get_all();
        all.iter()
            .find(|m| m.handle == hmon)
            .cloned()
            .unwrap_or_else(|| all[0].clone())
    }

    pub fn get_cursor_monitor(&mut self) -> MonitorSnapshot {
        let point = Self::cursor_position();
        self.get_monitor_at(point)
    }

    pub fn from_window(&mut self, hwnd: isize) -> Option<MonitorSnapshot> {
        let hmon = unsafe { MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST) } as isize;
        self.get_all().iter().find(|m| m.handle == hmon).cloned()
    }
}
