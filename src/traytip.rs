//! 托盘悬停信息窗：无标题栏弹出，鼠标离开自动收起。
//! 两种模式：纯文本（网卡详情）/ 条目（配置切换、快捷入口，可点击直接执行）。

use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WS_EX_TOOLWINDOW_V: u32 = 0x0000_0080;
const WS_EX_TOPMOST_V: u32 = 0x0000_0008;
const WS_EX_NOACTIVATE_V: u32 = 0x0800_0000;
const WS_VISIBLE_V: u32 = 0x1000_0000;
const WS_BORDER_V: u32 = 0x0080_0000;
const WS_DISABLED_V: u32 = 0x0800_0000;
const SS_ETCHEDHORZ_V: u32 = 0x0000_0010;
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

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(HWND) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

pub fn is_visible() -> bool {
    unsafe { !h().is_null() && IsWindowVisible(h()) != 0 }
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
pub fn show_text(text: &str) {
    unsafe {
        build_window();
        // 清空旧条目（按钮），放一个只读多行 EDIT
        clear_children();
        let hinst = GetModuleHandleW(null());
        let lines: Vec<&str> = text.lines().collect();
        let wd = 340usize;
        let ht = (lines.len() * 17 + 22).max(40).min(560) as i32;
        let e = CreateWindowExW(
            0,
            w("STATIC").as_ptr(),
            w(text).as_ptr(),
            WS_CHILD | WS_VISIBLE,
            10,
            8,
            wd as i32 - 20,
            ht - 16,
            h(),
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        apply_font(e, font(false));
        size_and_place(wd as i32, ht);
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
        let wd = 340i32;
        let mut y = 8i32;
        for (i, it) in items.iter().enumerate() {
            if it.text == "-" {
                // 分隔线
                let sep = CreateWindowExW(
                    0,
                    w("STATIC").as_ptr(),
                    w("").as_ptr(),
                    WS_CHILD | WS_VISIBLE_V | SS_ETCHEDHORZ_V,
                    8,
                    y + 4,
                    wd - 16,
                    2,
                    h(),
                    std::ptr::null_mut(),
                    hinst,
                    null() as *const c_void,
                );
                let _ = sep;
                y += 12;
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
                8,
                y,
                wd - 16,
                28,
                h(),
                (IDC_ITEM_BASE + i as i32) as *mut c_void,
                hinst,
                null() as *const c_void,
            );
            apply_font(b, font(it.bold));
            y += 30;
        }
        size_and_place(wd, y + 8);
        // 条目内容存到窗口属性，供 WM_COMMAND 查 cmd
        let cmds: Vec<Option<i32>> = items.iter().map(|i| i.cmd).collect();
        store_cmds(cmds);
        ShowWindow(h(), SW_SHOWNOACTIVATE);
        SetWindowPos(h(), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        start_hover_watch();
    }
}

unsafe fn font(bold: bool) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    if FONT == 0 {
        let f = make_font();
        FONT = f as isize;
    }
    if bold && FONT_BOLD == 0 {
        let f = crate::util::make_bold_font();
        FONT_BOLD = f as isize;
    }
    (if bold { FONT_BOLD } else { FONT }) as windows_sys::Win32::Graphics::Gdi::HFONT
}

unsafe fn build_window() {
    if !h().is_null() {
        return;
    }
    let hinst = GetModuleHandleW(null());
    let class = w("NPTrayTipWnd");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
    wc.hbrBackground = (COLOR_WINDOW as usize + 1) as HBRUSH;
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
    let mut wa: RECT = zeroed();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut c_void, 0);
    let mut x = pt.x + 12;
    let mut y = pt.y + 12;
    if x + wd > wa.right {
        x = pt.x - wd - 12;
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
