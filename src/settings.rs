//! 设置窗：常规（自启/导入导出）+ 悬停/左键/右键三动作页，
//! 每页显示内容可选：配置切换 / 网卡详情 / 快捷入口，各自独立设置。
//! 键名与 C# 版一致（profiles.json settings 节互通）。

use crate::netinfo;
use crate::store::ContentCfg;
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_ETCHEDHORZ, SS_RIGHT};
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, LVIS_STATEIMAGEMASK, LVM_DELETEALLITEMS, LVM_GETITEMCOUNT, LVM_GETITEMSTATE, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVS_EX_CHECKBOXES, LVS_EX_FULLROWSELECT,
    LVS_REPORT,
};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 480; // 客户区宽
const CH: i32 = 600;

const IDC_AUTOSTART: i32 = 10;
const IDC_IMPORT: i32 = 11;
const IDC_EXPORT: i32 = 12;
/// CSV 导入/导出（P1-13：CSV 功能此前是死代码，这里接到界面上）
const IDC_IMPORT_CSV: i32 = 16;
const IDC_EXPORT_CSV: i32 = 17;
/// 快捷入口页的装饰控件（分隔线/组标题），随面板一起显隐
const IDC_MENU_DECOR: i32 = 60;
const IDC_PAGE: i32 = 13;
const IDC_SAVE: i32 = 14;
const IDC_CANCEL: i32 = 15;
/// 顶层页签按钮（140..=143）：0 常规 / 1 托盘动作 / 2 任务栏数据条 / 3 灵动岛
/// 注意：不能落在 80..=97 灵动岛页控件 ID 区间内，否则点复选框会触发页签切换。
const IDC_TAB_BASE: i32 = 140;
/// 顶层页数
const TOP_PAGES: usize = 4;
/// 顶部页签栏占用的高度：各页内容整体下移这么多
const TOPBAR_H: i32 = 44;
// 任务栏数据条页（70..=78）
const IDC_FL_ON: i32 = 70;
const IDC_FL_DOUBLE: i32 = 71;
const IDC_FL_NET: i32 = 72;
const IDC_FL_CPU: i32 = 73;
const IDC_FL_MEM: i32 = 74;
const IDC_FL_GPU: i32 = 75;
const IDC_FL_DISK: i32 = 76;
const IDC_FL_BATTERY: i32 = 77;
const IDC_FL_FONT: i32 = 78;
const IDC_FL_TRANSPARENT: i32 = 79;
// 任务栏数据条页扩展（TrafficMonitor 核心能力）
const IDC_FL_MODE_BASE: i32 = 100; // 100 任务栏内嵌 / 101 独立悬浮窗
const IDC_FL_PAL_BASE: i32 = 110;  // 110 深色 / 111 浅色 / 112 蓝色
const IDC_FL_ACT_BASE: i32 = 120;  // 120 无 / 121 网络详情 / 122 历史流量 / 123 设置
const IDC_FL_NIC_AUTO: i32 = 130;
const IDC_FL_NIC_LIST: i32 = 131;
// 灵动岛页（80..=97）：全部直接在本页设置，不跳转到外部窗口
const IDC_IS_ON: i32 = 80;
const IDC_IS_FS: i32 = 86;
const IDC_IS_CAPTURE: i32 = 87;
const IDC_IS_PILL: i32 = 88;
const IDC_IS_LYRICS: i32 = 89;
const IDC_IS_LYRICS_ONLINE: i32 = 90;
const IDC_IS_EQ: i32 = 91;
const IDC_IS_NOTICE_PUSH: i32 = 92;
const IDC_IS_NOTICE_WECHAT: i32 = 93;
const IDC_IS_DEVICES: i32 = 94;
const IDC_IS_DATE: i32 = 95;
const IDC_IS_STAY: i32 = 96;
const IDC_IS_SCALE: i32 = 97;
// 每页控件（三页复用，切换时换内容）
const IDC_CONTENT: i32 = 20;
// 配置切换面板
const IDC_SW_GROUPED: i32 = 21;
const IDC_SW_MAX: i32 = 22;
const IDC_SW_PER: i32 = 23;
const IDC_SW_EXIT: i32 = 24;
// 网卡详情面板
const IDC_SHOW_IP: i32 = 30;
const IDC_SHOW_MASK: i32 = 31;
const IDC_SHOW_GW: i32 = 32;
const IDC_SHOW_DNS: i32 = 33;
const IDC_SHOW_MAC: i32 = 34;
const IDC_SHOW_DOWN: i32 = 35;
const IDC_NICLIST: i32 = 36;
const IDC_SHOW_WIFI_NAME: i32 = 37;
const IDC_SHOW_WIFI_PWD: i32 = 38;
// 快捷入口面板（12 项连续 ID）
// 40..=51（12 项：4 个独立项 + 快捷工具 5 + Windows 位置 4；「网络状态摘要」已下线）
const IDC_MENU_BASE: i32 = 40;
// 面板内的无交互标签（也要跟面板一起显隐，否则三页控件叠在一起）
const IDC_LBL_NIC: i32 = 504;
const IDC_LBL_NICTIP: i32 = 505;
const IDC_LBL_SW_MAX: i32 = 506;
const IDC_LBL_SW_PER: i32 = 507;

static mut HWND: Option<HWND> = None;
static mut PAGE: usize = 0;
static mut CONTENT: [i64; 3] = [1, 2, 0];
static mut CFG: [Option<ContentCfg>; 3] = [None, None, None];
static mut LOADING: bool = false;
/// 网卡列表当前的"未勾选"名单（打开设置时从存档载入）。
/// 用户每次改动都同步进这里，换页/重建列表回填也用它——
/// 旧版只在点「保存」时从控件读一次，切「设置对象」页就把还没保存的勾选冲掉了。
static mut NIC_HIDDEN: Option<Vec<String>> = None;
/// 列表每一行对应的网卡名（建表那一刻的快照）。
/// 保存时必须按这张表把行号翻译回网卡名：不能用"保存时重新枚举的名单"按下标对，
/// 中途拔插 USB/虚拟网卡会让整张表错位，把没勾的网卡写进隐藏名单。
static mut NIC_ROWS: Option<Vec<String>> = None;

/// 当前顶层页签
static mut TOP: usize = 0;
/// 每页控件的 HWND 清单：build 时按页登记，换页只切显隐、不重建
static mut PAGE_CTRLS: [Vec<HWND>; TOP_PAGES] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
/// 正在往哪一页登记控件；None = 全局控件（页签栏 / 保存 / 取消）
static mut BUILDING: Option<usize> = None;
/// 登记期间的 Y 偏移（给顶部页签栏让位）
static mut BUILD_DY: i32 = 0;

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(HWND) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

/// 调试用：直接切到指定显示内容页（0 配置切换 / 1 网卡详情 / 2 快捷入口），供截图核对版式
pub fn debug_select_page(p: usize) {
    unsafe {
        let hw = h();
        if hw.is_null() {
            return;
        }
        SendMessageW(GetDlgItem(hw, IDC_CONTENT), CB_SETCURSEL, p.min(2), 0);
        SendMessageW(
            hw,
            WM_COMMAND,
            ((CBN_SELCHANGE as i32) << 16 | IDC_CONTENT) as usize,
            GetDlgItem(hw, IDC_CONTENT) as isize,
        );
    }
}

