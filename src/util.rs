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
///
/// 注意：这里额外挡掉了"UTF-8 校验通过但含 NUL"的情况 —— 无 BOM 的 UTF-16LE
/// ASCII 文本（"A\0B\0"）是合法 UTF-8，直接返回会得到带 NUL 的垃圾串，
/// 而且 trim().is_empty() 为 false → 永远不会回退 stderr，垃圾直接显示给用户。
pub fn os_bytes_to_string(b: &[u8]) -> String {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    if let Ok(s) = std::str::from_utf8(b) {
        if !s.contains('\0') {
            return s.to_string();
        }
        // 含 NUL：极可能是无 BOM 的 UTF-16，改走 UTF-16 解码
        if let Some(le) = looks_like_utf16(b) {
            return decode_utf16(b, 0, le);
        }
        // 实在认不出来，至少把 NUL 去掉，不要把控制字符糊到界面上
        return s.replace('\0', "");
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

/// NUL 字节统计：(总数, 偶数位上的 NUL 数, 奇数位上的 NUL 数)
fn nul_stats(b: &[u8]) -> (usize, usize, usize) {
    let mut total = 0usize;
    let mut even = 0usize;
    let mut odd = 0usize;
    for (i, &c) in b.iter().enumerate() {
        if c == 0 {
            total += 1;
            if i % 2 == 0 {
                even += 1;
            } else {
                odd += 1;
            }
        }
    }
    (total, even, odd)
}

/// 无 BOM 的 UTF-16 启发式识别。
///
/// 判定依据（NUL 密度 > 1/3）：
///   - UTF-16LE 的 ASCII 文本："A\0B\0" → NUL 全在奇数位
///   - UTF-16BE 的 ASCII 文本："\0A\0B" → NUL 全在偶数位
/// 返回 Some(true)=LE，Some(false)=BE，None=不是 UTF-16。
fn looks_like_utf16(b: &[u8]) -> Option<bool> {
    if b.len() < 4 {
        return None;
    }
    let (total, even, odd) = nul_stats(b);
    // NUL 密度必须 > 1/3，否则只是普通二进制/文本里恰好带了 NUL
    if total * 3 <= b.len() {
        return None;
    }
    Some(odd >= even)
}

/// 按 UTF-16 解码（le=true 为小端）。skip 为跳过的 BOM 字节数。
fn decode_utf16(b: &[u8], skip: usize, le: bool) -> String {
    let mut w = Vec::with_capacity(b.len() / 2);
    let mut i = skip;
    while i + 1 < b.len() {
        w.push(if le {
            u16::from_le_bytes([b[i], b[i + 1]])
        } else {
            u16::from_be_bytes([b[i], b[i + 1]])
        });
        i += 2;
    }
    String::from_utf16_lossy(&w)
}

/// 控制台输出解码（子进程 stdout/stderr 专用）。
///
/// Windows 控制台工具的输出编码有三种来源：
///   ① UTF-16LE / UTF-16BE + BOM（schtasks /XML、部分 netsh）
///   ② UTF-16LE 无 BOM（netsh 在部分区域设置下重定向到管道时的输出）
///   ③ 系统 ANSI 代码页（中文 Windows = GBK，ping / arp / netsh 错误信息）
///
/// 旧实现只做了 ③ 的回退（util.rs::os_bytes_to_string 先试 UTF-8），
/// 结果 ② 的 UTF-16LE 输出能通过 UTF-8 校验（NUL 是合法 UTF-8 字符），
/// 返回带 NUL 的垃圾串且不会回退 stderr —— 垃圾直接显示给用户。
pub fn decode_console_bytes(b: &[u8]) -> String {
    if b.is_empty() {
        return String::new();
    }
    if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE {
        return decode_utf16(b, 2, true);
    }
    if b.len() >= 2 && b[0] == 0xFE && b[1] == 0xFF {
        return decode_utf16(b, 2, false);
    }
    os_bytes_to_string(b)
}

// ---------- 时间戳 ----------

/// 当前时间分解：(年, 月, 日, 时, 分, 秒)，东八区
fn now_parts() -> (i64, i64, i64, i64, i64, i64) {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
        + 8 * 3600;
    let days = t.div_euclid(86400);
    let day = t.rem_euclid(86400);
    // civil_from_days（Howard Hinnant 算法）
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, day / 3600, (day % 3600) / 60, day % 60)
}

/// "HH:MM:SS"（东八区）
pub fn now_hm() -> String {
    let (_, _, _, h, m, s) = now_parts();
    format!("{:02}:{:02}:{:02}", h, m, s)
}

/// "yyyy-MM-dd HH:mm"（东八区）
pub fn now_full_min() -> String {
    let (y, mo, d, h, mi, _) = now_parts();
    format!("{:04}-{:02}-{:02} {:02}:{:02}", y, mo, d, h, mi)
}

/// "yyyy-MM-dd HH:mm:ss"（东八区），落盘日志用
pub fn now_stamp() -> String {
    let (y, mo, d, h, mi, s) = now_parts();
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s)
}

// ---------- 运行期落盘日志 ----------

/// 运行期日志文件路径：exe 同目录（绿色版），不可写时退回临时目录。
fn runtime_log_path() -> std::path::PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("netprofiles-runtime.log");
            if std::fs::OpenOptions::new().create(true).append(true).open(&p).is_ok() {
                return p;
            }
        }
    }
    std::env::temp_dir().join("netprofiles-runtime.log")
}

/// 落盘一行运行期日志。
///
/// 界面日志只在主窗口可见时才收得到；netsh 超时这类"什么都没发生"的事件
/// 必须留痕 —— 没有痕迹就无从查起。
pub fn log_line(msg: &str) {
    use std::io::Write;
    let path = runtime_log_path();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] {}", now_stamp(), msg);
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
