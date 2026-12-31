//! 路由跟踪：把 tracert 包一层，省得现场开 CMD。
//!
//! 为什么要包：现场排障时经常要先判断"卡在哪一跳"——是本单位网关、
//! 是运营商城域网、还是对端机房。开 CMD 敲 `tracert -d xxx` 再复制结果太慢，
//! 而且用户往往记不住 `-d`（不反解域名）这个参数，不加它每跳都要等一下 DNS。
//!
//! 实现上直接调用系统 tracert.exe（而不是自己发 ICMP TTL），理由：
//! 1. 与 Windows 自带工具口径一致，跟客户/运营商沟通时结果能对得上；
//! 2. 自己实现 ICMP 需要处理 TTL 超时的各种厂商差异，没有必要；
//! 3. tracert 的输出本来就是给人看的，直接展示最省事。
//!
//! 输出按控制台代码页解码（简体中文系统是 GBK），否则全是乱码。

use crate::theme;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 660;
const CH: i32 = 500;

const IDC_TARGET: i32 = 10;
const IDC_START: i32 = 11;
const IDC_COPY: i32 = 12;
const IDC_OUT: i32 = 13;
const IDC_HINT: i32 = 14;

/// 跟踪结果回传消息
const WM_TRACE_DONE: u32 = WM_APP + 1;
/// 单次跟踪超时：20 跳 × 0.5 秒 + 余量
const TRACE_TIMEOUT_MS: u64 = 60_000;

static mut W: Option<HWND> = None;
static mut RUNNING: bool = false;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

unsafe fn get_text(id: i32) -> String {
    let c = GetDlgItem(h(), id);
    let n = GetWindowTextLengthW(c);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn set_out(s: &str) {
    SetWindowTextW(GetDlgItem(h(), IDC_OUT), w(s).as_ptr());
}

/// 目标合法性：不允许空、不允许以 '-' 开头（否则会被 tracert 当成参数）
pub fn valid_target(t: &str) -> bool {
    let t = t.trim();
    !t.is_empty()
        && !t.starts_with('-')
        && t.len() <= 255
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))
}

