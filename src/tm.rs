//! TrafficMonitor 核心能力（Rust 重写）：网卡枚举与选择、网络详细信息、
//! 历史流量统计与查看窗口。
//!
//! 参考 TrafficMonitor 原版实现（/tmp/tm-src）：
//! * 网卡信息：GetAdaptersAddresses（友好名、描述、链路速率、IPv4、网关、DNS）
//! * 历史流量：history_traffic.txt，格式 `YYYY/MM/DD up_kBytes/down_kBytes`
//!   （与 CHistoryTrafficFile::WriteTrafficRecord 一致，便于对照迁移）
//! * 显示项与 Billboard 窗口：网络详情 / 历史流量，点任务栏条左键唤出。
//!
//! 配置文件键：
//! * `float.nic` = "auto"（默认，合计所有真网卡）或网卡友好名
//! * `float.action.left` = 0 无 / 1 网络详情 / 2 历史流量 / 3 设置

use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::Networking::WinSock::{AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::w;

// ---------- 网卡枚举 ----------

#[derive(Clone, Debug)]
pub struct Adapter {
    pub index: u32,
    pub name: String,
    pub desc: String,
    pub speed_bps: u64,
    pub oper_up: bool,
    pub ip4: Vec<String>,
    pub gateway: Vec<String>,
    pub dns: Vec<String>,
}

/// 枚举全部网卡（含未连接的，方便设置页选）。
pub fn adapters() -> Vec<Adapter> {
    unsafe {
        let mut size: u32 = 0;
        // 第一次取所需缓冲大小
        let r = GetAdaptersAddresses(AF_UNSPEC as u32, GAA_FLAG_INCLUDE_GATEWAYS, null_mut(), null_mut(), &mut size);
        if r != 111 || size == 0 {
            // 111 = ERROR_BUFFER_OVERFLOW（正常的两段式第一步）
            return Vec::new();
        }
        let mut buf: Vec<u8> = vec![0u8; size as usize];
        let ptr = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        if GetAdaptersAddresses(AF_UNSPEC as u32, GAA_FLAG_INCLUDE_GATEWAYS, null_mut(), ptr, &mut size) != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cur = ptr;
        while !cur.is_null() {
            let a = &*cur;
            if !a.FriendlyName.is_null() {
                let name = wide_str(a.FriendlyName as *const u16);
                let desc = if a.Description.is_null() { String::new() } else { wide_str(a.Description as *const u16) };
                let mut ip4 = Vec::new();
                let mut u = a.FirstUnicastAddress;
                while !u.is_null() {
                    let s = sockaddr_str((*u).Address.lpSockaddr);
                    if !s.is_empty() {
                        ip4.push(s);
                    }
                    u = (*u).Next;
                }
                let mut gateway = Vec::new();
                let mut g = a.FirstGatewayAddress;
                while !g.is_null() {
                    let s = sockaddr_str((*g).Address.lpSockaddr);
                    if !s.is_empty() {
                        gateway.push(s);
                    }
                    g = (*g).Next;
                }
                let mut dns = Vec::new();
                let mut d = a.FirstDnsServerAddress;
                while !d.is_null() {
                    let s = sockaddr_str((*d).Address.lpSockaddr);
                    if !s.is_empty() {
                        dns.push(s);
                    }
                    d = (*d).Next;
                }
                out.push(Adapter {
                    index: a.Anonymous1.Anonymous.IfIndex,
                    name,
                    desc,
                    speed_bps: a.TransmitLinkSpeed,
                    oper_up: a.OperStatus == 1,
                    ip4,
                    gateway,
                    dns,
                });
            }
            cur = a.Next;
        }
        out
    }
}

unsafe fn wide_str(p: *const u16) -> String {
    let mut n = 0usize;
    while *p.add(n) != 0 && n < 512 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

/// 只解析 IPv4（IPv6 地址太长，详情窗一行放不下）；返回点分十进制。
unsafe fn sockaddr_str(p: *const SOCKADDR) -> String {
    if p.is_null() {
        return String::new();
    }
    let sa = &*p;
    if sa.sa_family == AF_UNSPEC as u16 {
        return String::new();
    }
    // AF_INET = 2
    if sa.sa_family == 2 {
        let sin = &*(p as *const SOCKADDR_IN);
        let b = sin.sin_addr.S_un.S_addr.to_ne_bytes();
        return format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]);
    }
    // AF_INET6 = 23：简单输出前 4 组十六进制，够辨识
    if sa.sa_family == 23 {
        let s6 = &*(p as *const SOCKADDR_IN6);
        let b = s6.sin6_addr.u.Byte;
        return (0..8)
            .map(|i| format!("{:x}:{:x}", b[i * 2], b[i * 2 + 1]))
            .collect::<Vec<_>>()
            .join(":");
    }
    String::new()
}

/// 选中的网卡名；"auto" 或空 = 合计所有真网卡。
pub fn selected_nic() -> Option<String> {
    let st = crate::store::Store::load();
    let s = st.s_str("float.nic", "auto");
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(s.to_string())
    }
}

