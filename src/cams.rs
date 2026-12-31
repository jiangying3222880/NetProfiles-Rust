//! 摄像头 / 设备发现：海康 SADP + 大华 DHIP + 通用 ONVIF WS-Discovery
//!
//! 三条链路并行发探测包，谁先回就先用谁的信息，最后按 IP 合并：
//!   1. 海康 SADP  —— 组播 239.255.255.250:37020，XML 探针，回包带 MAC/序列号/固件
//!   2. 大华 DHIP  —— 广播 37810，单字节 0xFF，回包是 DHIP 头 + JSON
//!   3. ONVIF      —— 组播 239.255.255.250:3702，SOAP Probe，厂商无关（海康大华都支持）
//!
//! 这样做的好处：不依赖某一家厂商的工具，也不需要预先知道设备 IP；
//! 设备只要和本机在同一广播域（同一台交换机 / 同一 VLAN）就能收到。

use crate::theme;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::net::UdpSocket;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, SetBkMode, SetTextColor, HDC, TRANSPARENT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCOLUMNW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVIF_PARAM, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS,
    LVM_GETITEMCOUNT, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM,
    LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
    NM_DBLCLK, NMHDR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 900;
const CH: i32 = 580;
const CLR_GRAY: u32 = 0x008C_8C8C;

const IDC_START: i32 = 10;
const IDC_STOP: i32 = 11;
const IDC_WEB: i32 = 12;
const IDC_COPY: i32 = 13;
const IDC_CSV: i32 = 14;
const IDC_LIST: i32 = 15;
const IDC_STAT: i32 = 16;
const IDC_HINT: i32 = 17;
const IDC_SADP: i32 = 18;
const IDC_DAHUA: i32 = 19;
const IDC_ONVIF: i32 = 20;

const SADP_PORT: u16 = 37020;
const DHIP_PORT: u16 = 37810;
const ONVIF_PORT: u16 = 3702;
const SCAN_SECS: u64 = 8;

/// 一台被发现的设备
#[derive(Clone, Default)]
struct Cam {
    ip: String,
    mac: String,
    vendor: String,
    model: String,
    name: String,
    sn: String,
    source: String,
    port: u16,
}

static mut W: Option<HWND> = None;
static CAMS: Mutex<Vec<Cam>> = Mutex::new(Vec::new());
static GEN: AtomicUsize = AtomicUsize::new(0);
static SCANNING: AtomicBool = AtomicBool::new(false);
static mut END_AT: Option<Instant> = None;
static mut SHOWN_GEN: usize = usize::MAX;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

pub fn show(parent: HWND) {
    show_with(parent, false);
}

/// autostart 供 /cam 调试参数使用（自截图核对版式）
pub fn show_with(parent: HWND, autostart: bool) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPCamWnd");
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
            w("摄像头 / 设备发现 - 海康 · 大华 · ONVIF").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x.max(0),
            y.max(0),
            rc.right - rc.left,
            rc.bottom - rc.top,
            parent,
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        W = Some(hwnd);
        theme::round_corners(hwnd);
        build();
        ShowWindow(hwnd, SW_SHOW);
        set_text(GetDlgItem(hwnd, IDC_STAT), "就绪。点【开始搜索】，设备会在几秒内陆续出现在列表里。");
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

unsafe fn check(text: &str, x: i32, y: i32, wd: i32, id: i32) -> HWND {
    let c = ctl("BUTTON", text, BS_AUTOCHECKBOX as u32 | WS_TABSTOP, x, y, wd, 22, id);
    SendMessageW(c, BM_SETCHECK, 1, 0);
    c
}