unsafe fn do_start() {
    if RUNNING {
        return;
    }
    let target = get_text(IDC_TARGET).trim().to_string();
    if !valid_target(&target) {
        MessageBoxW(
            h(),
            w("请填一个合法的目标：IP 或域名（不能为空、不能以 - 开头）。").as_ptr(),
            w("路由跟踪").as_ptr(),
            MB_ICONINFORMATION,
        );
        return;
    }
    RUNNING = true;
    EnableWindow(GetDlgItem(h(), IDC_START), 0);
    set_out(&format!("正在跟踪 {} …（最多 20 跳，每跳等 0.5 秒）", target));
    let hwnd = h() as usize;
    std::thread::spawn(move || {
        // -d 不反解域名（快很多）；-h 20 限制跳数；-w 500 每跳等 0.5 秒
        let r = crate::netinfo::run_console(
            &crate::netinfo::sys_exe("tracert.exe"),
            &["-d", "-h", "20", "-w", "500", &target],
            TRACE_TIMEOUT_MS,
        );
        let text = match r {
            Ok(t) => {
                if t.trim().is_empty() {
                    "没有拿到任何输出。请确认目标可达、网络未做 ICMP 拦截。".to_string()
                } else {
                    t
                }
            }
            // 超时/失败时 err 里带的是已解码的部分输出或错误原因
            Err(e) => format!("跟踪失败或超时：{}\n\n提示：目标禁 Ping、或中间设备丢弃 ICMP 时，tracert 会停在某一跳不再前进——这不代表网络断了。", e),
        };
        PostMessageW(hwnd as HWND, WM_TRACE_DONE, 0, Box::into_raw(Box::new(text)) as LPARAM);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            build(hwnd);
            0
        }
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            match id {
                IDC_START => do_start(),
                IDC_COPY => {
                    let t = get_text(IDC_OUT);
                    if !t.trim().is_empty() {
                        set_clipboard(hwnd, &t);
                    }
                }
                _ => {}
            }
            0
        }
        WM_TRACE_DONE => {
            let text = *Box::from_raw(lp as *mut String);
            set_out(&text);
            RUNNING = false;
            EnableWindow(GetDlgItem(hwnd, IDC_START), 1);
            0
        }
        WM_CTLCOLORSTATIC => {
            theme::style_static(wp as _, theme::CLR_TEXT);
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn build(hwnd: HWND) {
    let hinst = GetModuleHandleW(null());
    let _ = hinst;
    ctl_in(hwnd, "STATIC", "目标（IP 或域名）", 0, 0, 10, 14, 200, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 10, 34, CW - 210, 26, IDC_TARGET);
    set_cue_in(hwnd, IDC_TARGET, "例如 223.5.5.5 或 www.baidu.com");
    btn_in(hwnd, CW - 190, 34, 84, "开始", IDC_START);
    btn_in(hwnd, CW - 98, 34, 88, "复制结果", IDC_COPY);

    ctl_in(
        hwnd,
        "EDIT",
        "",
        (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_LEFT) as u32 | WS_VSCROLL,
        WS_EX_CLIENTEDGE,
        10,
        70,
        CW - 20,
        CH - 130,
        IDC_OUT,
    );
    ctl_in(
        hwnd,
        "STATIC",
        "说明：结果直接来自系统 tracert（-d 不反解域名）。某跳显示 * 通常是该设备不回 ICMP，不代表断网。",
        0,
        0,
        10,
        CH - 50,
        CW - 20,
        36,
        -1,
    );
}

unsafe fn ctl_in(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex: u32,
    x: i32,
    y: i32,
    wd: i32,
    ht: i32,
    id: i32,
) -> HWND {
    let hinst = GetModuleHandleW(null());
    let hctl = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        crate::dpi::s(x),
        crate::dpi::s(y),
        crate::dpi::s(wd),
        crate::dpi::s(ht),
        parent,
        id as usize as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    crate::dpi::register(hctl, x, y, wd, ht);
    // 无条件设字体：之前按 id != -1 过滤，导致说明文字这类标签用系统默认宋体，
    // 与本窗口其余控件、以及主界面的微软雅黑不一致。
    apply_font(hctl, crate::ui_main::ui_font());
    hctl
}

unsafe fn btn_in(parent: HWND, x: i32, y: i32, wd: i32, text: &str, id: i32) {
    ctl_in(parent, "BUTTON", text, BS_PUSHBUTTON as u32 | WS_TABSTOP, 0, x, y, wd, 26, id);
}

unsafe fn set_cue_in(parent: HWND, id: i32, text: &str) {
    let c = GetDlgItem(parent, id);
    let t = w(text);
    SendMessageW(c, 0x1501 /* EM_SETCUEBANNER */, 1, t.as_ptr() as isize);
}

pub fn show(parent: HWND) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPRouteWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: crate::dpi::s(CW),
            bottom: crate::dpi::s(CH),
        };
        AdjustWindowRect(&mut rc, style, 0);
        let wd = rc.right - rc.left;
        let ht = rc.bottom - rc.top;
        let mut pr = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - wd) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - ht) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("路由跟踪").as_ptr(),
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
        W = Some(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::valid_target;

    #[test]
    fn accepts_ip_and_domain() {
        assert!(valid_target("223.5.5.5"));
        assert!(valid_target("www.baidu.com"));
        assert!(valid_target("ntp.aliyun.com"));
        assert!(valid_target("2408:8207::1"));
    }

    /// 真跑一次 tracert（默认跳过）。验证：进程能起、输出能按 GBK 解出来。
    #[test]
    #[ignore]
    fn live_tracert_works() {
        let r = crate::netinfo::run_console(
            &crate::netinfo::sys_exe("tracert.exe"),
            &["-d", "-h", "5", "-w", "500", "223.5.5.5"],
            30_000,
        );
        let text = r.unwrap_or_else(|e| format!("ERR: {}", e));
        eprintln!("{}", text);
        assert!(
            text.contains("223.5.5.5") || text.contains("跟踪") || text.contains("Tracing"),
            "输出不像 tracert：{}",
            text
        );
    }

    #[test]
    fn rejects_empty_and_option_like() {
        assert!(!valid_target(""));
        assert!(!valid_target("   "));
        assert!(!valid_target("-t"));
        assert!(!valid_target("a b"));
        assert!(!valid_target("a;rm -rf"));
    }
}
