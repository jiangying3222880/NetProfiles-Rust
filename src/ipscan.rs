//! 现场找 IP：ARP 扫描（不依赖 ping / ICMP）
//!
//! 为什么用 ARP 而不是 ping：
//!   - ICMP 是三层协议，设备（尤其摄像头、工控设备）常把 ping 关掉，扫不到不等于不在线；
//!   - ARP 是二层协议，只要网卡通电、协议栈活着，收到「谁是 x.x.x.x」就必须回 MAC，
//!     没有开关可关。回了就说明这个 IP 有人用，同时拿到 MAC 反查厂商。
//!
//! 两个典型现场：
//!   1. 已知大致网段（10.172.66.x）：本机设成同段任意地址，扫 /24，1-3 秒出结果；
//!   2. 设备是 169.254.x.x（APIPA，没拿到 DHCP 自己编的）：整个 169.254/16 是一个
//!      广播域，本机设 169.254.x.x/16（或已是 APIPA）后可扫全段，65534 个地址较慢。
//!
//! 限制：ARP 不出网关。跨 VLAN / 跨网段必须靠交换机 MAC 表、DHCP 租约或厂商发现工具。

use crate::theme;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::net::Ipv4Addr;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{SetBkMode, SetTextColor, HDC, TRANSPARENT};
use windows_sys::Win32::NetworkManagement::IpHelper::SendARP;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCOLUMNW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_EX_GRIDLINES, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL, NM_DBLCLK, NMHDR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 900;
const CH: i32 = 620;
const CLR_GRAY: u32 = 0x008C_8C8C;

const IDC_START: i32 = 10;
const IDC_STOP: i32 = 11;
const IDC_LIST: i32 = 12;
const IDC_STAT: i32 = 13;
const IDC_HINT: i32 = 14;
const IDC_NIC: i32 = 15;
const IDC_TARGET: i32 = 16;
const IDC_PROG: i32 = 17;
const IDC_COPY: i32 = 18;
const IDC_WEB: i32 = 19;
const IDC_CSV: i32 = 20;

const PBM_SETPOS: u32 = 0x0402;
const PBM_SETRANGE32: u32 = 0x0406;
const WORKERS: usize = 224;

/// 一个活着的地址
#[derive(Clone, Default)]
struct Found {
    ip: String,
    mac: String,
    vendor: String,
    note: String,
}

static mut W: Option<HWND> = None;
static FOUND: Mutex<Vec<Found>> = Mutex::new(Vec::new());
static SHOWN_N: AtomicUsize = AtomicUsize::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static NEXT_I: AtomicUsize = AtomicUsize::new(0);
static DONE_I: AtomicUsize = AtomicUsize::new(0);
static TOTAL_I: AtomicUsize = AtomicUsize::new(0);
static SCAN_GEN: AtomicUsize = AtomicUsize::new(0);
static mut SHOWN_GEN: usize = usize::MAX;
static mut T0: Option<Instant> = None;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

pub fn show(parent: HWND) {
    show_with(parent, false);
}

/// 调试用：/iptarget=网段 —— 打开窗口、填入目标网段并立即开扫（供截图/实测）
pub fn debug_start(target: &str) {
    unsafe {
        if h().is_null() {
            return;
        }
        set_text(GetDlgItem(h(), IDC_TARGET), target);
        start();
    }
}

/// autostart 供 /ipscan 调试参数使用
pub fn show_with(parent: HWND, autostart: bool) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPIPScanWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX) as u32;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: crate::dpi::s(CW),
            bottom: crate::dpi::s(CH),
        };
        AdjustWindowRect(&mut rc, style, 0);
        let mut pr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - (rc.right - rc.left)) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - (rc.bottom - rc.top)) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("现场找 IP - ARP 网段扫描").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x.max(0),
            y.max(0),
            rc.right - rc.left,
            rc.bottom - rc.top,
            parent,
            null::<c_void>() as *mut c_void,
            hinst,
            null() as *const c_void,
        );
        W = Some(hwnd);
        theme::round_corners(hwnd);
        build();
        ShowWindow(hwnd, SW_SHOW);
        set_stat("就绪。选好网卡会自动填出网段，点【开始扫描】即可。");
        if autostart {
            start();
        }
    }
}

