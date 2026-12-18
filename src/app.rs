//! 应用主控：托盘图标与菜单、WinEvent 钩子、启动器、定时器、单实例唤出。

use crate::filter;
use crate::monitors::{MonitorService, MonitorSnapshot};
use crate::placement::{self, PendingReassert, PlacementState};
use crate::settings::SettingsStore;
use crate::ui::{self, PanelUi};
use crate::win32::*;
use std::path::Path;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};

pub const CORE_CLASS: &str = "ScreenPilotRsCore";

pub const DEFAULT_LAUNCH_STATUS: &str = "点击“添加并启动…”，所选程序会在鼠标当前所在屏打开。";

const CMD_OPEN: usize = 1001;
const CMD_ADD_APP: usize = 1002;
const CMD_APP_BASE: usize = 1100;
const CMD_TOGGLE_GLOBAL: usize = 1010;
const CMD_TOGGLE_RESTORE: usize = 1011;
const CMD_EXIT: usize = 1012;

pub const TIMER_LAUNCH: usize = 2;
pub const TIMER_REASSERT: usize = 3;

pub static APP_PTR: AtomicPtr<App> = AtomicPtr::new(null_mut());

pub struct WinEventWatcher {
    show_hook: HWINEVENTHOOK,
    restore_hook: HWINEVENTHOOK,
}

impl WinEventWatcher {
    pub fn new() -> Self {
        Self {
            show_hook: null_mut(),
            restore_hook: null_mut(),
        }
    }

    /// 钩子按开关按需装卸：某个跟随开关关闭时不占用对应的系统钩子。
    pub fn update(&mut self, follow_new: bool, follow_restore: bool) {
        unsafe {
            set_hook(&mut self.show_hook, follow_new, EVENT_OBJECT_SHOW);
            set_hook(&mut self.restore_hook, follow_restore, EVENT_SYSTEM_MINIMIZEEND);
        }
    }

    pub fn dispose(&mut self) {
        unsafe {
            if !self.show_hook.is_null() {
                UnhookWinEvent(self.show_hook);
                self.show_hook = null_mut();
            }
            if !self.restore_hook.is_null() {
                UnhookWinEvent(self.restore_hook);
                self.restore_hook = null_mut();
            }
        }
    }
}