unsafe fn build() {
    ctl(
        "STATIC",
        "在同一广播域内探测，不需要预先知道摄像头 IP。三条链路并行：海康 SADP(37020)、大华 DHIP(37810)、通用 ONVIF(3702)。",
        0,
        16,
        14,
        CW - 32,
        20,
        IDC_HINT,
    );

    check("海康 SADP", 16, 56, 110, IDC_SADP);
    check("大华 DHIP", 134, 56, 110, IDC_DAHUA);
    check("ONVIF（通用）", 252, 56, 130, IDC_ONVIF);

    ctl("BUTTON", "开始搜索", BS_PUSHBUTTON as u32 | WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 520, 52, 92, 28, IDC_START);
    ctl("BUTTON", "停止", BS_PUSHBUTTON as u32 | WS_TABSTOP, 618, 52, 64, 28, IDC_STOP);
    ctl("BUTTON", "导出 CSV…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 688, 52, 96, 28, IDC_CSV);
    ctl("BUTTON", "浏览器打开", BS_PUSHBUTTON as u32 | WS_TABSTOP, 790, 52, 94, 28, IDC_WEB);

    ctl("STATIC", "就绪。", 0, 16, 92, 600, 20, IDC_STAT);
    ctl("BUTTON", "复制 IP", BS_PUSHBUTTON as u32 | WS_TABSTOP, 790, 88, 94, 26, IDC_COPY);

    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | WS_TABSTOP as u32,
        crate::dpi::s(16),
        crate::dpi::s(120),
        crate::dpi::s(CW - 32),
        crate::dpi::s(CH - 160),
        h(),
        IDC_LIST as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    crate::dpi::register(lv, 16, 120, CW - 32, CH - 160);
    apply_font(lv, crate::ui_main::ui_font());
    let cols = [
        ("IP 地址", 112),
        ("MAC", 128),
        ("厂商", 56),
        ("型号", 150),
        ("设备名称", 104),
        ("序列号", 168),
        ("HTTP", 48),
        ("来源", 98),
    ];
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

    ctl(
        "STATIC",
        "找不到设备时先确认：① 摄像头和本机在同一台交换机/VLAN；② 摄像头 IP 与本机不同网段时，给本机临时加一个同网段地址；③ 海康设备需在网页端开启「组播发现」。",
        0,
        16,
        CH - 42,
        CW - 32,
        36,
        IDC_HINT + 100,
    );

    EnableWindow(GetDlgItem(h(), IDC_STOP), 0);
    SetTimer(h(), 1, 250, None);
}

unsafe fn checked(id: i32) -> bool {
    SendDlgItemMessageW(h(), id, BM_GETCHECK, 0, 0) != 0
}

unsafe fn set_stat(s: &str) {
    set_text(GetDlgItem(h(), IDC_STAT), s);
}

unsafe fn set_busy(b: bool) {
    EnableWindow(GetDlgItem(h(), IDC_START), if b { 0 } else { 1 });
    EnableWindow(GetDlgItem(h(), IDC_STOP), if b { 1 } else { 0 });
}

// ---------- 探测 ----------

/// 本机所有网段的广播地址 + 全局广播。摄像头跨网段时，只有广播能打穿同 VLAN。
fn broadcast_targets() -> Vec<String> {
    let mut out = vec!["255.255.255.255".to_string()];
    for n in crate::netinfo::get_nics() {
        for (ip, mask) in n.ips.iter().zip(n.masks.iter()) {
            let (Some(a), Some(m)) = (crate::tools::parse_ipv4(ip), crate::tools::parse_ipv4(mask)) else {
                continue;
            };
            if m == 0 || m == u32::MAX {
                continue;
            }
            out.push(crate::tools::u32_to_ip(a | !m));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 优先绑指定端口（SADP 回包可能回到 37020），被占用就退回随机端口
fn bind_first(port: u16) -> UdpSocket {
    if let Ok(s) = UdpSocket::bind(("0.0.0.0", port)) {
        return s;
    }
    UdpSocket::bind(("0.0.0.0", 0)).unwrap_or_else(|_| UdpSocket::bind(("0.0.0.0", 0)).unwrap())
}

fn running(deadline: Instant) -> bool {
    SCANNING.load(Ordering::SeqCst) && Instant::now() < deadline
}

fn sadp_worker(deadline: Instant) {
    let sock = bind_first(SADP_PORT);
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let uuid = "6A1B2C3D-4E5F-4071-8A9B-0C1D2E3F4A5B";
    let probe =
        format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><Probe><Uuid>{}</Uuid><Types>inquiry</Types></Probe>", uuid);
    let targets = broadcast_targets();
    let mut buf = [0u8; 4096];
    while running(deadline) {
        for t in &targets {
            let _ = sock.send_to(probe.as_bytes(), format!("{}:{}", t, SADP_PORT));
        }
        let _ = sock.send_to(probe.as_bytes(), format!("239.255.255.250:{}", SADP_PORT));
        let until = Instant::now() + Duration::from_millis(800);
        while Instant::now() < until && running(deadline) {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some(c) = parse_sadp(&String::from_utf8_lossy(&buf[..n])) {
                    merge(c);
                }
            }
        }
    }
}

fn dahua_worker(deadline: Instant) {
    let sock = bind_first(DHIP_PORT);
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let targets = broadcast_targets();
    let mut buf = [0u8; 4096];
    while running(deadline) {
        for t in &targets {
            let _ = sock.send_to(&[0xFFu8], format!("{}:{}", t, DHIP_PORT));
        }
        let until = Instant::now() + Duration::from_millis(800);
        while Instant::now() < until && running(deadline) {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some(c) = parse_dahua(&String::from_utf8_lossy(&buf[..n])) {
                    merge(c);
                }
            }
        }
    }
}

fn onvif_worker(deadline: Instant) {
    let sock = bind_first(0);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let probe = crate::udpprobe::payload_for(ONVIF_PORT);
    let mut buf = vec![0u8; 8192];
    while running(deadline) {
        let _ = sock.send_to(&probe, format!("239.255.255.250:{}", ONVIF_PORT));
        let until = Instant::now() + Duration::from_millis(800);
        while Instant::now() < until && running(deadline) {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some(c) = parse_onvif(&String::from_utf8_lossy(&buf[..n])) {
                    merge(c);
                }
            }
        }
    }
}

// ---------- 解析 ----------

/// 取 XML 标签内容（大小写不敏感，标签都是 ASCII）
///
/// `low` 必须是 `xml` 的 ASCII 小写副本。调用方算一次、多次查询复用。
/// 原来这个函数内部每次调用都 `xml.to_ascii_lowercase()` —— 一台设备的回复
/// 要查 6~8 个标签，等于把整份 XML 复制 6~8 遍（P1-10 的性能债）。
fn tag(xml: &str, low: &str, name: &str) -> String {
    let open = format!("<{}>", name.to_ascii_lowercase());
    let close = format!("</{}>", name.to_ascii_lowercase());
    let Some(i) = low.find(&open) else {
        return String::new();
    };
    let start = i + open.len();
    let Some(j) = low[start..].find(&close) else {
        return String::new();
    };
    xml[start..start + j].trim().to_string()
}

fn looks_like_ip(s: &str) -> bool {
    crate::tools::parse_ipv4(s).is_some()
}

/// 从任意文本里捞第一个 IPv4（兼容紧凑格式的固件回包）
fn first_ip(text: &str) -> String {
    for tok in text.split(|c: char| c == ' ' || c == '\t' || c == '\r' || c == '\n' || c == '"' || c == '<' || c == '>')
    {
        let t = tok.trim();
        if looks_like_ip(t) {
            return t.to_string();
        }
    }
    String::new()
}

fn first_mac(text: &str) -> String {
    let b = text.as_bytes();
    let hex = |c: u8| c.is_ascii_hexdigit();
    // 形式一：aa-bb-cc-dd-ee-ff / 形式二：aa:bb:cc:dd:ee:ff
    for (i, &c) in b.iter().enumerate() {
        if !hex(c) {
            continue;
        }
        for sep in [b'-', b':'] {
            if i + 17 <= b.len() {
                let s = &b[i..i + 17];
                let ok = s.iter().enumerate().all(|(k, &ch)| if k % 3 == 2 { ch == sep } else { hex(ch) });
                if ok {
                    return String::from_utf8_lossy(s).to_string();
                }
            }
        }
    }
    String::new()
}

fn parse_sadp(xml: &str) -> Option<Cam> {
    // 一次小写化，供下面全部标签查询复用（原来每个 tag() 各复制一遍整份 XML）
    let low = xml.to_ascii_lowercase();
    let mut ip = tag(xml, &low, "IPv4Address");
    if !looks_like_ip(&ip) {
        ip = first_ip(xml);
    }
    if !looks_like_ip(&ip) {
        return None;
    }
    let model = tag(xml, &low, "DeviceDescription");
    let mut c = Cam {
        ip,
        mac: {
            let m = tag(xml, &low, "MAC");
            if m.is_empty() {
                first_mac(xml)
            } else {
                m
            }
        },
        model: model.clone(),
        name: {
            let n = tag(xml, &low, "DeviceName");
            if n.is_empty() {
                model.clone()
            } else {
                n
            }
        },
        sn: tag(xml, &low, "DeviceSN"),
        port: tag(xml, &low, "HttpPort").parse().unwrap_or(80),
        source: "SADP".to_string(),
        vendor: if model.to_ascii_uppercase().contains("DS-") || low.contains("hikvision") {
            "海康".to_string()
        } else {
            "海康?".to_string()
        },
    };
    if c.vendor == "海康?" {
        c.vendor = "海康".to_string();
    }
    Some(c)
}

/// 从 JSON 里取 `"key":"value"` 或 `"key":123`
fn jstr(json: &str, key: &str) -> String {
    let pat = format!("\"{}\":", key);
    let Some(i) = json.find(&pat) else {
        return String::new();
    };
    let rest = &json[i + pat.len()..];
    let rest = rest.trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        match stripped.find('"') {
            Some(e) => stripped[..e].to_string(),
            None => String::new(),
        }
    } else {
        let end = rest.find([',', '}', '\n']).unwrap_or(rest.len());
        rest[..end].trim().to_string()
    }
}

