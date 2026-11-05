//! 小工具：宽字符转换、字体等

use windows_sys::Win32::Graphics::Gdi::{CreateFontW, HFONT, FW_NORMAL};
use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SETFONT};

pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}

pub unsafe fn get_text(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextLengthW;
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1);
    from_wide(buf.as_ptr())
}

pub unsafe fn set_text(hwnd: windows_sys::Win32::Foundation::HWND, s: &str) {
    let t = w(s);
    windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW(hwnd, t.as_ptr());
}

/// 微软雅黑 UI 9pt（-12px）——比"微软雅黑"字面更紧凑现代，是 Win10/11 系统默认 UI 字体
pub fn make_font() -> HFONT {
    unsafe {
        CreateFontW(
            -12,
            0, 0, 0,
            FW_NORMAL as i32,
            0, 0, 0,
            1 /* DEFAULT_CHARSET */,
            0, 0, 5 /* CLEARTYPE_QUALITY */, 0,
            w("Microsoft YaHei UI").as_ptr(),
        )
    }
}

/// 微软雅黑 UI 9pt 粗体
pub fn make_bold_font() -> HFONT {
    unsafe {
        CreateFontW(
            -12,
            0, 0, 0,
            700 /* FW_BOLD */,
            0, 0, 0,
            1,
            0, 0, 5, 0,
            w("Microsoft YaHei UI").as_ptr(),
        )
    }
}

/// 任意像素高度/粗细的字体（-px 表示字符高度，正数表示单元格高度）
pub fn make_font_px(px: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -px,
            0, 0, 0,
            if bold { 700 } else { FW_NORMAL as i32 },
            0, 0, 0,
            1 /* DEFAULT_CHARSET */,
            0, 0, 5 /* CLEARTYPE_QUALITY */, 0,
            w("Microsoft YaHei UI").as_ptr(),
        )
    }
}

pub unsafe fn apply_font(hwnd: windows_sys::Win32::Foundation::HWND, f: HFONT) {
    SendMessageW(hwnd, WM_SETFONT, f as usize, 1);
}

/// 复制文本到剪贴板（失败静默：复制是辅助动作，不该打断用户）
pub unsafe fn set_clipboard(owner: windows_sys::Win32::Foundation::HWND, s: &str) {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    if OpenClipboard(owner) == 0 {
        return;
    }
    EmptyClipboard();
    let wide = w(s);
    let bytes = wide.len() * 2;
    let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if !h.is_null() {
        let p = GlobalLock(h) as *mut u16;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            GlobalUnlock(h);
            SetClipboardData(CF_UNICODETEXT, h);
        }
    }
    CloseClipboard();
}

/// 给 EDIT 加灰色水印
pub unsafe fn set_cue(hwnd: windows_sys::Win32::Foundation::HWND, s: &str) {
    const EM_SETCUEBANNER: u32 = 0x1501;
    let t = w(s);
    SendMessageW(hwnd, EM_SETCUEBANNER, 1, t.as_ptr() as isize);
}

// ---------- 文件对话框 ----------

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OPENFILENAMEW, OFN_OVERWRITEPROMPT,
};

/// 双 NUL 结尾的过滤器转换
fn filter_u16(filter: &str) -> Vec<u16> {
    let mut v: Vec<u16> = filter.encode_utf16().collect();
    v.push(0); // filter 段间
    v.push(0); // 结束
    v
}

pub unsafe fn save_file_dialog(owner: HWND, title: &str, filter: &str, def_name: &str) -> Option<String> {
    let mut file = vec![0u16; 512];
    for (i, c) in w(def_name).iter().take(511).enumerate() {
        file[i] = *c;
    }
    let mut fbuf = filter_u16(filter);
    let mut tbuf = w(title);
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = fbuf.as_mut_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = tbuf.as_mut_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT;
    if GetSaveFileNameW(&mut ofn) == 0 {
        return None;
    }
    Some(from_wide(file.as_ptr()))
}

pub unsafe fn open_file_dialog(owner: HWND, title: &str, filter: &str) -> Option<String> {
    let mut file = vec![0u16; 1024];
    let mut fbuf = filter_u16(filter);
    let mut tbuf = w(title);
    let mut ofn: OPENFILENAMEW = std::mem::zeroed();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = fbuf.as_mut_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrTitle = tbuf.as_mut_ptr();
    if GetOpenFileNameW(&mut ofn) == 0 {
        return None;
    }
    Some(from_wide(file.as_ptr()))
}

/// 进程当前工作集（字节），关于窗显示用
pub fn working_set_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    unsafe {
        let h = windows_sys::Win32::System::Threading::GetCurrentProcess();
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        if GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0 {
            pmc.WorkingSetSize as u64
        } else {
            0
        }
    }
}

/// 子进程输出解码：合法 UTF-8 直接用；否则按系统 ANSI（中文系统=GBK）解码。
/// netsh/ping/arp 等在中文 Windows 输出 GBK，直接 lossy-UTF8 会变乱码。
pub fn os_bytes_to_string(b: &[u8]) -> String {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    unsafe {
        let n = MultiByteToWideChar(0 /*CP_ACP*/, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::from_utf8_lossy(b).to_string();
        }
        let mut w = vec![0u16; n as usize];
        MultiByteToWideChar(0, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
        String::from_utf16_lossy(&w)
    }
}

/// 临时 trace 日志（排崩溃用；平时无人调用，保留作调试工具）
#[allow(dead_code)]
pub fn trace(s: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open("trace.log") {
        let _ = writeln!(f, "{}", s);
    }
}

/// 闲置时把工作集交还系统（任务管理器读数下降）
pub unsafe fn trim_memory() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    let h = GetCurrentProcess();
    let _ = SetProcessWorkingSetSize(h, usize::MAX, usize::MAX);
}
