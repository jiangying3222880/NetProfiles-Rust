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

/// exe 同目录下的某个文件路径。
///
/// 日志类文件统一放这里：写 CWD 的话，开机自启时 CWD 可能是 System32,
/// 提权进程会污染系统目录（或写不进导致日志静默丢失）。
pub fn exe_dir_file(name: &str) -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| std::path::PathBuf::from(name))
}

/// 微软雅黑 UI 9pt（-12px）——比"微软雅黑"字面更紧凑现代，是 Win10/11 系统默认 UI 字体
pub fn make_font() -> HFONT {
    unsafe {
        CreateFontW(
            -12,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            1, /* DEFAULT_CHARSET */
            0,
            0,
            5, /* CLEARTYPE_QUALITY */
            0,
            w("Microsoft YaHei UI").as_ptr(),
        )
    }
}

/// 微软雅黑 UI 9pt 粗体
pub fn make_bold_font() -> HFONT {
    unsafe {
        CreateFontW(-12, 0, 0, 0, 700 /* FW_BOLD */, 0, 0, 0, 1, 0, 0, 5, 0, w("Microsoft YaHei UI").as_ptr())
    }
}

/// 日志等宽字体 Consolas 9pt（对齐看列）
pub fn make_mono_font() -> HFONT {
    unsafe {
        CreateFontW(-12, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, 1, 0, 0, 5, 0, w("Consolas").as_ptr())
    }
}

/// 任意像素高度/粗细的字体（-px 表示字符高度，正数表示单元格高度）
pub fn make_font_px(px: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            if bold { 700 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            1, /* DEFAULT_CHARSET */
            0,
            0,
            5, /* CLEARTYPE_QUALITY */
            0,
            w("Microsoft YaHei UI").as_ptr(),
        )
    }
}

pub unsafe fn apply_font(hwnd: windows_sys::Win32::Foundation::HWND, f: HFONT) {
    SendMessageW(hwnd, WM_SETFONT, f as usize, 1);
}

/// 复制文本到剪贴板（失败静默：复制是辅助动作，不该打断用户）
pub unsafe fn set_clipboard(owner: windows_sys::Win32::Foundation::HWND, s: &str) {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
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
use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, GetSaveFileNameW, OPENFILENAMEW, OFN_OVERWRITEPROMPT};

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
/// 编码判定顺序（每一步都有明确的证据，不靠猜）：
///   ① UTF-16 BOM（FF FE / FE FF）→ 直接按 UTF-16 解
///   ② 合法 UTF-8 且不含 NUL → 直接用
///   ③ 合法 UTF-8 但含 NUL → 无 BOM 的 UTF-16（ASCII 型："E\0r\0r\0o\0r\0"）
///      —— NUL 是合法 UTF-8 字符，不挡掉就会得到带 NUL 的垃圾串，
///         而且 trim().is_empty() 为 false → 永远不会回退 stderr
///   ④ UTF-8 校验失败 → 可能是系统 ANSI（GBK），也可能是**无 BOM 的 UTF-16 中文**。
///      用"在系统 ANSI 代码页里能否无损往返"判别：
///        能往返 → 就是 ANSI 文本，走 ANSI 解码；
///        不能往返 → 多半是 UTF-16，按 UTF-16 解（汉字的 UTF-16 里一个 NUL 都没有，
///        NUL 密度启发式对它完全失效，只能靠这个反证）
///   ⑤ 兜底：系统 ANSI 解码
pub fn os_bytes_to_string(b: &[u8]) -> String {
    if b.is_empty() {
        return String::new();
    }
    // ① BOM
    if b.len() >= 2 && b[0] == 0xFF && b[1] == 0xFE {
        return decode_utf16(b, 2, true);
    }
    if b.len() >= 2 && b[0] == 0xFE && b[1] == 0xFF {
        return decode_utf16(b, 2, false);
    }
    // ②③ 合法 UTF-8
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
    // ④ UTF-8 校验失败：可能是系统 ANSI（GBK），也可能是**无 BOM 的 UTF-16 中文**。
    //    判据：按 DBCS 结构走一遍 —— 不符合 DBCS 结构就不是 ANSI 文本，
    //    再用 UTF-16 解一遍看是否讲得通。
    if acp_is_dbcs() && !looks_like_dbcs_ansi(b) {
        if let Some(s) = decode_utf16_plausible(b) {
            return s;
        }
    }
    // ⑤ 系统 ANSI 代码页（中文 Windows = GBK）
    decode_acp_lossy(b)
}