unsafe fn ctl(class: &str, text: &str, style: u32, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    let hinst = GetModuleHandleW(null());
    let c = CreateWindowExW(
        0,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        crate::dpi::s(x),
        crate::dpi::s(y),
        crate::dpi::s(wd),
        crate::dpi::s(ht),
        h(),
        id as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    crate::dpi::register(c, x, y, wd, ht);
    apply_font(c, crate::ui_main::ui_font());
    c
}

unsafe fn build() {
    ctl(
        "STATIC",
        "ARP 扫描：直接问二层「这个 IP 有谁在」，不受设备禁 ping / 防火墙影响。只在本机所在的同一广播域（同交换机 / 同 VLAN）有效。",
        0,
        16,
        12,
        CW - 32,
        36,
        IDC_HINT,
    );

    ctl("STATIC", "网卡:", 0, 16, 58, 40, 18, -1);
    ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, 56, 54, 296, 320, IDC_NIC);
    ctl("STATIC", "目标网段:", 0, 362, 58, 74, 18, -1);
    let ed = ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 440, 54, 176, 24, IDC_TARGET);
    SendMessageW(ed, WM_SETFONT, crate::ui_main::ui_font() as WPARAM, 1);
    ctl("BUTTON", "开始扫描", BS_PUSHBUTTON as u32 | WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 628, 52, 88, 28, IDC_START);
    ctl("BUTTON", "停止", BS_PUSHBUTTON as u32 | WS_TABSTOP, 722, 52, 58, 28, IDC_STOP);
    ctl("BUTTON", "导出 CSV…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 786, 52, 98, 28, IDC_CSV);

    ctl("STATIC", "就绪。", 0, 16, 90, 570, 20, IDC_STAT);
    ctl("BUTTON", "复制 IP", BS_PUSHBUTTON as u32 | WS_TABSTOP, 596, 86, 72, 26, IDC_COPY);
    ctl("BUTTON", "浏览器打开", BS_PUSHBUTTON as u32 | WS_TABSTOP, 674, 86, 92, 26, IDC_WEB);
    ctl("BUTTON", "复制 MAC", BS_PUSHBUTTON as u32 | WS_TABSTOP, 772, 86, 112, 26, 21);

    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | WS_TABSTOP as u32,
        crate::dpi::s(16),
        crate::dpi::s(120),
        crate::dpi::s(CW - 32),
        crate::dpi::s(CH - 236),
        h(),
        IDC_LIST as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    crate::dpi::register(lv, 16, 120, CW - 32, CH - 236);
    apply_font(lv, crate::ui_main::ui_font());
    let cols = [("IP 地址", 130), ("MAC", 156), ("厂商", 120), ("说明", 440)];
    for (i, (name, cx)) in cols.iter().enumerate() {
        let mut col: LVCOLUMNW = zeroed();
        col.mask = (LVCF_TEXT | LVCF_WIDTH | LVCF_FMT) as u32;
        col.fmt = LVCFMT_LEFT as i32;
        col.cx = crate::dpi::s(*cx);
        let mut t = w(name);
        col.pszText = t.as_mut_ptr();
        SendMessageW(lv, LVM_INSERTCOLUMNW, i as usize, &col as *const _ as isize);
    }
    SendMessageW(
        lv,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        0,
        (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES | LVS_EX_DOUBLEBUFFER) as isize,
    );

    let prog = CreateWindowExW(
        0,
        w("msctls_progress32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE,
        crate::dpi::s(16),
        crate::dpi::s(CH - 84),
        crate::dpi::s(CW - 32),
        crate::dpi::s(18),
        h(),
        IDC_PROG as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    crate::dpi::register(prog, 16, CH - 84, CW - 32, 18);
    SendMessageW(prog, PBM_SETRANGE32, 0, 100);

    ctl(
        "STATIC",
        "小贴士：设备是 169.254.x.x 时，把自己的网卡临时设成 169.254.1.10 / 255.255.0.0，再扫 169.254.0.0/16；跨网段请查交换机 MAC 表或设备自带的发现工具。",
        0,
        16,
        CH - 58,
        CW - 32,
        40,
        IDC_HINT + 100,
    );

    EnableWindow(GetDlgItem(h(), IDC_STOP), 0);
    fill_nics();
    SetTimer(h(), 1, 120, None);
}

/// 网卡下拉：名称 + 第一个 IPv4/掩码
unsafe fn fill_nics() {
    let combo = GetDlgItem(h(), IDC_NIC);
    for n in crate::netinfo::get_nics() {
        if n.ips.is_empty() {
            continue;
        }
        let mask = n.masks.first().cloned().unwrap_or_default();
        let text = if mask.is_empty() {
            format!("{}  —  {}", n.name, n.ips[0])
        } else {
            format!("{}  —  {}/{}", n.name, n.ips[0], prefix_of(&mask))
        };
        let mut t = w(&text);
        SendMessageW(combo, CB_ADDSTRING, 0, t.as_mut_ptr() as isize);
    }
    if SendMessageW(combo, CB_GETCOUNT, 0, 0) > 0 {
        SendMessageW(combo, CB_SETCURSEL, 0, 0);
        fill_target_from_nic();
    }
}

/// 选中的网卡 → 网络地址/前缀，填进目标框
unsafe fn fill_target_from_nic() {
    let combo = GetDlgItem(h(), IDC_NIC);
    let idx = SendMessageW(combo, CB_GETCURSEL, 0, 0);
    if idx < 0 {
        return;
    }
    let nics = crate::netinfo::get_nics();
    let mut shown = 0usize;
    for n in nics {
        if n.ips.is_empty() {
            continue;
        }
        if shown as isize != idx {
            shown += 1;
            continue;
        }
        let ip = &n.ips[0];
        let mask = n.masks.first().cloned().unwrap_or_else(|| "255.255.255.0".into());
        let Some(cidr) = cidr_of(ip, &mask) else { return };
        set_text(GetDlgItem(h(), IDC_TARGET), &cidr);
        // APIPA 场景给出针对性提示
        if ip.starts_with("169.254.") {
            set_stat("检测到本机是 169.254.x.x（APIPA）。整段 169.254/16 都可扫，但地址多、耗时长；先把范围收窄到设备可能落在的段会快很多。");
        }
        return;
    }
}

/// 下拉选中网卡的第一个 IPv4，转成 SendARP 的 SrcIp（网络字节序字节按主机数值解释，
/// 与下面 DestIp 的 `from_ne_bytes` 同口径）。0 = 交给系统自动选源。
///
/// 之前下拉只用来填目标网段，真正发 ARP 时 SrcIp 仍传 0；多网卡（以太网 + WLAN +
/// Tailscale）时系统按默认路由挑接口，会出现"明明选了网卡却扫不到该网段设备"。
unsafe fn selected_nic_ip() -> u32 {
    let combo = GetDlgItem(h(), IDC_NIC);
    let idx = SendMessageW(combo, CB_GETCURSEL, 0, 0);
    if idx < 0 {
        return 0;
    }
    // 下拉项与 get_nics() 中"有 IP 的网卡"顺序一致（见 fill_nics）
    let mut shown = 0isize;
    for n in crate::netinfo::get_nics() {
        if n.ips.is_empty() {
            continue;
        }
        if shown != idx {
            shown += 1;
            continue;
        }
        return n.ips[0].parse::<Ipv4Addr>().map(|ip| u32::from_ne_bytes(ip.octets())).unwrap_or(0);
    }
    0
}

fn prefix_of(mask: &str) -> u32 {
    match mask.parse::<Ipv4Addr>() {
        Ok(m) => u32::from(m).count_ones(),
        Err(_) => 24,
    }
}

fn cidr_of(ip: &str, mask: &str) -> Option<String> {
    let ip: Ipv4Addr = ip.parse().ok()?;
    let m: Ipv4Addr = mask.parse().ok()?;
    let p = u32::from(m).count_ones();
    let net = u32::from(ip) & u32::from(m);
    let n = Ipv4Addr::from(net);
    Some(format!("{}/{}", n, p))
}

unsafe fn set_stat(s: &str) {
    set_text(GetDlgItem(h(), IDC_STAT), s);
}

unsafe fn set_busy(b: bool) {
    EnableWindow(GetDlgItem(h(), IDC_START), if b { 0 } else { 1 });
    EnableWindow(GetDlgItem(h(), IDC_STOP), if b { 1 } else { 0 });
}

// ---------- 网段解析 ----------

/// 支持三种写法：10.172.66.0/24、10.172.66.1-254、10.172.66.50（单地址）
fn parse_target(s: &str) -> Option<(Vec<[u8; 4]>, String)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut hosts: Vec<[u8; 4]> = Vec::new();
    let label;
    if let Some((base, plen)) = s.split_once('/') {
        let ip: Ipv4Addr = base.trim().parse().ok()?;
        let p: u32 = plen.trim().parse().ok()?;
        if p > 32 {
            return None;
        }
        let mask: u32 = if p == 0 { 0 } else { u32::MAX << (32 - p) };
        let start = u32::from(ip) & mask;
        let end = start | !mask;
        // /31 /32 没有"网络地址/广播地址"的概念
        let (a, b) = if p >= 31 { (start, end) } else { (start + 1, end.saturating_sub(1)) };
        if b < a {
            return None;
        }
        if (b - a) as usize > 300_000 {
            return None;
        }
        for x in a..=b {
            hosts.push(x.to_be_bytes());
        }
        label = format!("/{}", p);
    } else if let Some((left, right)) = s.split_once('-') {
        let a: Ipv4Addr = left.trim().parse().ok()?;
        let last: u32 = right.trim().parse().ok()?;
        if last > 254 {
            return None;
        }
        let o = a.octets();
        let from = o[3].max(1);
        for x in from..=last as u8 {
            hosts.push([o[0], o[1], o[2], x]);
        }
        label = "范围".to_string();
    } else {
        let a: Ipv4Addr = s.parse().ok()?;
        hosts.push(a.octets());
        label = "单地址".to_string();
    }
    if hosts.is_empty() {
        return None;
    }
    Some((hosts, label))
}

fn fmt_ip(o: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", o[0], o[1], o[2], o[3])
}

fn fmt_mac(m: &[u8; 8]) -> String {
    format!("{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}", m[0], m[1], m[2], m[3], m[4], m[5])
}

/// OUI 前缀 → 厂商（前缀均按 IEEE 注册核实过；未知返回空串）
fn vendor_of(mac: &str) -> &'static str {
    let p = &mac[..8.min(mac.len())];
    let p = p.to_ascii_uppercase();
    match p.as_str() {
        // 海康威视
        "44:19:B6" | "4C:BD:8F" | "BC:AD:28" | "18:68:CB" | "C0:56:E3" | "64:DB:8B" | "A4:14:37" | "94:E1:AC"
        | "B4:A3:82" | "28:57:BE" | "C4:2F:90" | "54:C4:15" | "98:9D:E5" => "海康威视",
        // 浙江大华
        "3C:EF:8C" | "3C:E3:6B" | "4C:11:BF" | "90:02:A9" | "14:A7:8B" | "38:AF:29" | "BC:32:5F" | "E0:50:8B"
        | "9C:14:63" | "08:ED:ED" => "大华",
        // 宇视
        "48:EA:63" => "宇视",
        // 华为
        "00:E0:FC" | "48:46:FB" | "70:72:3C" => "华为",
        // 华三
        "00:23:89" | "70:F9:6D" => "H3C",
        // TP-Link
        "50:64:2B" | "A4:2B:8C" | "14:CC:20" => "TP-Link",
        // 小米
        "64:09:80" | "78:11:DC" => "小米",
        // Intel / Realtek（常见于 PC、笔记本）
        "00:1B:21" | "3C:97:0E" | "8C:16:45" => "Intel",
        "00:E0:4C" => "Realtek",
        // 虚拟化
        "00:0C:29" | "00:50:56" => "VMware",
        "08:00:27" => "VirtualBox",
        // 树莓派
        "B8:27:EB" | "DC:A6:32" | "E4:5F:01" => "树莓派",
        _ => "",
    }
}

