//! 主题：现代浅色配色、字体、窗口圆角。
//! 控件的现代化由 app.manifest 里的 comctl32 v6 负责（按钮/树/输入框自动变 Win11 风格），
//! 这里只补：窗口底色、静态文字颜色、标题栏下信息条强调色、Win11 圆角。

use windows_sys::Win32::Foundation::{HWND, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, DrawFocusRect, ExtTextOutW, FillRect, GetTextExtentPoint32W, HBRUSH, HDC, HGDIOBJ,
    HFONT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
pub use windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows_sys::Win32::UI::Controls::{ODS_DISABLED, ODS_FOCUS, ODS_SELECTED};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GetWindowTextW};

const GWLP_HFONT: i32 = -16;

/// 窗口底色 #F7F8FA（COLORREF = 0x00BBGGRR）
pub const CLR_BG: u32 = 0x00FA_F8F7;
/// 主文字 #1F2329
pub const CLR_TEXT: u32 = 0x00_29_23_1F;
/// 次级文字（表单标签）#4E5969
pub const CLR_SUBTEXT: u32 = 0x00_69_59_4E;
/// 强调色（当前网络信息条 / 主按钮底）#2563EB
pub const CLR_ACCENT: u32 = 0x00_EB_63_25;
/// 主按钮按下态 #1D52D6
pub const CLR_PRIMARY_PRESS: u32 = 0x00_D6_52_1D;
/// 主按钮禁用态 #C9CDD4
pub const CLR_BTN_DISABLED: u32 = 0x00_D4_CD_C9;
/// 成功/已生效色（配置列表里"当前激活"的那条）#16A34A
///
/// 写成 `0x004AA316` 而不是 `0x00_4A_A3_16`：
/// 后者会被词法分析读成"十六进制 0x004AA3 + 数字后缀 16"，触发
/// `clippy::mistyped_literal_suffixes`（deny-by-default，直接让 clippy 编译失败）。
/// 数值完全相同（COLORREF = 0x00BBGGRR → R=0x16 G=0xA3 B=0x4A → #16A34A），
/// 渲染结果不变；改成单组 8 位十六进制后也不再触发 `unusual_byte_groupings`。
pub const CLR_OK: u32 = 0x004AA316;
static mut BG_BRUSH: isize = 0;

pub fn bg_brush() -> windows_sys::Win32::Graphics::Gdi::HBRUSH {
    unsafe {
        if BG_BRUSH == 0 {
            BG_BRUSH = windows_sys::Win32::Graphics::Gdi::CreateSolidBrush(CLR_BG) as isize;
        }
        BG_BRUSH as windows_sys::Win32::Graphics::Gdi::HBRUSH
    }
}

/// 静态文字着色：返回值放 WM_CTLCOLORSTATIC 里用
/// （调用方负责区分是哪个控件）
pub fn style_static(hdc: windows_sys::Win32::Graphics::Gdi::HDC, color: u32) {
    unsafe {
        windows_sys::Win32::Graphics::Gdi::SetTextColor(hdc, color as u32);
        windows_sys::Win32::Graphics::Gdi::SetBkMode(hdc, windows_sys::Win32::Graphics::Gdi::TRANSPARENT as i32);
    }
}

