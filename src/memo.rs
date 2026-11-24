//! 常用地址备忘录：NTP 服务器、单位设备、平台地址……
//!
//! 为什么单独一个文件、一个窗口，而不是塞进配置列表：
//! 配置列表是"用来切网卡的"（有 IP/掩码/网关，双击就改网卡），
//! 备忘是"用来查的"（只读信息，双击复制）。混在一起，用户新建一条备忘
//! 就可能误点到"应用配置"，把网卡改了——这是危险的耦合。
//!
//! 存储：与 profiles.json 同目录的 memo.json，原子写，损坏则隔离后重建。

use crate::theme;
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::mem::zeroed;
use std::path::PathBuf;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_LEFT, LVIF_PARAM, LVIF_TEXT, LVITEMW,
    LVM_DELETEALLITEMS, LVM_GETITEMCOUNT, LVM_GETITEMW, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM, LVN_ITEMCHANGED, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, LVS_SINGLESEL, NM_DBLCLK,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 780;
const CH: i32 = 448;

const IDC_SEARCH: i32 = 10;
const IDC_LIST: i32 = 11;
const IDC_SITE: i32 = 22;
const IDC_CAT: i32 = 12;
const IDC_NAME: i32 = 13;
const IDC_ADDR: i32 = 14;
const IDC_NOTE: i32 = 15;
const IDC_ADD: i32 = 16;
const IDC_SAVE: i32 = 17;
const IDC_DEL: i32 = 18;
const IDC_COPY: i32 = 19;
const IDC_PING: i32 = 20;
const IDC_CLOSE: i32 = 21;

/// ping 结果回传消息（后台线程 → UI 线程）
const WM_PING_DONE: u32 = WM_APP + 1;

/// 一条备忘
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Memo {
    #[serde(default)]
    pub id: String,
    /// 所属单位/客户（用于和配置名、分组做模糊匹配，例如"XX林业局"）
    #[serde(default)]
    pub site: String,
    /// 分类：NTP / DNS / 设备 / 平台 / 其它（自由文本，可输入新分类）
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub name: String,
    /// 地址：IP、域名、URL 都放这里
    #[serde(default)]
    pub addr: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Default, Serialize, Deserialize)]
struct MemoFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    memos: Vec<Memo>,
}

static mut W: Option<HWND> = None;
static mut MEMOS: Vec<Memo> = Vec::new();
static mut FILE: Option<PathBuf> = None;
/// 当前编辑的是第几条（usize::MAX = 新建）
static mut SEL: usize = usize::MAX;
static mut FILTER: String = String::new();
/// 备忘缓存：托盘悬停要频繁取，不能每次都读盘。窗口保存时置空失效。
static mut CACHE: Option<Vec<Memo>> = None;

/// 取全部备忘（带缓存）。悬停窗、应用结果弹框都用它，避免每次读文件。
pub fn all() -> Vec<Memo> {
    unsafe {
        if (*std::ptr::addr_of!(CACHE)).is_none() {
            let v = load();
            CACHE = Some(v);
        }
        (*std::ptr::addr_of!(CACHE)).clone().unwrap_or_default()
    }
}

/// 让缓存失效（备忘窗口保存/删除后调用）
pub fn invalidate_cache() {
    unsafe {
        CACHE = None;
    }
}

/// 单条备忘是否属于某个单位提示串（纯函数，便于单测）
fn site_matches(m: &Memo, hint_lower: &str) -> bool {
    let site = m.site.trim().to_lowercase();
    !site.is_empty() && (hint_lower.contains(&site) || site.contains(hint_lower))
}

/// 按"单位"匹配备忘：备忘录的 site 与给定的配置名/分组互相包含即算命中。
///
/// 为什么用双向包含而不是精确相等：
/// 配置名常写成「XX林业局-办公网」「XX林业局 调试」，用户填的 site 只会写「XX林业局」；
/// 反过来也有用户 site 写全称、配置名写简称的情况。双向包含两边都能命中，
/// 又不会像"模糊搜索"那样把无关条目扯进来。
pub fn memos_for_site(hint: &str, limit: usize) -> Vec<Memo> {
    let hint = hint.trim().to_lowercase();
    if hint.is_empty() {
        return Vec::new();
    }
    all().into_iter().filter(|m| site_matches(m, &hint)).take(limit).collect()
}

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

