//! 窗口落位引擎：把任意进程的顶层窗口移动到目标显示器并居中在工作区内。

use crate::monitors::{MonitorService, MonitorSnapshot};
use crate::win32::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub struct PlacementState {
    placing: HashSet<isize>,
    handled_at: HashMap<isize, Instant>,
}

impl PlacementState {
    pub fn new() -> Self {
        Self {
            placing: HashSet::new(),
            handled_at: HashMap::new(),
        }
    }

    pub fn is_placing(&self, hwnd: isize) -> bool {
        self.placing.contains(&hwnd)
    }

    pub fn was_handled_recently(&self, hwnd: isize) -> bool {
        self.handled_at
            .get(&hwnd)
            .map(|t| t.elapsed() < Duration::from_millis(1500))
            .unwrap_or(false)
    }

    fn remember(&mut self, hwnd: isize) {
        if self.handled_at.len() > 128 {
            self.handled_at.clear();
        }
        self.handled_at.insert(hwnd, Instant::now());
    }
}

pub struct PendingReassert {
    pub hwnd: isize,
    pub target: MonitorSnapshot,
    pub stage: u8,
    pub due: Instant,
}

/// 将窗口落到目标显示器工作区中央；`only_if_on_other` 为 true 时，窗口已在目标屏则不动。
/// 返回值表示是否发生了实际移动。
#[allow(clippy::too_many_arguments)]
pub fn place_on_monitor(
    monitors: &mut MonitorService,
    state: &mut PlacementState,
    reasserts: &mut Vec<PendingReassert>,
    hwnd: isize,
    target: &MonitorSnapshot,
    only_if_on_other: bool,
    schedule_reassert: bool,
) -> bool {
    if hwnd == 0 || !state.placing.insert(hwnd) {
        return false;
    }
    let moved = place_inner(monitors, state, reasserts, hwnd, target, only_if_on_other, schedule_reassert);
    state.placing.remove(&hwnd);
    moved
}

fn place_inner(
    monitors: &mut MonitorService,
    state: &mut PlacementState,
    reasserts: &mut Vec<PendingReassert>,
    hwnd: isize,
    target: &MonitorSnapshot,
    only_if_on_other: bool,
    schedule_reassert: bool,
) -> bool {
    unsafe {
        let h = hwnd as HWND;
        if IsWindow(h) == 0 {
            return false;
        }

        if only_if_on_other {
            if let Some(current) = monitors.from_window(hwnd) {
                if current.handle == target.handle {
                    state.remember(hwnd);
                    return false;
                }
            }
        }

        let mut wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            flags: 0,
            show_cmd: 0,
            pt_min_position: POINT::default(),
            pt_max_position: POINT::default(),
            rc_normal_position: RECT::default(),
        };
        if GetWindowPlacement(h, &mut wp) == 0 {
            return false;
        }

        // 最小化时 GetWindowRect 返回 -32000 之类的无效坐标，先还原
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }

        let maximized = IsZoomed(h) != 0 || wp.show_cmd == SW_MAXIMIZE as u32;

        let mut normal = wp.rc_normal_position;
        let mut normal_w = normal.width();
        let mut normal_h = normal.height();
        if normal_w <= 0 || normal_h <= 0 {
            if GetWindowRect(h, &mut normal) == 0 {
                return false;
            }
            normal_w = normal.width();
            normal_h = normal.height();
        }
        if normal_w <= 0 || normal_h <= 0 {
            return false;
        }

        let target_dpi = target.dpi.max(96) as f64;
        let mut source_dpi = GetDpiForWindow(h);
        if source_dpi < 96 {
            source_dpi = 96;
        }
        let scale = target_dpi / source_dpi as f64;

        let work_w = target.work_width();
        let work_h = target.work_height();
        if work_w <= 0 || work_h <= 0 {
            return false;
        }

        let mut width = (normal_w as f64 * scale).round() as i32;
        let mut height = (normal_h as f64 * scale).round() as i32;
        width = width.clamp(320.min(work_w), work_w);
        height = height.clamp(200.min(work_h), work_h);

        let x = target.work_left() + (work_w - width) / 2;
        let y = target.work_top() + (work_h - height) / 2;

        // 最大化窗口先还原成普通状态，挪到目标屏后再最大化
        if maximized {
            ShowWindow(h, SW_SHOWNOACTIVATE);
        }

        SetWindowPos(
            h,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );

        if maximized {
            ShowWindow(h, SW_MAXIMIZE);
        }

        state.remember(hwnd);
        if schedule_reassert {
            reasserts.push(PendingReassert {
                hwnd,
                target: target.clone(),
                stage: 0,
                due: Instant::now() + Duration::from_millis(300),
            });
        }
        true
    }
}

/// 处理到期的二次校正：部分应用（Chrome / Electron / Office）启动后会延迟恢复自己的位置，
/// 只有它们又跑回别的屏时才拉回目标屏。第 0 阶段结束后追加第 1 阶段（+800ms）。
pub fn process_reasserts(
    monitors: &mut MonitorService,
    state: &mut PlacementState,
    reasserts: &mut Vec<PendingReassert>,
) {
    let now = Instant::now();
    let mut due: Vec<PendingReassert> = Vec::new();
    let mut rest: Vec<PendingReassert> = Vec::new();
    for r in reasserts.drain(..) {
        if r.due <= now {
            due.push(r);
        } else {
            rest.push(r);
        }
    }
    *reasserts = rest;

    for r in due {
        unsafe {
            let h = r.hwnd as HWND;
            if IsWindow(h) == 0 || IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
                continue;
            }
        }
        let on_target = monitors
            .from_window(r.hwnd)
            .map(|m| m.handle == r.target.handle)
            .unwrap_or(false);
        if !on_target {
            place_on_monitor(monitors, state, reasserts, r.hwnd, &r.target, true, false);
        }
        if r.stage == 0 {
            reasserts.push(PendingReassert {
                hwnd: r.hwnd,
                target: r.target,
                stage: 1,
                due: Instant::now() + Duration::from_millis(800),
            });
        }
    }
}