fn parse_dahua(text: &str) -> Option<Cam> {
    if !text.contains("DHIP") && !text.contains("deviceInfo") {
        return None;
    }
    // IPv4Address 是个嵌套对象，取其中的 IPAddress
    let mut ip = String::new();
    if let Some(i) = text.find("\"IPv4Address\":") {
        let seg = &text[i..];
        ip = jstr(seg, "IPAddress");
    }
    if !looks_like_ip(&ip) {
        ip = first_ip(text);
    }
    if !looks_like_ip(&ip) {
        return None;
    }
    let model = jstr(text, "DeviceType");
    let mut c = Cam {
        ip,
        mac: {
            let m = jstr(text, "mac");
            if m.is_empty() {
                first_mac(text)
            } else {
                m
            }
        },
        model: model.clone(),
        name: {
            let n = jstr(text, "MachineName");
            if n.is_empty() {
                model
            } else {
                n
            }
        },
        sn: jstr(text, "SerialNo"),
        port: jstr(text, "HttpPort").parse().unwrap_or(80),
        source: "DHIP".to_string(),
        vendor: "大华".to_string(),
    };
    if c.port == 0 {
        c.port = 80;
    }
    Some(c)
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_onvif(xml: &str) -> Option<Cam> {
    // 一次小写化，供下面全部标签查询复用
    let low = xml.to_ascii_lowercase();
    if !low.contains("probematch") && !low.contains("xaddrs") {
        return None;
    }
    let addrs = tag(xml, &low, "d:XAddrs");
    let addrs = if addrs.is_empty() {
        // 有些设备不写前缀
        tag(xml, &low, "XAddrs")
    } else {
        addrs
    };
    // http://192.168.1.64/onvif/device_service  → 取主机与端口
    let hostpart =
        addrs.split_whitespace().next().unwrap_or("").trim_start_matches("http://").trim_start_matches("https://");
    let hostport = hostpart.split('/').next().unwrap_or("");
    let (ip, port) = match hostport.rsplit_once(':') {
        Some((a, p)) => (a.to_string(), p.parse().unwrap_or(80)),
        None => (hostport.to_string(), 80),
    };
    if !looks_like_ip(&ip) {
        return None;
    }
    let scopes = tag(xml, &low, "d:Scopes");
    let scopes = if scopes.is_empty() { tag(xml, &low, "Scopes") } else { scopes };
    let mut name = String::new();
    let mut hardware = String::new();
    for s in scopes.split_whitespace() {
        if let Some(v) = s.strip_prefix("onvif://www.onvif.org/name/") {
            name = url_decode(v);
        } else if let Some(v) = s.strip_prefix("onvif://www.onvif.org/hardware/") {
            hardware = url_decode(v);
        }
    }
    let up = format!("{} {}", scopes, hardware).to_ascii_uppercase();
    let vendor = if up.contains("HIKVISION") || up.contains("HIK") {
        "海康"
    } else if up.contains("DAHUA") || up.contains("DH-") {
        "大华"
    } else if up.contains("UNIVIEW") {
        "宇视"
    } else {
        "ONVIF"
    };
    Some(Cam {
        ip,
        mac: String::new(),
        vendor: vendor.to_string(),
        model: hardware,
        name,
        sn: String::new(),
        port,
        source: "ONVIF".to_string(),
    })
}

// ---------- 合并 ----------

fn merge(mut c: Cam) {
    if c.ip.is_empty() {
        return;
    }
    if c.port == 0 {
        c.port = 80;
    }
    let mut g = match CAMS.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    match g.iter_mut().find(|x| x.ip == c.ip) {
        Some(e) => {
            let mut changed = false;
            macro_rules! fill {
                ($f:ident) => {
                    if e.$f.is_empty() && !c.$f.is_empty() {
                        e.$f = c.$f.clone();
                        changed = true;
                    }
                };
            }
            fill!(mac);
            fill!(model);
            fill!(name);
            fill!(sn);
            if e.vendor.is_empty() || e.vendor == "ONVIF" {
                if !c.vendor.is_empty() && c.vendor != "ONVIF" {
                    e.vendor = c.vendor.clone();
                    changed = true;
                }
            }
            if c.port != 80 && e.port == 80 {
                e.port = c.port;
                changed = true;
            }
            if !e.source.split('+').any(|s| s == c.source) {
                e.source = format!("{}+{}", e.source, c.source);
                changed = true;
            }
            if changed {
                GEN.fetch_add(1, Ordering::SeqCst);
            }
        }
        None => {
            g.push(c);
            GEN.fetch_add(1, Ordering::SeqCst);
        }
    }
}

// ---------- 界面 ----------

unsafe fn add_row(c: &Cam) {
    let lv = GetDlgItem(h(), IDC_LIST);
    let mut it: LVITEMW = zeroed();
    it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
    it.iItem = SendMessageW(lv, LVM_GETITEMCOUNT, 0, 0) as i32;
    it.lParam = it.iItem as isize;
    let mut c0 = w(&c.ip);
    it.pszText = c0.as_mut_ptr();
    let idx = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize) as i32;
    let cells = [
        c.mac.clone(),
        c.vendor.clone(),
        c.model.clone(),
        c.name.clone(),
        c.sn.clone(),
        c.port.to_string(),
        c.source.clone(),
    ];
    for (i, txt) in cells.iter().enumerate() {
        let mut b = w(txt);
        let mut it2: LVITEMW = zeroed();
        it2.mask = LVIF_TEXT as u32;
        it2.iItem = idx;
        it2.iSubItem = (i + 1) as i32;
        it2.pszText = b.as_mut_ptr();
        SendMessageW(lv, LVM_SETITEM, 0, &it2 as *const _ as isize);
    }
}

