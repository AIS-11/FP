//! 命令行自检入口（ScreenPilot.exe --selftest）：
//! 枚举显示器，并用落位引擎把一个测试窗口移到鼠标所在屏，结果写入 %TEMP%\ScreenPilot-rs-selftest.txt。

use crate::monitors::MonitorService;
use crate::placement::{self, PlacementState};
use crate::win32::*;
use std::fs;
use std::ptr::null_mut;

unsafe extern "system" fn st_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn record(lines: &mut Vec<String>, pass: &mut bool, cond: bool, msg: &str) {
    lines.push(format!(
        "{}{}",
        if cond { "[PASS] " } else { "[FAIL] " },
        msg
    ));
    if !cond {
        *pass = false;
    }
}

fn finish(lines: &mut Vec<String>, pass: bool) -> i32 {
    lines.push(String::from(if pass { "RESULT=PASS" } else { "RESULT=FAIL" }));
    let path = std::env::temp_dir().join("ScreenPilot-rs-selftest.txt");
    let _ = fs::write(path, lines.join("\n"));
    if pass {
        0
    } else {
        1
    }
}

pub fn run() -> i32 {
    unsafe {
    SetProcessDpiAwarenessContext(-4isize);

    let mut lines: Vec<String> = Vec::new();
    let mut pass = true;
    let mut monitors = MonitorService::new();

    let all = monitors.get_all().to_vec();
    lines.push(format!("monitors={}", all.len()));
    for m in &all {
        lines.push(format!(
            "  {} bounds=({},{},{},{}) work=({},{},{},{}) dpi={} scale={:.2}",
            m.display_name(),
            m.bounds.left,
            m.bounds.top,
            m.bounds.right,
            m.bounds.bottom,
            m.work.left,
            m.work.top,
            m.work.right,
            m.work.bottom,
            m.dpi,
            m.scale()
        ));
    }
    record(&mut lines, &mut pass, !all.is_empty(), "枚举到至少一个显示器");
    if all.is_empty() {
        return finish(&mut lines, false);
    }

    let cursor = MonitorService::cursor_position();
    let target = monitors.get_monitor_at(cursor);
    lines.push(format!(
        "cursor=({},{}) target={}",
        cursor.x,
        cursor.y,
        target.display_name()
    ));

    // 在虚拟屏左上角建一个 420x260 的测试窗口，再用落位引擎把它挪到鼠标所在屏中央
    let instance = GetModuleHandleW(null_mut());
    let class_name = wide("ScreenPilotRsSelfTest");
    let wc = WNDCLASSEXW {
        cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfn_wnd_proc: Some(st_wndproc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: instance,
        h_icon: null_mut(),
        h_cursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
        hbr_background: 6usize as HBRUSH,
        lpsz_menu_name: std::ptr::null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: null_mut(),
    };
    RegisterClassExW(&wc);
    let title = wide("ScreenPilot SelfTest");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        WS_OVERLAPPEDWINDOW,
        0,
        0,
        420,
        260,
        null_mut(),
        null_mut(),
        instance,
        null_mut(),
    );
    if hwnd.is_null() {
        record(&mut lines, &mut pass, false, "创建测试窗口失败");
        return finish(&mut lines, false);
    }
    ShowWindow(hwnd, SW_SHOWNORMAL);

    let mut wp = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        flags: 0,
        show_cmd: 0,
        pt_min_position: POINT::default(),
        pt_max_position: POINT::default(),
        rc_normal_position: RECT::default(),
    };
    GetWindowPlacement(hwnd, &mut wp);
    let before_w = wp.rc_normal_position.width();
    let before_h = wp.rc_normal_position.height();
    let mut source_dpi = GetDpiForWindow(hwnd);
    if source_dpi < 96 {
        source_dpi = 96;
    }
    lines.push(format!(
        "before rect=({},{},{},{}) sourceDpi={}",
        wp.rc_normal_position.left,
        wp.rc_normal_position.top,
        wp.rc_normal_position.right,
        wp.rc_normal_position.bottom,
        source_dpi
    ));

    let mut state = PlacementState::new();
    let mut reasserts = Vec::new();
    let moved = placement::place_on_monitor(
        &mut monitors,
        &mut state,
        &mut reasserts,
        hwnd as isize,
        &target,
        false,
        false,
    );
    record(&mut lines, &mut pass, moved, "PlaceOnMonitor 返回已移动");

    let mut rect = RECT::default();
    GetWindowRect(hwnd, &mut rect);
    lines.push(format!(
        "after rect=({},{},{},{})",
        rect.left, rect.top, rect.right, rect.bottom
    ));

    let scale = target.dpi as f64 / source_dpi as f64;
    let expected_w = ((before_w as f64 * scale).round() as i32).min(target.work_width());
    let expected_h = ((before_h as f64 * scale).round() as i32).min(target.work_height());
    let expected_x = target.work_left() + (target.work_width() - expected_w) / 2;
    let expected_y = target.work_top() + (target.work_height() - expected_h) / 2;

    record(
        &mut lines,
        &mut pass,
        ((rect.right - rect.left) - expected_w).abs() <= 2,
        &format!(
            "窗口宽度匹配（期望 {}，实际 {}）",
            expected_w,
            rect.right - rect.left
        ),
    );
    record(
        &mut lines,
        &mut pass,
        ((rect.bottom - rect.top) - expected_h).abs() <= 2,
        &format!(
            "窗口高度匹配（期望 {}，实际 {}）",
            expected_h,
            rect.bottom - rect.top
        ),
    );
    record(
        &mut lines,
        &mut pass,
        (rect.left - expected_x).abs() <= 2 && (rect.top - expected_y).abs() <= 2,
        &format!(
            "窗口在目标屏工作区居中（期望 {},{}，实际 {},{}）",
            expected_x, expected_y, rect.left, rect.top
        ),
    );
    record(
        &mut lines,
        &mut pass,
        rect.left >= target.work_left()
            && rect.top >= target.work_top()
            && rect.right <= target.work_left() + target.work_width()
            && rect.bottom <= target.work_top() + target.work_height(),
        "窗口完全落在目标屏工作区内",
    );

    let moved_again = placement::place_on_monitor(
        &mut monitors,
        &mut state,
        &mut reasserts,
        hwnd as isize,
        &target,
        true,
        false,
    );
    record(
        &mut lines,
        &mut pass,
        !moved_again,
        "窗口已在目标屏时 onlyIfOnOtherMonitor 不重复移动",
    );

    DestroyWindow(hwnd);
    finish(&mut lines, pass)
    }
}