pub fn show(parent: HWND) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        PAGE = 0;
        TOP = 0;
        BUILDING = None;
        BUILD_DY = 0;
        for v in (*std::ptr::addr_of_mut!(PAGE_CTRLS)).iter_mut() {
            v.clear();
        }
        let store = crate::ui_main::store();
        CONTENT = [store.content_of(0), store.content_of(1), store.content_of(2)];
        CFG = [
            Some(ContentCfg::load(&store, "hover")),
            Some(ContentCfg::load(&store, "left")),
            Some(ContentCfg::load(&store, "right")),
        ];
        // 网卡隐藏名单以存档为准起手；列表行名快照等 fill_nic_list 时再建
        NIC_HIDDEN = Some(store.hidden_nics());
        NIC_ROWS = None;
        let hinst = GetModuleHandleW(null());
        let class = w("NPSettingsWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = crate::theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // 计算含边框的窗口尺寸（此前 0×0 创建，GetWindowRect 拿回 0 尺寸，内容全被裁掉只剩标题栏）
        let wstyle = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut wrc: RECT = zeroed();
        wrc.right = CW;
        wrc.bottom = CH;
        AdjustWindowRect(&mut wrc, wstyle, 0);
        let wd = wrc.right - wrc.left;
        let ht = wrc.bottom - wrc.top;
        // WS_EX_DLGMODALFRAME 是 Win95 立体灰边，去掉更现代
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("设置").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            0,
            0,
            wd,
            ht,
            parent,
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        HWND = Some(hwnd);
        crate::theme::round_corners(hwnd);
        build();
        // 居中
        let mut rc: RECT = zeroed();
        GetWindowRect(hwnd, &mut rc);
        let wd = rc.right - rc.left;
        let ht = rc.bottom - rc.top;
        let mut pr: RECT = zeroed();
        GetWindowRect(parent, &mut pr);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            pr.left + ((pr.right - pr.left) - wd) / 2,
            pr.top + ((pr.bottom - pr.top) - ht) / 2,
            wd,
            ht,
            SWP_NOZORDER,
        );
        ShowWindow(hwnd, SW_SHOW);
    }
}

unsafe fn ctl(class: &str, text: &str, style: u32, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    let hinst = GetModuleHandleW(null());
    // 只有输入类控件保留凹边框；按钮/复选框/静态文本全部平铺，
    // 否则每个复选框都带一圈下陷的方框（用户反馈"方框陷进去"的根源）
    let ex = if class == "EDIT" || class == "COMBOBOX" { WS_EX_CLIENTEDGE } else { 0 };
    let h = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        x,
        y + *std::ptr::addr_of!(BUILD_DY),
        wd,
        ht,
        h(),
        id as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    apply_font(h, crate::ui_main::ui_font());
    // 按页登记，换页时整页切显隐
    if let Some(p) = *std::ptr::addr_of!(BUILDING) {
        (*std::ptr::addr_of_mut!(PAGE_CTRLS))[p].push(h);
    }
    h
}

unsafe fn check(text: &str, x: i32, y: i32, wd: i32, id: i32) -> HWND {
    ctl("BUTTON", text, BS_AUTOCHECKBOX as u32 | WS_TABSTOP, x, y, wd, 22, id)
}

unsafe fn load_page_controls() {
    LOADING = true;
    let page = PAGE;
    let content = CONTENT[page];
    SendMessageW(GetDlgItem(h(), IDC_CONTENT), CB_SETCURSEL, content as usize, 0);
    let c = CFG[page].as_ref().unwrap().clone();
    // 配置切换
    set_check(IDC_SW_GROUPED, c.sw_grouped);
    set_text(GetDlgItem(h(), IDC_SW_MAX), &c.sw_max.to_string());
    set_text(GetDlgItem(h(), IDC_SW_PER), &c.sw_per.to_string());
    set_check(IDC_SW_EXIT, c.sw_show_exit);
    // 网卡详情
    set_check(IDC_SHOW_IP, c.show_ip);
    set_check(IDC_SHOW_MASK, c.show_mask);
    set_check(IDC_SHOW_GW, c.show_gw);
    set_check(IDC_SHOW_DNS, c.show_dns);
    set_check(IDC_SHOW_MAC, c.show_mac);
    set_check(IDC_SHOW_DOWN, c.show_down);
    set_check(IDC_SHOW_WIFI_NAME, c.show_wifi_name);
    set_check(IDC_SHOW_WIFI_PWD, c.show_wifi_password);
    fill_nic_list();
    // 快捷入口（12 项，顺序必须与控件 ID 一一对应）
    let flags = [
        c.menu_main,
        c.menu_multiping,
        c.menu_mask,
        c.menu_portscan,
        c.menu_cam,
        c.menu_ipscan,
        c.menu_ncpa,
        c.menu_netsharing,
        c.menu_panel,
        c.menu_devmgr,
        c.menu_about,
        c.menu_exit,
    ];
    for (i, f) in flags.iter().enumerate() {
        set_check(IDC_MENU_BASE + i as i32, *f);
    }
    show_panels(content as usize);
    LOADING = false;
}

unsafe fn set_check(id: i32, v: bool) {
    SendMessageW(GetDlgItem(h(), id), BM_SETCHECK, if v { BST_CHECKED as usize } else { 0 }, 0);
}

unsafe fn get_check(id: i32) -> bool {
    SendMessageW(GetDlgItem(h(), id), BM_GETCHECK, 0, 0) == BST_CHECKED as isize
}

/// 读平铺网卡列表当前选中项（去掉 "  (已连接)" 后缀）
unsafe fn list_selected_text(h: HWND, id: i32) -> Option<String> {
    let lb = GetDlgItem(h, id);
    let idx = SendMessageW(lb, LB_GETCURSEL, 0, 0);
    if idx < 0 {
        return None;
    }
    let len = SendMessageW(lb, LB_GETTEXTLEN, idx as WPARAM, 0);
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    SendMessageW(lb, LB_GETTEXT, idx as WPARAM, buf.as_mut_ptr() as LPARAM);
    let s = String::from_utf16_lossy(&buf[..len as usize]);
    Some(s.split("  (").next().unwrap_or(&s).to_string())
}

unsafe fn fill_nic_list() {
    let lv = GetDlgItem(h(), IDC_NICLIST);
    // 清空重建
    SendMessageW(lv, WM_SETREDRAW, 0, 0);
    let lv = GetDlgItem(h(), IDC_NICLIST);
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    let names = netinfo::registry_adapter_names();
    // 勾选态来自 NIC_HIDDEN（存档 + 用户当前改动），不直接读 store：
    // 这样换页重建列表不会把还没保存的勾选冲掉
    let hidden = match &*std::ptr::addr_of!(NIC_HIDDEN) {
        Some(v) => v.clone(),
        None => Vec::new(),
    };
    for (i, n) in names.iter().enumerate() {
        let mut it: windows_sys::Win32::UI::Controls::LVITEMW = zeroed();
        it.mask = (windows_sys::Win32::UI::Controls::LVIF_TEXT) as u32;
        let mut t = w(n);
        it.pszText = t.as_mut_ptr();
        it.iItem = i as i32;
        let idx = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        let checked = !hidden.iter().any(|x| x == n);
        let mut st: windows_sys::Win32::UI::Controls::LVITEMW = zeroed();
        // LVM_SETITEMSTATE 只认 LVITEM.stateMask（配 state），mask 字段在这里是没用的。
        // 旧代码写成 st.mask = LVIS_STATEIMAGEMASK → stateMask 为 0 → 一个状态位都不改，
        // 于是每次打开设置网卡全是未勾选（"勾好保存，重开又全没了"的根因）。
        st.stateMask = LVIS_STATEIMAGEMASK as u32;
        st.state = (if checked { 0x2000 } else { 0x1000 }) as u32; // INDEXTOSTATEIMAGEMASK(2/1)
        st.iItem = idx as i32;
        SendMessageW(lv, LVM_SETITEMSTATE, idx as usize, &st as *const _ as isize);
    }
    NIC_ROWS = Some(names);
    SendMessageW(lv, WM_SETREDRAW, 1, 0);
    InvalidateRect(lv, std::ptr::null(), 1);
}

