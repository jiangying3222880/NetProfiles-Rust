//! 端口扫描：TCP connect / UDP 探测，多线程，结果进列表，可导出 CSV。
//! 界面对齐老版 C# PortScanForm：列表情 + 进度条 + 只显示开放 + 端口预设。

use crate::theme;
use crate::udpprobe::UdpState;
use crate::tools;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    InvalidateRect, SetBkMode, SetTextColor, HDC, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCOLUMNW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVIF_PARAM, LVIF_TEXT, LVITEMW,
    LVM_DELETEALLITEMS, LVM_GETITEMCOUNT, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW,
    LVM_GETITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM, LVM_SETITEMCOUNT, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, NM_DBLCLK, NMHDR, PBM_SETRANGE32,
    PBM_SETPOS, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const IDC_HOST: i32 = 10;
const IDC_PORTS: i32 = 11;
const IDC_TIMEOUT: i32 = 12;
const IDC_THREADS: i32 = 13;
const IDC_TCP: i32 = 14;
const IDC_UDP: i32 = 15;
const IDC_PRESET: i32 = 16;
const IDC_ONLYOPEN: i32 = 17;
const IDC_START: i32 = 18;
const IDC_STOP: i32 = 19;
const IDC_CSV: i32 = 20;
const IDC_LIST: i32 = 21;
const IDC_STAT: i32 = 22;
const IDC_HINT: i32 = 23;
const IDC_PROG: i32 = 24;

pub const WM_SCAN_RESULT: u32 = WM_APP + 7;
pub const WM_SCAN_DONE: u32 = WM_APP + 8;

const CW: i32 = 780;
const CH: i32 = 620;
const CLR_GRAY: u32 = 0x008C_8C8C;

const COMMON_PORTS: &[u16] = &[
    21, 22, 23, 25, 53, 80, 110, 135, 139, 143, 443, 445, 993, 995, 1433, 1521, 3306, 3389, 5432,
    5900, 6379, 8080, 8443, 9000, 27017,
];
const WEB_PORTS: &str = "80,443,8000,8008,8080,8081,8443,8888,9000,9090";

/// 一条扫描结果
struct Row {
    port: u16,
    proto: u8, // 0=tcp 1=udp
    status: String,
    ms: u32,
    note: String,
}

static mut W: Option<HWND> = None;
static mut ROWS: Option<Vec<Row>> = None;
static mut DONE: usize = 0;
static mut TOTAL: usize = 0;
static mut OPEN: usize = 0;
static CANCEL: AtomicBool = AtomicBool::new(false);
static mut RUNNING: bool = false;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

unsafe fn rows() -> &'static mut Vec<Row> {
    let p = std::ptr::addr_of_mut!(ROWS);
    if (*p).is_none() {
        *p = Some(Vec::new());
    }
    (*p).as_mut().unwrap()
}

pub fn show(parent: HWND) {
    show_with(parent, "", "", false);
}

/// 可预填目标/端口并自动开扫（/scantarget 调试参数用）
pub fn show_with(parent: HWND, host: &str, ports: &str, autostart: bool) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPPortScanWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: CW, bottom: CH };
        AdjustWindowRect(&mut rc, style, 0);
        let mut pr = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - (rc.right - rc.left)) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - (rc.bottom - rc.top)) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("端口扫描 - TCP / UDP").as_ptr(),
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
        if !host.is_empty() {
            set_text(GetDlgItem(hwnd, IDC_HOST), host);
        }
        if !ports.is_empty() {
            set_text(GetDlgItem(hwnd, IDC_PORTS), ports);
        }
        ShowWindow(hwnd, SW_SHOW);
        if autostart {
            start();
        } else {
            set_text(GetDlgItem(hwnd, IDC_STAT), "就绪。填目标主机和端口范围后点【开始扫描】。");
        }
    }
}

unsafe fn ctl(class: &str, text: &str, style: u32, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    let hinst = GetModuleHandleW(null());
    let ex = if class == "EDIT" { WS_EX_CLIENTEDGE } else { 0 };
    let c = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        x, y, wd, ht,
        h(), id as *mut c_void, hinst, null() as *const c_void,
    );
    apply_font(c, crate::ui_main::ui_font());
    c
}

