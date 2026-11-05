//! 开发期自截图：把自己的窗口抓成 BMP，用于核对版式（不参与正常流程）

use std::ffi::c_void;
use std::io::Write;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetWindowDC,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

// windows-sys 把 PrintWindow 放在 Storage::Xps 模块下，为它多开一个 feature 不值当
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: windows_sys::Win32::Graphics::Gdi::HDC, flags: u32) -> i32;
}

/// 把窗口（含子控件）绘制到位图并写成 24 位 BMP。成功返回 true。
pub fn save_window_bmp(hwnd: HWND, path: &std::path::Path) -> bool {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return false;
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        if w <= 0 || h <= 0 {
            return false;
        }
        let sdc = GetWindowDC(hwnd);
        let mdc = CreateCompatibleDC(sdc);
        let bmp = CreateCompatibleBitmap(sdc, w, h);
        let old = SelectObject(mdc, bmp);
        // PW_RENDERFULLCONTENT = 2：带视觉样式的控件（comctl32 v6）必须用这个才画得出来
        let _ = PrintWindow(hwnd, mdc, 2);
        SelectObject(mdc, old);

        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // 负值 = 自上而下
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 24;
        bi.bmiHeader.biCompression = BI_RGB;
        let stride = ((w * 3 + 3) / 4) * 4;
        let mut buf = vec![0u8; (stride * h) as usize];
        let ok = GetDIBits(
            mdc,
            bmp,
            0,
            h as u32,
            buf.as_mut_ptr() as *mut c_void,
            &mut bi,
            DIB_RGB_COLORS,
        );
        DeleteObject(bmp as *mut c_void);
        DeleteDC(mdc);
        ReleaseDC(hwnd, sdc);
        if ok == 0 {
            return false;
        }
        let mut f = match std::fs::File::create(path) {
            Ok(f) => f,
            Err(_) => return false,
        };
        let file_size = 14u32 + 40 + buf.len() as u32;
        let mut head = Vec::with_capacity(14);
        head.extend_from_slice(b"BM");
        head.extend_from_slice(&file_size.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(&54u32.to_le_bytes());
        let _ = f.write_all(&head);
        let _ = f.write_all(&bi.bmiHeader.biSize.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biWidth.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biHeight.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biPlanes.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biBitCount.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biCompression.to_le_bytes());
        let _ = f.write_all(&bi.bmiHeader.biSizeImage.to_le_bytes());
        let _ = f.write_all(&0i32.to_le_bytes());
        let _ = f.write_all(&0i32.to_le_bytes());
        let _ = f.write_all(&0u32.to_le_bytes());
        let _ = f.write_all(&0u32.to_le_bytes());
        let _ = f.write_all(&buf);
        true
    }
}

/// 按类名（+可选标题）找顶层窗口；标题传空串则只按类名匹配（避免命令行引号麻烦）
pub fn find_top(class_name: &str, title: &str) -> HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    unsafe {
        let c = crate::util::w(class_name);
        if title.is_empty() {
            return FindWindowW(c.as_ptr(), std::ptr::null());
        }
        let t = crate::util::w(title);
        FindWindowW(c.as_ptr(), t.as_ptr())
    }
}