/// 把列表当前勾选状态同步进 NIC_HIDDEN（未勾选 = 隐藏）。
/// 只在 collect() 里调用：切页、点保存前都会走一遍，用户改动永不丢失。
unsafe fn sync_hidden_from_list() {
    let rows = match &*std::ptr::addr_of!(NIC_ROWS) {
        Some(v) if !v.is_empty() => v.clone(),
        _ => return,
    };
    let lv = GetDlgItem(h(), IDC_NICLIST);
    if lv.is_null() {
        return;
    }
    let n = SendMessageW(lv, LVM_GETITEMCOUNT, 0, 0).max(0) as usize;
    let mut hidden: Vec<String> = Vec::new();
    for i in 0..rows.len().min(n) {
        let checked = SendMessageW(lv, LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK as isize) & 0x2000 != 0;
        if !checked {
            hidden.push(rows[i].clone());
        }
    }
    // 本次没枚举到的历史隐藏项原样保留：USB / 虚拟网卡临时拔掉再插回来，
    // 不该因为"这一行没出现在列表里"就被当作已勾选而从名单里抹掉
    if let Some(old) = &*std::ptr::addr_of!(NIC_HIDDEN) {
        for x in old {
            if !rows.iter().any(|r| r == x) && !hidden.iter().any(|hh| hh == x) {
                hidden.push(x.clone());
            }
        }
    }
    NIC_HIDDEN = Some(hidden);
}

unsafe fn show_panel_ids(ids: &[i32], show: bool) {
    for &id in ids {
        ShowWindow(GetDlgItem(h(), id), if show { SW_SHOW } else { SW_HIDE });
    }
}

unsafe fn show_panels(content: usize) {
    // 三个面板的控件逐个切显隐（平铺布局后没有组框可切）
    let sw_ids = [IDC_SW_GROUPED, IDC_SW_MAX, IDC_SW_PER, IDC_SW_EXIT, IDC_LBL_SW_MAX, IDC_LBL_SW_PER];
    let dt_ids = [
        IDC_SHOW_IP,
        IDC_SHOW_MASK,
        IDC_SHOW_GW,
        IDC_SHOW_DNS,
        IDC_SHOW_MAC,
        IDC_SHOW_DOWN,
        IDC_SHOW_WIFI_NAME,
        IDC_SHOW_WIFI_PWD,
        IDC_NICLIST,
        IDC_LBL_NIC,
        IDC_LBL_NICTIP,
    ];
    let mu_ids: [i32; 12] = std::array::from_fn(|i| IDC_MENU_BASE + i as i32);
    let decor_ids: [i32; 5] = std::array::from_fn(|i| IDC_MENU_DECOR + i as i32);
    show_panel_ids(&sw_ids, content == 0);
    show_panel_ids(&dt_ids, content == 1);
    show_panel_ids(&mu_ids, content == 2);
    show_panel_ids(&decor_ids, content == 2);
}

unsafe fn collect() {
    let page = PAGE;
    let c = CFG[page].as_mut().unwrap();
    let sw_max: i64 = get_text(GetDlgItem(h(), IDC_SW_MAX)).trim().parse().unwrap_or(0);
    let sw_per: i64 = get_text(GetDlgItem(h(), IDC_SW_PER)).trim().parse().unwrap_or(0);
    // 「网络状态摘要」已下线（悬停「网卡详情」已完整展示网卡状态）：
    // 界面上不再有控件承载它的勾选态，原值原样透传，
    // 免得每次保存都把 profiles.json 里的 menuStatus 抹成 false 而丢了 C# 版互导的字段
    let keep_status = c.menu_status;
    *c = ContentCfg {
        sw_max: sw_max.clamp(0, 500),
        sw_per: sw_per.clamp(0, 200),
        sw_grouped: get_check(IDC_SW_GROUPED),
        sw_show_exit: get_check(IDC_SW_EXIT),
        show_ip: get_check(IDC_SHOW_IP),
        show_mask: get_check(IDC_SHOW_MASK),
        show_gw: get_check(IDC_SHOW_GW),
        show_dns: get_check(IDC_SHOW_DNS),
        show_mac: get_check(IDC_SHOW_MAC),
        show_down: get_check(IDC_SHOW_DOWN),
        show_wifi_name: get_check(IDC_SHOW_WIFI_NAME),
        show_wifi_password: get_check(IDC_SHOW_WIFI_PWD),
        menu_main: get_check(IDC_MENU_BASE),
        // 组不单设开关：托盘里由子项推导（任一子项勾选就显示该组）
        menu_tools: true,
        menu_multiping: get_check(IDC_MENU_BASE + 1),
        menu_mask: get_check(IDC_MENU_BASE + 2),
        menu_portscan: get_check(IDC_MENU_BASE + 3),
        menu_cam: get_check(IDC_MENU_BASE + 4),
        menu_ipscan: get_check(IDC_MENU_BASE + 5),
        menu_win: true,
        menu_ncpa: get_check(IDC_MENU_BASE + 6),
        menu_netsharing: get_check(IDC_MENU_BASE + 7),
        menu_panel: get_check(IDC_MENU_BASE + 8),
        menu_devmgr: get_check(IDC_MENU_BASE + 9),
        menu_status: keep_status,
        menu_about: get_check(IDC_MENU_BASE + 10),
        menu_exit: get_check(IDC_MENU_BASE + 11),
    };
    // 网卡勾选也在这里收：切页/保存前都会走 collect()，
    // 不在这里收的话"切到左键页再切回来"就会把勾选冲掉（旧版就这么丢的）
    sync_hidden_from_list();
}

