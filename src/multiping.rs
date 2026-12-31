//! 多 Ping：网段扫描，多线程 ICMP，结果实时进列表，可导出 CSV。
//! 界面对齐老版 C# MultiPingForm：列表 + 进度条 + 只显示在线 + 回车开扫。

use crate::theme;
use crate::tools;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, SetBkMode, SetTextColor, HDC, TRANSPARENT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCOLUMNW, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVIF_PARAM, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS,
    LVM_GETITEMCOUNT, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_GETITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE,
    LVM_SETITEM, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, NM_DBLCLK, NMHDR,
    PBM_SETRANGE32, PBM_SETPOS,
};
use windows_sys::Win32::UI::Controls::{LVS_SHOWSELALWAYS, LVS_SINGLESEL};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const IDC_TARGET: i32 = 10;
const IDC_TIMEOUT: i32 = 11;
const IDC_THREADS: i32 = 12;
const IDC_START: i32 = 13;
const IDC_STOP: i32 = 14;
const IDC_CSV: i32 = 15;
const IDC_LIST: i32 = 16;
const IDC_ONLYALIVE: i32 = 17;
const IDC_STAT: i32 = 18;
const IDC_HINT: i32 = 19;
const IDC_PROG: i32 = 20;
/// 出口网卡下拉：0 = 自动（系统选路），其余下标与 NIC_SOURCES 一一对应
const IDC_NIC: i32 = 21;

pub const WM_PING_RESULT: u32 = WM_APP + 5;
pub const WM_PING_DONE: u32 = WM_APP + 6;

const CW: i32 = 760;
const CH: i32 = 600;
const CLR_GRAY: u32 = 0x008C_8C8C;

/// 一条扫描结果
struct Row {
    /// 在目标列表里的序号：结果按到达顺序入列，收尾时按它排回 IP 顺序
    pos: usize,
    ip: String,
    alive: bool,
    ms: u32,
}

static mut W: Option<HWND> = None;
static mut ROWS: Option<Vec<Row>> = None;
static mut DONE: usize = 0;
static mut TOTAL: usize = 0;
static mut ONLINE: usize = 0;
static CANCEL: AtomicBool = AtomicBool::new(false);
static mut RUNNING: bool = false;
/// 下拉第 i 项对应的 IPv4 源地址；第 0 项是空串 = 不指定（走系统默认路由）
static mut NIC_SOURCES: Vec<String> = Vec::new();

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
    show_with(parent, "", false);
}

/// 可预填目标并自动开扫（/pingtarget 调试参数用）
pub fn show_with(parent: HWND, target: &str, autostart: bool) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPMultiPingWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: crate::dpi::s(CW),
            bottom: crate::dpi::s(CH),
        };
        AdjustWindowRect(&mut rc, style, 0);
        let mut pr = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - (rc.right - rc.left)) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - (rc.bottom - rc.top)) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("多 Ping 工具 - 网段扫描").as_ptr(),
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
        if !target.is_empty() {
            set_text(GetDlgItem(hwnd, IDC_TARGET), target);
        }
        ShowWindow(hwnd, SW_SHOW);
        if autostart {
            start();
        } else {
            set_text(GetDlgItem(hwnd, IDC_STAT), "就绪。点【开始扫描】或按回车开始。");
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
    ctl("STATIC", "目标", 0, 16, 20, 44, 18, -1);
    let t = ctl("EDIT", "192.168.1.0/24", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 62, 16, 432, 25, IDC_TARGET);
    subclass_enter(t);
    ctl("STATIC", "超时(ms)", 0, 506, 20, 64, 18, -1);
    ctl("EDIT", "1000", ES_NUMBER as u32 | WS_TABSTOP, 572, 16, 62, 25, IDC_TIMEOUT);
    ctl("STATIC", "并发", 0, 652, 20, 40, 18, -1);
    // 走系统 ping.exe 后每个地址一个进程，并发别开太高，免得现场机器内存吃紧
    ctl("EDIT", "12", ES_NUMBER as u32 | WS_TABSTOP, 692, 16, 52, 25, IDC_THREADS);

    ctl(
        "STATIC",
        "支持：192.168.1.0/24　|　192.168.1.1-254　|　192.168.1.*　|　单个 IP；多个用逗号分隔（最多 4096 个）",
        0,
        16,
        46,
        728,
        20,
        IDC_HINT,
    );

    ctl("BUTTON", "开始扫描", BS_PUSHBUTTON as u32 | WS_TABSTOP, 16, 72, 96, 30, IDC_START);
    ctl("BUTTON", "停止", BS_PUSHBUTTON as u32 | WS_TABSTOP, 120, 72, 84, 30, IDC_STOP);
    ctl("BUTTON", "导出结果", BS_PUSHBUTTON as u32 | WS_TABSTOP, 212, 72, 96, 30, IDC_CSV);
    ctl("BUTTON", "只显示在线", BS_AUTOCHECKBOX as u32 | WS_TABSTOP, 320, 76, 110, 24, IDC_ONLYALIVE);
    ctl("STATIC", "出口网卡", 0, 452, 76, 60, 18, -1);
    // 高度 200 是下拉展开高度，显示部分由控件按字体自定（约 25px）
    ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP | WS_VSCROLL, 516, 72, 228, 200, IDC_NIC);

    let bar = ctl("msctls_progress32", "", 0, 16, 112, 728, 16, IDC_PROG);
    SendMessageW(bar, PBM_SETRANGE32, 0, 100);

    ctl("STATIC", "", 0, 16, 134, 728, 20, IDC_STAT);

    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_SINGLESEL,
        crate::dpi::s(16),
        crate::dpi::s(160),
        crate::dpi::s(728),
        crate::dpi::s(420),
        h(),
        IDC_LIST as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    crate::dpi::register(lv, 16, 160, 728, 420);
    apply_font(lv, crate::ui_main::ui_font());
    let cols = [("IP 地址", 300), ("状态", 260), ("延迟 (ms)", 160)];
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

    EnableWindow(GetDlgItem(h(), IDC_STOP), 0);
    fill_nics();
}

