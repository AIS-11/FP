//! 面板窗口：纯 GDI 自绘 UI（小地图、开关、启动列表、按钮）。

use crate::app::{self, App};
use crate::monitors::{MonitorService, MonitorSnapshot, ScreenPoint};
use crate::win32::*;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;

pub const PANEL_CLASS: &str = "ScreenPilotRsPanel";
pub const PANEL_TIMER_ID: usize = 1;
pub const VISIBLE_ROWS: usize = 2;

pub const HIT_NONE: i32 = 0;
pub const HIT_ADD: i32 = 1;
pub const HIT_LAUNCH: i32 = 2;
pub const HIT_REMOVE: i32 = 3;
pub const HIT_HIDE: i32 = 4;
pub const HIT_EXIT: i32 = 5;
pub const HIT_CHECK1: i32 = 6;
pub const HIT_CHECK2: i32 = 7;
pub const HIT_LIST: i32 = 8;

// 颜色（COLORREF = 0x00BBGGRR）
const BG: u32 = rgb(0xF3, 0xF4, 0xF6);
const CARD_BG: u32 = rgb(0xFF, 0xFF, 0xFF);
const BORDER: u32 = rgb(0xE5, 0xE7, 0xEB);
const TEXT_PRIMARY: u32 = rgb(0x11, 0x18, 0x27);
const TEXT_MUTED: u32 = rgb(0x6B, 0x72, 0x80);
const GREEN: u32 = rgb(0x0F, 0xDC, 0x78);
const GREEN_SOFT: u32 = rgb(0xE5, 0xFF, 0xF2);
const GREEN_TEXT: u32 = rgb(0x00, 0x4D, 0x26);
const LIST_BG: u32 = rgb(0xF8, 0xF9, 0xFB);
const BTN_SECONDARY: u32 = rgb(0xEE, 0xF0, 0xF3);
const BTN_SECONDARY_HOVER: u32 = rgb(0xE1, 0xE5, 0xEA);
const BTN_PRIMARY_HOVER: u32 = rgb(0x0B, 0xC9, 0x6C);
const BTN_GHOST_HOVER: u32 = rgb(0xE9, 0xEB, 0xEF);
const CHECK_BORDER: u32 = rgb(0xCB, 0xD2, 0xDB);
const WHITE: u32 = rgb(0xFF, 0xFF, 0xFF);
const ROW_HOVER: u32 = rgb(0xEE, 0xF1, 0xF6);
const DISABLED_PRIMARY_BG: u32 = rgb(0xBF, 0xEF, 0xD6);
const DISABLED_PRIMARY_TEXT: u32 = rgb(0x6F, 0xA4, 0x8D);
const DISABLED_SECONDARY_BG: u32 = rgb(0xF3, 0xF4, 0xF6);
const DISABLED_TEXT: u32 = rgb(0xB8, 0xBF, 0xC9);

pub struct Fonts {
    pub title: HFONT,
    pub card: HFONT,
    pub row: HFONT,
    pub btn_bold: HFONT,
    pub body: HFONT,
    pub caption: HFONT,
}

impl Fonts {
    pub unsafe fn create(dpi: u32) -> Self {
        let s = dpi.max(96) as f64 / 96.0;
        let face = wide("Microsoft YaHei UI");
        let make = |dip: f64, weight: i32| -> HFONT {
            let h = -((dip * s).round() as i32).max(1);
            CreateFontW(
                h,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                CLEARTYPE_QUALITY,
                0,
                face.as_ptr(),
            )
        };
        Self {
            title: make(20.0, FW_BOLD),
            card: make(14.0, FW_SEMIBOLD),
            row: make(13.0, FW_SEMIBOLD),
            btn_bold: make(12.0, FW_SEMIBOLD),
            body: make(12.0, FW_NORMAL),
            caption: make(11.0, FW_NORMAL),
        }
    }

    pub unsafe fn destroy(&mut self) {
        for f in [
            self.title, self.card, self.row, self.btn_bold, self.body, self.caption,
        ] {
            if !f.is_null() {
                DeleteObject(f);
            }
        }
        self.title = null_mut();
        self.card = null_mut();
        self.row = null_mut();
        self.btn_bold = null_mut();
        self.body = null_mut();
        self.caption = null_mut();
    }
}

pub struct PanelUi {
    pub hwnd: HWND,
    pub dpi: u32,
    pub fonts: Fonts,
    pub hover: i32,
    pub hover_row: i32,
    pub selection: Option<usize>,
    pub scroll: usize,
    pub last_cursor: Option<ScreenPoint>,
    pub last_version: u32,
    pub last_monitor: Option<isize>,
    pub visible: bool,
}