unsafe fn save() {
    // 收集当前页（内含网卡勾选同步）
    collect();
    let mut store = crate::ui_main::store();
    // 不用 CFG.iter()/CFG.len()：对 static mut 取共享引用是 UB 风险（static_mut_refs）
    for i in 0..3usize {
        if let Some(c) = CFG[i].clone() {
            c.save(
                &mut store,
                if i == 0 {
                    "hover"
                } else if i == 1 {
                    "left"
                } else {
                    "right"
                },
            );
        }
        store.set_content_of(i, CONTENT[i]);
    }
    // 网卡隐藏名单：直接用 collect() 收好的那份（按建表时的行名快照翻译，不用重新枚举的名单）
    let hidden = match &*std::ptr::addr_of!(NIC_HIDDEN) {
        Some(v) => v.clone(),
        None => Vec::new(),
    };
    store.set_hidden_nics(hidden);
    // 任务栏数据条（float.*）
    store.s_set_bool("float.enabled", get_check(IDC_FL_ON));
    store.s_set_bool("float.double", get_check(IDC_FL_DOUBLE));
    store.s_set_bool("float.show.net", get_check(IDC_FL_NET));
    store.s_set_bool("float.show.cpu", get_check(IDC_FL_CPU));
    store.s_set_bool("float.show.mem", get_check(IDC_FL_MEM));
    store.s_set_bool("float.show.gpu", get_check(IDC_FL_GPU));
    store.s_set_bool("float.show.disk", get_check(IDC_FL_DISK));
    store.s_set_bool("float.show.battery", get_check(IDC_FL_BATTERY));
    store.s_set_bool("float.transparent", get_check(IDC_FL_TRANSPARENT));
    let fpx = get_text(GetDlgItem(h(), IDC_FL_FONT)).trim().parse::<i64>().unwrap_or(13).clamp(10, 20);
    store.s_set_int("float.font", fpx);
    store.s_set_int("float.mode", if get_check(IDC_FL_MODE_BASE + 1) { 1 } else { 0 });
    store.s_set_int(
        "float.palette",
        (0..3).find(|&i| get_check(IDC_FL_PAL_BASE + i)).unwrap_or(0) as i64,
    );
    store.s_set_int(
        "float.action.left",
        (0..4).find(|&i| get_check(IDC_FL_ACT_BASE + i)).unwrap_or(1) as i64,
    );
    let nic = list_selected_text(h(), IDC_FL_NIC_LIST).unwrap_or_else(|| "auto".into());
    store.s_set_str("float.nic", &nic);
    // 灵动岛：开关键在 profiles.json，细项直接下发到同进程内置 notchi 并落盘
    let ic = crate::island::IslandCfg {
        enabled: get_check(IDC_IS_ON),
        hide_fullscreen: get_check(IDC_IS_FS),
        hide_in_capture: get_check(IDC_IS_CAPTURE),
        media_pill: get_check(IDC_IS_PILL),
        lyrics_mode: get_check(IDC_IS_LYRICS),
        lyrics_online: get_check(IDC_IS_LYRICS_ONLINE),
        equalizer: get_check(IDC_IS_EQ),
        notice_push: get_check(IDC_IS_NOTICE_PUSH),
        notice_wechat: get_check(IDC_IS_NOTICE_WECHAT),
        devices: get_check(IDC_IS_DEVICES),
        clock_date: get_check(IDC_IS_DATE),
        notice_secs: get_text(GetDlgItem(h(), IDC_IS_STAY))
            .trim()
            .parse::<i64>()
            .unwrap_or(6)
            .clamp(2, 30),
        scale: get_text(GetDlgItem(h(), IDC_IS_SCALE))
            .trim()
            .parse::<i32>()
            .unwrap_or(100)
            .clamp(80, 160),
    };
    store.s_set_bool("island.enabled", ic.enabled);
    if let Err(e) = store.save() {
        MessageBoxW(h(), w(&e).as_ptr(), w("保存失败").as_ptr(), 0x10);
        return;
    }
    crate::island::apply_cfg(&ic);
    // 开机自启
    let want = get_check(IDC_AUTOSTART);
    let cur = netinfo::is_auto_start();
    if want != cur {
        let msg = netinfo::set_auto_start(want);
        // 结果必须让用户看见：原来 log_any 是空函数 → 提示被静默丢弃，
        // 用户以为开成功了，下次开机发现没自启，只能理解为"这软件的开关坏了"。
        // 尤其在有组策略/安全软件的环境里 schtasks /Create 被拦是常见情况，
        // 那正是**最需要提示**的场景。
        let ok = netinfo::is_auto_start() == want;
        log_any(&msg, ok);
    }
    // 两个小工具的缓存刷新 + 立即生效（开关改了要马上显隐，不能等下次启动）
    crate::float::reload_cfg();
    crate::float::apply();
    crate::tm::reload_cfg();
    crate::island::reload_cfg();
    crate::ui_main::on_settings_saved();
    DestroyWindow(h());
}

/// 把一条结果提示弹给用户（成功也提示一句，失败必须把原因给用户）
unsafe fn log_any(s: &str, ok: bool) {
    if s.trim().is_empty() {
        return;
    }
    MessageBoxW(
        h(),
        w(s).as_ptr(),
        w("开机自启").as_ptr(),
        if ok { MB_OK | MB_ICONINFORMATION } else { MB_OK | MB_ICONERROR },
    );
}

unsafe fn do_import() {
    let path = match open_file_dialog(
        h(),
        "导入全部配置（将替换当前配置与设置）",
        "配置备份文件 (*.ini)\0*.ini\0所有文件 (*.*)\0*.*",
    ) {
        Some(p) => p,
        None => return,
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            MessageBoxW(h(), w(&format!("读不了这个文件: {}", e)).as_ptr(), w("导入配置").as_ptr(), 0x10);
            return;
        }
    };
    // 找 [Data] 节 json=
    let mut json = String::new();
    let mut in_data = false;
    for line in text.replace("\r\n", "\n").split('\n') {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_data = line == "[Data]";
            continue;
        }
        if in_data && line.starts_with("json=") {
            json = line[5..].trim().to_string();
        }
    }
    if json.is_empty() {
        MessageBoxW(
            h(),
            w("这不是本程序的备份文件（没找到 [Data] 节的 json 数据）。").as_ptr(),
            w("导入配置").as_ptr(),
            0x40,
        );
        return;
    }
    let v: serde_json::Value = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(e) => {
            MessageBoxW(h(), w(&format!("备份文件数据不完整或已损坏: {}", e)).as_ptr(), w("导入配置").as_ptr(), 0x10);
            return;
        }
    };
    if v.get("profiles").is_none() {
        MessageBoxW(h(), w("备份文件数据不完整或已损坏，导入已取消。").as_ptr(), w("导入配置").as_ptr(), 0x10);
        return;
    }
    let r = MessageBoxW(
        h(),
        w("导入将替换当前全部配置和设置。\n\n导入前会自动备份当前数据到 profiles.json.bak-* 文件。\n\n继续？").as_ptr(),
        w("确认导入").as_ptr(),
        MB_OKCANCEL | MB_ICONQUESTION,
    );
    if r != IDOK {
        return;
    }
    let store = crate::ui_main::store();
    let _ = crate::ui_main::backup_current();
    // 启动若是"文件损坏/不可读"的写保护状态，不解锁的话下面的 save() 必被拒，
    // 导入只落在内存、重启又回原样——而弹窗恰恰引导用户走这条路恢复。
    store.unlock_for_import();
    store.data.lastAdapter = v.get("lastAdapter").and_then(|x| x.as_str()).unwrap_or("").to_string();
    store.data.startMinimized = v.get("startMinimized").and_then(|x| x.as_bool()).unwrap_or(true);
    if let Some(s) = v.get("settings") {
        if let Some(map) = s.as_object() {
            store.data.settings = map.iter().map(|(k, val)| (k.clone(), val.clone())).collect();
        }
    }
    // 分组显示顺序：备份里带着就得一起还原（否则"导出备份→导入备份"会丢分组顺序）
    if let Some(go) = v.get("groupOrder") {
        if let Some(arr) = go.as_array() {
            store.data.groupOrder =
                arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).filter(|s| !s.is_empty()).collect();
        }
    }
    if let Some(arr) = v.get("profiles").and_then(|x| x.as_array()) {
        // 导入校验（P1-4）：内容非法（IP/掩码/网关/DNS 不合法）的配置整条拒绝并汇总提示，
        // **不让一份坏文件导致整批导入失败**。
        // 此前只做字段级过滤、零内容校验，恶意 .ini 可静默把 DNS 指向任意解析器。
        let mut bad = 0usize;
        let mut ps: Vec<crate::store::Profile> = Vec::new();
        for p in arr.iter().filter_map(crate::store::Profile::from_json_value) {
            if crate::store::profile_content_valid(&p) {
                ps.push(p);
            } else {
                bad += 1;
            }
        }
        store.data.profiles = ps;
        if bad > 0 {
            MessageBoxW(
                h(),
                w(&format!("有 {} 条配置内容非法（IP/掩码/网关/DNS 不合法），已跳过未导入。", bad)).as_ptr(),
                w("导入配置").as_ptr(),
                0x30,
            );
        }
    }
    let n = store.data.profiles.len();
    if let Err(e) = store.save() {
        // 此前 let _ = 吞掉保存失败，用户以为导入成功
        MessageBoxW(
            h(),
            w(&format!("导入完成但写盘失败：{}\n\n请检查磁盘空间后重新导出/导入。", e)).as_ptr(),
            w("导入配置").as_ptr(),
            0x10,
        );
        crate::ui_main::on_data_imported();
        return;
    }
    crate::ui_main::on_data_imported();
    MessageBoxW(
        h(),
        w(&format!("导入完成：共 {} 条配置（含分组、托盘显示设置等全部内容）。", n)).as_ptr(),
        w("导入配置").as_ptr(),
        0x40,
    );
    DestroyWindow(h());
}