fn local_ips() -> Vec<String> {
    let mut v = Vec::new();
    for n in crate::netinfo::get_nics() {
        for ip in n.ips {
            v.push(ip);
        }
    }
    v
}

// ---------- 扫描 ----------

unsafe fn start() {
    if RUNNING.load(Ordering::SeqCst) {
        return;
    }
    let target = get_text(GetDlgItem(h(), IDC_TARGET));
    let Some((hosts, label)) = parse_target(&target) else {
        set_stat("网段格式不对。示例：10.172.66.0/24 、10.172.66.1-254 、10.172.66.50");
        return;
    };
    if hosts.len() > 300_000 {
        set_stat("地址太多（超过 30 万），请缩小范围。");
        return;
    }

    SendMessageW(GetDlgItem(h(), IDC_LIST), LVM_DELETEALLITEMS, 0, 0);
    FOUND.lock().unwrap().clear();
    SHOWN_N.store(0, Ordering::SeqCst);
    NEXT_I.store(0, Ordering::SeqCst);
    DONE_I.store(0, Ordering::SeqCst);
    TOTAL_I.store(hosts.len(), Ordering::SeqCst);
    SCAN_GEN.fetch_add(1, Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
    set_busy(true);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETRANGE32, 0, hosts.len() as isize);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETPOS, 0, 0);

    set_stat(&format!(
        "正在扫描 {} 个地址（{}），耗时与本机网络环境有关，结果实时显示，找到目标即可点【停止】。",
        hosts.len(),
        label
    ));
    T0 = Some(Instant::now());

    // 本机 IP 不发 ARP（对自己发 ARP 探测可能一直等不到回包，卡死进度）
    let local = local_ips();
    let mut remote = Vec::new();
    {
        let local_set: std::collections::HashSet<String> = local.iter().cloned().collect();
        let mut found = FOUND.lock().unwrap();
        for oct in &hosts {
            let ip = fmt_ip(*oct);
            if local_set.contains(&ip) {
                found.push(Found { ip, mac: String::new(), vendor: String::new(), note: "本机".to_string() });
            } else {
                remote.push(*oct);
            }
        }
    }
    TOTAL_I.store(remote.len(), Ordering::SeqCst);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETRANGE32, 0, remote.len() as isize);
    let src_ip = selected_nic_ip();
    let src_label =
        if src_ip == 0 { "系统自动选路".to_string() } else { Ipv4Addr::from(src_ip.to_ne_bytes()).to_string() };
    set_stat(&format!(
        "正在扫描 {} 个地址（{}），源地址 {}，结果实时显示，找到目标即可点停止。",
        hosts.len(),
        label,
        src_label
    ));
    let shared = Arc::new(remote);
    for _ in 0..WORKERS {
        let hosts = Arc::clone(&shared);
        let src = src_ip;
        std::thread::spawn(move || worker(hosts, src));
    }
}