unsafe fn set_hook(slot: &mut HWINEVENTHOOK, enable: bool, event: u32) {
    if enable {
        if slot.is_null() {
            *slot = SetWinEventHook(
                event,
                event,
                null_mut(),
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
        }
    } else if !slot.is_null() {
        UnhookWinEvent(*slot);
        *slot = null_mut();
    }
}

pub struct PendingLaunch {
    pub child: Child,
    pub pid: u32,
    pub name: String,
    pub target: MonitorSnapshot,
    pub started: Instant,
}

pub struct App {
    pub ctrl_hwnd: HWND,
    pub panel: PanelUi,
    pub monitors: MonitorService,
    pub placement: PlacementState,
    pub reasserts: Vec<PendingReassert>,
    pub settings: SettingsStore,
    pub watcher: WinEventWatcher,
    pub tray_added: bool,
    pub tray_icon: HICON,
    pub taskbar_created_msg: u32,
    pub pending_launch: Option<PendingLaunch>,
    pub launch_status: String,
    pub own_pid: u32,
    pub exit_requested: bool,
}

impl App {
    pub fn refresh_hooks(&mut self) {
        self.watcher.update(
            self.settings.current.global_follow,
            self.settings.current.follow_restore,
        );
    }

    pub fn refresh_panel(&mut self) {
        if self.panel.visible {
            unsafe {
                InvalidateRect(self.panel.hwnd, null(), 0);
            }
        }
    }

    pub fn show_panel(&mut self) {
        let target = self.monitors.get_cursor_monitor();
        unsafe {
            ui::show_panel_on_monitor(self, &target);
        }
    }

    pub fn toggle_global(&mut self) {
        self.settings.current.global_follow = !self.settings.current.global_follow;
        self.after_rules_changed();
    }

    pub fn toggle_restore(&mut self) {
        self.settings.current.follow_restore = !self.settings.current.follow_restore;
        self.after_rules_changed();
    }

    fn after_rules_changed(&mut self) {
        self.settings.save();
        self.refresh_hooks();
        self.refresh_panel();
    }

    pub fn ensure_reassert_timer(&mut self) {
        unsafe {
            if self.reasserts.is_empty() {
                KillTimer(self.ctrl_hwnd, TIMER_REASSERT);
            } else {
                SetTimer(self.ctrl_hwnd, TIMER_REASSERT, 100, null());
            }
        }
    }

    pub fn on_reassert_timer(&mut self) {
        {
            let App {
                monitors,
                placement,
                reasserts,
                ..
            } = self;
            placement::process_reasserts(monitors, placement, reasserts);
        }
        self.ensure_reassert_timer();
    }

    /// 从托盘/面板/对话框选择 exe 后在鼠标所在屏启动它，并轮询等待主窗口出现。
    pub fn start_launch(&mut self, path: &str) {
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let target = self.monitors.get_cursor_monitor();

        // 取消上一次尚未完成的等待（不结束已启动的进程）
        self.pending_launch = None;
        unsafe {
            KillTimer(self.ctrl_hwnd, TIMER_LAUNCH);
        }

        self.launch_status = format!("正在启动 {}，等待窗口落到{}…", name, target.display_name());
        self.refresh_panel();

        let mut cmd = std::process::Command::new(path);
        if let Some(dir) = Path::new(path).parent() {
            cmd.current_dir(dir);
        }
        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id();
                self.pending_launch = Some(PendingLaunch {
                    child,
                    pid,
                    name,
                    target,
                    started: Instant::now(),
                });
                unsafe {
                    SetTimer(self.ctrl_hwnd, TIMER_LAUNCH, 150, null());
                }
            }
            Err(e) => {
                self.launch_status = format!("启动失败：{}", e);
                self.refresh_panel();
            }
        }
    }

    pub fn on_launch_timer(&mut self) {
        enum Poll {
            Done,
            Timeout,
            Wait,
            Found(isize),
        }

        let poll = match self.pending_launch.as_mut() {
            None => Poll::Done,
            Some(p) => {
                let exited = matches!(p.child.try_wait(), Ok(Some(_)));
                let timeout = p.started.elapsed() > Duration::from_secs(12);
                if exited || timeout {
                    Poll::Timeout
                } else if let Some(hwnd) = find_main_window_for_pid(p.pid) {
                    Poll::Found(hwnd)
                } else {
                    Poll::Wait
                }
            }
        };

        match poll {
            Poll::Wait => {}
            Poll::Done => unsafe {
                KillTimer(self.ctrl_hwnd, TIMER_LAUNCH);
            },
            Poll::Timeout => {
                let name = self
                    .pending_launch
                    .take()
                    .map(|p| p.name)
                    .unwrap_or_default();
                unsafe {
                    KillTimer(self.ctrl_hwnd, TIMER_LAUNCH);
                }
                self.launch_status = format!(
                    "{} 已启动，但未在时限内找到新主窗口（若它已在运行，可能只激活了旧窗口）",
                    name
                );
                self.refresh_panel();
            }
            Poll::Found(hwnd) => {
                let Some(pending) = self.pending_launch.take() else {
                    return;
                };
                unsafe {
                    KillTimer(self.ctrl_hwnd, TIMER_LAUNCH);
                }
                let moved = {
                    let App {
                        monitors,
                        placement,
                        reasserts,
                        ..
                    } = self;
                    placement::place_on_monitor(
                        monitors,
                        placement,
                        reasserts,
                        hwnd,
                        &pending.target,
                        true,
                        true,
                    )
                };
                if moved {
                    self.ensure_reassert_timer();
                }
                self.launch_status = format!(
                    "已捕获 {} 的主窗口，目标屏：{}",
                    pending.name,
                    pending.target.display_name()
                );
                self.refresh_panel();
            }
        }
    }
}

// ---------------- 工作集回收 ----------------