/// 导入 CSV 配置（列格式与 C# 版 IP配置模板.csv 一致，追加导入，重名跳过）
unsafe fn do_import_csv() {
    let path =
        match open_file_dialog(h(), "导入 CSV 配置（追加，重名跳过）", "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*")
        {
            Some(p) => p,
            None => return,
        };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            MessageBoxW(h(), w(&format!("读不了这个文件: {}", e)).as_ptr(), w("导入 CSV").as_ptr(), 0x10);
            return;
        }
    };
    let text = crate::csvio::decode_csv_bytes(&bytes);
    let rows = crate::csvio::parse_csv(&text);
    let mut ps: Vec<crate::store::Profile> = Vec::new();
    let mut bad = 0usize;
    let mut first = true;
    for r in &rows {
        // 跳过表头（第一行且首列是"分组"）
        if first {
            first = false;
            if r.first().map(|c| c.trim() == "分组").unwrap_or(false) {
                continue;
            }
        }
        match crate::csvio::row_to_profile(r) {
            Some(p) => {
                // 校验复用数据层的公共函数（与 JSON 导入同一套规则，P1-4）
                if crate::store::profile_content_valid(&p) {
                    ps.push(p);
                } else {
                    bad += 1;
                }
            }
            None => bad += 1,
        }
    }
    if ps.is_empty() {
        MessageBoxW(
            h(),
            w("没有从 CSV 解析出任何有效配置（请确认列格式：分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注）。").as_ptr(),
            w("导入 CSV").as_ptr(),
            0x30,
        );
        return;
    }
    let store = crate::ui_main::store();
    // CSV 是追加，但同样要防写保护状态把 save() 拒掉（损坏文件恢复场景）
    let _ = crate::ui_main::backup_current();
    store.unlock_for_import();
    // 重名跳过（同名同分组视为已有）
    let mut skipped = 0usize;
    let mut added = 0usize;
    for p in ps {
        let dup = store.data.profiles.iter().any(|x| x.group == p.group && x.name == p.name);
        if dup {
            skipped += 1;
        } else {
            store.data.profiles.push(p);
            added += 1;
        }
    }
    if let Err(e) = store.save() {
        MessageBoxW(h(), w(&format!("导入完成但写盘失败：{}", e)).as_ptr(), w("导入 CSV").as_ptr(), 0x10);
        crate::ui_main::on_data_imported();
        return;
    }
    crate::ui_main::on_data_imported();
    let mut msg = format!("导入完成：新增 {} 条配置。", added);
    if skipped > 0 {
        msg.push_str(&format!("\n重名跳过 {} 条。", skipped));
    }
    if bad > 0 {
        msg.push_str(&format!("\n内容非法跳过 {} 条。", bad));
    }
    msg.push_str("\n\n说明：CSV 只承载配置条目本身，导入的配置是新记录（不含原 ID、分组顺序与托盘设置）。");
    MessageBoxW(h(), w(&msg).as_ptr(), w("导入 CSV").as_ptr(), 0x40);
}

/// 导出 CSV 配置（Excel 可直接打开；列格式与 C# 版模板一致）
unsafe fn do_export_csv() {
    // CSV 是**有损投影**：丢 ID / lastUsed / 分组顺序 / 托盘设置，
    // 且 DHCP 配置的 IP 会被清空（IP 列留空 = 自动获取）。
    // 必须提前说清楚，否则用户会拿它当"完整备份"用。
    let r = MessageBoxW(
        h(),
        w("CSV 仅包含配置条目，不含 ID、分组顺序与托盘设置；DHCP 配置的 IP 会留空。\r\n\r\n完整迁移请用「导出备份…」。\r\n\r\n继续导出 CSV？")
            .as_ptr(),
        w("导出 CSV 配置").as_ptr(),
        MB_OKCANCEL | MB_ICONQUESTION,
    );
    if r != IDOK {
        return;
    }
    let path = match save_file_dialog(
        h(),
        "导出 CSV 配置（仅配置条目）",
        "CSV 文件 (*.csv)\0*.csv\0所有文件 (*.*)\0*.*",
        "配置.csv",
    ) {
        Some(p) => p,
        None => return,
    };
    let store = crate::ui_main::store();
    let count = store.data.profiles.len();
    let csv = crate::csvio::profiles_to_csv(&store.data.profiles);
    let mut bytes = vec![0xEF, 0xBB, 0xBF]; // UTF-8 BOM，Excel 不乱码
    bytes.extend_from_slice(csv.as_bytes());
    match std::fs::write(&path, bytes) {
        Ok(_) => MessageBoxW(
            h(),
            w(&format!(
                "已导出 {} 条配置到\r\n{}\r\n\r\nCSV 仅包含配置条目，不含 ID、分组顺序与托盘设置；完整迁移请用「导出备份…」。",
                count, path
            ))
            .as_ptr(),
            w("导出 CSV").as_ptr(),
            0x40,
        ),
        Err(e) => MessageBoxW(h(), w(&format!("导出失败: {}", e)).as_ptr(), w("导出 CSV").as_ptr(), 0x10),
    };
}

unsafe fn do_export() {
    let path = match save_file_dialog(
        h(),
        "导出全部配置（含所有配置项、分组、托盘设置）",
        "配置备份文件 (*.ini)\0*.ini\0所有文件 (*.*)\0*.*",
        "config.ini",
    ) {
        Some(p) => p,
        None => return,
    };
    let store = crate::ui_main::store();
    // 用数据层的规范化导出（version=1、schema_version=当前、groupOrder 双写），
    // 备份文件与磁盘上的 profiles.json 保持同一套格式
    let json = crate::store::store_data_json(&store.data).unwrap_or_default();
    let count = store.data.profiles.len();
    let content = format!(
        "[NetProfiles Backup]\r\nformat=1\r\nexported={}\r\ncount={}\r\n\r\n[Data]\r\njson={}\r\n",
        crate::ui_main::now_full(),
        count,
        json
    );
    // UTF-8 BOM
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(content.as_bytes());
    match std::fs::write(&path, bytes) {
        Ok(_) => MessageBoxW(
            h(),
            w(&format!("已导出全部配置到\r\n{}（{} 条配置）", path, count)).as_ptr(),
            w("导出配置").as_ptr(),
            0x40,
        ),
        Err(e) => MessageBoxW(h(), w(&format!("导出失败: {}", e)).as_ptr(), w("导出配置").as_ptr(), 0x10),
    };
}

/// 平铺小节标题：粗体文字 + 底部分隔线，替代旧版立体组框
unsafe fn flat_header(text: &str, x: i32, y: i32, wd: i32, bold: HFONT) {
    let t = ctl("STATIC", text, 0, x, y, wd, 20, -1);
    apply_font(t, bold);
    let _ = ctl("STATIC", "", SS_ETCHEDHORZ as u32, x, y + 22, wd, 2, -1);
}