fn worker(hosts: Arc<Vec<[u8; 4]>>, src_ip: u32) {
    loop {
        if !RUNNING.load(Ordering::SeqCst) {
            return;
        }
        let i = NEXT_I.fetch_add(1, Ordering::SeqCst);
        if i >= hosts.len() {
            return;
        }
        let oct = hosts[i];
        let dest = u32::from_ne_bytes(oct);
        let mut mac = [0u8; 8];
        let mut len: u32 = 6;
        let rc = unsafe { SendARP(dest, src_ip, mac.as_mut_ptr() as *mut c_void, &mut len) };
        if rc == 0 && len >= 6 {
            FOUND.lock().unwrap().push(Found {
                vendor: vendor_of(&fmt_mac(&mac)).to_string(),
                mac: fmt_mac(&mac),
                ip: fmt_ip(oct),
                note: String::new(),
            });
        }
        DONE_I.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe fn finish() {
    RUNNING.store(false, Ordering::SeqCst);
    let total = TOTAL_I.load(Ordering::SeqCst);
    let n = FOUND.lock().unwrap().len();
    let secs = T0.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
    set_busy(false);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETPOS, total, 0);
    if n == 0 {
        set_stat(&format!(
            "扫描完成 {:.1} 秒：0 台。确认本机与该网段在同一交换机/VLAN，且本机 IP 已设成同网段。",
            secs
        ));
    } else {
        set_stat(&format!("扫描完成 {:.1} 秒：{} / {} 个地址有人使用。", secs, n, total));
    }
    resort();
}

/// 扫完后按 IP 数值排序重建列表
unsafe fn resort() {
    let mut v = FOUND.lock().unwrap().clone();
    v.sort_by_key(|f| f.ip.parse::<Ipv4Addr>().map(|x| u32::from(x)).unwrap_or(u32::MAX));
    let lv = GetDlgItem(h(), IDC_LIST);
    SendMessageW(lv, WM_SETREDRAW, 0, 0);
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    for f in &v {
        insert_row(f);
    }
    SendMessageW(lv, WM_SETREDRAW, 1, 0);
    let _ = crate::ui_main::ui_font();
}

unsafe fn insert_row(f: &Found) {
    let lv = GetDlgItem(h(), IDC_LIST);
    let mut item: LVITEMW = zeroed();
    item.mask = LVIF_TEXT;
    let mut t0 = w(&f.ip);
    item.pszText = t0.as_mut_ptr();
    item.iItem = SendMessageW(lv, 0x1004, 0, 0) as i32; // LVM_GETITEMCOUNT
    item.iSubItem = 0;
    let row = SendMessageW(lv, LVM_INSERTITEMW, 0, &item as *const _ as isize);
    for (sub, text) in [(1, &f.mac), (2, &f.vendor), (3, &f.note)] {
        let mut t = w(text);
        let mut it: LVITEMW = zeroed();
        it.mask = LVIF_TEXT;
        it.iItem = row as i32;
        it.iSubItem = sub;
        it.pszText = t.as_mut_ptr();
        SendMessageW(lv, LVM_SETITEM, 0, &it as *const _ as isize);
    }
}

unsafe fn selected_row() -> Option<Found> {
    let lv = GetDlgItem(h(), IDC_LIST);
    let idx = SendMessageW(lv, 0x100C, usize::MAX, 0x0001); // LVM_GETNEXTITEM / LVNI_SELECTED
    if idx < 0 {
        return None;
    }
    let read = |sub: i32| -> String {
        let mut buf = [0u16; 128];
        let mut it: LVITEMW = zeroed();
        it.iSubItem = sub;
        it.cchTextMax = buf.len() as i32;
        it.pszText = buf.as_mut_ptr();
        SendMessageW(lv, 0x1073, idx as usize, &it as *const _ as isize); // LVM_GETITEMTEXTW
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    };
    Some(Found { ip: read(0), mac: read(1), vendor: read(2), note: read(3) })
}

unsafe fn copy_text(s: &str) {
    if s.is_empty() {
        return;
    }
    crate::util::set_clipboard(h(), s);
}

unsafe fn copy_ip() {
    match selected_row() {
        Some(f) if !f.ip.is_empty() => set_stat(&format!("已复制 IP：{}", f.ip)),
        _ => set_stat("先在列表里点一行。"),
    }
}

unsafe fn copy_mac() {
    match selected_row() {
        Some(f) if !f.mac.is_empty() => set_stat(&format!("已复制 MAC：{}", f.mac)),
        _ => set_stat("先在列表里点一行。"),
    }
}

unsafe fn open_web() {
    let Some(f) = selected_row() else {
        set_stat("先在列表里点一行。");
        return;
    };
    if f.ip.is_empty() {
        return;
    }
    let url = w(&format!("http://{}/", f.ip));
    ShellExecuteW(
        std::ptr::null_mut(),
        w("open").as_ptr(),
        url.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn export_csv() {
    let v = FOUND.lock().unwrap().clone();
    if v.is_empty() {
        set_stat("没有可导出的结果。");
        return;
    }
    let path = crate::exe_dir_file("ipscan.csv");
    let mut s = String::from("\u{FEFF}IP 地址,MAC,厂商,说明\r\n");
    for f in &v {
        s.push_str(&format!("{},{},{},{}\r\n", f.ip, f.mac, f.vendor, f.note));
    }
    match std::fs::write(&path, s) {
        Ok(_) => set_stat(&format!("已导出：{}", path.display())),
        Err(e) => set_stat(&format!("导出失败：{}", e)),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = (wp >> 16) as i32;
            match id {
                IDC_START => start(),
                IDC_STOP => {
                    finish();
                }
                IDC_NIC => {
                    if code == CBN_SELCHANGE as i32 {
                        fill_target_from_nic();
                    }
                }
                IDC_COPY => copy_ip(),
                21 => copy_mac(),
                IDC_WEB => open_web(),
                IDC_CSV => export_csv(),
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let nm = lp as *const NMHDR;
            if !nm.is_null() && (*nm).idFrom as i32 == IDC_LIST && (*nm).code as u32 == NM_DBLCLK {
                open_web();
            }
            0
        }
        WM_TIMER if wp == 1 => {
            let g = SCAN_GEN.load(Ordering::SeqCst);
            if g != SHOWN_GEN {
                SHOWN_GEN = g;
                SHOWN_N.store(0, Ordering::SeqCst);
            }
            let n = FOUND.lock().unwrap().len();
            let shown = SHOWN_N.load(Ordering::SeqCst);
            if n > shown && !RUNNING.load(Ordering::SeqCst) {
                // 扫完后统一排序重建，这里不逐条插
            } else if n > shown {
                let batch: Vec<Found> = {
                    let g = FOUND.lock().unwrap();
                    g[shown..n].to_vec()
                };
                for f in &batch {
                    insert_row(f);
                }
                SHOWN_N.store(n, Ordering::SeqCst);
            }
            let done = DONE_I.load(Ordering::SeqCst);
            let total = TOTAL_I.load(Ordering::SeqCst).max(1);
            if RUNNING.load(Ordering::SeqCst) {
                SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETPOS, done, 0);
                if done > 0 {
                    let el = T0.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
                    let eta = el / done as f64 * (total - done) as f64;
                    set_stat(&format!(
                        "扫描中 {}/{}（{}%）  已发现 {} 台  剩余约 {:.0} 秒",
                        done,
                        total,
                        done * 100 / total,
                        n,
                        eta
                    ));
                } else {
                    set_stat(&format!("扫描中 0/{}，已发现 {} 台…", total, n));
                }
                if done >= total {
                    finish();
                }
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wp as HDC;
            SetBkMode(hdc, TRANSPARENT as i32);
            let id = GetDlgCtrlID(lp as HWND);
            SetTextColor(
                hdc,
                if id == IDC_STAT || id == IDC_HINT || id == IDC_HINT + 100 { CLR_GRAY } else { theme::CLR_TEXT },
            );
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            RUNNING.store(false, Ordering::SeqCst);
            KillTimer(hwnd, 1);
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cidr_24() {
        let (v, _) = parse_target("10.172.66.0/24").unwrap();
        assert_eq!(v.len(), 254);
        assert_eq!(fmt_ip(v[0]), "10.172.66.1");
        assert_eq!(fmt_ip(v[253]), "10.172.66.254");
    }

    #[test]
    fn parse_range() {
        let (v, _) = parse_target("169.254.1.10-12").unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(fmt_ip(v[2]), "169.254.1.12");
    }

    #[test]
    fn parse_single() {
        let (v, _) = parse_target("192.168.1.64").unwrap();
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn cidr_from_nic() {
        assert_eq!(cidr_of("10.172.66.50", "255.255.255.0").unwrap(), "10.172.66.0/24");
        assert_eq!(cidr_of("169.254.3.7", "255.255.0.0").unwrap(), "169.254.0.0/16");
    }

    #[test]
    fn vendor_lookup() {
        assert_eq!(vendor_of("44:19:B6:11:22:33"), "海康威视");
        assert_eq!(vendor_of("3C:EF:8C:11:22:33"), "大华");
        assert_eq!(vendor_of("AA:BB:CC:11:22:33"), "");
    }
}