fn memo_file() -> PathBuf {
    let base = crate::store::Store::resolve_data_file();
    base.parent().map(|p| p.join("memo.json")).unwrap_or_else(|| PathBuf::from("memo.json"))
}

/// 首次运行的预置条目：现场最常问的就是"这台单位的 NTP 是多少"。
/// 预置只是起点，用户可以随时删改。
fn defaults() -> Vec<Memo> {
    let mk = |cat: &str, name: &str, addr: &str, note: &str| Memo {
        id: format!("m{}", addr.replace('.', "")),
        site: String::new(),
        category: cat.to_string(),
        name: name.to_string(),
        addr: addr.to_string(),
        note: note.to_string(),
    };
    vec![
        mk("NTP", "阿里云 NTP", "ntp.aliyun.com", "公网可用，国内延迟低"),
        mk("NTP", "腾讯云 NTP", "time.cloud.tencent.com", "公网可用"),
        mk("NTP", "国家授时中心", "ntp.ntsc.ac.cn", "中科院国家授时中心"),
        mk("NTP", "Windows 默认", "time.windows.com", "系统自带，偶尔不稳"),
        mk("DNS", "阿里 DNS", "223.5.5.5", "备用 223.6.6.6"),
        mk("DNS", "腾讯 DNS", "119.29.29.29", "备用 182.254.116.116"),
        mk("DNS", "114 DNS", "114.114.114.114", "备用 114.114.115.115"),
    ]
}

fn load() -> Vec<Memo> {
    let f = memo_file();
    if !f.exists() {
        let v = defaults();
        let _ = save_to(&f, &v);
        return v;
    }
    match std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<MemoFile>(&b).ok()) {
        Some(mut mf) => {
            mf.memos.retain(|m| !m.name.trim().is_empty() || !m.addr.trim().is_empty());
            mf.memos
        }
        None => {
            // 损坏：留证据再重建，绝不静默覆盖用户数据
            let bak = f.with_extension(format!("corrupt-{}", now_stamp()));
            let _ = std::fs::rename(&f, &bak);
            log_line(&format!("地址备忘文件损坏，已备份为 {}，本次从空表开始", bak.display()));
            Vec::new()
        }
    }
}

fn save_to(path: &std::path::Path, memos: &[Memo]) -> Result<(), String> {
    let body = serde_json::json!({ "schema": 1, "memos": memos });
    let text = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    crate::store::atomic_write(path, text.as_bytes())
}

unsafe fn persist() {
    let memos = (*std::ptr::addr_of!(MEMOS)).clone();
    let f = memo_file();
    if let Err(e) = save_to(&f, &memos) {
        MessageBoxW(h(), w(&format!("保存失败：{}", e)).as_ptr(), w("地址备忘").as_ptr(), MB_ICONERROR);
    }
}

fn matches(m: &Memo, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let q = q.to_lowercase();
    m.site.to_lowercase().contains(&q)
        || m.category.to_lowercase().contains(&q)
        || m.name.to_lowercase().contains(&q)
        || m.addr.to_lowercase().contains(&q)
        || m.note.to_lowercase().contains(&q)
}

unsafe fn refresh_list() {
    let lv = GetDlgItem(h(), IDC_LIST);
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    let qv = (*std::ptr::addr_of!(FILTER)).clone();
    let memos = &*std::ptr::addr_of!(MEMOS);
    for (i, m) in memos.iter().enumerate() {
        if !matches(m, &qv) {
            continue;
        }
        let mut cols = [m.site.clone(), m.category.clone(), m.name.clone(), m.addr.clone(), m.note.clone()];
        let mut it: LVITEMW = zeroed();
        it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
        it.iItem = SendMessageW(lv, LVM_GETITEMCOUNT, 0, 0) as i32;
        let mut t0 = w(&cols[0]);
        it.pszText = t0.as_mut_ptr();
        it.lParam = i as isize;
        let row = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        for (c, text) in cols.iter_mut().enumerate().skip(1) {
            let mut t = w(text);
            let mut sub: LVITEMW = zeroed();
            sub.mask = LVIF_TEXT as u32;
            sub.iItem = row as i32;
            sub.iSubItem = c as i32;
            sub.pszText = t.as_mut_ptr();
            SendMessageW(lv, LVM_SETITEM, 0, &sub as *const _ as isize);
        }
    }
}