pub fn trim_working_set() {
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

// ---------------- 文件名对话框 / 启动项管理 ----------------

pub unsafe fn pick_exe(owner: HWND) -> Option<String> {
    let mut buf = [0u16; 520];
    let filter: Vec<u16> = "可执行程序 (*.exe)\0*.exe\0\0".encode_utf16().collect();
    let title = wide("选择要在鼠标所在屏启动的程序");
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.struct_size = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwnd_owner = owner;
    ofn.filter = filter.as_ptr();
    ofn.file = buf.as_mut_ptr();
    ofn.max_file = buf.len() as u32;
    ofn.title = title.as_ptr();
    ofn.flags = OFN_EXPLORER
        | OFN_FILEMUSTEXIST
        | OFN_PATHMUSTEXIST
        | OFN_HIDEREADONLY
        | OFN_NOCHANGEDIR;
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

pub unsafe fn add_and_launch(app: &mut App) {
    let owner = if app.panel.visible {
        app.panel.hwnd
    } else {
        null_mut()
    };
    let Some(path) = pick_exe(owner) else {
        return;
    };
    app.settings.add_app(&path);
    app.settings.save();
    app.panel.selection = None;
    app.panel.scroll = 0;
    app.refresh_panel();
    app.start_launch(&path);
}

pub fn remove_selected(app: &mut App) {
    let Some(sel) = app.panel.selection else {
        return;
    };
    let Some(path) = app.settings.current.saved_apps.get(sel).cloned() else {
        return;
    };
    app.settings.remove_app(&path);
    app.settings.save();
    app.panel.selection = None;
    let max_scroll = app
        .settings
        .current
        .saved_apps
        .len()
        .saturating_sub(ui::VISIBLE_ROWS);
    if app.panel.scroll > max_scroll {
        app.panel.scroll = max_scroll;
    }
    app.refresh_panel();
}

// ---------------- 托盘 ----------------

pub unsafe fn register_core_class(instance: HINSTANCE) {
    let class_name = wide(CORE_CLASS);
    let wc = WNDCLASSEXW {
        cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfn_wnd_proc: Some(core_wndproc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: instance,
        h_icon: null_mut(),
        h_cursor: null_mut(),
        hbr_background: null_mut(),
        lpsz_menu_name: null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: null_mut(),
    };
    RegisterClassExW(&wc);
}

pub unsafe fn tray_add(app: &mut App) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cb_size = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.h_wnd = app.ctrl_hwnd;
    nid.u_id = 1;
    nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.u_callback_message = WM_TRAY;
    nid.h_icon = app.tray_icon;
    let tip = wide("ScreenPilot-rs · 分屏窗口助手");
    for (i, c) in tip.iter().take(127).enumerate() {
        nid.sz_tip[i] = *c;
    }
    if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
        app.tray_added = true;
    }
}

pub unsafe fn tray_remove(app: &mut App) {
    if !app.tray_added {
        return;
    }
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cb_size = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.h_wnd = app.ctrl_hwnd;
    nid.u_id = 1;
    Shell_NotifyIconW(NIM_DELETE, &nid);
    app.tray_added = false;
}

pub unsafe fn show_tray_menu(app: &mut App) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let open_text = wide("打开面板（鼠标所在屏）");
    AppendMenuW(menu, MF_STRING | MF_DEFAULT, CMD_OPEN, open_text.as_ptr());

    // 常用程序子菜单
    let sub = CreatePopupMenu();
    let apps = app.settings.current.saved_apps.clone();
    for (i, path) in apps.iter().enumerate().take(10) {
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let item = wide(&name);
        AppendMenuW(sub, MF_STRING, CMD_APP_BASE + i, item.as_ptr());
    }
    if !apps.is_empty() {
        AppendMenuW(sub, MF_SEPARATOR, 0, null());
    }
    let add_text = wide("添加程序…");
    AppendMenuW(sub, MF_STRING, CMD_ADD_APP, add_text.as_ptr());
    let sub_title = wide("在鼠标所在屏启动");
    AppendMenuW(menu, MF_POPUP, sub as usize, sub_title.as_ptr());

    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    let global_flag = MF_STRING
        | if app.settings.current.global_follow {
            MF_CHECKED
        } else {
            0
        };
    let global_text = wide("全局接管新窗口");
    AppendMenuW(menu, global_flag, CMD_TOGGLE_GLOBAL, global_text.as_ptr());

    let restore_flag = MF_STRING
        | if app.settings.current.follow_restore {
            MF_CHECKED
        } else {
            0
        };
    let restore_text = wide("最小化恢复跟随");
    AppendMenuW(menu, restore_flag, CMD_TOGGLE_RESTORE, restore_text.as_ptr());

    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    let exit_text = wide("退出");
    AppendMenuW(menu, MF_STRING, CMD_EXIT, exit_text.as_ptr());

    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    SetForegroundWindow(app.ctrl_hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        app.ctrl_hwnd,
        null(),
    );
    DestroyMenu(menu);
    PostMessageW(app.ctrl_hwnd, WM_NULL, 0, 0);

    if cmd > 0 {
        handle_command(app, cmd as usize);
    }
}