/// 按系统 ANSI 代码页解码（失败时退回 lossy UTF-8）
fn decode_acp_lossy(b: &[u8]) -> String {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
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

/// 系统 ANSI 代码页是不是双字节（DBCS）代码页。
///
/// 中文 CP936 / 日文 CP932 / 韩文 CP949 / 繁体 CP950 都是 DBCS；
/// 英文 CP1252 是单字节（SBCS），不存在"lead + trail"结构。
fn acp_is_dbcs() -> bool {
    use windows_sys::Win32::Globalization::{GetCPInfo, CPINFO};
    unsafe {
        let mut info: CPINFO = std::mem::zeroed();
        if GetCPInfo(0 /*CP_ACP*/, &mut info) == 0 {
            return false;
        }
        info.MaxCharSize > 1
    }
}

/// 字节序列是否符合 DBCS ANSI 代码页的结构。
///
/// DBCS 通用规则（CP932 / CP936 / CP949 / CP950 一致）：
///   - 0x00..=0x7F 是单字节 ASCII，**其后不能紧跟一个 DBCS lead byte**
///     （真 GBK 里 ASCII 后面接高位字节是非法的）；
///   - 0x81..=0xFE 是 lead byte，必须跟一个 0x40..=0xFE（除 0x7F）的 trail byte；
///   - 0xFF 单独出现是非法的。
///
/// 用途：这是判断"无 BOM 的 UTF-16 中文"的**关键反证**。
/// 为什么不能用"解码再编码能否往返"来判断：CP936 的解码器非常宽松，
/// 任何 ≥0x81 的字节都能当 lead byte 吃掉，往返照样一致 —— 实测
/// "指定端口" 的 UTF-16LE（07 63 9A 5B EF 7A E3 53）按 CP936 解得出来、
/// 再编码回去字节也一模一样，靠往返是区分不出来的。
/// 而按 DBCS 结构走一遍，07 后面跟 0x63（ASCII）没问题、0x63 后面跟 0x9A
/// （高位 lead byte）**非法** → 判定"不是 GBK" → 转 UTF-16 路径。
fn looks_like_dbcs_ansi(b: &[u8]) -> bool {
    let mut i = 0usize;
    while i < b.len() {
        let lead = b[i];
        if lead < 0x80 {
            // 单字节 ASCII：其后不能紧跟 DBCS lead byte
            if i + 1 < b.len() && b[i + 1] >= 0x81 {
                return false;
            }
            i += 1;
        } else {
            if lead > 0xFE {
                return false; // 0xFF 不能作 lead byte
            }
            if i + 1 >= b.len() {
                return false; // 落单的 lead byte（被截断）
            }
            let trail = b[i + 1];
            if trail < 0x40 || trail > 0xFE || trail == 0x7F {
                return false;
            }
            i += 2;
        }
    }
    true
}

/// 是不是"像中文的码位"（汉字 / 假名 / CJK 标点 / 全角字符）。
///
/// 用来给 UTF-16 解码结果做合理性把关：真中文文本必然含这类码位，
/// 而随机字节解出来的多半不含。
fn is_cjk_like(c: u16) -> bool {
    (0x2E80..0xA000).contains(&c) // 部首 / 假名 / CJK 标点 / 汉字统一表意文字
        || (0xF900..0xFB00).contains(&c) // 兼容汉字
        || (0xFF00..0xFFF0).contains(&c) // 全角字符
}

/// 无 BOM 的 UTF-16 文本识别（含中文）。
///
/// 为什么需要它：汉字的 UTF-16 编码里**一个 NUL 都没有**（汉字码位不会是 U+0000），
/// 所以 `looks_like_utf16` 的 NUL 密度启发式对中文完全失效。
/// 实测（中文 Windows，CP936）：
///   "指定端口" 的 UTF-16LE = 07 63 9A 5B EF 7A E3 53
///   → UTF-8 校验失败 → 旧实现直接按 CP936 解 → 得到 "歔飠鉙" 之类的乱码。
///
/// 判定信号：
///   ① 长度必须是偶数（UTF-16 单元数）；
///   ② 按 UTF-16 解出的码位必须全部合法：无未配对代理、无 C0 控制字符；
///   ③ 必须含至少一个"像中文的码位"（否则不如交给 ANSI 路径）；
///   ④ 大小端靠"CJK 高字节落在奇数位(LE)还是偶数位(BE)"区分 —— 汉字的
///      UTF-16 高字节集中在 0x4E..=0x9F（基本区）。
///
/// 已知局限：只覆盖含中日韩字符的 UTF-16 文本；
/// 纯西文 / 纯西里尔的 UTF-16 仍然识别不了（那种情况由 NUL 密度启发式兜底）。
fn decode_utf16_plausible(b: &[u8]) -> Option<String> {
    if b.len() < 4 || b.len() % 2 != 0 {
        return None;
    }
    // ④ 大小端判别：统计"CJK 高字节"落在偶数位还是奇数位
    let mut even_cjk = 0usize;
    let mut odd_cjk = 0usize;
    for i in (0..b.len()).step_by(2) {
        if (0x4E..=0x9F).contains(&b[i + 1]) {
            odd_cjk += 1; // LE：奇数位是高字节
        }
        if (0x4E..=0x9F).contains(&b[i]) {
            even_cjk += 1; // BE：偶数位是高字节
        }
    }
    // 必须"压倒性"偏向某一端，否则判不出来（宁可交给 ANSI 路径）
    if odd_cjk == even_cjk {
        return None;
    }
    let le = odd_cjk > even_cjk;
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
        .collect();
    // ②③ 合理性检查
    let mut has_cjk = false;
    for &c in &units {
        if (0xD800..0xE000).contains(&c) {
            return None; // 未配对代理
        }
        if c < 0x20 && c != 0x09 && c != 0x0A && c != 0x0D {
            return None; // 控制字符
        }
        if is_cjk_like(c) {
            has_cjk = true;
        }
    }
    if !has_cjk {
        return None;
    }
    Some(String::from_utf16_lossy(&units))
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
        w.push(if le { u16::from_le_bytes([b[i], b[i + 1]]) } else { u16::from_be_bytes([b[i], b[i + 1]]) });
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
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64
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

// ---------- 编码解码测试 ----------
//
// 这一组测的是"子进程输出解码"——netsh / ping / arp / schtasks 的输出会直接
// 显示给用户。解错了就是满屏乱码，而且是用户第一眼看到的东西。
//
// 关键背景：Windows 控制台工具的输出有三种编码来源
//   ① UTF-16LE / UTF-16BE + BOM（schtasks /XML、部分 netsh）
//   ② UTF-16LE 无 BOM（netsh 在部分区域设置下重定向到管道时的输出）
//   ③ 系统 ANSI 代码页（中文 Windows = GBK，ping / arp / netsh 错误信息）
// 三种都必须解对，且**不能解出 NUL 字符**——NUL 是合法 UTF-8 字符，
// 旧实现不挡它就会产出带 NUL 的垃圾串，而且 trim().is_empty() 为 false
// 导致永远不��回退 stderr。
#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Globalization::{GetACP, MultiByteToWideChar};

    /// 显式按 CP936（GBK）解码，用来确认字节 ↔ 汉字的映射，
    /// 不受运行机器的 ACP 影响（CI 上可能是英文系统，ACP=1252）。
    fn decode_cp936(b: &[u8]) -> String {
        unsafe {
            let n = MultiByteToWideChar(936, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
            assert!(n > 0, "CP936 解码失败");
            let mut w = vec![0u16; n as usize];
            MultiByteToWideChar(936, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
            String::from_utf16_lossy(&w)
        }
    }

    fn system_acp() -> u32 {
        unsafe { GetACP() }
    }

    /// 字符串 → UTF-16LE 字节（可带 BOM）
    fn utf16le(s: &str, bom: bool) -> Vec<u8> {
        let mut v = Vec::new();
        if bom {
            v.push(0xFF);
            v.push(0xFE);
        }
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    /// 字符串 → UTF-16BE 字节（可带 BOM）
    fn utf16be(s: &str, bom: bool) -> Vec<u8> {
        let mut v = Vec::new();
        if bom {
            v.push(0xFE);
            v.push(0xFF);
        }
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_be_bytes());
        }
        v
    }

    // ---------- ① UTF-16LE + BOM ----------

    #[test]
    fn decode_utf16le_with_bom() {
        let b = utf16le("指定端口", true);
        let s = decode_console_bytes(&b);
        assert_eq!(s, "指定端口");
        assert!(!s.contains('\0'), "解码结果里不能有 NUL");
        // os_bytes_to_string 是通用入口，也必须认 BOM
        let s2 = os_bytes_to_string(&b);
        assert_eq!(s2, "指定端口");
        assert!(!s2.contains('\0'));
    }

    // ---------- ② UTF-16LE 无 BOM（ASCII 型）----------

    #[test]
    fn decode_utf16le_without_bom_ascii() {
        // 这就是修复前的漏洞：UTF-16LE 的 ASCII 文本 "E\0r\0r\0o\0r\0"
        // 是**合法 UTF-8**（NUL 是合法 UTF-8 字符），旧实现直接返回，
        // 产出的带 NUL 垃圾串 trim().is_empty() 为 false → 永不回退 stderr。
        let b = utf16le("Error", false);
        let s = decode_console_bytes(&b);
        assert_eq!(s, "Error");
        assert!(!s.contains('\0'), "解码结果里不能有 NUL");
        assert_eq!(os_bytes_to_string(&b), "Error");
        // 两种入口结果必须一致
        assert_eq!(os_bytes_to_string(&b), decode_console_bytes(&b));
    }

    // ---------- ③ UTF-16LE 无 BOM（中文型）----------

    #[test]
    fn decode_utf16le_without_bom_chinese() {
        // 汉字的 UTF-16 里**一个 NUL 都没有** → NUL 密度启发式对它完全失效。
        // 旧实现在这里直接按 CP936 解，得到 "歔飠鉙" 之类的乱码。
        let b = utf16le("指定端口", false);
        let s = decode_console_bytes(&b);
        assert_eq!(s, "指定端口", "无 BOM 的 UTF-16LE 中文必须正确解码");
        assert!(!s.contains('\0'));
        assert_eq!(os_bytes_to_string(&b), "指定端口");
        assert_eq!(os_bytes_to_string(&b), decode_console_bytes(&b));
    }

    #[test]
    fn decode_utf16be_with_bom() {
        let b = utf16be("指定端口", true);
        let s = decode_console_bytes(&b);
        assert_eq!(s, "指定端口");
        assert!(!s.contains('\0'));
    }

    // ---------- ④ GBK（系统 ANSI 代码页）----------

    #[test]
    fn gbk_reference_mapping_is_verified_explicitly() {
        // 确认字节 ↔ 汉字的映射（用显式 CP936，不依赖运行机器的 ACP）
        assert_eq!(decode_cp936(&[0xD6, 0xB8, 0xB6, 0xA8]), "指定");
        // 顺带纠正一个流传很广的误传：D6 B8 D5 E2 是 "指这"，不是 "指定"
        assert_eq!(decode_cp936(&[0xD6, 0xB8, 0xD5, 0xE2]), "指这");
    }

    #[test]
    fn decode_gbk_uses_system_ansi_code_page() {
        let b = [0xD6u8, 0xB8, 0xD5, 0xE2]; // GBK: "指这"
        let s = os_bytes_to_string(&b);
        if system_acp() == 936 {
            assert_eq!(s, "指这", "中文系统上 GBK 必须原样解出");
        } else {
            // 非中文系统（ACP=1252 等）：具体字形随代码页变化，
            // 但绝不能出现 NUL，也不能是空串
            assert!(!s.is_empty());
            assert!(!s.contains('\0'));
        }
        assert!(!s.contains('\0'));
    }

    #[test]
    fn decode_gbk_must_not_be_mistaken_for_utf16() {
        // 回归护栏：合法 GBK 文本即便"看起来也像 UTF-16"，
        // 也必须走 ANSI 路径（判据：符合 DBCS 结构）。
        let b = [0xD6u8, 0xB8, 0xD5, 0xE2];
        assert!(looks_like_dbcs_ansi(&b), "合法 GBK 必须符合 DBCS 结构，否则会被误判成 UTF-16");
        if system_acp() == 936 {
            assert_eq!(os_bytes_to_string(&b), "指这");
        }
        // 带 ASCII 前缀的 GBK（真 GBK 里 ASCII 后不能接高位 lead byte）
        let mixed = [0xB4u8, 0xED, 0xCE, 0xF3, 0x20, 0x35]; // "错误 5"
        assert!(looks_like_dbcs_ansi(&mixed));
        if system_acp() == 936 {
            assert_eq!(os_bytes_to_string(&mixed), "错误 5");
        }
    }

    // ---------- ⑤ UTF-8 中文 ----------

    #[test]
    fn decode_utf8_chinese() {
        let b = "指定端口".as_bytes();
        assert_eq!(os_bytes_to_string(b), "指定端口");
        assert_eq!(decode_console_bytes(b), "指定端口");
        assert!(!os_bytes_to_string(b).contains('\0'));
    }

    // ---------- 边界 ----------

    #[test]
    fn decode_empty_input() {
        assert_eq!(os_bytes_to_string(&[]), "");
        assert_eq!(decode_console_bytes(&[]), "");
    }

    #[test]
    fn decode_never_emits_nul_for_any_input() {
        // 通用护栏：任何输入都不能解出 NUL 字符
        let cases: Vec<Vec<u8>> = vec![
            utf16le("指定端口", true),
            utf16le("Error", false),
            utf16le("指定端口", false),
            utf16be("指定端口", true),
            vec![0xD6, 0xB8, 0xD5, 0xE2],
            "指定端口".as_bytes().to_vec(),
            vec![0x00],
            vec![0xFF],
            vec![0x41, 0x00, 0x42],
        ];
        for b in &cases {
            for s in [os_bytes_to_string(b), decode_console_bytes(b)] {
                assert!(!s.contains('\0'), "输入 {:?} 解出了带 NUL 的结果 {:?}", b, s);
            }
        }
    }

    #[test]
    fn dbcs_structure_check_rejects_utf16_chinese() {
        // UTF-16LE 的汉字序列不符合 DBCS 结构（ASCII 后紧跟高位 lead byte）
        let b = utf16le("指定端口", false);
        assert!(!looks_like_dbcs_ansi(&b), "UTF-16LE 中文不符合 DBCS 结构，必须被判为非 ANSI 文本");
        // 纯 ASCII 符合 DBCS 结构（单字节）
        assert!(looks_like_dbcs_ansi(b"Error"));
    }

    #[test]
    fn decode_utf16_plausible_rejects_junk() {
        // 未配对代理（两种字节序下都是代理区）→ 拒绝
        assert!(decode_utf16_plausible(&[0x00, 0xD8, 0x00, 0xDC]).is_none());
        // 奇数长度 → 拒绝
        assert!(decode_utf16_plausible(&[0x07, 0x63, 0x9A]).is_none());
        // 纯 ASCII、无中文码位 → 拒绝
        assert!(decode_utf16_plausible(b"Error").is_none());
        // 长度不足 → 拒绝
        assert!(decode_utf16_plausible(&[0x07, 0x63]).is_none());
    }

    // ---------- 既有的小工具 ----------

    #[test]
    fn wide_roundtrip() {
        let s = "网络配置管理器 v1.2.0";
        let w = w(s);
        assert_eq!(w.last(), Some(&0), "宽字符串必须以 NUL 结尾");
        assert_eq!(from_wide(w.as_ptr()), s);
    }

    #[test]
    fn from_wide_handles_null_pointer() {
        assert_eq!(from_wide(std::ptr::null()), "");
    }

    #[test]
    fn time_stamp_is_well_formed() {
        // 时间戳格式错了会让运行期日志没法按时间排序
        let s = now_stamp();
        assert_eq!(s.len(), 19, "时间戳格式：{}", s);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[10..11], " ");
        assert_eq!(&s[13..14], ":");
        assert_eq!(&s[16..17], ":");
        let hm = now_hm();
        assert_eq!(hm.len(), 8, "时分秒格式：{}", hm);
        let fm = now_full_min();
        assert_eq!(fm.len(), 16, "分��时间格式：{}", fm);
    }
}