unsafe fn rebuild() {
    let list: Vec<Cam> = match CAMS.lock() {
        Ok(g) => g.clone(),
        Err(e) => e.into_inner().clone(),
    };
    let lv = GetDlgItem(h(), IDC_LIST);
    SendMessageW(lv, WM_SETREDRAW, 0, 0);
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    for c in &list {
        add_row(c);
    }
    SendMessageW(lv, WM_SETREDRAW, 1, 0);
    InvalidateRect(lv, std::ptr::null(), 1);
    // 顺带刷新计数
    set_stat(&format!("已发现 {} 台设备（搜索中… 直接双击一行可用浏览器打开）", list.len()));
}

unsafe fn selected_ip() -> Option<String> {
    let lv = GetDlgItem(h(), IDC_LIST);
    let i = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, 0x2 /* LVNI_SELECTED */);
    if i < 0 {
        return None;
    }
    let mut it: LVITEMW = zeroed();
    it.mask = LVIF_PARAM as u32;
    it.iItem = i as i32;
    if SendMessageW(lv, 0x100C /* LVM_GETITEMW */, 0, &mut it as *mut _ as isize) == 0 {
        return None;
    }
    let g = match CAMS.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    g.get(it.lParam as usize).map(|c| c.ip.clone())
}

unsafe fn open_web() {
    let Some(ip) = selected_ip() else {
        set_stat("先在列表里选中一台设备");
        return;
    };
    let url = w(&format!("http://{}", ip));
    ShellExecuteW(h(), w("open").as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
}

unsafe fn copy_ip() {
    match selected_ip() {
        Some(ip) => {
            set_clipboard(h(), &ip);
            set_stat(&format!("已复制 {}", ip));
        }
        None => set_stat("先在列表里选中一台设备"),
    }
}

unsafe fn export_csv() {
    let list: Vec<Cam> = match CAMS.lock() {
        Ok(g) => g.clone(),
        Err(e) => e.into_inner().clone(),
    };
    if list.is_empty() {
        set_stat("列表为空，先搜索");
        return;
    }
    let path =
        match save_file_dialog(h(), "导出摄像头清单", "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*", "cameras.csv")
        {
            Some(p) => p,
            None => return,
        };
    let mut out = String::from("\u{FEFF}IP 地址,MAC,厂商,型号,设备名称,序列号,HTTP 端口,来源\r\n");
    for c in &list {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\r\n",
            c.ip, c.mac, c.vendor, c.model, c.name, c.sn, c.port, c.source
        ));
    }
    match std::fs::write(&path, out) {
        Ok(_) => {
            MessageBoxW(h(), w(&format!("已导出到\r\n{}", path)).as_ptr(), w("导出").as_ptr(), 0x40);
        }
        Err(e) => {
            MessageBoxW(h(), w(&format!("写入失败：{}", e)).as_ptr(), w("导出").as_ptr(), 0x10);
        }
    }
}