unsafe fn build() {
    let bold = crate::util::make_bold_font();

    // ===== 顶部页签栏（全局：所有页可见） =====
    // 平铺标签：四个自绘按钮横排，选中项强调色文字 + 底部强调线
    *std::ptr::addr_of_mut!(BUILDING) = None;
    *std::ptr::addr_of_mut!(BUILD_DY) = 0;
    const TAB_W: i32 = (CW - 28) / 4;
    for (i, name) in ["常规", "托盘动作", "任务栏数据条", "灵动岛"].iter().enumerate() {
        let _ = ctl(
            "BUTTON",
            name,
            BS_PUSHBUTTON as u32 | BS_OWNERDRAW as u32 | WS_TABSTOP,
            14 + i as i32 * TAB_W,
            8,
            TAB_W,
            30,
            IDC_TAB_BASE + i as i32,
        );
    }

    // ===== 第 0 页：常规 =====
    *std::ptr::addr_of_mut!(BUILDING) = Some(0);
    *std::ptr::addr_of_mut!(BUILD_DY) = TOPBAR_H;
    flat_header("常规", 14, 8, CW - 28, bold);
    let asr = check("开机自动启动（最小化到托盘）", 14, 38, 240, IDC_AUTOSTART);
    let _ = asr;
    set_check(IDC_AUTOSTART, netinfo::is_auto_start());
    ctl("BUTTON", "导入备份…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 258, 34, 96, 28, IDC_IMPORT);
    ctl("BUTTON", "导出备份…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 358, 34, 96, 28, IDC_EXPORT);
    // CSV 导入导出（P1-13）：此前 do_import_csv / do_export_csv 是死代码，这里接到界面上。
    // CSV 是**有损投影**（丢 ID / lastUsed / 分组顺序 / 托盘设置，DHCP 的 IP 留空），
    // 完整迁移请用上面的「导入备份…/导出备份…」。
    ctl("BUTTON", "导入 CSV 配置…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 14, 68, 130, 26, IDC_IMPORT_CSV);
    ctl("BUTTON", "导出 CSV 配置…", BS_PUSHBUTTON as u32 | WS_TABSTOP, 154, 68, 130, 26, IDC_EXPORT_CSV);
    let csv_tip = ctl("STATIC", "CSV 只含配置条目，\r\n不含 ID / 分组顺序 / 托盘设置", 0, 292, 68, 170, 32, -1);
    let _ = csv_tip;

    // ===== 第 1 页：托盘动作 =====
    *std::ptr::addr_of_mut!(BUILDING) = Some(1);
    // 控件 y 沿用旧版 120px 顶栏的坐标；平铺标签后顶部只有 44px，
    // 统一上移 76px，消掉页签下方那一截空白。
    *std::ptr::addr_of_mut!(BUILD_DY) = TOPBAR_H - 120;
    // ===== 设置对象 =====
    let l = ctl("STATIC", "设置对象:", SS_RIGHT as u32, 14, 120, 70, 18, -1);
    let _ = l;
    let page = ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32, 92, 116, 230, 200, IDC_PAGE);
    SendMessageW(page, CB_ADDSTRING, 0, w("悬停（鼠标停在托盘图标上）").as_ptr() as isize);
    SendMessageW(page, CB_ADDSTRING, 0, w("左键（单击托盘图标）").as_ptr() as isize);
    SendMessageW(page, CB_ADDSTRING, 0, w("右键（单击托盘图标）").as_ptr() as isize);
    SendMessageW(page, CB_SETCURSEL, 0, 0);

    // ===== 动作内容 =====
    flat_header("动作内容", 14, 148, CW - 28, bold);
    let lc = ctl("STATIC", "显示内容:", SS_RIGHT as u32, 14, 180, 70, 18, -1);
    let _ = lc;
    let content = ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32, 92, 176, 260, 200, IDC_CONTENT);
    SendMessageW(content, CB_ADDSTRING, 0, w("配置切换（列出全部配置供应用）").as_ptr() as isize);
    SendMessageW(content, CB_ADDSTRING, 0, w("网卡详情").as_ptr() as isize);
    SendMessageW(content, CB_ADDSTRING, 0, w("快捷入口").as_ptr() as isize);

    // --- 面板1：配置切换 ---
    check("按分组展示（取消勾选则全部平铺列出）", 24, 210, 340, IDC_SW_GROUPED);
    let l1 = ctl("STATIC", "最大展示条数（0=不限）", 0, 36, 240, 150, 18, IDC_LBL_SW_MAX);
    let _ = l1;
    ctl("EDIT", "0", ES_AUTOHSCROLL as u32, 200, 236, 70, 24, IDC_SW_MAX);
    let l2 = ctl("STATIC", "每组最多条数（0=不限）", 0, 36, 268, 150, 18, IDC_LBL_SW_PER);
    let _ = l2;
    ctl("EDIT", "0", ES_AUTOHSCROLL as u32, 200, 264, 70, 24, IDC_SW_PER);
    check("显示「退出」", 36, 294, 200, IDC_SW_EXIT);

    // --- 面板2：网卡详情 ---
    check("IP 地址", 24, 210, 130, IDC_SHOW_IP);
    check("子网掩码", 24, 234, 130, IDC_SHOW_MASK);
    check("网关", 24, 258, 130, IDC_SHOW_GW);
    check("DNS", 24, 282, 130, IDC_SHOW_DNS);
    check("MAC 地址", 24, 306, 130, IDC_SHOW_MAC);
    check("显示未连接的网卡", 24, 330, 180, IDC_SHOW_DOWN);
    // WiFi 两项：单独勾选。名称人人可读；密码需要管理员权限读明文，
    // 拿不到时托盘上会显示提示而不是空白
    check("WiFi 名称", 24, 354, 130, IDC_SHOW_WIFI_NAME);
    check("WiFi 密码", 24, 378, 180, IDC_SHOW_WIFI_PWD);
    let ln = ctl("STATIC", "要显示的网卡（取消勾选则不显示）:", 0, 220, 210, 210, 18, IDC_LBL_NIC);
    let _ = ln;
    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | LVS_REPORT | WS_TABSTOP as u32,
        220,
        232 + *std::ptr::addr_of!(BUILD_DY),
        234,
        180,
        h(),
        IDC_NICLIST as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    apply_font(lv, crate::ui_main::ui_font());
    // ListView 不走 ctl()，手动登记到第 1 页
    (*std::ptr::addr_of_mut!(PAGE_CTRLS))[1].push(lv);
    let mut col: windows_sys::Win32::UI::Controls::LVCOLUMNW = zeroed();
    col.mask = (windows_sys::Win32::UI::Controls::LVCF_TEXT | windows_sys::Win32::UI::Controls::LVCF_WIDTH) as u32;
    let mut ct = w("网卡");
    col.pszText = ct.as_mut_ptr();
    col.cx = 224;
    SendMessageW(lv, LVM_INSERTCOLUMNW, 0, &col as *const _ as isize);
    SendMessageW(lv, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, (LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT) as isize);
    // 脚注（全局设置说明）
    let tip = ctl(
        "STATIC",
        "名单是全局设置：取消勾选的网卡不会出现在悬停/菜单的网卡详情里。",
        0,
        26,
        436,
        CW - 44,
        18,
        IDC_LBL_NICTIP,
    );
    let _ = tip;

    // --- 面板3：快捷入口 ---
    // 组不单设勾选框：子项全不勾选时，托盘里整组自动隐藏（见 tray.rs 的 show_tools/show_win）
    let col2 = 24 + 214 + 10;
    let mut y = 206;
    // 装饰控件固定 5 个：分隔线 3 条 + 组标题 2 个（ID 必须随面板一起显隐）
    let decor_sep = |yy: i32, id: i32| {
        ctl("STATIC", "", SS_ETCHEDHORZ as u32, 24, yy, CW - 48, 1, id);
    };
    let decor_group = |yy: i32, text: &str, id: i32| {
        let l = ctl("STATIC", text, 0, 24, yy, 240, 18, id);
        apply_font(l, bold);
    };
    check("打开主界面", 24, y, 210, IDC_MENU_BASE);
    y += 30;
    decor_sep(y, IDC_MENU_DECOR);
    y += 10;
    decor_group(y, "快捷工具", IDC_MENU_DECOR + 1);
    y += 24;
    check("多 Ping", 24, y, 210, IDC_MENU_BASE + 1);
    check("掩码计算", col2, y, 210, IDC_MENU_BASE + 2);
    y += 26;
    check("端口扫描", 24, y, 210, IDC_MENU_BASE + 3);
    check("摄像头发现", col2, y, 210, IDC_MENU_BASE + 4);
    y += 26;
    check("现场找 IP", 24, y, 210, IDC_MENU_BASE + 5);
    y += 30;
    decor_sep(y, IDC_MENU_DECOR + 2);
    y += 10;
    decor_group(y, "Windows 位置", IDC_MENU_DECOR + 3);
    y += 24;
    check("网络连接", 24, y, 210, IDC_MENU_BASE + 6);
    check("网络和共享中心", col2, y, 210, IDC_MENU_BASE + 7);
    y += 26;
    check("控制面板", 24, y, 210, IDC_MENU_BASE + 8);
    check("设备管理器", col2, y, 210, IDC_MENU_BASE + 9);
    y += 30;
    decor_sep(y, IDC_MENU_DECOR + 4);
    y += 10;
    // 「网络状态摘要」已删除：网卡状态请用「网卡详情」显示内容（含 IP/掩码/网关/DNS/MAC）
    check("关于", 24, y, 210, IDC_MENU_BASE + 10);
    check("退出", col2, y, 210, IDC_MENU_BASE + 11);

    // ===== 第 2 页：任务栏数据条（TrafficMonitor 核心能力 Rust 重写） =====
    *std::ptr::addr_of_mut!(BUILDING) = Some(2);
    // 必须显式重置：上一页用的是 TOPBAR_H - 120，不重置会让本页控件上移 76px 压住页签栏
    *std::ptr::addr_of_mut!(BUILD_DY) = TOPBAR_H;
    flat_header("任务栏数据条", 14, 8, CW - 28, bold);
    check("启用任务栏数据条", 14, 38, 300, IDC_FL_ON);
    check("双行显示（第一行网速，第二行其余指标）", 14, 64, 400, IDC_FL_DOUBLE);
    flat_header("显示项", 14, 96, CW - 28, bold);
    check("网速", 14, 122, 120, IDC_FL_NET);
    check("CPU", 154, 122, 120, IDC_FL_CPU);
    check("内存", 294, 122, 120, IDC_FL_MEM);
    check("GPU", 14, 148, 120, IDC_FL_GPU);
    check("磁盘", 154, 148, 120, IDC_FL_DISK);
    check("电池", 294, 148, 120, IDC_FL_BATTERY);
    let lf = ctl("STATIC", "字号（10-20）", 0, 14, 184, 90, 18, -1);
    let _ = lf;
    ctl("EDIT", "13", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 110, 180, 60, 24, IDC_FL_FONT);
    check("透明背景（只显示文字）", 184, 180, 240, IDC_FL_TRANSPARENT);

    flat_header("显示形态（滚轮 = 音量，中键 = 静音，右键 = 隐藏）", 14, 212, CW - 28, bold);
    ctl("BUTTON", "任务栏内嵌", BS_AUTORADIOBUTTON as u32 | WS_GROUP as u32 | WS_TABSTOP as u32, 14, 234, 160, 26, IDC_FL_MODE_BASE);
    ctl("BUTTON", "独立悬浮窗（可拖动）", BS_AUTORADIOBUTTON as u32 | WS_TABSTOP as u32, 184, 234, 210, 26, IDC_FL_MODE_BASE + 1);

    flat_header("配色", 14, 270, CW - 28, bold);
    for (i, name) in ["深色", "浅色", "蓝色"].iter().enumerate() {
        let group = if i == 0 { WS_GROUP as u32 } else { 0 };
        ctl("BUTTON", name, BS_AUTORADIOBUTTON as u32 | group | WS_TABSTOP as u32, 14 + i as i32 * 154, 292, 144, 26, IDC_FL_PAL_BASE + i as i32);
    }

    flat_header("左键点击", 14, 328, CW - 28, bold);
    for (i, name) in ["无", "网络详情", "历史流量", "设置"].iter().enumerate() {
        let group = if i == 0 { WS_GROUP as u32 } else { 0 };
        ctl("BUTTON", name, BS_AUTORADIOBUTTON as u32 | group | WS_TABSTOP as u32, 14 + i as i32 * 115, 350, 107, 26, IDC_FL_ACT_BASE + i as i32);
    }

    flat_header("统计网卡（自动 = 合计所有已连接网卡）", 14, 386, CW - 28, bold);
    ctl("BUTTON", "自动", BS_PUSHBUTTON as u32 | WS_TABSTOP as u32, CW - 14 - 90, 384, 90, 26, IDC_FL_NIC_AUTO);
    ctl("LISTBOX", "", LBS_NOTIFY as u32 | WS_VSCROLL as u32 | WS_BORDER as u32 | WS_TABSTOP as u32, 14, 418, CW - 28, 88, IDC_FL_NIC_LIST);

    let fc = crate::float::cfg_now();
    set_check(IDC_FL_ON, crate::float::enabled());
    set_check(IDC_FL_DOUBLE, fc.double);
    set_check(IDC_FL_NET, fc.show_net);
    set_check(IDC_FL_CPU, fc.show_cpu);
    set_check(IDC_FL_MEM, fc.show_mem);
    set_check(IDC_FL_GPU, fc.show_gpu);
    set_check(IDC_FL_DISK, fc.show_disk);
    set_check(IDC_FL_BATTERY, fc.show_battery);
    set_check(IDC_FL_TRANSPARENT, fc.transparent);
    set_text(GetDlgItem(h(), IDC_FL_FONT), &fc.font_px.to_string());
    for i in 0..2 { set_check(IDC_FL_MODE_BASE + i, fc.mode == i); }
    for i in 0..3 { set_check(IDC_FL_PAL_BASE + i, fc.palette == i); }
    for i in 0..4 { set_check(IDC_FL_ACT_BASE + i, fc.left_action == i); }
    // 回填网卡列表
    let lb = GetDlgItem(h(), IDC_FL_NIC_LIST);
    let cur_nic = crate::store::Store::load().s_str("float.nic", "auto");
    let mut sel = -1isize;
    for a in crate::tm::adapters().iter() {
        let label = format!("{}  ({})", a.name, if a.oper_up { "已连接" } else { "未连接" });
        let pos = SendMessageW(lb, LB_ADDSTRING as u32, 0, w(&label).as_ptr() as LPARAM);
        if a.name == cur_nic || a.index.to_string() == cur_nic {
            sel = pos;
        }
    }
    if sel >= 0 {
        SendMessageW(lb, LB_SETCURSEL as u32, sel as WPARAM, 0);
    }

    // ===== 第 3 页：灵动岛（内置 notchi 源码，全部在本页平铺设置） =====
    *std::ptr::addr_of_mut!(BUILDING) = Some(3);
    *std::ptr::addr_of_mut!(BUILD_DY) = TOPBAR_H;
    flat_header("灵动岛", 14, 8, CW - 28, bold);
    check("启用灵动岛（屏幕正上方）", 14, 36, 300, IDC_IS_ON);
    flat_header("显示与交互", 14, 66, CW - 28, bold);
    check("全屏应用时隐藏", 14, 92, 210, IDC_IS_FS);
    check("截图 / 录屏时隐藏", 240, 92, 220, IDC_IS_CAPTURE);
    check("播放时显示音乐胶囊", 14, 118, 210, IDC_IS_PILL);
    check("展开时显示歌词", 240, 118, 220, IDC_IS_LYRICS);
    check("在线搜索歌词", 14, 144, 210, IDC_IS_LYRICS_ONLINE);
    check("显示均衡器", 240, 144, 220, IDC_IS_EQ);
    check("系统通知提醒", 14, 170, 210, IDC_IS_NOTICE_PUSH);
    check("微信消息提醒", 240, 170, 220, IDC_IS_NOTICE_WECHAT);
    check("外设电量", 14, 196, 210, IDC_IS_DEVICES);
    check("关闭态显示日期", 240, 196, 220, IDC_IS_DATE);
    flat_header("细节", 14, 226, CW - 28, bold);
    let ls = ctl("STATIC", "通知停留秒数（2-30）", 0, 14, 254, 150, 18, -1);
    let _ = ls;
    ctl("EDIT", "6", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 168, 250, 60, 24, IDC_IS_STAY);
    let lsc = ctl("STATIC", "大小百分比（80-160）", 0, 248, 254, 150, 18, -1);
    let _ = lsc;
    ctl("EDIT", "100", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 402, 250, 60, 24, IDC_IS_SCALE);
    let tipi = ctl(
        "STATIC",
        "采用 notchi 原版源码（MIT）：专辑封面 / 播放控制 / 番茄钟 / 喝水提醒 /\r\n剪贴板 / 文件架等能力全部内置，保存后立即生效，无需重启。",
        0,
        14,
        290,
        CW - 28,
        42,
        -1,
    );
    let _ = tipi;
    let ic = crate::island::cfg_now();
    set_check(IDC_IS_ON, ic.enabled);
    set_check(IDC_IS_FS, ic.hide_fullscreen);
    set_check(IDC_IS_CAPTURE, ic.hide_in_capture);
    set_check(IDC_IS_PILL, ic.media_pill);
    set_check(IDC_IS_LYRICS, ic.lyrics_mode);
    set_check(IDC_IS_LYRICS_ONLINE, ic.lyrics_online);
    set_check(IDC_IS_EQ, ic.equalizer);
    set_check(IDC_IS_NOTICE_PUSH, ic.notice_push);
    set_check(IDC_IS_NOTICE_WECHAT, ic.notice_wechat);
    set_check(IDC_IS_DEVICES, ic.devices);
    set_check(IDC_IS_DATE, ic.clock_date);
    set_text(GetDlgItem(h(), IDC_IS_STAY), &ic.notice_secs.to_string());
    set_text(GetDlgItem(h(), IDC_IS_SCALE), &ic.scale.to_string());

    // ===== 底部按钮（主按钮靠右，owner-draw 实心蓝底） =====
    *std::ptr::addr_of_mut!(BUILDING) = None;
    *std::ptr::addr_of_mut!(BUILD_DY) = 0;
    let save_btn = ctl(
        "BUTTON",
        "保存",
        BS_PUSHBUTTON as u32 | WS_TABSTOP | BS_OWNERDRAW as u32,
        CW - 14 - 110,
        CH - 44,
        110,
        32,
        IDC_SAVE,
    );
    apply_font(save_btn, crate::util::make_bold_font());
    ctl("BUTTON", "取消", BS_PUSHBUTTON as u32 | WS_TABSTOP, CW - 14 - 110 - 10 - 84, CH - 44, 84, 32, IDC_CANCEL);

    // 顺序要紧：load_page_controls() 末尾会 show_panels()，把第 1 页的控件
    // 重新显示出来；必须先填值、再由 show_top(0) 把第 1 页整页藏掉。
    load_page_controls();
    show_top(0);
}

/// 切顶层页签：整页显隐（控件不重建，用户未保存的改动不会丢）。
unsafe fn show_top(p: usize) {
    *std::ptr::addr_of_mut!(TOP) = p;
    for i in 0..TOP_PAGES {
        let show = i == p;
        for &hw in (*std::ptr::addr_of!(PAGE_CTRLS))[i].iter() {
            ShowWindow(hw, if show { SW_SHOW } else { SW_HIDE });
        }
    }
    if p == 1 {
        // 托盘动作页内部还要按"显示内容"切三个面板
        show_panels((*std::ptr::addr_of!(CONTENT))[1] as usize);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = (wp >> 16) as i32;
            match id {
                // 页签按钮：点哪个切哪页
                _ if (IDC_TAB_BASE..IDC_TAB_BASE + TOP_PAGES as i32).contains(&id) => {
                    show_top((id - IDC_TAB_BASE) as usize);
                    // 立刻重画四个页签（选中态跟着走）
                    for i in 0..TOP_PAGES as i32 {
                        let hb = GetDlgItem(hwnd, IDC_TAB_BASE + i);
                        if !hb.is_null() {
                            InvalidateRect(hb, null(), 0);
                        }
                    }
                }
                IDC_PAGE => {
                    if code == CBN_SELCHANGE as i32 {
                        collect();
                        let p = SendMessageW(GetDlgItem(hwnd, IDC_PAGE), CB_GETCURSEL, 0, 0) as usize;
                        PAGE = p.min(2);
                        load_page_controls();
                    }
                }
                IDC_CONTENT => {
                    if code == CBN_SELCHANGE as i32 && !LOADING {
                        let c = SendMessageW(GetDlgItem(hwnd, IDC_CONTENT), CB_GETCURSEL, 0, 0) as i64;
                        CONTENT[PAGE] = c;
                        show_panels(c as usize);
                    }
                }
                IDC_SAVE => save(),
                IDC_CANCEL | IDCLOSE => {
                    DestroyWindow(hwnd);
                }
                IDC_FL_NIC_AUTO => {
                    // 点「自动」= 清空网卡列表选中
                    SendMessageW(GetDlgItem(hwnd, IDC_FL_NIC_LIST), LB_SETCURSEL as u32, (-1isize) as WPARAM, 0);
                }
                IDC_IMPORT => do_import(),
                IDC_EXPORT => do_export(),
                IDC_IMPORT_CSV => do_import_csv(),
                IDC_EXPORT_CSV => do_export_csv(),
                _ => {}
            }
            0
        }
        WM_DRAWITEM => {
            let dis = lp as *const crate::theme::DRAWITEMSTRUCT;
            let id = unsafe { (*dis).CtlID } as i32;
            if id == IDC_SAVE {
                unsafe { crate::theme::draw_primary_button(dis) };
                1
            } else if (IDC_TAB_BASE..IDC_TAB_BASE + TOP_PAGES as i32).contains(&id) {
                let selected = (id - IDC_TAB_BASE) as usize == *std::ptr::addr_of!(TOP);
                unsafe { crate::theme::draw_tab(dis, selected) };
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_CTLCOLORSTATIC => {
            use windows_sys::Win32::Graphics::Gdi::{SetBkMode, SetTextColor, HDC, TRANSPARENT};
            let hdc = wp as HDC;
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, crate::theme::CLR_TEXT);
            crate::theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_NCDESTROY => {
            HWND = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
