//! 主题：现代浅色配色、字体、窗口圆角。
//! 控件的现代化由 app.manifest 里的 comctl32 v6 负责（按钮/树/输入框自动变 Win11 风格），
//! 这里只补：窗口底色、静态文字颜色、标题栏下信息条强调色、Win11 圆角。

use windows_sys::Win32::Foundation::HWND;

/// 窗口底色 #F7F8FA（COLORREF = 0x00BBGGRR）
pub const CLR_BG: u32 = 0x00FA_F8F7;
/// 主文字 #1F2329
pub const CLR_TEXT: u32 = 0x00_29_23_1F;
/// 强调色（当前网络信息条）#2563EB
pub const CLR_ACCENT: u32 = 0x00_EB_63_25;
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

/// Win11 窗口圆角（DWMWA_WINDOW_CORNER_PREFERENCE = 33，ROUND = 2）。
/// Win10 及更早会返回错误，静默忽略。
pub fn round_corners(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    let pref: u32 = 2;
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            33,
            &pref as *const u32 as *const core::ffi::c_void,
            4,
        );
    }
}