/// 输入框回车 = 开始扫描（老版行为）
unsafe fn subclass_enter(edit: HWND) {
    let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
    SetWindowLongPtrW(edit, GWLP_USERDATA, old);
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN && wp as i32 == 0x0D {
        start();
        return 0;
    }
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
}

unsafe fn build() {
    ctl("STATIC", "目标主机", 0, 16, 20, 64, 18, -1);
    let host = ctl("EDIT", "127.0.0.1", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 84, 16, 200, 25, IDC_HOST);
    subclass_enter(host);
    ctl("STATIC", "端口", 0, 296, 20, 34, 18, -1);
    let ports = ctl("EDIT", "1-1024", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 332, 16, 180, 25, IDC_PORTS);
    subclass_enter(ports);
    ctl("STATIC", "超时(ms)", 0, 524, 20, 60, 18, -1);
    ctl("EDIT", "400", ES_NUMBER as u32 | WS_TABSTOP, 586, 16, 60, 25, IDC_TIMEOUT);
    ctl("STATIC", "并发", 0, 656, 20, 34, 18, -1);
    ctl("EDIT", "64", ES_NUMBER as u32 | WS_TABSTOP, 692, 16, 56, 25, IDC_THREADS);

    ctl(
        "STATIC",
        "端口写法：1-1024　|　80,443,8000-8100　|　单个 3389。UDP 已按端口发送协议专用载荷（DNS/NTP/SNMP/ONVIF 等），仍「无响应」的端口会在确认 ICMP 通道通畅后标为「开放(推测)」",
        0, 16, 46, 748, 20, IDC_HINT,
    );

    ctl(
        "BUTTON", "TCP",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
        16, 76, 64, 24, IDC_TCP,
    );
    ctl(
        "BUTTON", "UDP",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
        88, 76, 64, 24, IDC_UDP,
    );
    SendDlgItemMessageW(h(), IDC_TCP, BM_SETCHECK, 1, 0);
    SendDlgItemMessageW(h(), IDC_UDP, BM_SETCHECK, 1, 0);

    let preset = ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, 160, 74, 200, 200, IDC_PRESET);
    for t in [
        "预设：常用 25 个端口",
        "预设：1 - 1024",
        "预设：1 - 10000",
        "预设：1 - 65535（慢）",
        "预设：Web 常用端口",
    ] {
        SendMessageW(preset, CB_ADDSTRING, 0, w(t).as_ptr() as isize);
    }

    ctl(
        "BUTTON", "只显示开放端口",
        BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
        376, 78, 140, 24, IDC_ONLYOPEN,
    );
    ctl("BUTTON", "开始扫描", BS_PUSHBUTTON as u32 | WS_TABSTOP, 528, 74, 84, 28, IDC_START);
    ctl("BUTTON", "停止", BS_PUSHBUTTON as u32 | WS_TABSTOP, 616, 74, 64, 28, IDC_STOP);
    ctl("BUTTON", "导出", BS_PUSHBUTTON as u32 | WS_TABSTOP, 684, 74, 64, 28, IDC_CSV);

    let bar = ctl("msctls_progress32", "", 0, 16, 112, 748, 16, IDC_PROG);
    SendMessageW(bar, PBM_SETRANGE32, 0, 100);
    ctl("STATIC", "", 0, 16, 134, 748, 20, IDC_STAT);

    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_SINGLESEL,
        16, 160, 748, 440,
        h(), IDC_LIST as *mut c_void, GetModuleHandleW(null()), null() as *const c_void,
    );
    apply_font(lv, crate::ui_main::ui_font());
    let cols = [("端口", 110), ("协议", 80), ("状态", 110), ("耗时(ms)", 110), ("说明", 330)];
    for (i, (name, cx)) in cols.iter().enumerate() {
        let mut col: LVCOLUMNW = zeroed();
        col.mask = (LVCF_TEXT | LVCF_WIDTH | LVCF_FMT) as u32;
        col.fmt = LVCFMT_LEFT as i32;
        col.cx = *cx;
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

    EnableWindow(GetDlgItem(h(), IDC_STOP), 0);
}

unsafe fn checked(id: i32) -> bool {
    SendDlgItemMessageW(h(), id, BM_GETCHECK, 0, 0) != 0
}