/// 选中的网卡 IfIndex（perf.rs 用它过滤 GetIfTable2 行）；缓存避免每秒枚举。
static NIC_INDEX: OnceLock<Mutex<Option<u32>>> = OnceLock::new();

pub fn selected_nic_index() -> Option<u32> {
    NIC_INDEX
        .get_or_init(|| Mutex::new(resolve_nic_index()))
        .lock()
        .ok()
        .and_then(|g| *g)
}

fn resolve_nic_index() -> Option<u32> {
    let name = selected_nic()?;
    adapters().into_iter().find(|a| a.name == name || a.index.to_string() == name).map(|a| a.index)
}

/// 设置页保存后调用：刷新网卡索引缓存。
pub fn reload_cfg() {
    let fresh = resolve_nic_index();
    let cell = NIC_INDEX.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = fresh;
    }
}

// ---------- 历史流量统计（TrafficMonitor 同款文本格式） ----------

#[derive(Clone, Debug)]
pub struct DayTraffic {
    pub y: u32,
    pub m: u32,
    pub d: u32,
    pub up_kb: u64,
    pub down_kb: u64,
}

impl DayTraffic {
    fn key(&self) -> u32 {
        self.y * 10000 + self.m * 100 + self.d
    }
}

pub fn local_date() -> (u32, u32, u32) {
    unsafe {
        let mut st: SYSTEMTIME = zeroed();
        GetLocalTime(&mut st);
        (st.wYear as u32, st.wMonth as u32, st.wDay as u32)
    }
}

fn history_file() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join("history_traffic.txt"))
}

pub fn load_history() -> Vec<DayTraffic> {
    let Some(file) = history_file() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // 格式：YYYY/MM/DD up_kB/down_kB（兼容旧版只有 down_kB）
        let mut parts = line.split_whitespace();
        let Some(date) = parts.next() else { continue };
        let Some(nums) = parts.next() else { continue };
        let dp: Vec<&str> = date.split('/').collect();
        if dp.len() != 3 {
            continue;
        }
        let (Ok(y), Ok(m), Ok(d)) = (dp[0].parse::<u32>(), dp[1].parse::<u32>(), dp[2].parse::<u32>()) else {
            continue;
        };
        if y == 0 || m < 1 || m > 12 || d < 1 || d > 31 {
            continue;
        }
        let np: Vec<&str> = nums.split('/').collect();
        let (up_kb, down_kb) = if np.len() >= 2 {
            (np[0].parse::<u64>().unwrap_or(0), np[1].parse::<u64>().unwrap_or(0))
        } else {
            (0, np[0].parse::<u64>().unwrap_or(0))
        };
        out.push(DayTraffic { y, m, d, up_kb, down_kb });
    }
    out
}

fn save_history(list: &[DayTraffic]) {
    let Some(file) = history_file() else { return };
    let mut text = String::new();
    for t in list {
        text.push_str(&format!("{:04}/{:02}/{:02} {}/{}\r\n", t.y, t.m, t.d, t.up_kb, t.down_kb));
    }
    let tmp = file.with_extension("txt.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

/// 今日累计（上传 kB, 下载 kB）
pub fn today() -> (u64, u64) {
    let (y, m, d) = local_date();
    let key = y * 10000 + m * 100 + d;
    load_history()
        .into_iter()
        .find(|t| t.key() == key)
        .map(|t| (t.up_kb, t.down_kb))
        .unwrap_or((0, 0))
}

/// 累加一拍的字节差（内存缓存，每 10 秒落盘一次；跨日自动另起一行）。
static HIST: OnceLock<Mutex<HistoryCache>> = OnceLock::new();

struct HistoryCache {
    list: Vec<DayTraffic>,
    last_save: std::time::Instant,
}

pub fn add_bytes(up_bytes: u64, down_bytes: u64) {
    let cache = HIST.get_or_init(|| Mutex::new(HistoryCache { list: load_history(), last_save: std::time::Instant::now() }));
    let Ok(mut g) = cache.lock() else { return };
    let (y, m, d) = local_date();
    let key = y * 10000 + m * 100 + d;
    // 只保留最近 400 天，防止文件无限增长
    if g.list.len() > 400 {
        g.list.sort_by_key(|t| t.key());
        let n = g.list.len() - 400;
        g.list.drain(..n);
    }
    let entry = if let Some(t) = g.list.iter_mut().find(|t| t.key() == key) {
        t
    } else {
        g.list.push(DayTraffic { y, m, d, up_kb: 0, down_kb: 0 });
        g.list.last_mut().unwrap()
    };
    entry.up_kb += up_bytes / 1024;
    entry.down_kb += down_bytes / 1024;
    if g.last_save.elapsed() >= std::time::Duration::from_secs(10) {
        save_history(&g.list);
        g.last_save = std::time::Instant::now();
    }
}

/// 全部历史汇总（总上传 kB, 总下载 kB, 天数）
pub fn summary() -> (u64, u64, usize) {
    let list = load_history();
    let up = list.iter().map(|t| t.up_kb).sum();
    let down = list.iter().map(|t| t.down_kb).sum();
    (up, down, list.len())
}

fn kb_str(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.2} GB", kb as f64 / 1048576.0)
    } else if kb >= 1024 {
        format!("{:.1} MB", kb as f64 / 1024.0)
    } else {
        format!("{} KB", kb)
    }
}

