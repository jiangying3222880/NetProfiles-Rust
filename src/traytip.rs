//! 托盘悬停信息窗：无标题栏弹出，鼠标离开自动收起。
//! 两种模式：纯文本（网卡详情）/ 条目（配置切换、快捷入口，可点击直接执行）。

use crate::util::*;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null;
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, GetMonitorInfoW, MonitorFromPoint, HBRUSH, HDC, MONITOR_DEFAULTTONEAREST,
    MONITORINFO,
};
use windows_sys::Win32::Graphics::Gdi::{SetBkColor, SetTextColor};

// HiDpi feature 未启用，windows-sys 没有导出 GetDpiForWindow；直接声明链接 user32.dll
#[link(name = "user32")]
extern "system" {
    fn GetDpiForWindow(hwnd: HWND) -> u32;
}

/// windows-sys 0.59 没有导出 RGB 宏，这里等价实现 COLORREF：(B<<16)|(G<<8)|R
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// 窗口所在显示器的 DPI。程序清单是 PerMonitorV2，GDI 的像素坐标不会自动缩放，
/// 必须自己按 DPI 放大字号和布局，否则 150%/200% 屏上文字只有一半大。
/// 取不到时退回 96（=100%）。
unsafe fn dpi() -> u32 {
    let hwnd = h();
    if hwnd.is_null() {
        return 96;
    }
    let d = GetDpiForWindow(hwnd);
    if d == 0 {
        96
    } else {
        d
    }
}

/// 按 DPI 把 96 基准下的像素值缩放到当前显示器
unsafe fn scale(px: i32) -> i32 {
    let d = dpi();
    // 四舍五入：(px*d + 48) / 96
    (px * d as i32 + 48) / 96
}
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WS_EX_TOOLWINDOW_V: u32 = 0x0000_0080;
const WS_EX_TOPMOST_V: u32 = 0x0000_0008;
const WS_EX_NOACTIVATE_V: u32 = 0x0800_0000;
const WS_VISIBLE_V: u32 = 0x1000_0000;
const WS_BORDER_V: u32 = 0x0080_0000;
const WS_DISABLED_V: u32 = 0x0800_0000;
const BS_LEFT_V: u32 = 0x0000_0100;

/// windows-sys 0.59 的 WindowsAndMessaging 模块不导出 WM_MOUSELEAVE（在 UI::Controls 里）。
/// 不定义的话，match 里 `WM_MOUSELEAVE =>` 会变成"变量绑定"匹配一切消息，
/// 吞掉 WM_ACTIVATEAPP/WM_NCDESTROY/DefWindowProc 兜底——悬浮窗一收到消息就隐藏。
/// 值 0x02A3 已核对 SDK（0x02A2 是 WM_NCMOUSEHOVER，不能混用）。
const WM_MOUSELEAVE: u32 = 0x02A3;

/// 一条可点击条目
pub struct TipItem {
    pub text: String,
    pub disabled: bool,
    /// 点击后发给主窗口的命令 ID（None = 纯展示行）
    pub cmd: Option<i32>,
    pub bold: bool,
}

const IDC_ITEM_BASE: i32 = 900;

/// 悬停窗"光标移开自动收起"的轮询定时器 ID（与其它窗口的定时器互不干扰，按窗口隔离）
const TIMER_HOVER_WATCH: usize = 1;
/// 弹出时记录的锚点（托盘图标处光标位置）与容差半径
static mut ANCHOR_X: i32 = 0;
static mut ANCHOR_Y: i32 = 0;
const ANCHOR_R: i32 = 48;

static mut HWND: Option<HWND> = None;
static mut FONT: isize = 0;
static mut FONT_BOLD: isize = 0;
/// 当前字体对应的 DPI，跨屏移动（不同缩放）时据此重建字体
static mut FONT_DPI: u32 = 0;
/// 统一的扁平底色画刷（白底），所有子控件都刷成同一种背景，避免标题/明细/分隔线出现灰白不一
static mut BG_BRUSH: isize = 0;
/// 分隔线画刷（扁平浅灰，无 3D 凹凸），替代原来的 SS_ETCHEDHORZ 立体灰条
static mut SEP_BRUSH: isize = 0;
/// 分隔线控件的控件 ID，供 WM_CTLCOLORSTATIC 区分"分隔线"与"文本"
const SEP_ID: i32 = 0x7000;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(HWND) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

pub fn is_visible() -> bool {
    unsafe { !h().is_null() && IsWindowVisible(h()) != 0 }
}

/// 悬停窗句柄（供开发期自截图用；正式版不调用）
pub fn window_handle() -> HWND {
    unsafe { h() }
}

