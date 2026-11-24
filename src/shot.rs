//! 开发期自截图：把自己的窗口抓成 BMP，用于核对版式（不参与正常流程）

use std::ffi::c_void;
use std::io::Write;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetWindowDC,
    ReleaseDC, SelectObject, SRCCOPY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HBITMAP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, SendMessageW};

// windows-sys 把 PrintWindow 放在 Storage::Xps 模块下，为它多开一个 feature 不值当
#[link(name = "user32")]
extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: windows_sys::Win32::Graphics::Gdi::HDC, flags: u32) -> i32;
}

/// 位图是否全白（PrintWindow 失败的特征：一张纯白图）
fn bitmap_is_blank(mdc: HDC, bmp: HBITMAP, w: i32, h: i32) -> bool {
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 24;
        bi.bmiHeader.biCompression = BI_RGB;
        let stride = ((w * 3 + 3) / 4) * 4;
        let mut buf = vec![0u8; (stride * h) as usize];
        if GetDIBits(mdc, bmp, 0, h as u32, buf.as_mut_ptr() as *mut c_void, &mut bi, DIB_RGB_COLORS) == 0 {
            return true;
        }
        // 抽样：全是 0xFF（白）就认为是空白
        let mut non_white = 0;
        for i in (0..buf.len()).step_by(3 * 37) {
            if buf[i] != 0xFF || buf[i + 1] != 0xFF || buf[i + 2] != 0xFF {
                non_white += 1;
                if non_white > 5 {
                    return false;
                }
            }
        }
        true
    }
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
        let pr = PrintWindow(hwnd, mdc, 2);
        // PrintWindow 对"置顶弹出窗 + 子控件"常返回空白（实测托盘悬停窗就是），
        // 补一发 WM_PRINT 让窗口自己往 DC 上画（PRF_CHILDREN 连子控件一起画）
        if pr == 0 {
            let flags = 0x00000004u32 /* PRF_CHILDREN */ | 0x00000010u32 /* PRF_ERASEBKGND */ | 0x00000008u32 /* PRF_CLIENT */;
            SendMessageW(hwnd, 0x0317 /* WM_PRINT */, mdc as usize, flags as isize);
        }
        // 还是空白（返回 0 或全白）时，直接抓**屏幕**上那块区域：
        // 弹窗是置顶显示的，屏幕上本来就有真实像素
        if pr == 0 || bitmap_is_blank(mdc, bmp, w, h) {
            let sdc2 = GetDC(std::ptr::null_mut());
            BitBlt(mdc, 0, 0, w, h, sdc2, rc.left, rc.top, SRCCOPY);
            ReleaseDC(std::ptr::null_mut(), sdc2);
        }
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
        let ok = GetDIBits(mdc, bmp, 0, h as u32, buf.as_mut_ptr() as *mut c_void, &mut bi, DIB_RGB_COLORS);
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