unsafe fn handle_command(app: &mut App, cmd: usize) {
    match cmd {
        CMD_OPEN => app.show_panel(),
        CMD_ADD_APP => add_and_launch(app),
        CMD_TOGGLE_GLOBAL => app.toggle_global(),
        CMD_TOGGLE_RESTORE => app.toggle_restore(),
        CMD_EXIT => exit_app(app),
        c if (CMD_APP_BASE..CMD_APP_BASE + 10).contains(&c) => {
            let idx = c - CMD_APP_BASE;
            if let Some(path) = app.settings.current.saved_apps.get(idx).cloned() {
                app.start_launch(&path);
            }
        }
        _ => {}
    }
}

// ---------------- 控制器窗口过程 ----------------

pub unsafe extern "system" fn core_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = APP_PTR.load(Ordering::Relaxed).as_mut() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_TRAY => {
            let ev = loword(lp);
            if ev == WM_LBUTTONUP {
                app.show_panel();
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(app);
            }
            0
        }
        WM_TIMER => {
            if wp == TIMER_LAUNCH {
                app.on_launch_timer();
            } else if wp == TIMER_REASSERT {
                app.on_reassert_timer();
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        m if app.taskbar_created_msg != 0 && m == app.taskbar_created_msg => {
            // 资源管理器重启后重新添加托盘图标
            app.tray_added = false;
            tray_add(app);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------- WinEvent 回调与路由 ----------------

pub unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != 0 || id_child != 0 || hwnd.is_null() {
        return;
    }
    let Some(app) = APP_PTR.load(Ordering::Relaxed).as_mut() else {
        return;
    };
    if event == EVENT_OBJECT_SHOW {
        on_window_shown(app, hwnd as isize);
    } else if event == EVENT_SYSTEM_MINIMIZEEND {
        on_window_restored(app, hwnd as isize);
    }
}

pub fn on_window_shown(app: &mut App, hwnd: isize) {
    if !app.settings.current.global_follow {
        return;
    }
    if !filter::is_eligible_top_level_window(hwnd, app.own_pid) {
        return;
    }
    if app.placement.was_handled_recently(hwnd) {
        return;
    }
    let target = app.monitors.get_cursor_monitor();
    let moved = {
        let App {
            monitors,
            placement,
            reasserts,
            ..
        } = app;
        placement::place_on_monitor(monitors, placement, reasserts, hwnd, &target, true, true)
    };
    if moved {
        app.ensure_reassert_timer();
    }
}

pub fn on_window_restored(app: &mut App, hwnd: isize) {
    if !app.settings.current.follow_restore {
        return;
    }
    if app.placement.is_placing(hwnd) {
        return;
    }
    if !filter::is_eligible_top_level_window(hwnd, app.own_pid) {
        return;
    }
    if app.placement.was_handled_recently(hwnd) {
        return;
    }
    let target = app.monitors.get_cursor_monitor();
    let moved = {
        let App {
            monitors,
            placement,
            reasserts,
            ..
        } = app;
        placement::place_on_monitor(monitors, placement, reasserts, hwnd, &target, true, true)
    };
    if moved {
        app.ensure_reassert_timer();
    }
}

// ---------------- 启动器：按 PID 找主窗口 ----------------

struct FindWindowCtx {
    pid: u32,
    result: isize,
}

unsafe extern "system" fn find_window_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
    let ctx = &mut *(lp as *mut FindWindowCtx);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == ctx.pid
        && IsWindowVisible(hwnd) != 0
        && GetAncestor(hwnd, GA_ROOT) == hwnd
        && GetWindowTextLengthW(hwnd) > 0
    {
        ctx.result = hwnd as isize;
        return 0; // 停止枚举
    }
    1
}

pub fn find_main_window_for_pid(pid: u32) -> Option<isize> {
    let mut ctx = FindWindowCtx { pid, result: 0 };
    unsafe {
        EnumWindows(find_window_proc, &mut ctx as *mut FindWindowCtx as isize);
    }
    if ctx.result != 0 {
        Some(ctx.result)
    } else {
        None
    }
}

// ---------------- 退出 ----------------

pub unsafe fn exit_app(app: &mut App) {
    if app.exit_requested {
        return;
    }
    app.exit_requested = true;
    app.watcher.dispose();
    tray_remove(app);
    KillTimer(app.ctrl_hwnd, TIMER_LAUNCH);
    KillTimer(app.ctrl_hwnd, TIMER_REASSERT);
    app.pending_launch = None;
    ui::destroy_panel(app);
    DestroyWindow(app.ctrl_hwnd);
}

/// 进程循环结束后做兜底清理。
pub unsafe fn cleanup(app: &mut App) {
    app.watcher.dispose();
    tray_remove(app);
    app.panel.fonts.destroy();
}
