//! 子网掩码计算器（对齐老版 C# MaskForm：滑块联动 + 大号掩码显示 + 一键复制）

use crate::theme;
use crate::tools;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{SetBkMode, SetTextColor, HDC, TRANSPARENT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::SS_ETCHEDHORZ;
use windows_sys::Win32::UI::Controls::{
    TBM_SETLINESIZE, TBM_SETPAGESIZE, TBM_SETPOS, TBM_SETRANGE, TBM_SETTICFREQ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const IDC_IP: i32 = 10;
const IDC_MASK: i32 = 11;
const IDC_SLIDER: i32 = 12;
const IDC_BIG: i32 = 13;
const IDC_WILD: i32 = 14;
const IDC_HOSTS: i32 = 15;
const IDC_NET: i32 = 16;
const IDC_BCAST: i32 = 17;
const IDC_RANGE: i32 = 18;
const IDC_CIDR: i32 = 19;
const IDC_HINT: i32 = 20;
const IDC_CPMASK: i32 = 21;
const IDC_CPCIDR: i32 = 22;
const IDC_CLOSE: i32 = 23;

const CW: i32 = 560;
const CH: i32 = 424;

/// 蓝色高亮（C# Color.FromArgb(31,111,235)）；COLORREF 是 0x00BBGGRR
const CLR_BLUE: u32 = 0x00EB_6F1F;
const CLR_GRAY: u32 = 0x008C_8C8C;

static mut W: Option<HWND> = None;
static mut F_BIG: usize = 0;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

pub fn show(parent: HWND) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPMaskCalcWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: CW, bottom: CH };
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
            w("子网掩码计算器").as_ptr(),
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
        theme::round_corners(hwnd);
        build();
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        recalc();
    }
}

unsafe fn ctl(class: &str, text: &str, style: u32, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    let hinst = GetModuleHandleW(null());
    let ex = if class == "EDIT" { WS_EX_CLIENTEDGE } else { 0 };
    let c = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        x, y, wd, ht,
        h(), id as *mut c_void, hinst, null() as *const c_void,
    );
    apply_font(c, crate::ui_main::ui_font());
    c
}

unsafe fn lbl(text: &str, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    ctl("STATIC", text, SS_LEFT as u32, x, y, wd, ht, id)
}

unsafe fn build() {
    lbl("IP 地址", 20, 24, 60, 18, -1);
    let ip = ctl("EDIT", "192.168.1.100", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 82, 20, 210, 25, IDC_IP);
    set_cue(ip, "192.168.1.100");
    lbl("掩码", 310, 24, 40, 18, -1);
    ctl("EDIT", "255.255.255.0", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 352, 20, 180, 25, IDC_MASK);
    // 滑块：0..32，每 4 格一个刻度
    let s = ctl(
        "msctls_trackbar32", "",
        TBS_AUTOTICKS as u32 | TBS_HORZ as u32 | WS_TABSTOP,
        14, 56, 532, 45, IDC_SLIDER,
    );
    SendMessageW(s, TBM_SETRANGE, 1, ((32 << 16) | 0) as isize);
    SendMessageW(s, TBM_SETTICFREQ, 4, 0);
    SendMessageW(s, TBM_SETPAGESIZE, 0, 1);
    SendMessageW(s, TBM_SETLINESIZE, 0, 1);
    SendMessageW(s, TBM_SETPOS, 1, 24);

    // 大号掩码 + /位数
    F_BIG = make_font_px(23, true) as usize;
    let big = ctl("STATIC", "", SS_LEFT as u32, 20, 104, 520, 38, IDC_BIG);
    apply_font(big, F_BIG as *mut c_void);
    ctl("STATIC", "", SS_ETCHEDHORZ as u32, 20, 150, 520, 2, -1);

    lbl("", 20, 160, 520, 24, IDC_WILD);
    lbl("", 20, 190, 520, 24, IDC_HOSTS);
    lbl("", 20, 220, 520, 24, IDC_NET);
    lbl("", 20, 250, 520, 24, IDC_BCAST);
    lbl("", 20, 280, 520, 24, IDC_RANGE);
    lbl("", 20, 310, 520, 24, IDC_CIDR);
    lbl(
        "提示：掩码框里可以直接输入 24 这样的前缀长度；把上面的 IP 换成任意地址，下面会同步算出该网段的网络地址和可用范围。",
        20, 340, 520, 34, IDC_HINT,
    );

    ctl("BUTTON", "复制掩码", BS_PUSHBUTTON as u32 | WS_TABSTOP, 20, 380, 110, 30, IDC_CPMASK);
    ctl("BUTTON", "复制 CIDR", BS_PUSHBUTTON as u32 | WS_TABSTOP, 138, 380, 110, 30, IDC_CPCIDR);
    ctl("BUTTON", "关闭", BS_PUSHBUTTON as u32 | WS_TABSTOP, 458, 380, 82, 30, IDC_CLOSE);
}

unsafe fn slider_pos() -> u32 {
    SendMessageW(GetDlgItem(h(), IDC_SLIDER), TBM_GETPOS, 0, 0) as u32
}

/// 掩码文本 → 前缀长度。接受 "24" 或点分形式；分不清就返回 None
fn mask_text_to_bits(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<u32>() {
        return if v <= 32 { Some(v) } else { None };
    }
    let v = tools::parse_ipv4(t)?;
    if v == 0 {
        return Some(0); // 0.0.0.0 是合法的 /0
    }
    let b = tools::mask_to_bits(t);
    if b == 0 {
        None // 非连续掩码
    } else {
        Some(b)
    }
}