impl PanelUi {
    pub unsafe fn new(hwnd: HWND, dpi: u32) -> Self {
        Self {
            hwnd,
            dpi,
            fonts: Fonts::create(dpi),
            hover: HIT_NONE,
            hover_row: -1,
            selection: None,
            scroll: 0,
            last_cursor: None,
            last_version: u32::MAX,
            last_monitor: None,
            visible: false,
        }
    }
}

pub struct Layout {
    pub scale: f64,
    pub client_width: i32,
    pub client_height: i32,
    pub header: RECT,
    pub pill: RECT,
    pub card1: RECT,
    pub title1: RECT,
    pub map: RECT,
    pub card2: RECT,
    pub title2: RECT,
    pub check1: RECT,
    pub check2: RECT,
    pub hint: RECT,
    pub card3: RECT,
    pub title3: RECT,
    pub list: RECT,
    pub btn_add: RECT,
    pub btn_launch: RECT,
    pub btn_remove: RECT,
    pub status: RECT,
    pub btn_hide: RECT,
    pub btn_exit: RECT,
}

impl Layout {
    pub fn compute(dpi: u32) -> Self {
        let s = dpi.max(96) as f64 / 96.0;
        let sc = |v: f64| -> i32 { (v * s).round() as i32 };
        let rc = |x: f64, y: f64, w: f64, h: f64| -> RECT {
            RECT {
                left: sc(x),
                top: sc(y),
                right: sc(x + w),
                bottom: sc(y + h),
            }
        };
        const CARD_X: f64 = 16.0;
        const CARD_W: f64 = 528.0;
        const INNER_X: f64 = 30.0;
        const INNER_W: f64 = 500.0;
        Self {
            scale: s,
            client_width: sc(560.0),
            client_height: sc(652.0),
            header: rc(CARD_X, 14.0, CARD_W, 28.0),
            pill: rc(560.0 - 16.0 - 172.0, 17.0, 172.0, 22.0),
            card1: rc(CARD_X, 52.0, CARD_W, 162.0),
            title1: rc(INNER_X, 64.0, INNER_W, 20.0),
            map: rc(INNER_X, 92.0, INNER_W, 110.0),
            card2: rc(CARD_X, 224.0, CARD_W, 160.0),
            title2: rc(INNER_X, 236.0, INNER_W, 20.0),
            check1: rc(INNER_X, 264.0, INNER_W, 38.0),
            check2: rc(INNER_X, 310.0, INNER_W, 38.0),
            hint: rc(INNER_X, 356.0, INNER_W, 16.0),
            card3: rc(CARD_X, 394.0, CARD_W, 204.0),
            title3: rc(INNER_X, 406.0, INNER_W, 20.0),
            list: rc(INNER_X, 434.0, INNER_W, 92.0),
            btn_add: rc(INNER_X, 534.0, 116.0, 30.0),
            btn_launch: rc(INNER_X + 124.0, 534.0, 76.0, 30.0),
            btn_remove: rc(INNER_X + 204.0, 534.0, 54.0, 30.0),
            status: rc(INNER_X, 570.0, INNER_W, 16.0),
            btn_hide: rc(560.0 - 16.0 - 54.0 - 6.0 - 88.0, 608.0, 88.0, 30.0),
            btn_exit: rc(560.0 - 16.0 - 54.0, 608.0, 54.0, 30.0),
        }
    }
}

// ---------------- 窗口类与创建 ----------------

