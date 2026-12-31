//! 简单输入对话框（模态）：新建分组等场景用。

use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const IDC_EDIT: i32 = 3;
const IDC_OK: i32 = 1;
const IDC_CANCEL: i32 = 2;
const CW: i32 = 320;
const CH: i32 = 150;

static mut DLG: Option<HWND> = None;
static mut RESULT: Option<String> = None;

unsafe fn d() -> HWND {
    match &*std::ptr::addr_of!(DLG) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            if id == IDC_OK || id == IDCANCEL {
                if id == IDC_OK {
                    let text = get_text(GetDlgItem(hwnd, IDC_EDIT));
                    RESULT = Some(text.trim().to_string());
                }
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            DLG = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 模态输入框：返回 None = 取消；Some(去空白文本) = 确定
pub fn prompt_input(parent: HWND, title: &str, label: &str, initial: &str) -> Option<String> {
    unsafe {
        RESULT = None;
        let hinst = GetModuleHandleW(null());
        let class = w("NPInputBox");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = crate::theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut rc: RECT = zeroed();
        rc.right = crate::dpi::s(CW);
        rc.bottom = crate::dpi::s(CH);
        AdjustWindowRect(&mut rc, style, 0);
        let wd = rc.right - rc.left;
        let ht = rc.bottom - rc.top;

        // 居中于父窗口
        let mut pr: RECT = zeroed();
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - wd) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - ht) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w(title).as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x.max(0),
            y.max(0),
            wd,
            ht,
            parent,
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        if hwnd.is_null() {
            return None;
        }
        DLG = Some(hwnd);
        crate::theme::round_corners(hwnd);

        let hinst2 = GetModuleHandleW(null());
        let mk = |cls: &str, text: &str, st: u32, x: i32, y: i32, wd2: i32, ht2: i32, id: i32| {
            let c = CreateWindowExW(
                if cls == "EDIT" { WS_EX_CLIENTEDGE } else { 0 },
                w(cls).as_ptr(),
                w(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | st,
                crate::dpi::s(x),
                crate::dpi::s(y),
                crate::dpi::s(wd2),
                crate::dpi::s(ht2),
                hwnd,
                id as *mut c_void,
                hinst2,
                null() as *const c_void,
            );
            crate::dpi::register(c, x, y, wd2, ht2);
            apply_font(c, crate::ui_main::ui_font());
            c
        };
        mk("STATIC", label, 0, 18, 20, 120, 18, -1);
        let edit = mk("EDIT", initial, ES_AUTOHSCROLL as u32 | WS_TABSTOP, 18, 46, CW - 36, 25, IDC_EDIT);
        apply_font(edit, crate::ui_main::ui_font());
        mk("BUTTON", "确定", BS_PUSHBUTTON as u32 | BS_DEFPUSHBUTTON as u32 | WS_TABSTOP, CW - 190, 96, 80, 30, IDC_OK);
        mk("BUTTON", "取消", BS_PUSHBUTTON as u32 | WS_TABSTOP, CW - 102, 96, 80, 30, IDC_CANCEL);

        EnableWindow(parent, 0);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(edit);

        // 局部消息循环（Tab/回车导航交给对话框管理器）
        let mut msg: MSG = zeroed();
        loop {
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            if IsDialogMessageW(hwnd, &mut msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if d().is_null() {
                break;
            }
        }
        EnableWindow(parent, 1);
        SetForegroundWindow(parent);
        (*std::ptr::addr_of_mut!(RESULT)).take()
    }
}