pub fn hide() {
    unsafe {
        if !h().is_null() {
            stop_hover_watch();
            ShowWindow(h(), SW_HIDE);
        }
    }
}

/// 纯文本模式（网卡详情）
///
/// ## 渲染方式：逐行创建控件，而不是一个大 STATIC
///
/// 之前是把整段文本塞进一个多行 STATIC，网卡名和下面的 IP/网关 挤在一起，
/// 网卡一多就分不清哪行是哪块网卡的。现在按行拆：
/// - **网卡名行**（顶格，含"【已连接】"这类标记）→ **粗体**，前面加一条分隔线
/// - **明细行**（缩进 4 空格）→ 普通字体
///
/// 判据是缩进：顶格 = 网卡标题行，缩进 = 归属该网卡的字段。
/// 这样不用改 netinfo::nic_detail_text 的输出格式，两边解耦。
pub fn show_text(text: &str) {
    unsafe {
        build_window();
        // 清空旧条目（按钮），改成逐行渲染
        clear_children();
        let hinst = GetModuleHandleW(null());
        let lines: Vec<&str> = text.lines().collect();
        let wd = scale(340);
        let line_h = scale(17);
        let mut y = scale(8);
        let mut first = true;
        for l in lines {
            let trimmed = l.trim_start();
            // 顶格行 = 网卡标题（缩进为 0 且非空）
            let is_title = !l.starts_with(' ') && !l.starts_with('\t') && !trimmed.is_empty();
            if is_title && !first {
                // 两块网卡之间画一条横向分隔线（扁平浅灰，1px，无 3D 凹凸）
                y += scale(4);
                let sep = CreateWindowExW(
                    0,
                    w("STATIC").as_ptr(),
                    w("").as_ptr(),
                    WS_CHILD | WS_VISIBLE_V,
                    scale(10),
                    y,
                    wd - scale(20),
                    1,
                    h(),
                    SEP_ID as *mut c_void,
                    hinst,
                    null() as *const c_void,
                );
                let _ = sep;
                y += scale(6);
            }
            let e = CreateWindowExW(
                0,
                w("STATIC").as_ptr(),
                w(l).as_ptr(),
                WS_CHILD | WS_VISIBLE,
                scale(10),
                y,
                wd - scale(20),
                line_h,
                h(),
                std::ptr::null_mut(),
                hinst,
                null() as *const c_void,
            );
            // 网卡名加粗，明细行用常规字体
            apply_font(e, font(is_title));
            y += line_h;
            first = false;
        }
        let ht = (y + scale(10)).max(scale(40));
        // 不再在这里 min(560) 硬裁：内容多时被切掉看不到。改由 size_and_place
        // 按当前显示器工作区高度封顶，保证任何屏幕都能完整显示或至少贴近全屏。
        size_and_place(wd, ht);
        // 与 show_items 相同的三件套：显示 + 置顶 + 跟踪离开（缺了就什么都看不到）
        ShowWindow(h(), SW_SHOWNOACTIVATE);
        SetWindowPos(h(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        start_hover_watch();
    }
}

/// 条目模式（配置切换 / 快捷入口），返回是否真有内容
pub fn show_items(items: Vec<TipItem>) {
    unsafe {
        build_window();
        clear_children();
        if items.is_empty() {
            return;
        }
        let hinst = GetModuleHandleW(null());
        let wd = scale(340);
        let mut y = scale(8);
        for (i, it) in items.iter().enumerate() {
            if it.text == "-" {
                // 分隔线（扁平浅灰，1px，无 3D 凹凸）
                let sep = CreateWindowExW(
                    0,
                    w("STATIC").as_ptr(),
                    w("").as_ptr(),
                    WS_CHILD | WS_VISIBLE_V,
                    scale(8),
                    y + scale(4),
                    wd - scale(16),
                    1,
                    h(),
                    SEP_ID as *mut c_void,
                    hinst,
                    null() as *const c_void,
                );
                let _ = sep;
                y += scale(12);
                continue;
            }
            let style: u32 = if it.disabled {
                (BS_PUSHBUTTON as u32) | WS_DISABLED_V | BS_LEFT_V
            } else {
                (BS_PUSHBUTTON as u32) | WS_TABSTOP | BS_LEFT_V
            };
            let b = CreateWindowExW(
                0,
                w("BUTTON").as_ptr(),
                w(&it.text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                scale(8),
                y,
                wd - scale(16),
                scale(28),
                h(),
                (IDC_ITEM_BASE + i as i32) as *mut c_void,
                hinst,
                null() as *const c_void,
            );
            apply_font(b, font(it.bold));
            y += scale(30);
        }
        size_and_place(wd, y + scale(8));
        // 条目内容存到窗口属性，供 WM_COMMAND 查 cmd
        let cmds: Vec<Option<i32>> = items.iter().map(|i| i.cmd).collect();
        store_cmds(cmds);
        ShowWindow(h(), SW_SHOWNOACTIVATE);
        SetWindowPos(h(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        start_hover_watch();
    }
}

unsafe fn font(bold: bool) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    use windows_sys::Win32::Graphics::Gdi::HFONT;
    let d = dpi();
    // 跨屏移动或 DPI 变化：销毁旧字体重建，避免文字大小不跟随显示器
    if FONT_DPI != d {
        if FONT != 0 {
            DeleteObject(FONT as HANDLE);
        }
        if FONT_BOLD != 0 {
            DeleteObject(FONT_BOLD as HANDLE);
        }
        FONT = 0;
        FONT_BOLD = 0;
        FONT_DPI = d;
    }
    // 96 基准下 12px，按 DPI 放大（-px 表示字符高度）
    let px = scale(12);
    if FONT == 0 {
        FONT = make_font_px(px, false) as isize;
    }
    if bold && FONT_BOLD == 0 {
        FONT_BOLD = make_font_px(px, true) as isize;
    }
    (if bold { FONT_BOLD } else { FONT }) as HFONT
}

unsafe fn build_window() {
    if !h().is_null() {
        return;
    }
    let hinst = GetModuleHandleW(null());
    // 统一的扁平底色画刷：窗口与所有子控件都刷成同一种白底，杜绝灰白不一
    if BG_BRUSH == 0 {
        BG_BRUSH = CreateSolidBrush(rgb(0xFF, 0xFF, 0xFF)) as isize;
    }
    if SEP_BRUSH == 0 {
        SEP_BRUSH = CreateSolidBrush(rgb(0xE3, 0xE3, 0xE3)) as isize;
    }
    let class = w("NPTrayTipWnd");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
    wc.hbrBackground = BG_BRUSH as HBRUSH;
    wc.lpszClassName = class.as_ptr();
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW_V | WS_EX_TOPMOST_V | WS_EX_NOACTIVATE_V,
        class.as_ptr(),
        w("").as_ptr(),
        WS_POPUP | WS_BORDER_V,
        0,
        0,
        340,
        100,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinst,
        null() as *const c_void,
    );
    HWND = Some(hwnd);
}

unsafe fn clear_children() {
    let hwnd = h();
    let mut child = GetWindow(hwnd, GW_CHILD);
    while !child.is_null() {
        let next = GetWindow(child, GW_HWNDNEXT);
        DestroyWindow(child);
        child = next;
    }
}

unsafe fn store_cmds(cmds: Vec<Option<i32>>) {
    // 存在堆上，指针放窗口属性。SetPropW 前必须释放旧值，否则每悬停一次漏一块堆内存
    let wname = w("NP_CMDS");
    let old = GetPropW(h(), wname.as_ptr());
    if old != 0 as windows_sys::Win32::Foundation::HANDLE {
        RemovePropW(h(), wname.as_ptr());
        drop(Box::from_raw(old as *mut Vec<Option<i32>>));
    }
    let leaked = Box::into_raw(Box::new(cmds));
    SetPropW(h(), wname.as_ptr(), leaked as windows_sys::Win32::Foundation::HANDLE);
}

unsafe fn take_cmd(id: i32) -> Option<i32> {
    let prop = GetPropW(h(), w("NP_CMDS").as_ptr());
    if prop == 0 as windows_sys::Win32::Foundation::HANDLE {
        return None;
    }
    let cmds = &*(prop as *const Vec<Option<i32>>);
    let idx = (id - IDC_ITEM_BASE) as usize;
    cmds.get(idx).copied().flatten()
}

unsafe fn size_and_place(wd: i32, ht: i32) {
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    // 用光标所在显示器的工作区，而不是 SPI_GETWORKAREA（只给主屏）。
    // 副屏在主屏左侧/上方时坐标是负的，用主屏工作区会把窗口钳回主屏。
    let mut wa: RECT = zeroed();
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
        wa = mi.rcWork;
    } else {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut c_void, 0);
    }
    // 高度按当前屏工作区封顶，内容再多也不会顶出屏幕（保证整窗可见）
    let ht = ht.min(wa.bottom - wa.top - 8).max(scale(40));
    let gap = scale(12);
    let mut x = pt.x + gap;
    let mut y = pt.y + gap;
    if x + wd > wa.right {
        x = pt.x - wd - gap;
    }
    if y + ht > wa.bottom {
        y = wa.bottom - ht - 4;
    }
    if x < wa.left {
        x = wa.left;
    }
    if y < wa.top {
        y = wa.top;
    }
    SetWindowPos(h(), std::ptr::null_mut(), x, y, wd, ht, SWP_NOZORDER | SWP_NOACTIVATE);
}

/// 开始"光标移开就收起"的轮询。
/// 这里不能用 TrackMouseEvent(TME_LEAVE)：面板是按 size_and_place() 摆在光标右下 12px，
/// 光标本来就在窗外，ShowWindow 之后系统会立刻投递一条 WM_MOUSELEAVE，
/// 旧逻辑在 LEAVE 里判"光标不在窗内 → 隐藏"就把面板当场藏掉——用户实际只能看到
/// Windows 自带的托盘 tooltip（"网卡名: IP/前缀"），于是表现为"悬停只显示 IP，
/// 勾选的掩码/网关/DNS/MAC 全都不出现"。改成轮询光标位置后，弹出瞬间不再误藏。
unsafe fn start_hover_watch() {
    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    ANCHOR_X = pt.x;
    ANCHOR_Y = pt.y;
    SetTimer(h(), TIMER_HOVER_WATCH, 200, None);
}

unsafe fn stop_hover_watch() {
    if !h().is_null() {
        KillTimer(h(), TIMER_HOVER_WATCH);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLORSTATIC => {
            // 统一子控件底色：分隔线刷浅灰，文本刷白底黑字——整窗只有两种一致的扁平色，
            // 不再出现"标题行灰条 / 明细行白底"的割裂观感。
            let hdc = wp as HDC;
            let child = lp as HWND;
            if GetDlgCtrlID(child) == SEP_ID {
                SetBkColor(hdc, rgb(0xE3, 0xE3, 0xE3));
                SEP_BRUSH as LRESULT
            } else {
                SetTextColor(hdc, rgb(0, 0, 0));
                SetBkColor(hdc, rgb(0xFF, 0xFF, 0xFF));
                BG_BRUSH as LRESULT
            }
        }
        WM_CTLCOLORBTN => {
            // 条目模式的按钮也要统一成白底黑字，否则和 STATIC 行的白底不一致
            let hdc = wp as HDC;
            SetTextColor(hdc, rgb(0, 0, 0));
            SetBkColor(hdc, rgb(0xFF, 0xFF, 0xFF));
            BG_BRUSH as LRESULT
        }
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            if id >= IDC_ITEM_BASE {
                if let Some(cmd) = take_cmd(id) {
                    // 发给主窗口执行
                    let main = crate::ui_main::main_hwnd();
                    stop_hover_watch();
                    ShowWindow(hwnd, SW_HIDE);
                    if !main.is_null() {
                        PostMessageW(main, WM_COMMAND, cmd as usize, 0);
                    }
                }
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSELEAVE => {
            // 硬要求：这条消息绝不能"收到就隐藏"。面板摆在光标右下 12px，光标本来就在窗外，
            // ShowWindow 之后系统立刻投递一条 LEAVE；照旧处理就等于把面板当场藏掉
            // （见 start_hover_watch 的注释）。收起统一交给 WM_TIMER 轮询光标位置。
            // 保留这一条匹配分支是为了防 windows-sys 0.59 的坑：WM_MOUSELEAVE 未导出，
            // 若写成 `WM_MOUSELEAVE =>` 的变量绑定会吞掉下面所有消息。
            0
        }
        WM_TIMER if wp == TIMER_HOVER_WATCH => {
            // 光标在面板内（含 4px 容差）或仍停在弹出位置附近（托盘图标上）→ 保持；
            // 两者都不满足 → 收起并停表。轮询间隔 200ms，肉眼无感。
            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            let mut rc: RECT = zeroed();
            GetWindowRect(hwnd, &mut rc);
            let in_panel = pt.x >= rc.left - 4 && pt.x < rc.right + 4 && pt.y >= rc.top - 4 && pt.y < rc.bottom + 4;
            let dx = pt.x - ANCHOR_X;
            let dy = pt.y - ANCHOR_Y;
            let near_anchor = dx * dx + dy * dy <= ANCHOR_R * ANCHOR_R;
            if !in_panel && !near_anchor {
                stop_hover_watch();
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_ACTIVATEAPP => {
            // 失去激活就收起
            if wp == 0 {
                stop_hover_watch();
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_NCDESTROY => {
            // 释放挂在窗口属性上的堆内存
            stop_hover_watch();
            let wname = w("NP_CMDS");
            let old = GetPropW(hwnd, wname.as_ptr());
            if old != 0 as windows_sys::Win32::Foundation::HANDLE {
                RemovePropW(hwnd, wname.as_ptr());
                drop(Box::from_raw(old as *mut Vec<Option<i32>>));
            }
            HWND = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