unsafe fn recalc() {
    let bits = slider_pos();
    let mask_dotted = tools::bits_to_mask(bits);
    let mask: u32 = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };

    set_text(GetDlgItem(h(), IDC_BIG), &format!("{}    /{}", mask_dotted, bits));
    set_text(
        GetDlgItem(h(), IDC_WILD),
        &format!("反掩码（通配符，配 ACL 常用）:   {}", tools::u32_to_ip(!mask)),
    );

    let hosts: u64 = match bits {
        32 => 1,
        31 => 2,
        _ => (1u64 << (32 - bits)) - 2,
    };
    set_text(GetDlgItem(h(), IDC_HOSTS), &format!("可用主机数:   {} 个", thousand(hosts)));

    let ip_text = get_text(GetDlgItem(h(), IDC_IP));
    let Some(ip) = tools::parse_ipv4(&ip_text) else {
        set_text(GetDlgItem(h(), IDC_NET), "网络地址:   （上面的 IP 格式不对）");
        set_text(GetDlgItem(h(), IDC_BCAST), "广播地址:   —");
        set_text(GetDlgItem(h(), IDC_RANGE), "可用范围:   —");
        set_text(GetDlgItem(h(), IDC_CIDR), "CIDR 写法:   —");
        return;
    };
    let net = ip & mask;
    let bc = net | !mask;
    set_text(GetDlgItem(h(), IDC_NET), &format!("网络地址:   {}", tools::u32_to_ip(net)));
    set_text(GetDlgItem(h(), IDC_BCAST), &format!("广播地址:   {}", tools::u32_to_ip(bc)));
    set_text(
        GetDlgItem(h(), IDC_RANGE),
        &match bits {
            32 => format!("地址范围:   {}（单主机）", tools::u32_to_ip(net)),
            31 => format!(
                "地址范围:   {}  ~  {}（点对点，两个都可用）",
                tools::u32_to_ip(net),
                tools::u32_to_ip(bc)
            ),
            _ => format!(
                "可用范围:   {}  ~  {}",
                tools::u32_to_ip(net + 1),
                tools::u32_to_ip(bc - 1)
            ),
        },
    );
    set_text(
        GetDlgItem(h(), IDC_CIDR),
        &format!("CIDR 写法:   {}/{}", tools::u32_to_ip(net), bits),
    );
}

/// 1234567 → 1,234,567（可用主机数可能很大，加千分位更好读）
fn thousand(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = (wp >> 16) as i32;
            match id {
                IDC_CPMASK => {
                    let bits = slider_pos();
                    set_clipboard(hwnd, &tools::bits_to_mask(bits));
                }
                IDC_CPCIDR => {
                    let bits = slider_pos();
                    let mask: u32 = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
                    let ip_text = get_text(GetDlgItem(hwnd, IDC_IP));
                    let s = match tools::parse_ipv4(&ip_text) {
                        Some(ip) => format!("{}/{}", tools::u32_to_ip(ip & mask), bits),
                        None => format!("{}/{}", ip_text.trim(), bits),
                    };
                    set_clipboard(hwnd, &s);
                }
                IDC_CLOSE => {
                    DestroyWindow(hwnd);
                }
                IDC_IP => {
                    if code == EN_CHANGE {
                        recalc();
                    }
                }
                IDC_MASK => {
                    if code == EN_CHANGE {
                        // 输入前缀数字时同步滑块；输入点分掩码时也同步
                        let t = get_text(GetDlgItem(hwnd, IDC_MASK));
                        if let Some(b) = mask_text_to_bits(&t) {
                            SendMessageW(GetDlgItem(hwnd, IDC_SLIDER), TBM_SETPOS, 1, b as isize);
                            recalc();
                        }
                    }
                }
                _ => {}
            }
            0
        }
        WM_HSCROLL => {
            // 拖动滑块（TB_THUMBTRACK/LINEUP/PAGEUP...）都落到这里
            let bits = slider_pos();
            // 回写掩码框（不加这句用户会觉得"滑块和掩码是两套东西"）
            set_text(GetDlgItem(hwnd, IDC_MASK), &tools::bits_to_mask(bits));
            recalc();
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wp as HDC;
            let ctl = lp as HWND;
            SetBkMode(hdc, TRANSPARENT as i32);
            let id = GetDlgCtrlID(ctl);
            let color = if id == IDC_BIG {
                CLR_BLUE
            } else if id == IDC_HINT {
                CLR_GRAY
            } else {
                theme::CLR_TEXT
            };
            SetTextColor(hdc, color);
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            unsafe {
                if F_BIG != 0 {
                    windows_sys::Win32::Graphics::Gdi::DeleteObject(F_BIG as *mut c_void);
                    F_BIG = 0;
                }
            }
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// EN_CHANGE
const EN_CHANGE: i32 = 0x0300;
/// SS_LEFT
const SS_LEFT: i32 = 0x0000;
/// TBS_AUTOTICKS / TBS_HORZ
const TBS_AUTOTICKS: u32 = 0x0001;
const TBS_HORZ: u32 = 0x0000;
/// WM_USER + 1（windows-sys 未导出 TBM_GETPOS）
const TBM_GETPOS: u32 = 0x0400;