/// 填出口网卡下拉：只列已启用且有 IPv4 的网卡；一块网卡多个 IP 各列一项。
/// 现场同一块网卡常配了业务 IP 又配调试 IP，按"地址"选比按"网卡名"选更准，
/// 因为 ping -S 要的本来就是源地址。
unsafe fn fill_nics() {
    let cb = GetDlgItem(h(), IDC_NIC);
    let mut sources = vec![String::new()]; // 0 = 自动
    SendMessageW(cb, CB_ADDSTRING, 0, w("自动（系统选路）").as_ptr() as isize);
    for n in crate::netinfo::get_nics() {
        if !n.up || n.disabled {
            continue;
        }
        for ip in &n.ips {
            if crate::tools::parse_ipv4(ip).is_none() {
                continue;
            }
            let label = format!("{}  ({})", n.name, ip);
            SendMessageW(cb, CB_ADDSTRING, 0, w(&label).as_ptr() as isize);
            sources.push(ip.clone());
        }
    }
    NIC_SOURCES = sources;
    SendMessageW(cb, CB_SETCURSEL, 0, 0);
}

/// 当前下拉选中的 IPv4 源地址；None = 自动（不传 -S）
unsafe fn selected_source() -> Option<String> {
    let cb = GetDlgItem(h(), IDC_NIC);
    let i = SendMessageW(cb, CB_GETCURSEL, 0, 0);
    if i <= 0 {
        return None;
    }
    let sources = &*std::ptr::addr_of!(NIC_SOURCES);
    sources.get(i as usize).cloned().filter(|s| !s.is_empty())
}

/// 目标输入框子类化：回车即开扫（老版行为）
unsafe fn subclass_enter(edit: HWND) {
    let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
    SetWindowLongPtrW(edit, GWLP_USERDATA, old);
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN && wp as i32 == 0x0D
    /* VK_RETURN */
    {
        start();
        return 0;
    }
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
}

unsafe fn only_alive() -> bool {
    SendMessageW(GetDlgItem(h(), IDC_ONLYALIVE), BM_GETCHECK, 0, 0) != 0
}