unsafe fn set_edit(id: i32, s: &str) {
    SetWindowTextW(GetDlgItem(h(), id), w(s).as_ptr());
}

unsafe fn get_edit(id: i32) -> String {
    let c = GetDlgItem(h(), id);
    let n = GetWindowTextLengthW(c);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn fill_form(i: usize) {
    let memos = &*std::ptr::addr_of!(MEMOS);
    match memos.get(i) {
        Some(m) => {
            set_edit(IDC_SITE, &m.site);
            set_edit(IDC_CAT, &m.category);
            set_edit(IDC_NAME, &m.name);
            set_edit(IDC_ADDR, &m.addr);
            set_edit(IDC_NOTE, &m.note);
            SEL = i;
        }
        None => clear_form(),
    }
}

unsafe fn clear_form() {
    SEL = usize::MAX;
    set_edit(IDC_SITE, "");
    set_edit(IDC_CAT, "");
    set_edit(IDC_NAME, "");
    set_edit(IDC_ADDR, "");
    set_edit(IDC_NOTE, "");
    SetFocus(GetDlgItem(h(), IDC_NAME));
}

/// 当前列表里选中的那条在 MEMOS 里的下标
unsafe fn selected_index() -> Option<usize> {
    let lv = GetDlgItem(h(), IDC_LIST);
    let row = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, 0x2 /* LVNI_SELECTED */);
    if row < 0 {
        return None;
    }
    let mut it: LVITEMW = zeroed();
    it.mask = LVIF_PARAM as u32;
    it.iItem = row as i32;
    if SendMessageW(lv, LVM_GETITEMW, 0, &mut it as *mut _ as isize) == 0 {
        return None;
    }
    Some(it.lParam as usize)
}

unsafe fn do_add() {
    clear_form();
}

unsafe fn do_save() {
    let site = get_edit(IDC_SITE).trim().to_string();
    let cat = get_edit(IDC_CAT).trim().to_string();
    let name = get_edit(IDC_NAME).trim().to_string();
    let addr = get_edit(IDC_ADDR).trim().to_string();
    let note = get_edit(IDC_NOTE).trim().to_string();
    if name.is_empty() || addr.is_empty() {
        MessageBoxW(h(), w("名称和地址不能为空。").as_ptr(), w("地址备忘").as_ptr(), MB_ICONINFORMATION);
        return;
    }
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    if SEL == usize::MAX || SEL >= memos.len() {
        memos.push(Memo { id: format!("m{}", now_stamp()), site, category: cat, name, addr, note });
        SEL = memos.len() - 1;
    } else {
        let m = &mut memos[SEL];
        m.site = site;
        m.category = cat;
        m.name = name;
        m.addr = addr;
        m.note = note;
    }
    persist();
    invalidate_cache();
    refresh_list();
    log_line("地址备忘：已保存");
}