pub unsafe fn register_panel_class(instance: HINSTANCE) {
    let class_name = wide(PANEL_CLASS);
    let wc = WNDCLASSEXW {
        cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfn_wnd_proc: Some(panel_wndproc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        h_instance: instance,
        h_icon: LoadIconW(null_mut(), IDI_APPLICATION as *const u16),
        h_cursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
        hbr_background: null_mut(),
        lpsz_menu_name: null(),
        lpsz_class_name: class_name.as_ptr(),
        h_icon_sm: null_mut(),
    };
    RegisterClassExW(&wc);
}

pub unsafe fn create_panel_window(instance: HINSTANCE) -> HWND {
    let class_name = wide(PANEL_CLASS);
    let title = wide("ScreenPilot · 多屏窗口助手");
    CreateWindowExW(
        WS_EX_APPWINDOW,
        class_name.as_ptr(),
        title.as_ptr(),
        WS_CAPTION | WS_SYSMENU | WS_OVERLAPPED,
        0,
        0,
        560,
        652,
        null_mut(),
        null_mut(),
        instance,
        null_mut(),
    )
}

pub unsafe fn destroy_panel(app: &mut App) {
    let hwnd = app.panel.hwnd;
    if !hwnd.is_null() {
        KillTimer(hwnd, PANEL_TIMER_ID);
        DestroyWindow(hwnd);
    }
}

// ---------------- 显示 / 隐藏 ----------------

pub unsafe fn show_panel_on_monitor(app: &mut App, monitor: &MonitorSnapshot) {
    let hwnd = app.panel.hwnd;
    if app.panel.dpi != monitor.dpi {
        app.panel.dpi = monitor.dpi;
        app.panel.fonts.destroy();
        app.panel.fonts = Fonts::create(monitor.dpi);
    }
    let layout = Layout::compute(app.panel.dpi);
    let style = WS_CAPTION | WS_SYSMENU | WS_OVERLAPPED;
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: layout.client_width,
        bottom: layout.client_height,
    };
    AdjustWindowRectEx(&mut rc, style, 0, WS_EX_APPWINDOW);
    let w = rc.width().min(monitor.work_width());
    let h = rc.height().min(monitor.work_height());
    let x = monitor.work_left() + (monitor.work_width() - w) / 2;
    let y = monitor.work_top() + (monitor.work_height() - h) / 2;

    app.panel.last_cursor = None;
    app.panel.last_version = u32::MAX;
    app.panel.last_monitor = None;

    SetWindowPos(
        hwnd,
        null_mut(),
        x,
        y,
        w,
        h,
        SWP_SHOWWINDOW,
    );
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetForegroundWindow(hwnd);
    SetTimer(hwnd, PANEL_TIMER_ID, 250, null());
    app.panel.visible = true;
    InvalidateRect(hwnd, null(), 0);
}

pub unsafe fn hide_panel(app: &mut App) {
    let hwnd = app.panel.hwnd;
    KillTimer(hwnd, PANEL_TIMER_ID);
    ShowWindow(hwnd, SW_HIDE);
    app.panel.visible = false;
    app.panel.hover = HIT_NONE;
    app.panel.hover_row = -1;
    app::trim_working_set();
}

// ---------------- 小地图 / 定时刷新 ----------------

pub unsafe fn on_panel_timer(app: &mut App) {
    let cursor = MonitorService::cursor_position();
    let version = app.monitors.version;
    let current_handle = app.monitors.get_monitor_at(cursor).handle;
    let layout = Layout::compute(app.panel.dpi);

    let mut full = false;
    let mut map_only = false;

    if app.panel.last_version != version {
        app.panel.last_version = version;
        full = true;
    }
    if app.panel.last_cursor != Some(cursor) {
        app.panel.last_cursor = Some(cursor);
        if app.panel.last_monitor != Some(current_handle) {
            full = true;
        } else {
            map_only = true;
        }
        app.panel.last_monitor = Some(current_handle);
    } else if app.panel.last_monitor != Some(current_handle) {
        full = true;
        app.panel.last_monitor = Some(current_handle);
    }

    if full {
        InvalidateRect(app.panel.hwnd, null(), 0);
    } else if map_only {
        InvalidateRect(app.panel.hwnd, &layout.map, 0);
    }
}

// ---------------- GDI 绘制辅助 ----------------

unsafe fn fill_rect(hdc: HDC, rect: RECT, color: u32) {
    let brush = CreateSolidBrush(color);
    FillRect(hdc, &rect, brush);
    DeleteObject(brush);
}

unsafe fn fill_round_rect(hdc: HDC, rect: RECT, radius: i32, fill: u32, border: Option<(u32, i32)>) {
    let brush = CreateSolidBrush(fill);
    let pen = match border {
        Some((color, width)) => CreatePen(PS_SOLID, width.max(1), color),
        None => GetStockObject(NULL_PEN) as HPEN,
    };
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    RoundRect(
        hdc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        (radius * 2).max(1),
        (radius * 2).max(1),
    );
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(brush);
    if border.is_some() {
        DeleteObject(pen);
    }
}

unsafe fn fill_ellipse(hdc: HDC, rect: RECT, fill: u32, border: Option<(u32, i32)>) {
    let brush = CreateSolidBrush(fill);
    let pen = match border {
        Some((color, width)) => CreatePen(PS_SOLID, width.max(1), color),
        None => GetStockObject(NULL_PEN) as HPEN,
    };
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    Ellipse(hdc, rect.left, rect.top, rect.right, rect.bottom);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(brush);
    if border.is_some() {
        DeleteObject(pen);
    }
}

unsafe fn draw_text(hdc: HDC, text: &str, mut rect: RECT, font: HFONT, color: u32, flags: u32) {
    let w = wide(text);
    let old_font = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    DrawTextW(
        hdc,
        w.as_ptr(),
        (w.len() - 1) as i32,
        &mut rect,
        flags | DT_NOPREFIX,
    );
    SelectObject(hdc, old_font);
}