/// 扫描前检查出口网卡。
///
/// 返回 (硬告警, 提示)：
/// - 硬告警：目标网段确实配在本机某块网卡上，但那块网卡**已断线**（网线没插/链路 down）。
///   这时 ICMP 发不出去，结果必然是"全不在线"加零星假在线。
/// - 提示：本机没有任何网卡配在该网段，ICMP 会走默认路由（WLAN / VPN），结果要自己判断。
unsafe fn link_check(first_ip: &str) -> (Option<String>, Option<String>) {
    let target = match tools::parse_ipv4(first_ip) {
        Some(t) => t,
        None => return (None, None),
    };
    let mut matched = false;
    let mut any_up = false;
    let mut down: Option<String> = None;
    for n in crate::netinfo::get_nics() {
        for (ip, m) in n.ips.iter().zip(n.masks.iter()) {
            let (a, bits) = match (tools::parse_ipv4(ip), crate::tools::mask_to_bits(m)) {
                (Some(a), Some(b)) => (a, b),
                _ => continue,
            };
            if bits > 32 {
                continue;
            }
            let mask = if bits == 0 { 0u32 } else { u32::MAX << (32 - bits) };
            if target & mask != a & mask {
                continue;
            }
            matched = true;
            if n.up {
                any_up = true;
            } else if !n.disabled && down.is_none() {
                down = Some(n.name.clone());
            }
        }
    }
    if matched {
        if any_up {
            (None, None)
        } else {
            (
                Some(format!(
                    "目标网段对应的网卡「{}」当前是断开的（网线未插 / 链路 down）。\n\
                     这块网卡上虽然还配着 IP，但 ICMP 发不出去，扫出来只会是假象。\n\
                     请先接好网线或确认交换机端口，再扫。",
                    down.unwrap_or_else(|| "未知网卡".into())
                )),
                None,
            )
        }
    } else {
        (None, Some(format!("注意：本机没有配在 {} 同网段的网卡，ICMP 走默认路由（WLAN / VPN）", first_ip)))
    }
}