unsafe fn start() {
    if SCANNING.load(Ordering::SeqCst) {
        return;
    }
    let do_sadp = checked(IDC_SADP);
    let do_dahua = checked(IDC_DAHUA);
    let do_onvif = checked(IDC_ONVIF);
    if !do_sadp && !do_dahua && !do_onvif {
        MessageBoxW(h(), w("至少勾选一种探测方式").as_ptr(), w("设备发现").as_ptr(), 0x40);
        return;
    }
    match CAMS.lock() {
        Ok(mut g) => g.clear(),
        Err(e) => e.into_inner().clear(),
    }
    GEN.fetch_add(1, Ordering::SeqCst);
    SHOWN_GEN = usize::MAX;
    rebuild();
    *std::ptr::addr_of_mut!(END_AT) = Some(Instant::now() + Duration::from_secs(SCAN_SECS));
    SCANNING.store(true, Ordering::SeqCst);
    set_busy(true);
    set_stat(&format!("正在搜索…（最多 {} 秒，设备响应越快出现越早）", SCAN_SECS));

    let deadline = Instant::now() + Duration::from_secs(SCAN_SECS);
    if do_sadp {
        std::thread::spawn(move || sadp_worker(deadline));
    }
    if do_dahua {
        std::thread::spawn(move || dahua_worker(deadline));
    }
    if do_onvif {
        std::thread::spawn(move || onvif_worker(deadline));
    }
}

unsafe fn finish() {
    SCANNING.store(false, Ordering::SeqCst);
    *std::ptr::addr_of_mut!(END_AT) = None;
    set_busy(false);
    let n = match CAMS.lock() {
        Ok(g) => g.len(),
        Err(e) => e.into_inner().len(),
    };
    if n == 0 {
        set_stat("搜索结束：没有发现设备。检查是否同网段 / 摄像头是否开启组播发现。");
    } else {
        set_stat(&format!("搜索结束：共发现 {} 台设备。双击一行可用浏览器打开。", n));
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            match id {
                IDC_START => start(),
                IDC_STOP => {
                    SCANNING.store(false, Ordering::SeqCst);
                    set_stat("已停止。");
                    finish();
                }
                IDC_WEB => open_web(),
                IDC_COPY => copy_ip(),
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
            let g = GEN.load(Ordering::SeqCst);
            if g != SHOWN_GEN {
                SHOWN_GEN = g;
                rebuild();
            }
            if let Some(end) = *std::ptr::addr_of!(END_AT) {
                if Instant::now() >= end && SCANNING.load(Ordering::SeqCst) {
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
            SCANNING.store(false, Ordering::SeqCst);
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