unsafe fn add_row(i: usize) {
    let r = &rows()[i];
    // 「开放(推测)」也算开放，否则排除法找出来的端口会被过滤掉
    if checked(IDC_ONLYOPEN) && !r.status.starts_with("开放") {
        return;
    }
    let lv = GetDlgItem(h(), IDC_LIST);
    let mut it: LVITEMW = zeroed();
    it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
    it.iItem = SendMessageW(lv, LVM_GETITEMCOUNT, 0, 0) as i32;
    it.lParam = i as isize;
    let mut c0 = w(&r.port.to_string());
    it.pszText = c0.as_mut_ptr();
    let idx = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize) as i32;
    let mut c1 = w(if r.proto == 0 { "TCP" } else { "UDP" });
    let mut c2 = w(&r.status);
    let ms_text = if r.ms > 0 { r.ms.to_string() } else { String::new() };
    let mut c3 = w(&ms_text);
    let mut c4 = w(&r.note);
    for (sub, txt) in [(1usize, &mut c1), (2, &mut c2), (3, &mut c3), (4, &mut c4)] {
        let mut it2: LVITEMW = zeroed();
        it2.mask = LVIF_TEXT as u32;
        it2.iItem = idx;
        it2.iSubItem = sub as i32;
        it2.pszText = txt.as_mut_ptr();
        SendMessageW(lv, LVM_SETITEM, 0, &it2 as *const _ as isize);
    }
}

unsafe fn rebuild() {
    let lv = GetDlgItem(h(), IDC_LIST);
    SendMessageW(lv, WM_SETREDRAW, 0, 0);
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    for i in 0..rows().len() {
        add_row(i);
    }
    SendMessageW(lv, WM_SETREDRAW, 1, 0);
    InvalidateRect(lv, std::ptr::null(), 1);
}

unsafe fn set_stat(s: &str) {
    set_text(GetDlgItem(h(), IDC_STAT), s);
}

unsafe fn set_busy(b: bool) {
    RUNNING = b;
    EnableWindow(GetDlgItem(h(), IDC_START), if b { 0 } else { 1 });
    EnableWindow(GetDlgItem(h(), IDC_STOP), if b { 1 } else { 0 });
}