unsafe fn add_row(i: usize) {
    let r = &rows()[i];
    if only_alive() && !r.alive {
        return;
    }
    let lv = GetDlgItem(h(), IDC_LIST);
    let mut it: LVITEMW = zeroed();
    it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
    it.iItem = SendMessageW(lv, LVM_GETITEMCOUNT, 0, 0) as i32;
    it.lParam = i as isize;
    let mut t0 = w(&r.ip);
    it.pszText = t0.as_mut_ptr();
    let idx = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize) as i32;
    let mut st = w(if r.alive { "在线" } else { "不在线" });
    let ms_text = if r.alive { r.ms.to_string() } else { String::new() };
    let mut ms = w(&ms_text);
    for (sub, txt) in [(1usize, &mut st), (2, &mut ms)] {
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
    // 结果按到达顺序收集，展示时按目标序号排回去，列表才不会乱序
    let mut order: Vec<usize> = (0..rows().len()).collect();
    order.sort_by_key(|&i| rows()[i].pos);
    for i in order {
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
    let target = get_text(GetDlgItem(h(), IDC_TARGET));
    let timeout: u32 = get_text(GetDlgItem(h(), IDC_TIMEOUT)).trim().parse().unwrap_or(1000);
    let timeout = timeout.clamp(100, 5000);
    let threads: usize = get_text(GetDlgItem(h(), IDC_THREADS)).trim().parse().unwrap_or(12);
    let threads = threads.clamp(2, 32);
    let list = match tools::expand_targets(&target, 4096) {
        Ok(l) => l,
        Err(e) => {
            MessageBoxW(h(), w(&e).as_ptr(), w("多 Ping").as_ptr(), 0x40);
            return;
        }
    };
    // 开扫前先自检出口：网段对应的网卡已断线时，ICMP 根本出不去，
    // 扫出来的"全不在线"和偶发的"在线"都是假象，先拦住。
    let (warn, note) = link_check(&list[0]);
    if let Some(msg) = warn {
        let ans = MessageBoxW(
            h(),
            w(&format!("{}\r\n\r\n仍要继续扫描吗？", msg)).as_ptr(),
            w("多 Ping - 出口网卡检查").as_ptr(),
            0x31, // MB_OKCANCEL | MB_ICONWARNING
        );
        if ans != 1 {
            return;
        }
    }
    *rows() = Vec::with_capacity(list.len());
    SendMessageW(GetDlgItem(h(), IDC_LIST), LVM_DELETEALLITEMS, 0, 0);
    DONE = 0;
    ONLINE = 0;
    TOTAL = list.len();
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETRANGE32, 0, list.len() as isize);
    SendMessageW(GetDlgItem(h(), IDC_PROG), PBM_SETPOS, 0, 0);
    let source = Arc::new(selected_source());
    let src_note = match source.as_ref() {
        Some(s) => format!("，源地址 {}", s),
        None => String::new(),
    };
    set_stat(&match &note {
        Some(n) => {
            format!("正在扫描… 共 {} 个地址，{} 线程，超时 {}ms{}（{}）", list.len(), threads, timeout, src_note, n)
        }
        None => format!("正在扫描… 共 {} 个地址，{} 线程，超时 {}ms{}", list.len(), threads, timeout, src_note),
    });
    set_busy(true);
    CANCEL.store(false, Ordering::SeqCst);

    let hwnd_usize = h() as usize;
    let idx = Arc::new(AtomicUsize::new(0));
    let targets = Arc::new(list);
    let mut handles = Vec::new();
    for _ in 0..threads {
        let idx = idx.clone();
        let targets = targets.clone();
        let source = source.clone();
        let hwnd = hwnd_usize;
        handles.push(std::thread::spawn(move || {
            loop {
                if CANCEL.load(Ordering::SeqCst) {
                    break;
                }
                let i = idx.fetch_add(1, Ordering::SeqCst);
                if i >= targets.len() {
                    break;
                }
                let ip = targets[i].clone();
                // 走系统 ping.exe：多网卡（Tailscale / 断开的以太网）环境下，
                // IpHelper 直接发包会选错出口，和 CMD 结论相反。
                // 选了出口网卡就用 -S 把源地址钉死，没选则维持系统默认路由。
                let ms = crate::netinfo::ping_cmd_src(&ip, timeout, source.as_deref());
                let row = Box::new(match ms {
                    Some(ms) => Row { pos: i, ip, alive: true, ms },
                    None => Row { pos: i, ip, alive: false, ms: 0 },
                });
                unsafe {
                    PostMessageW(hwnd as HWND, WM_PING_RESULT, 0, Box::into_raw(row) as LPARAM);
                }
            }
        }));
    }
    std::thread::spawn(move || {
        for j in handles {
            let _ = j.join();
        }
        unsafe {
            PostMessageW(hwnd_usize as HWND, WM_PING_DONE, 0, 0);
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            match id {
                IDC_START => start(),
                IDC_STOP => {
                    CANCEL.store(true, Ordering::SeqCst);
                    set_stat("正在停止…");
                }
                IDC_CSV => export_csv(),
                IDC_ONLYALIVE => rebuild(),
                IDC_NIC if !RUNNING => {
                    let s = selected_source();
                    set_stat(&match s {
                        Some(ip) => format!("出口已选 {}，开始扫描后从此地址发包。", ip),
                        None => "自动选路：由系统按默认路由决定出口。".to_string(),
                    });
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
        m if m == WM_PING_RESULT => {
            let row = Box::from_raw(lp as *mut Row);
            rows().push(*row);
            let i = rows().len() - 1;
            add_row(i);
            if rows()[i].alive {
                ONLINE += 1;
            }
            DONE += 1;
            SendMessageW(GetDlgItem(hwnd, IDC_PROG), PBM_SETPOS, DONE as usize, 0);
            let (d, t, on) = (*std::ptr::addr_of!(DONE), *std::ptr::addr_of!(TOTAL), *std::ptr::addr_of!(ONLINE));
            if d % 20 == 0 || d == t {
                set_stat(&format!("正在扫描… 已完成 {}/{}，在线 {}", d, t, on));
            }
            0
        }
        m if m == WM_PING_DONE => {
            set_busy(false);
            // 收尾按 IP 顺序重排一次（结果本来就是乱序到达的）
            rebuild();
            let (d, t, on) = (*std::ptr::addr_of!(DONE), *std::ptr::addr_of!(TOTAL), *std::ptr::addr_of!(ONLINE));
            if CANCEL.load(Ordering::SeqCst) {
                set_stat(&format!("已停止。完成 {}/{}，在线 {}", d, t, on));
            } else {
                set_stat(&format!("扫描完成：在线 {} / 共 {} 个地址。双击一行可复制 IP。", on, t));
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

/// 双击行 → 复制该行 IP（老版行为）
unsafe fn copy_selected() {
    let lv = GetDlgItem(h(), IDC_LIST);
    let sel = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, 0x0008 /* LVNI_SELECTED */);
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
    set_clipboard(hwnd_of(), &r.ip);
    set_stat(&format!("已复制 {}", r.ip));
}

unsafe fn hwnd_of() -> HWND {
    h()
}

unsafe fn export_csv() {
    if rows().is_empty() {
        return;
    }
    let path =
        match save_file_dialog(h(), "导出扫描结果", "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*", "multiping.csv")
        {
            Some(p) => p,
            None => return,
        };
    let mut out = String::from("地址,状态,耗时ms\r\n");
    for r in rows().iter() {
        if r.alive {
            out.push_str(&format!("{},在线,{}\r\n", r.ip, r.ms));
        } else {
            out.push_str(&format!("{},不在线,\r\n", r.ip));
        }
    }
    match std::fs::write(&path, out) {
        Ok(_) => MessageBoxW(h(), w(&format!("已导出到\r\n{}", path)).as_ptr(), w("导出结果").as_ptr(), 0x40),
        Err(e) => MessageBoxW(h(), w(&format!("导出失败: {}", e)).as_ptr(), w("导出结果").as_ptr(), 0x10),
    };
}
