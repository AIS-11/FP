#![windows_subsystem = "windows"]

mod app;
mod filter;
mod monitors;
mod placement;
mod selftest;
mod settings;
mod ui;
mod win32;

use app::App;
use monitors::MonitorService;
use placement::PlacementState;
use settings::SettingsStore;
use std::ptr::null_mut;
use std::sync::atomic::Ordering;
use ui::PanelUi;
use win32::*;

const WM_QUIT: u32 = 0x0012;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(selftest::run());
    }

    unsafe {
        // Per-Monitor V2 DPI 感知（运行时声明，无需嵌入 manifest 资源）
        SetProcessDpiAwarenessContext(-4isize);

        // 单实例：使用独立的内核对象名，可与 C# 版并存运行
        let mutex_name = wide("Local\\ScreenPilotRs.SingleInstance.v1");
        let mutex = CreateMutexW(null_mut(), 1, mutex_name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let ev_name = wide("Local\\ScreenPilotRs.ShowPanel.v1");
            let ev = OpenEventW(EVENT_MODIFY_STATE, 0, ev_name.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
                CloseHandle(ev);
            }
            if !mutex.is_null() {
                CloseHandle(mutex);
            }
            return;
        }
        let show_event_name = wide("Local\\ScreenPilotRs.ShowPanel.v1");
        let show_event = CreateEventW(null_mut(), 0, 0, show_event_name.as_ptr());

        let instance = GetModuleHandleW(null_mut());

        // 控制器隐藏窗口
        app::register_core_class(instance);
        let core_class = wide(app::CORE_CLASS);
        let core_title = wide("ScreenPilot-rs Core");
        let ctrl_hwnd = CreateWindowExW(
            0,
            core_class.as_ptr(),
            core_title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        );

        // 面板窗口（隐藏创建）
        let mut monitors = MonitorService::new();
        let initial_dpi = monitors.get_cursor_monitor().dpi;
        ui::register_panel_class(instance);
        let panel_hwnd = ui::create_panel_window(instance);

        let icon = LoadIconW(null_mut(), IDI_APPLICATION as *const u16);
        let taskbar_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());

        let mut settings = SettingsStore::new();
        settings.load();

        let app_box = Box::new(App {
            ctrl_hwnd,
            panel: PanelUi::new(panel_hwnd, initial_dpi),
            monitors,
            placement: PlacementState::new(),
            reasserts: Vec::new(),
            settings,
            watcher: app::WinEventWatcher::new(),
            tray_added: false,
            tray_icon: icon,
            taskbar_created_msg: taskbar_msg,
            pending_launch: None,
            launch_status: app::DEFAULT_LAUNCH_STATUS.to_string(),
            own_pid: std::process::id(),
            exit_requested: false,
        });
        let app_ptr = Box::into_raw(app_box);
        app::APP_PTR.store(app_ptr, Ordering::Relaxed);
        let app = &mut *app_ptr;

        app::tray_add(app);
        app.refresh_hooks();
        app.show_panel();

        // 消息循环：同时等待消息队列与单实例唤出事件
        let mut msg: MSG = std::mem::zeroed();
        'outer: loop {
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'outer;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let r = MsgWaitForMultipleObjects(1, &show_event, 0, MWMO_INFINITE, QS_ALLINPUT);
            if r == WAIT_OBJECT_0 {
                if let Some(a) = app::APP_PTR.load(Ordering::Relaxed).as_mut() {
                    a.show_panel();
                }
            }
        }

        // 清理
        app::cleanup(app);
        app::APP_PTR.store(null_mut(), Ordering::Relaxed);
        drop(Box::from_raw(app_ptr));
        if !show_event.is_null() {
            CloseHandle(show_event);
        }
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
    }
}