unsafe fn start() {
    if RUNNING {
        return;
    }
    let host = get_text(GetDlgItem(h(), IDC_HOST)).trim().to_string();
    let ports_text = get_text(GetDlgItem(h(), IDC_PORTS));
    let timeout: u32 = get_text(GetDlgItem(h(), IDC_TIMEOUT)).trim().parse().unwrap_or(400);
    let timeout = timeout.clamp(50, 5000);
    let threads: usize = get_text(GetDlgItem(h(), IDC_THREADS)).trim().parse().unwrap_or(64);
    let threads = threads.clamp(1, 256);
    let do_tcp = checked(IDC_TCP);
    let do_udp = checked(IDC_UDP);
    if !do_tcp && !do_udp {
        MessageBoxW(h(), w("TCP 和 UDP 至少勾一个").as_ptr(), w("端口扫描").as_ptr(), 0x40);
        return;
    }
    if tools::parse_ipv4(&host).is_none() {
        MessageBoxW(h(), w("目标主机不是合法的 IPv4 地址").as_ptr(), w("端口扫描").as_ptr(), 0x40);
        return;
    }
    let ports = match tools::parse_ports(&ports_text) {
        Ok(p) => p,
        Err(e) => {
            MessageBoxW(h(), w(&e).as_ptr(), w("端口扫描").as_ptr(), 0x40);
            return;
        }
    };
    if ports.len() > 65535 {
        MessageBoxW(h(), w("端口数过多").as_ptr(), w("端口扫描").as_ptr(), 0x40);
        return;
    }

    // 任务 = (端口, 协议)
    let mut tasks: Vec<(u16, u8)> = Vec::new();
    for p in &ports {
        if do_tcp {
            tasks.push((*p, 0));
        }
        if do_udp {
            tasks.push((*p, 1));
        }
    }

    *rows() = Vec::with_capacity(tasks.len());
    SendMessageW(GetDlgItem(h(), IDC_LIST), LVM_DELETEALLITEMS, 0, 0);
    SendMessageW(GetDlgItem(h(), IDC_LIST), LVM_SETITEMCOUNT, tasks.len() as usize, 0);
    DONE = 0;
    OPEN = 0;
    TOTAL = tasks.len();
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETRANGE32, 0, tasks.len() as isize);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETPOS, 0, 0);
    set_stat(&format!(
        "正在扫描 {} 的 {} 个端口（{}，{} 线程，超时 {}ms）…",
        host,
        ports.len(),
        match (do_tcp, do_udp) {
            (true, true) => "TCP+UDP".to_string(),
            (true, false) => "TCP".to_string(),
            _ => "UDP".to_string(),
        },
        threads,
        timeout
    ));
    set_busy(true);
    CANCEL.store(false, Ordering::SeqCst);

    let hwnd_usize = h() as usize;
    let idx = Arc::new(AtomicUsize::new(0));
    let tl = Arc::new(tasks);
    let host_arc = Arc::new(host);
    let mut handles = Vec::new();
    for _ in 0..threads {
        let idx = idx.clone();
        let tl = tl.clone();
        let host = host_arc.clone();
        let hwnd = hwnd_usize;
        handles.push(std::thread::spawn(move || loop {
            if CANCEL.load(Ordering::SeqCst) {
                break;
            }
            let i = idx.fetch_add(1, Ordering::SeqCst);
            if i >= tl.len() {
                break;
            }
            let (port, proto) = tl[i];
            let t0 = Instant::now();
            let (status, note) = if proto == 0 {
                if tools::tcp_probe(&host, port, timeout) {
                    ("开放", "TCP 连接成功".to_string())
                } else {
                    ("关闭", "连接被拒绝".to_string())
                }
            } else {
                // UDP：协议专用载荷 + 一次重试（无响应才重试，避免拖慢正常端口）
                let st = crate::udpprobe::probe_retry(&host, port, timeout);
                let note = match st {
                    UdpState::Open => "服务响应了 UDP 载荷",
                    UdpState::Closed => "ICMP 端口不可达",
                    UdpState::Silent => "无回包（可能开放但服务不回应，或被防火墙丢弃）",
                };
                (st.label(), note.to_string())
            };
            let row = Box::new(Row {
                port,
                proto,
                status: status.to_string(),
                ms: t0.elapsed().as_millis() as u32,
                note,
            });
            unsafe {
                PostMessageW(hwnd as HWND, WM_SCAN_RESULT, 0, Box::into_raw(row) as LPARAM);
            }
        }));
    }
    std::thread::spawn(move || {
        for j in handles {
            let _ = j.join();
        }
        unsafe {
            PostMessageW(hwnd_usize as HWND, WM_SCAN_DONE, 0, 0);
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = (wp >> 16) as i32;
            match id {
                IDC_START => start(),
                IDC_STOP => {
                    CANCEL.store(true, Ordering::SeqCst);
                    set_stat("正在停止…");
                }
                IDC_CSV => export_csv(),
                IDC_ONLYOPEN => rebuild(),
                IDC_PRESET => {
                    if code == 1 /* CBN_SELCHANGE */ {
                        let sel = SendDlgItemMessageW(hwnd, IDC_PRESET, CB_GETCURSEL, 0, 0);
                        let text = match sel {
                            0 => COMMON_PORTS.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(","),
                            1 => "1-1024".to_string(),
                            2 => "1-10000".to_string(),
                            3 => "1-65535".to_string(),
                            4 => WEB_PORTS.to_string(),
                            _ => String::new(),
                        };
                        if !text.is_empty() {
                            set_text(GetDlgItem(hwnd, IDC_PORTS), &text);
                        }
                    }
                }
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let nm = lp as *const NMHDR;
            if !nm.is_null() && (*nm).idFrom as i32 == IDC_LIST && (*nm).code as u32 == NM_DBLCLK {
                copy_selected();
            }
            0
        }
        m if m == WM_SCAN_RESULT => {
            let row = Box::from_raw(lp as *mut Row);
            rows().push(*row);
            let i = rows().len() - 1;
            add_row(i);
            if rows()[i].status == "开放" {
                OPEN += 1;
            }
            DONE += 1;
            SendMessageW(GetDlgItem(hwnd, IDC_PROG), PBM_SETPOS, DONE as usize, 0);
            let (d, t, on) = (
                *std::ptr::addr_of!(DONE),
                *std::ptr::addr_of!(TOTAL),
                *std::ptr::addr_of!(OPEN),
            );
            if d % 20 == 0 || d == t {
                set_stat(&format!("正在扫描… 已完成 {}/{}，开放 {}", d, t, on));
            }
            0
        }
        m if m == WM_SCAN_DONE => {
            set_busy(false);
            // ===== 局域网排除法 =====
            // 同一批里只要出现足够多的「关闭」，就说明目标的 ICMP 通道是通的
            // （Windows 默认不限速发送端口不可达）。此时"别人都回了 ICMP、唯独它没回"
            // 的端口，几乎一定是有人在静默监听 —— 这正是 nmap 3.70 之前的判定思路，
            // 在没有防火墙的可信局域网里非常有效。
            let closed_n = rows().iter().filter(|r| r.proto == 1 && r.status == "关闭").count();
            let mut guessed = 0usize;
            {
                // 临时诊断：确认 DONE 时机的行数据（验证后删除）
                let dump: Vec<String> = rows()
                    .iter()
                    .map(|r| format!("{} p{} {}", r.port, r.proto, r.status))
                    .collect();
                let _ = std::fs::write("scan_dbg.txt", format!("closed_n={} rows:\n{}\n", closed_n, dump.join("\n")));
            }
            if closed_n >= 3 && !CANCEL.load(Ordering::SeqCst) {
                for r in rows().iter_mut() {
                    if r.proto == 1 && r.status == "无响应" {
                        r.status = "开放(推测)".to_string();
                        r.note = format!(
                            "同批 {} 个端口都回了 ICMP，唯独此端口沉默 → 很可能有服务静默监听",
                            closed_n
                        );
                        guessed += 1;
                    }
                }
                if guessed > 0 {
                    rebuild();
                }
            }
            let (t, on) = (*std::ptr::addr_of!(TOTAL), *std::ptr::addr_of!(OPEN));
            if CANCEL.load(Ordering::SeqCst) {
                set_stat(&format!("已停止。完成 {}/{}，开放 {}", t, t, on));
            } else if guessed > 0 {
                set_stat(&format!(
                    "扫描完成：开放 {}（另有 {} 个推测开放）/ 共 {} 个端口。双击一行可复制端口。",
                    on, guessed, t
                ));
            } else {
                set_stat(&format!(
                    "扫描完成：开放 {} / 共 {} 个端口。双击一行可复制端口。",
                    on, t
                ));
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wp as HDC;
            SetBkMode(hdc, TRANSPARENT as i32);
            let id = GetDlgCtrlID(lp as HWND);
            SetTextColor(hdc, if id == IDC_HINT || id == IDC_STAT { CLR_GRAY } else { theme::CLR_TEXT });
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            CANCEL.store(true, Ordering::SeqCst);
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            W = None;
            ROWS = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 双击行 → 复制端口（老版行为：复制第一列）
unsafe fn copy_selected() {
    let lv = GetDlgItem(h(), IDC_LIST);
    let sel = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, 0x0008);
    if sel == -1 {
        return;
    }
    let mut it: LVITEMW = zeroed();
    it.mask = LVIF_PARAM as u32;
    it.iItem = sel as i32;
    if SendMessageW(lv, LVM_GETITEMW, 0, &mut it as *mut _ as isize) == 0 {
        return;
    }
    let i = it.lParam as usize;
    let r = &rows()[i];
    set_clipboard(h(), &r.port.to_string());
    set_stat(&format!("已复制端口 {}", r.port));
}

unsafe fn export_csv() {
    if rows().is_empty() {
        return;
    }
    let path = match save_file_dialog(
        h(),
        "导出扫描结果",
        "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*",
        "portscan.csv",
    ) {
        Some(p) => p,
        None => return,
    };
    let mut out = String::from("端口,协议,状态,耗时ms,说明\r\n");
    for r in rows().iter() {
        out.push_str(&format!(
            "{},{},{},{},{}\r\n",
            r.port,
            if r.proto == 0 { "tcp" } else { "udp" },
            r.status,
            r.ms,
            r.note
        ));
    }
    match std::fs::write(&path, out) {
        Ok(_) => MessageBoxW(h(), w(&format!("已导出到\r\n{}", path)).as_ptr(), w("导出").as_ptr(), 0x40),
        Err(e) => MessageBoxW(h(), w(&format!("导出失败: {}", e)).as_ptr(), w("导出").as_ptr(), 0x10),
    };
}