unsafe fn do_del() {
    let idx = selected_index().or(if SEL != usize::MAX { Some(SEL) } else { None });
    let Some(i) = idx else {
        MessageBoxW(h(), w("先选中一条再删除。").as_ptr(), w("地址备忘").as_ptr(), MB_ICONINFORMATION);
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    if i >= memos.len() {
        return;
    }
    let name = memos[i].name.clone();
    let r = MessageBoxW(
        h(),
        w(&format!("确定删除「{}」？", name)).as_ptr(),
        w("删除备忘").as_ptr(),
        MB_ICONQUESTION | MB_YESNO,
    );
    if r != IDYES {
        return;
    }
    memos.remove(i);
    clear_form();
    persist();
    refresh_list();
    log_line(&format!("地址备忘：已删除「{}」", name));
}

unsafe fn do_copy() {
    let addr = get_edit(IDC_ADDR).trim().to_string();
    let addr = if addr.is_empty() {
        selected_index()
            .and_then(|i| (&*std::ptr::addr_of!(MEMOS)).get(i).map(|m| m.addr.clone()))
            .unwrap_or_default()
    } else {
        addr
    };
    if addr.is_empty() {
        return;
    }
    set_clipboard(h(), &addr);
    log_line(&format!("地址备忘：已复制 {}", addr));
}

unsafe fn do_ping() {
    let addr = get_edit(IDC_ADDR).trim().to_string();
    if addr.is_empty() {
        return;
    }
    let hwnd = h() as usize;
    std::thread::spawn(move || {
        let out = crate::netinfo::ping_host(&addr, 1200);
        let text = match out {
            crate::netinfo::PingOutcome::Reachable(ms) => format!("{} 可达，延迟 {} ms", addr, ms),
            crate::netinfo::PingOutcome::Unresolvable(e) => format!("{} 无法解析：{}", addr, e),
            crate::netinfo::PingOutcome::Unreachable => {
                format!("{} 无回应（1.2 秒超时）。设备禁 Ping 时也会这样，不代表服务不可用。", addr)
            }
        };
        PostMessageW(hwnd as HWND, WM_PING_DONE, 0, Box::into_raw(Box::new(text)) as LPARAM);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            MEMOS = load();
            build(hwnd);
            refresh_list();
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let code = (wp >> 16) & 0xFFFF;
            match id as i32 {
                IDC_SEARCH if code == EN_CHANGE_CODE as usize => {
                    FILTER = get_edit(IDC_SEARCH);
                    refresh_list();
                }
                IDC_ADD => do_add(),
                IDC_SAVE => do_save(),
                IDC_DEL => do_del(),
                IDC_COPY => do_copy(),
                IDC_PING => do_ping(),
                IDC_CLOSE => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let nm = lp as *const windows_sys::Win32::UI::Controls::NMHDR;
            if !nm.is_null() && (*nm).idFrom == IDC_LIST as usize {
                let code = (*nm).code;
                if code == LVN_ITEMCHANGED {
                    if let Some(i) = selected_index() {
                        fill_form(i);
                    }
                } else if code == NM_DBLCLK {
                    do_copy();
                }
            }
            0
        }
        WM_PING_DONE => {
            let text = *Box::from_raw(lp as *mut String);
            MessageBoxW(hwnd, w(&text).as_ptr(), w("Ping 结果").as_ptr(), MB_ICONINFORMATION);
            0
        }
        WM_CTLCOLORSTATIC => {
            theme::style_static(wp as _, theme::CLR_TEXT);
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 建控件（坐标是固定版式，窗口不可拉伸）
unsafe fn build(hwnd: HWND) {
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 10, 10, 300, 24, IDC_SEARCH);
    set_cue_in(hwnd, IDC_SEARCH, "搜索分类、名称、地址、备注");
    ctl_in(hwnd, "STATIC", "双击一行 = 复制地址；选中后可点「Ping」测试连通", 0, 0, 320, 14, 440, 18, -1);

    let lv = ctl_in(
        hwnd,
        "SysListView32",
        "",
        (LVS_REPORT | LVS_SINGLESEL | WS_TABSTOP) as u32,
        WS_EX_CLIENTEDGE,
        10,
        40,
        CW - 20,
        240,
        IDC_LIST,
    );
    apply_font(lv, crate::ui_main::ui_font());
    let cols = [("单位", 100), ("分类", 70), ("名称", 150), ("地址", 200), ("备注", 240)];
    for (i, (name, cx)) in cols.iter().enumerate() {
        let mut col: windows_sys::Win32::UI::Controls::LVCOLUMNW = zeroed();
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

    ctl_in(hwnd, "STATIC", "单位", 0, 0, 10, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 46, 292, 140, 24, IDC_SITE);
    set_cue_in(hwnd, IDC_SITE, "XX林业局（可留空）");
    ctl_in(hwnd, "STATIC", "分类", 0, 0, 196, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 232, 292, 110, 24, IDC_CAT);
    set_cue_in(hwnd, IDC_CAT, "NTP / 设备…");
    ctl_in(hwnd, "STATIC", "名称", 0, 0, 352, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 388, 292, 150, 24, IDC_NAME);
    set_cue_in(hwnd, IDC_NAME, "核心交换机");
    ctl_in(hwnd, "STATIC", "地址", 0, 0, 548, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 584, 292, CW - 594, 24, IDC_ADDR);
    set_cue_in(hwnd, IDC_ADDR, "IP / 域名 / URL");

    ctl_in(hwnd, "STATIC", "备注", 0, 0, 10, 330, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 46, 326, CW - 56, 24, IDC_NOTE);

    btn_in(hwnd, 10, 362, 84, "新增", IDC_ADD);
    btn_in(hwnd, 102, 362, 96, "保存修改", IDC_SAVE);
    btn_in(hwnd, 206, 362, 72, "删除", IDC_DEL);
    btn_in(hwnd, 286, 362, 90, "复制地址", IDC_COPY);
    btn_in(hwnd, 384, 362, 64, "Ping", IDC_PING);
    btn_in(hwnd, CW - 90, 362, 80, "关闭", IDC_CLOSE);
}

const EN_CHANGE_CODE: u32 = 0x0300;

unsafe fn ctl_in(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex: u32,
    x: i32,
    y: i32,
    wd: i32,
    ht: i32,
    id: i32,
) -> HWND {
    let hinst = GetModuleHandleW(null());
    let hctl = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        x,
        y,
        wd,
        ht,
        parent,
        id as usize as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    // 无条件设字体：之前按 id != -1 过滤，导致所有纯文字标签（字段名、提示语）
    // 落到系统默认的宋体上，和按钮/输入框的微软雅黑混在一起，一眼就能看出不一致。
    apply_font(hctl, crate::ui_main::ui_font());
    hctl
}

unsafe fn btn_in(parent: HWND, x: i32, y: i32, wd: i32, text: &str, id: i32) {
    ctl_in(parent, "BUTTON", text, BS_PUSHBUTTON as u32 | WS_TABSTOP, 0, x, y, wd, 26, id);
}

unsafe fn set_cue_in(parent: HWND, id: i32, text: &str) {
    let c = GetDlgItem(parent, id);
    let t = w(text);
    SendMessageW(c, 0x1501 /* EM_SETCUEBANNER */, 1, t.as_ptr() as isize);
}

pub fn show(parent: HWND) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPMemoWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: CW, bottom: CH };
        AdjustWindowRect(&mut rc, style, 0);
        let wd = rc.right - rc.left;
        let ht = rc.bottom - rc.top;
        let mut pr = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - wd) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - ht) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("地址备忘").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x.max(0),
            y.max(0),
            wd,
            ht,
            parent,
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        W = Some(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_all_fields() {
        let m = Memo {
            id: "1".into(),
            site: String::new(),
            category: "NTP".into(),
            name: "阿里云".into(),
            addr: "ntp.aliyun.com".into(),
            note: "国内".into(),
        };
        assert!(matches(&m, ""));
        assert!(matches(&m, "ntp"));
        assert!(matches(&m, "阿里"));
        assert!(matches(&m, "aliyun"));
        assert!(!matches(&m, "腾讯"));
    }

    #[test]
    fn site_matching_is_bidirectional() {
        let m = Memo {
            id: "1".into(),
            site: "XX林业局".into(),
            category: "NTP".into(),
            name: "NTP".into(),
            addr: "10.1.1.1".into(),
            note: String::new(),
        };
        // 配置名带后缀 → 命中
        assert!(site_matches(&m, "xx林业局-办公网"));
        // 配置名是简称、备忘写全称 → 也命中
        let short = Memo { site: "XX林业局视频会议系统".into(), ..m.clone() };
        assert!(site_matches(&short, "xx林业局"));
        // 无关单位不命中
        assert!(!site_matches(&m, "yy水利局-调试"));
        // 没填单位的不参与匹配（否则会把所有备忘都带出来）
        let nosite = Memo { site: String::new(), ..m.clone() };
        assert!(!site_matches(&nosite, "xx林业局"));
    }

    #[test]
    fn defaults_are_unique_and_non_empty() {
        let v = defaults();
        assert!(v.len() >= 4);
        for m in &v {
            assert!(!m.name.is_empty() && !m.addr.is_empty() && !m.category.is_empty());
        }
        let mut ids: Vec<&str> = v.iter().map(|m| m.id.as_str()).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(n, ids.len(), "预置条目 id 不能重复");
    }

    #[test]
    fn memo_file_roundtrip_shape() {
        // 序列化结构必须与 load 的解析口径一致（schema 不参与业务）
        let v = defaults();
        let body = serde_json::json!({ "schema": 1, "memos": v });
        let text = serde_json::to_string(&body).unwrap();
        let back: MemoFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.schema, 1);
        assert_eq!(back.memos.len(), v.len());
        assert_eq!(back.memos[0].addr, v[0].addr);
    }
}