#[derive(Clone, Copy, PartialEq)]
enum BtnKind {
    Primary,
    Secondary,
    Ghost,
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_button(
    hdc: HDC,
    rect: RECT,
    label: &str,
    kind: BtnKind,
    enabled: bool,
    hovered: bool,
    s: f64,
    fonts: &Fonts,
) {
    let radius = (8.0 * s).round() as i32;
    let (bg, fg, use_bold) = match kind {
        BtnKind::Primary => {
            if !enabled {
                (Some(DISABLED_PRIMARY_BG), DISABLED_PRIMARY_TEXT, true)
            } else if hovered {
                (Some(BTN_PRIMARY_HOVER), GREEN_TEXT, true)
            } else {
                (Some(GREEN), GREEN_TEXT, true)
            }
        }
        BtnKind::Secondary => {
            if !enabled {
                (Some(DISABLED_SECONDARY_BG), DISABLED_TEXT, false)
            } else if hovered {
                (Some(BTN_SECONDARY_HOVER), rgb(0x37, 0x41, 0x51), false)
            } else {
                (Some(BTN_SECONDARY), rgb(0x37, 0x41, 0x51), false)
            }
        }
        BtnKind::Ghost => {
            if !enabled {
                (None, DISABLED_TEXT, false)
            } else {
                (if hovered { Some(BTN_GHOST_HOVER) } else { None }, TEXT_MUTED, false)
            }
        }
    };
    if let Some(bg_color) = bg {
        fill_round_rect(hdc, rect, radius, bg_color, None);
    }
    let font = if use_bold { fonts.btn_bold } else { fonts.body };
    draw_text(
        hdc,
        label,
        rect,
        font,
        fg,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_check_row(
    hdc: HDC,
    row: RECT,
    checked: bool,
    title: &str,
    desc: &str,
    s: f64,
    fonts: &Fonts,
) {
    let sc = |v: f64| -> i32 { (v * s).round() as i32 };
    let box_size = sc(16.0);
    let box_x = row.left + sc(2.0);
    let box_y = row.top + sc(3.0);
    let box_rect = RECT {
        left: box_x,
        top: box_y,
        right: box_x + box_size,
        bottom: box_y + box_size,
    };
    if checked {
        fill_round_rect(hdc, box_rect, sc(4.0), GREEN, Some((GREEN, 1)));
        let pts = [
            POINT { x: box_x + sc(3.5), y: box_y + sc(8.0) },
            POINT { x: box_x + sc(6.5), y: box_y + sc(11.0) },
            POINT { x: box_x + sc(12.0), y: box_y + sc(5.0) },
        ];
        let pen = CreatePen(PS_SOLID, sc(1.8).max(1), GREEN_TEXT);
        let old = SelectObject(hdc, pen);
        Polyline(hdc, pts.as_ptr(), 3);
        SelectObject(hdc, old);
        DeleteObject(pen);
    } else {
        fill_round_rect(hdc, box_rect, sc(4.0), WHITE, Some((CHECK_BORDER, 1)));
    }
    let text_x = row.left + sc(26.0);
    let title_rect = RECT {
        left: text_x,
        top: row.top,
        right: row.right,
        bottom: row.top + sc(18.0),
    };
    draw_text(
        hdc,
        title,
        title_rect,
        fonts.row,
        TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    let desc_rect = RECT {
        left: text_x,
        top: row.top + sc(20.0),
        right: row.right,
        bottom: row.top + sc(35.0),
    };
    draw_text(
        hdc,
        desc,
        desc_rect,
        fonts.caption,
        TEXT_MUTED,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
}

// ---------------- 绘制入口 ----------------

pub unsafe fn on_panel_paint(app: &mut App) {
    let hwnd = app.panel.hwnd;
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    GetClientRect(hwnd, &mut rc);
    let w = rc.width();
    let h = rc.height();
    if w > 0 && h > 0 {
        let mem = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mem, bmp);
        paint_to_dc(app, mem, w, h);
        BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
    }
    EndPaint(hwnd, &ps);
}

unsafe fn paint_to_dc(app: &mut App, hdc: HDC, w: i32, h: i32) {
    let layout = Layout::compute(app.panel.dpi);
    let s = layout.scale;
    let sc = |v: f64| -> i32 { (v * s).round() as i32 };

    let cursor: ScreenPoint = MonitorService::cursor_position();
    let monitors: Vec<MonitorSnapshot> = app.monitors.get_all().to_vec();
    let current = app.monitors.get_monitor_at(cursor);

    let fonts = Fonts {
        title: app.panel.fonts.title,
        card: app.panel.fonts.card,
        row: app.panel.fonts.row,
        btn_bold: app.panel.fonts.btn_bold,
        body: app.panel.fonts.body,
        caption: app.panel.fonts.caption,
    };
    let selection = app.panel.selection;
    let scroll = app.panel.scroll;
    let hover = app.panel.hover;
    let hover_row = app.panel.hover_row;
    let global_follow = app.settings.current.global_follow;
    let follow_restore = app.settings.current.follow_restore;
    let apps: Vec<String> = app.settings.current.saved_apps.clone();
    let status_text: String = app.launch_status.clone();

    // 背景
    SetBkMode(hdc, TRANSPARENT);
    fill_rect(
        hdc,
        RECT { left: 0, top: 0, right: w, bottom: h },
        BG,
    );

    // ------- 头部 -------
    let hdr = layout.header;
    draw_text(
        hdc,
        "ScreenPilot",
        RECT { left: hdr.left + sc(2.0), top: hdr.top, right: hdr.right, bottom: hdr.bottom },
        fonts.title,
        TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    draw_text(
        hdc,
        "多屏窗口助手",
        RECT {
            left: hdr.left + sc(124.0),
            top: hdr.top + sc(12.0),
            right: hdr.right,
            bottom: hdr.bottom,
        },
        fonts.body,
        TEXT_MUTED,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    fill_round_rect(hdc, layout.pill, sc(11.0), GREEN_SOFT, None);
    draw_text(
        hdc,
        "鼠标在哪屏，窗口就落哪屏",
        layout.pill,
        fonts.caption,
        GREEN_TEXT,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    // ------- 卡片 1：当前鼠标所在屏 -------
    fill_round_rect(hdc, layout.card1, sc(12.0), CARD_BG, Some((BORDER, 1)));
    draw_text(
        hdc,
        "当前鼠标所在屏",
        layout.title1,
        fonts.card,
        TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    let status = format!(
        "{} · {} × {} · 缩放 {}%",
        current.display_name(),
        current.width(),
        current.height(),
        (current.scale() * 100.0).round() as i32
    );
    draw_text(
        hdc,
        &status,
        RECT {
            left: layout.title1.left + sc(140.0),
            top: layout.title1.top,
            right: layout.title1.right,
            bottom: layout.title1.bottom,
        },
        fonts.body,
        TEXT_MUTED,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
    );

    fill_round_rect(hdc, layout.map, sc(8.0), LIST_BG, Some((BORDER, 1)));
    draw_monitor_map(hdc, &layout, &monitors, &current, cursor, &fonts);

    // ------- 卡片 2：跟随规则 -------
    fill_round_rect(hdc, layout.card2, sc(12.0), CARD_BG, Some((BORDER, 1)));
    draw_text(
        hdc,
        "跟随规则",
        layout.title2,
        fonts.card,
        TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    draw_check_row(
        hdc,
        layout.check1,
        global_follow,
        "新窗口跟随鼠标所在屏",
        "全局接管任意程序的新窗口，自动落到鼠标所在屏",
        s,
        &fonts,
    );
    draw_check_row(
        hdc,
        layout.check2,
        follow_restore,
        "最小化恢复跟随鼠标所在屏",
        "点哪块屏的任务栏恢复窗口，就把它移到哪块屏",
        s,
        &fonts,
    );
    draw_text(
        hdc,
        "提示：以管理员身份运行的程序窗口无法被普通权限进程移动。",
        layout.hint,
        fonts.caption,
        TEXT_MUTED,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // ------- 卡片 3：在鼠标所在屏启动程序 -------
    fill_round_rect(hdc, layout.card3, sc(12.0), CARD_BG, Some((BORDER, 1)));
    draw_text(
        hdc,
        "在鼠标所在屏启动程序",
        layout.title3,
        fonts.card,
        TEXT_PRIMARY,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    draw_text(
        hdc,
        "双击列表项即可启动",
        layout.title3,
        fonts.caption,
        TEXT_MUTED,
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
    );

    fill_round_rect(hdc, layout.list, sc(8.0), LIST_BG, Some((BORDER, 1)));
    if apps.is_empty() {
        draw_text(
            hdc,
            "还没有常用程序，点击下方“添加并启动…”选择一个 exe",
            layout.list,
            fonts.body,
            TEXT_MUTED,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    } else {
        let row_h = sc(44.0);
        let top0 = layout.list.top + sc(2.0);
        let row_left = layout.list.left + sc(2.0);
        let row_right = layout.list.right - sc(2.0);
        for r in 0..VISIBLE_ROWS {
            let idx = scroll + r;
            if idx >= apps.len() {
                break;
            }
            let row_top = top0 + r as i32 * row_h;
            let row_rect = RECT {
                left: row_left,
                top: row_top,
                right: row_right,
                bottom: row_top + row_h,
            };
            let is_selected = selection == Some(idx);
            let is_hovered = hover == HIT_LIST && hover_row == idx as i32;
            if is_selected {
                fill_round_rect(hdc, row_rect, sc(6.0), GREEN_SOFT, None);
            } else if is_hovered {
                fill_round_rect(hdc, row_rect, sc(6.0), ROW_HOVER, None);
            }
            let path = &apps[idx];
            let name = Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            let folder = Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text_left = row_rect.left + sc(8.0);
            let text_right = row_rect.right - sc(8.0);
            draw_text(
                hdc,
                &name,
                RECT {
                    left: text_left,
                    top: row_rect.top + sc(4.0),
                    right: text_right,
                    bottom: row_rect.top + sc(22.0),
                },
                fonts.row,
                TEXT_PRIMARY,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            draw_text(
                hdc,
                &folder,
                RECT {
                    left: text_left,
                    top: row_rect.top + sc(22.0),
                    right: text_right,
                    bottom: row_rect.top + sc(38.0),
                },
                fonts.caption,
                TEXT_MUTED,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
        // 滚动条（超过可见行数时）
        if apps.len() > VISIBLE_ROWS {
            let track_top = layout.list.top + sc(6.0);
            let track_bottom = layout.list.bottom - sc(6.0);
            let track_h = (track_bottom - track_top).max(1);
            let thumb_h = ((track_h as f64) * VISIBLE_ROWS as f64 / apps.len() as f64).round() as i32;
            let thumb_h = thumb_h.max(sc(16.0)).min(track_h);
            let max_scroll = apps.len() - VISIBLE_ROWS;
            let thumb_y = track_top + (track_h - thumb_h) * scroll as i32 / max_scroll.max(1) as i32;
            let sb_x = layout.list.right - sc(7.0);
            fill_round_rect(
                hdc,
                RECT {
                    left: sb_x,
                    top: thumb_y,
                    right: sb_x + sc(4.0),
                    bottom: thumb_y + thumb_h,
                },
                sc(2.0),
                CHECK_BORDER,
                None,
            );
        }
    }

    let can_act = selection.is_some();
    draw_button(hdc, layout.btn_add, "添加并启动…", BtnKind::Primary, true, hover == HIT_ADD, s, &fonts);
    draw_button(hdc, layout.btn_launch, "启动所选", BtnKind::Secondary, can_act, hover == HIT_LAUNCH, s, &fonts);
    draw_button(hdc, layout.btn_remove, "移除", BtnKind::Ghost, can_act, hover == HIT_REMOVE, s, &fonts);
    draw_text(
        hdc,
        &status_text,
        layout.status,
        fonts.caption,
        TEXT_MUTED,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    // ------- 底部操作 -------
    draw_button(hdc, layout.btn_hide, "隐藏到托盘", BtnKind::Secondary, true, hover == HIT_HIDE, s, &fonts);
    draw_button(hdc, layout.btn_exit, "退出", BtnKind::Ghost, true, hover == HIT_EXIT, s, &fonts);
}

unsafe fn draw_monitor_map(
    hdc: HDC,
    layout: &Layout,
    monitors: &[MonitorSnapshot],
    current: &MonitorSnapshot,
    cursor: ScreenPoint,
    fonts: &Fonts,
) {
    if monitors.is_empty() {
        return;
    }
    let s = layout.scale;
    let sc = |v: f64| -> i32 { (v * s).round() as i32 };
    let margin = sc(12.0);
    let inner = RECT {
        left: layout.map.left + margin,
        top: layout.map.top + margin,
        right: layout.map.right - margin,
        bottom: layout.map.bottom - margin,
    };
    let inner_w = inner.width().max(1) as f64;
    let inner_h = inner.height().max(1) as f64;

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for m in monitors {
        min_x = min_x.min(m.bounds.left);
        min_y = min_y.min(m.bounds.top);
        max_x = max_x.max(m.bounds.right);
        max_y = max_y.max(m.bounds.bottom);
    }
    let union_w = (max_x - min_x).max(1) as f64;
    let union_h = (max_y - min_y).max(1) as f64;
    let scale = (inner_w / union_w).min(inner_h / union_h);
    let off_x = inner.left as f64 + (inner_w - union_w * scale) / 2.0 - min_x as f64 * scale;
    let off_y = inner.top as f64 + (inner_h - union_h * scale) / 2.0 - min_y as f64 * scale;

    for m in monitors {
        let is_current = m.handle == current.handle;
        let rect = RECT {
            left: (off_x + m.bounds.left as f64 * scale).round() as i32,
            top: (off_y + m.bounds.top as f64 * scale).round() as i32,
            right: (off_x + m.bounds.right as f64 * scale).round() as i32,
            bottom: (off_y + m.bounds.bottom as f64 * scale).round() as i32,
        };
        let rect = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right.max(rect.left + 2),
            bottom: rect.bottom.max(rect.top + 2),
        };
        let fill = if is_current { GREEN_SOFT } else { WHITE };
        let border_color = if is_current { GREEN } else { CHECK_BORDER };
        let pen_w = if is_current { sc(1.6).max(1) } else { 1 };
        fill_round_rect(hdc, rect, sc(4.0), fill, Some((border_color, pen_w)));
        draw_text(
            hdc,
            &m.short_name(),
            RECT {
                left: rect.left + sc(6.0),
                top: rect.top + sc(4.0),
                right: rect.right + 200,
                bottom: rect.top + sc(20.0),
            },
            fonts.caption,
            if is_current { GREEN_TEXT } else { TEXT_MUTED },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    let cx = (off_x + cursor.x as f64 * scale).round() as i32;
    let cy = (off_y + cursor.y as f64 * scale).round() as i32;
    let r = sc(4.0).max(2);
    fill_ellipse(
        hdc,
        RECT { left: cx - r, top: cy - r, right: cx + r, bottom: cy + r },
        TEXT_PRIMARY,
        Some((WHITE, sc(1.5).max(1))),
    );
}

// ---------------- 交互 ----------------

fn pt_in(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

pub fn hit_test(layout: &Layout, x: i32, y: i32, apps_len: usize, scroll: usize) -> (i32, i32) {
    if pt_in(&layout.btn_add, x, y) {
        return (HIT_ADD, -1);
    }
    if pt_in(&layout.btn_launch, x, y) {
        return (HIT_LAUNCH, -1);
    }
    if pt_in(&layout.btn_remove, x, y) {
        return (HIT_REMOVE, -1);
    }
    if pt_in(&layout.btn_hide, x, y) {
        return (HIT_HIDE, -1);
    }
    if pt_in(&layout.btn_exit, x, y) {
        return (HIT_EXIT, -1);
    }
    if pt_in(&layout.list, x, y) {
        let s = layout.scale;
        let row_h = (44.0 * s).round() as i32;
        let top = layout.list.top + (2.0 * s).round() as i32;
        let rel = y - top;
        if rel >= 0 {
            let r = (rel / row_h) as usize;
            let idx = scroll + r;
            if idx < apps_len {
                return (HIT_LIST, idx as i32);
            }
        }
        return (HIT_LIST, -1);
    }
    if pt_in(&layout.check1, x, y) {
        return (HIT_CHECK1, -1);
    }
    if pt_in(&layout.check2, x, y) {
        return (HIT_CHECK2, -1);
    }
    (HIT_NONE, -1)
}

pub unsafe fn on_panel_click(app: &mut App, x: i32, y: i32) {
    let layout = Layout::compute(app.panel.dpi);
    let apps_len = app.settings.current.saved_apps.len();
    let (id, row) = hit_test(&layout, x, y, apps_len, app.panel.scroll);
    match id {
        HIT_ADD => app::add_and_launch(app),
        HIT_LAUNCH => {
            if let Some(sel) = app.panel.selection {
                if let Some(path) = app.settings.current.saved_apps.get(sel).cloned() {
                    app.start_launch(&path);
                }
            }
        }
        HIT_REMOVE => app::remove_selected(app),
        HIT_HIDE => hide_panel(app),
        HIT_EXIT => app::exit_app(app),
        HIT_CHECK1 => app.toggle_global(),
        HIT_CHECK2 => app.toggle_restore(),
        HIT_LIST => {
            if row >= 0 && (row as usize) < apps_len {
                app.panel.selection = Some(row as usize);
                InvalidateRect(app.panel.hwnd, null(), 0);
            }
        }
        _ => {}
    }
}

pub unsafe fn on_panel_dblclick(app: &mut App, x: i32, y: i32) {
    let layout = Layout::compute(app.panel.dpi);
    let apps_len = app.settings.current.saved_apps.len();
    let (id, row) = hit_test(&layout, x, y, apps_len, app.panel.scroll);
    if id == HIT_LIST && row >= 0 && (row as usize) < apps_len {
        app.panel.selection = Some(row as usize);
        if let Some(path) = app.settings.current.saved_apps.get(row as usize).cloned() {
            app.start_launch(&path);
        }
        InvalidateRect(app.panel.hwnd, null(), 0);
    }
}

pub unsafe fn on_panel_mouse_move(app: &mut App, x: i32, y: i32) {
    let layout = Layout::compute(app.panel.dpi);
    let apps_len = app.settings.current.saved_apps.len();
    let (mut id, mut row) = hit_test(&layout, x, y, apps_len, app.panel.scroll);
    // 仅按钮与列表需要 hover 反馈
    if id != HIT_ADD && id != HIT_LAUNCH && id != HIT_REMOVE && id != HIT_HIDE && id != HIT_EXIT && id != HIT_LIST {
        id = HIT_NONE;
        row = -1;
    }
    if app.panel.hover != id || app.panel.hover_row != row {
        app.panel.hover = id;
        app.panel.hover_row = row;
        InvalidateRect(app.panel.hwnd, null(), 0);
    }
    let mut tme = TRACKMOUSEEVENT {
        cb_size: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dw_flags: TME_LEAVE,
        hwnd_track: app.panel.hwnd,
        dw_hover_time: 0,
    };
    TrackMouseEvent(&mut tme);
}

pub unsafe fn on_panel_mouse_leave(app: &mut App) {
    if app.panel.hover != HIT_NONE || app.panel.hover_row != -1 {
        app.panel.hover = HIT_NONE;
        app.panel.hover_row = -1;
        InvalidateRect(app.panel.hwnd, null(), 0);
    }
}

pub unsafe fn on_panel_wheel(app: &mut App, screen_x: i32, screen_y: i32, delta: i32) {
    let hwnd = app.panel.hwnd;
    let mut pt = POINT { x: screen_x, y: screen_y };
    ScreenToClient(hwnd, &mut pt);
    let layout = Layout::compute(app.panel.dpi);
    if !pt_in(&layout.list, pt.x, pt.y) {
        return;
    }
    let len = app.settings.current.saved_apps.len();
    if len <= VISIBLE_ROWS {
        return;
    }
    let max_scroll = len - VISIBLE_ROWS;
    let old = app.panel.scroll;
    if delta > 0 {
        app.panel.scroll = app.panel.scroll.saturating_sub(1);
    } else if delta < 0 {
        app.panel.scroll = (app.panel.scroll + 1).min(max_scroll);
    }
    if app.panel.scroll != old {
        app.panel.hover_row = -1;
        InvalidateRect(hwnd, null(), 0);
    }
}

pub unsafe fn on_panel_keydown(app: &mut App, vk: usize) {
    let len = app.settings.current.saved_apps.len();
    if len == 0 {
        return;
    }
    match vk {
        VK_UP | VK_DOWN => {
            let next = match app.panel.selection {
                None => 0,
                Some(cur) => {
                    if vk == VK_DOWN {
                        (cur + 1).min(len - 1)
                    } else {
                        cur.saturating_sub(1)
                    }
                }
            };
            app.panel.selection = Some(next);
            let max_scroll = len.saturating_sub(VISIBLE_ROWS);
            if next < app.panel.scroll {
                app.panel.scroll = next;
            } else if next >= app.panel.scroll + VISIBLE_ROWS {
                app.panel.scroll = (next + 1 - VISIBLE_ROWS).min(max_scroll);
            }
            InvalidateRect(app.panel.hwnd, null(), 0);
        }
        VK_RETURN => {
            if let Some(sel) = app.panel.selection {
                if let Some(path) = app.settings.current.saved_apps.get(sel).cloned() {
                    app.start_launch(&path);
                }
            }
        }
        _ => {}
    }
}

// ---------------- 面板窗口过程 ----------------

pub unsafe extern "system" fn panel_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = app::APP_PTR.load(Ordering::Relaxed).as_mut() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            on_panel_paint(app);
            0
        }
        WM_TIMER => {
            if wp == PANEL_TIMER_ID {
                on_panel_timer(app);
            }
            0
        }
        WM_MOUSEMOVE => {
            on_panel_mouse_move(app, lparam_x(lp), lparam_y(lp));
            0
        }
        WM_MOUSELEAVE => {
            on_panel_mouse_leave(app);
            0
        }
        WM_LBUTTONDOWN => {
            on_panel_click(app, lparam_x(lp), lparam_y(lp));
            0
        }
        WM_LBUTTONDBLCLK => {
            on_panel_dblclick(app, lparam_x(lp), lparam_y(lp));
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            on_panel_wheel(app, lparam_x(lp), lparam_y(lp), delta);
            0
        }
        WM_KEYDOWN => {
            on_panel_keydown(app, wp);
            0
        }
        WM_CLOSE => {
            if !app.exit_requested {
                hide_panel(app);
            }
            0
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            app.monitors.invalidate();
            if app.panel.visible {
                app.panel.last_version = u32::MAX;
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            if new_dpi >= 96 && new_dpi != app.panel.dpi {
                app.panel.dpi = new_dpi;
                app.panel.fonts.destroy();
                app.panel.fonts = Fonts::create(new_dpi);
            }
            let suggested = &*(lp as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                suggested.left,
                suggested.top,
                suggested.width(),
                suggested.height(),
                SWP_NOZORDER,
            );
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_DESTROY => {
            app.panel.fonts.destroy();
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