/// 网络详细信息文本（多行，供弹窗显示）
pub fn detail_text() -> String {
    let list = adapters();
    let sel = selected_nic();
    let mut s = String::new();
    s.push_str("=== 网络详细信息 ===\r\n");
    for a in &list {
        if let Some(ref name) = sel {
            if &a.name != name && a.index.to_string() != *name {
                continue;
            }
        } else if !a.oper_up || a.ip4.is_empty() || a.speed_bps == 0 {
            continue;
        }
        s.push_str(&format!("网卡：{}\r\n", a.name));
        s.push_str(&format!("描述：{}\r\n", a.desc));
        s.push_str(&format!("状态：{}\r\n", if a.oper_up { "已连接" } else { "未连接" }));
        s.push_str(&format!("链路速率：{}\r\n", speed_str(a.speed_bps)));
        s.push_str(&format!("IPv4：{}\r\n", a.ip4.join(", ")));
        s.push_str(&format!("默认网关：{}\r\n", if a.gateway.is_empty() { "--".into() } else { a.gateway.join(", ") }));
        s.push_str(&format!("DNS：{}\r\n", if a.dns.is_empty() { "--".into() } else { a.dns.join(", ") }));
    }
    let (tu, td) = today();
    let (au, ad, days) = summary();
    s.push_str(&format!("今日上传 / 下载：{} / {}\r\n", kb_str(tu), kb_str(td)));
    s.push_str(&format!("历史累计（{} 天）：上传 {} / 下载 {}", days, kb_str(au), kb_str(ad)));
    s
}

/// 历史流量文本（按天倒序 + 汇总，供弹窗显示）
pub fn history_text() -> String {
    let mut list = load_history();
    list.sort_by_key(|t| t.key());
    let (tu, td) = today();
    let (au, ad, _) = summary();
    let mut s = format!("=== 历史流量统计 ===\r\n今日：上传 {} / 下载 {}\r\n累计：上传 {} / 下载 {}\r\n\r\n", kb_str(tu), kb_str(td), kb_str(au), kb_str(ad));
    s.push_str("日期           上传        下载\r\n");
    for t in list.iter().rev().take(120) {
        s.push_str(&format!("{:04}/{:02}/{:02}  {:>10}  {:>10}\r\n", t.y, t.m, t.d, kb_str(t.up_kb), kb_str(t.down_kb)));
    }
    s
}

fn speed_str(bps: u64) -> String {
    if bps >= 1_000_000_000 {
        format!("{:.1} Gbps", bps as f64 / 1_000_000_000.0)
    } else if bps >= 1_000_000 {
        format!("{:.1} Mbps", bps as f64 / 1_000_000.0)
    } else {
        format!("{} Kbps", bps / 1000)
    }
}

// ---------- 查看窗口（只读文本框，无第三方控件依赖） ----------

const IDC_TEXT: i32 = 1;
/// 当前详情/历史窗要显示的文本（窗口创建时一次性读出；单窗口场景足够）
static mut INFO_TEXT: Option<String> = None;

unsafe fn show_text_window(title: &str, body: &str) {
    INFO_TEXT = Some(body.to_string());
    let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut());
    let class = w("NPTmInfoWnd");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(info_wndproc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.hbrBackground = crate::theme::bg_brush();
    wc.lpszClassName = class.as_ptr();
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        class.as_ptr(),
        w(title).as_ptr(),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
        120,
        100,
        crate::dpi::s(560),
        crate::dpi::s(440),
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    crate::theme::round_corners(hwnd);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
}

unsafe extern "system" fn info_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let mut cr: RECT = zeroed();
            GetClientRect(hwnd, &mut cr);
            let edit = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w("EDIT").as_ptr(),
                w("").as_ptr(),
                (WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_HSCROLL) as u32
                    | ES_MULTILINE as u32
                    | ES_READONLY as u32
                    | ES_AUTOHSCROLL as u32,
                8,
                8,
                (cr.right - 16).max(100),
                (cr.bottom - 16).max(100),
                hwnd,
                IDC_TEXT as *mut c_void,
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null_mut()),
                null(),
            );
            crate::util::apply_font(edit, crate::util::make_mono_font());
            if let Some(text) = (*std::ptr::addr_of!(INFO_TEXT)).as_ref() {
                SetWindowTextW(edit, w(text).as_ptr());
            }
            0
        }
        WM_SIZE => {
            let edit = GetDlgItem(hwnd, IDC_TEXT);
            if !edit.is_null() {
                let wd = (lp & 0xFFFF) as i32;
                let ht = ((lp >> 16) & 0xFFFF) as i32;
                MoveWindow(edit, 8, 8, (wd - 16).max(100), (ht - 16).max(100), 1);
            }
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn show_detail() {
    unsafe { show_text_window("网络详细信息", &detail_text()) };
}

pub fn show_history() {
    unsafe { show_text_window("历史流量统计", &history_text()) };
}