/// 自绘主操作按钮：实心蓝底、白色粗体居中文字；按下加深、禁用置灰。
/// 供主窗与设置对话框共用（BS_OWNERDRAW 控件在 WM_DRAWITEM 里调用）。
pub unsafe fn draw_primary_button(dis: *const DRAWITEMSTRUCT) {
    let d = &*dis;
    let hdc: HDC = d.hDC;
    let disabled = (d.itemState & ODS_DISABLED) != 0;
    let pressed = (d.itemState & ODS_SELECTED) != 0;
    let fill = if disabled {
        CLR_BTN_DISABLED
    } else if pressed {
        CLR_PRIMARY_PRESS
    } else {
        CLR_ACCENT
    };

    let brush: HBRUSH = CreateSolidBrush(fill);
    FillRect(hdc, &d.rcItem, brush);
    DeleteObject(brush);

    let hfont = GetWindowLongPtrW(d.hwndItem, GWLP_HFONT) as HFONT;
    let old: HGDIOBJ = SelectObject(hdc, hfont as HGDIOBJ);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, 0x00_FFFFFF);

    let mut buf = [0u16; 128];
    let n = GetWindowTextW(d.hwndItem, buf.as_mut_ptr(), 128);
    let mut rc = d.rcItem;
    let p = crate::dpi::s(2);
    rc.left += p;
    rc.right -= p;
    rc.top += p;
    rc.bottom -= p;
    // 手动居中：取文本尺寸后按按钮客户区算居中坐标，ExtTextOut 输出
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, buf.as_ptr(), n, &mut size);
    let tx = rc.left + ((rc.right - rc.left) - size.cx) / 2;
    let ty = rc.top + ((rc.bottom - rc.top) - size.cy) / 2;
    ExtTextOutW(hdc, tx, ty, 0, std::ptr::null(), buf.as_ptr(), n as u32, std::ptr::null());
    SelectObject(hdc, old);

    if (d.itemState & ODS_FOCUS) != 0 {
        DrawFocusRect(hdc, &d.rcItem);
    }
}

/// 自绘平铺标签页按钮：无边框、无底色差，选中项用强调色文字 + 底部 2px 强调线。
/// 供设置窗口的页签栏使用（BS_OWNERDRAW 控件在 WM_DRAWITEM 里调用）。
pub unsafe fn draw_tab(dis: *const DRAWITEMSTRUCT, selected: bool) {
    let d = &*dis;
    let hdc: HDC = d.hDC;

    // 铺满窗口底色：按钮本身的立体边框就被盖掉了，看起来是平的
    let brush: HBRUSH = CreateSolidBrush(CLR_BG);
    FillRect(hdc, &d.rcItem, brush);
    DeleteObject(brush);

    let hfont = GetWindowLongPtrW(d.hwndItem, GWLP_HFONT) as HFONT;
    let old: HGDIOBJ = SelectObject(hdc, hfont as HGDIOBJ);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, if selected { CLR_ACCENT } else { CLR_SUBTEXT });

    let mut buf = [0u16; 128];
    let n = GetWindowTextW(d.hwndItem, buf.as_mut_ptr(), 128);
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(hdc, buf.as_ptr(), n, &mut size);
    let tx = d.rcItem.left + ((d.rcItem.right - d.rcItem.left) - size.cx) / 2;
    let ty = d.rcItem.top + ((d.rcItem.bottom - d.rcItem.top) - size.cy) / 2 - crate::dpi::s(1);
    ExtTextOutW(hdc, tx, ty, 0, std::ptr::null(), buf.as_ptr(), n as u32, std::ptr::null());
    SelectObject(hdc, old);

    if selected {
        // 底部 2px 强调线，左右各留 12px 不顶到边
        let line = RECT {
            left: d.rcItem.left + crate::dpi::s(12),
            top: d.rcItem.bottom - crate::dpi::s(2),
            right: d.rcItem.right - crate::dpi::s(12),
            bottom: d.rcItem.bottom,
        };
        let b: HBRUSH = CreateSolidBrush(CLR_ACCENT);
        FillRect(hdc, &line, b);
        DeleteObject(b);
    }
}

/// Win11 窗口圆角（DWMWA_WINDOW_CORNER_PREFERENCE = 33，ROUND = 2）。
/// Win10 及更早会返回错误，静默忽略。
pub fn round_corners(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let pref: u32 = 2;
    unsafe {
        DwmSetWindowAttribute(hwnd, 33, &pref as *const u32 as *const core::ffi::c_void, 4);
    }
}
