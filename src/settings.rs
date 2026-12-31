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
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, InvalidateRect, HGDIOBJ};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_DPICHANGED: u32 = 0x02E0;
const CW: i32 = 480; // 客户区宽
const CH: i32 = 680; // 任务栏数据条页新增「文字颜色」区，底部按钮随 CH 下移
/// 常规页「界面缩放」下拉（18 不与各页控件 ID 冲突）
const IDC_DISPLAY_SCALE: i32 = 18;
const SCALE_OPTIONS: [(&str, &str); 8] = [
    ("自动（跟随系统）", "auto"),
    ("100%", "100"),
    ("125%", "125"),
    ("150%", "150"),
    ("175%", "175"),
    ("200%", "200"),
    ("225%", "225"),
    ("250%", "250"),
];

/// 设置窗专用缩放 DPI：一般跟随全局，但受屏幕工作区尺寸限制，
/// 避免 175% 下 680×1.75=1190 高的窗口超出小屏导致「保存/取消」被裁掉。
static mut SCALE_DPI: u32 = 96;

unsafe fn sc(px: i32) -> i32 {
    crate::dpi::scale_with(px, SCALE_DPI)
}

unsafe fn calc_scale_dpi() -> u32 {
    let base = crate::dpi::current();
    // SPI_GETWORKAREA(0x0030)：GetSystemMetrics(SM_CXWORKAREA) 在部分环境返回 0
    let mut wr: RECT = zeroed();
    let ok = SystemParametersInfoW(0x0030, 0, &mut wr as *mut RECT as *mut c_void, 0);
    let (work_w, work_h) = if ok != 0 && wr.right > wr.left && wr.bottom > wr.top {
        ((wr.right - wr.left) as u32, (wr.bottom - wr.top) as u32)
    } else {
        (GetSystemMetrics(0) as u32, GetSystemMetrics(1) as u32)
    };
    let max_h = work_h.saturating_sub(40) * 96 / CH as u32;
    let max_w = work_w.saturating_sub(16) * 96 / CW as u32;
    base.min(max_h).min(max_w).max(96)
}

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
/// 任务栏数据条自定义颜色：160..=163 自绘色块（名称/数值/↑/↓），164 恢复预设
const IDC_FL_COLOR_BASE: i32 = 160;
const IDC_FL_COLOR_RESET: i32 = 164;
/// 双行布局下拉
const IDC_FL_LAYOUT: i32 = 170;
// 灵动岛：二级平铺子页签（200..=206），与顶层 140..=143、控件 300.. 互不冲突
const IDC_IS_SUB_BASE: i32 = 200;
const IS_SUB_PAGES: usize = 8;
/// 灵动岛启用开关（唯一落在 profiles.json 的灵动岛键）
const IDC_IS_ON: i32 = 80;
/// 页面顺序列表 / 上移 / 下移
const IDC_IS_ORDER: i32 = 300;
const IDC_IS_ORDER_UP: i32 = 301;
const IDC_IS_ORDER_DOWN: i32 = 302;
/// 关于页：打开数据目录 / 日志 / 许可证
const IDC_IS_OPEN_DIR: i32 = 303;
const IDC_IS_OPEN_LOG: i32 = 304;
const IDC_IS_OPEN_CFG: i32 = 305;
/// 灵动岛所有设置控件的起始 ID（含上面 300..305，之后按 BUILD_IS_ID 递增）
const IDC_IS_BASE: i32 = 306;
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

// ===== 任务栏数据条：自定义文字颜色 =====
/// 设置窗里的取色结果：None = 跟随配色方案
static mut FL_COLORS: crate::float::Colors = [None; 4];
/// 系统取色器的 16 格自定义色板（ChooseColorW 要求调用方持有）
static mut CUST_COLORS: [u32; 16] = [0; 16];

#[repr(C)]
struct ChooseColorDlg {
    l_struct_size: u32,
    hwnd_owner: *mut c_void,
    h_instance: *mut c_void,
    rgb_result: u32,
    lp_cust_colors: *mut u32,
    flags: u32,
    l_cust_data: isize,
    lpfn_hook: *mut c_void,
    lp_template_name: *const u16,
}

#[link(name = "comdlg32")]
extern "system" {
    fn ChooseColorW(cc: *mut ChooseColorDlg) -> i32;
}

/// 弹出系统取色器；取消返回 None。CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR
unsafe fn pick_color(owner: HWND, cur: u32) -> Option<u32> {
    let mut cc: ChooseColorDlg = zeroed();
    cc.l_struct_size = std::mem::size_of::<ChooseColorDlg>() as u32;
    cc.hwnd_owner = owner;
    cc.rgb_result = cur;
    cc.lp_cust_colors = (*std::ptr::addr_of_mut!(CUST_COLORS)).as_mut_ptr();
    cc.flags = 0x1 | 0x2 | 0x100;
    if ChooseColorW(&mut cc) != 0 { Some(cc.rgb_result) } else { None }
}

/// 色块按钮自绘：左边一块实际颜色，右边写名称 + 当前色值/「跟随预设」
unsafe fn draw_color_swatch(dis: *const windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT, idx: usize) {
    use windows_sys::Win32::Graphics::Gdi::{
        CreateSolidBrush, DeleteObject, DrawTextW, FillRect, SetBkMode, DT_LEFT, DT_SINGLELINE,
        DT_VCENTER, TRANSPARENT,
    };
    let d = &*dis;
    let pal = (0..3).find(|&i| get_check(IDC_FL_PAL_BASE + i)).unwrap_or(0) as i32;
    let defaults = crate::float::color_defaults(pal);
    let color = (*std::ptr::addr_of!(FL_COLORS))[idx].unwrap_or(defaults[idx]);
    let custom = (*std::ptr::addr_of!(FL_COLORS))[idx].is_some();
    let name = ["名称", "数值", "↑上传", "↓下载"][idx];
    // 按钮只有 88px 宽，写不下完整 hex：色块本身即颜色，自定义用 * 标记
    let text = if custom { format!("{} *", name) } else { name.to_string() };

    let bg: windows_sys::Win32::Graphics::Gdi::HBRUSH = CreateSolidBrush(crate::theme::CLR_BG);
    FillRect(d.hDC, &d.rcItem, bg);
    DeleteObject(bg as _);
    // 色块外框 + 内填
    let frame = RECT {
        left: d.rcItem.left + 4,
        top: d.rcItem.top + 5,
        right: d.rcItem.left + 22,
        bottom: d.rcItem.bottom - 5,
    };
    let fb = CreateSolidBrush(crate::theme::CLR_SUBTEXT);
    FillRect(d.hDC, &frame, fb);
    DeleteObject(fb as _);
    let inner = RECT { left: frame.left + 1, top: frame.top + 1, right: frame.right - 1, bottom: frame.bottom - 1 };
    let cb = CreateSolidBrush(color);
    FillRect(d.hDC, &inner, cb);
    DeleteObject(cb as _);

    SetBkMode(d.hDC, TRANSPARENT as i32);
    windows_sys::Win32::Graphics::Gdi::SetTextColor(d.hDC, crate::theme::CLR_TEXT);
    let mut rc = RECT { left: frame.right + 5, top: d.rcItem.top, right: d.rcItem.right, bottom: d.rcItem.bottom };
    let ws = w(&text);
    DrawTextW(d.hDC, ws.as_ptr(), ws.len() as i32, &mut rc, DT_SINGLELINE | DT_LEFT | DT_VCENTER);
}

// ===== 灵动岛完整设置（原版 settings.json 全字段，7 个平铺子页） =====
/// 当前灵动岛子页
static mut IS_SUB: usize = 0;
/// 每个子页的控件清单（顶层第 3 页显隐之外，再按子页切显隐）
static mut IS_SUB_CTRLS: [Vec<HWND>; IS_SUB_PAGES] = [
    Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(),
];
/// 正在往哪个灵动岛子页登记控件；None = 子页签栏本身（所有子页都可见）
static mut BUILDING_SUB: Option<usize> = None;
/// 控件 ID 自动分配器
static mut BUILD_IS_ID: i32 = IDC_IS_BASE;
/// 打开设置窗时读到的原版完整配置
static mut IS_CFG: Option<serde_json::Value> = None;
/// 控件 ID → settings.json 字段路径
static mut IS_FIELDS: Vec<(i32, Field)> = Vec::new();
/// 页面顺序（LISTBOX 内容，保存时写 pages.order）
static mut IS_ORDER: Vec<String> = Vec::new();

#[derive(Clone, Copy)]
enum Field {
    /// 复选框 → bool
    Bool(&'static str),
    /// 整数输入框 → 上下限内整数
    Int(&'static str, i64, i64),
    /// 小数输入框 → 上下限内浮点
    Float(&'static str, f64, f64),
    /// 文本输入框 → string
    Str(&'static str),
    /// 逗号分隔文本 → string 数组
    StrList(&'static str),
    /// 下拉框 → 枚举字符串（字段路径 / serde 值 / 界面中文标签）
    Enum(&'static str, &'static [&'static str], &'static [&'static str]),
    /// 百分比输入框（80..160）→ /100.0 的浮点
    Percent(&'static str, i32, i32),
    /// 语言下拉：选「跟随系统」时 language_chosen=false
    Language,
    /// 勾选时写 "Primary"（不勾选则保持原值）
    PrimaryIfTrue(&'static str),
}

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(HWND) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

/// 灵动岛设置按钮入口：打开 NetProfiles 设置窗口并直接切到「灵动岛」页。
/// 不再弹出 Notchi 自己的独立设置窗口。
pub fn show_island_tab(parent: HWND) {
    show(parent);
    debug_select_top(3);
}

/// 调试用：直接切到指定显示内容页（0 配置切换 / 1 网卡详情 / 2 快捷入口），供截图核对版式
/// 调试用：直接切到指定顶层页 / 灵动岛子页（配合 /settings /settop= /setsub= 截图核对版式）
pub fn debug_select_top(p: usize) {
    unsafe {
        show_top(p.min(TOP_PAGES - 1));
        for i in 0..TOP_PAGES as i32 {
            let hb = GetDlgItem(h(), IDC_TAB_BASE + i);
            if !hb.is_null() {
                InvalidateRect(hb, null(), 0);
            }
        }
    }
}

pub fn debug_select_island_sub(p: usize) {
    unsafe { show_island_sub(p.min(IS_SUB_PAGES - 1)) };
}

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
        SCALE_DPI = calc_scale_dpi();
        PAGE = 0;
        TOP = 0;
        BUILDING = None;
        BUILD_DY = 0;
        for v in (*std::ptr::addr_of_mut!(PAGE_CTRLS)).iter_mut() {
            v.clear();
        }
        for v in (*std::ptr::addr_of_mut!(IS_SUB_CTRLS)).iter_mut() {
            v.clear();
        }
        IS_SUB = 0;
        IS_CFG = None;
        IS_FIELDS = Vec::new();
        IS_ORDER = Vec::new();
        BUILDING_SUB = None;
        BUILD_IS_ID = IDC_IS_BASE;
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
        wrc.right = sc(CW);
        wrc.bottom = sc(CH);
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
    let by = y + *std::ptr::addr_of!(BUILD_DY);
    let h = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        sc(x),
        sc(by),
        sc(wd),
        sc(ht),
        h(),
        id as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    crate::dpi::register_with_dpi(h, x, by, wd, ht, SCALE_DPI);
    apply_font(h, crate::ui_main::ui_font());
    // 按页登记，换页时整页切显隐
    if let Some(p) = *std::ptr::addr_of!(BUILDING) {
        (*std::ptr::addr_of_mut!(PAGE_CTRLS))[p].push(h);
        // 灵动岛页再按二级子页登记（子页签栏本身 BUILDING_SUB=None，始终可见）
        if p == 3 {
            if let Some(s) = *std::ptr::addr_of!(BUILDING_SUB) {
                (*std::ptr::addr_of_mut!(IS_SUB_CTRLS))[s].push(h);
            }
        }
    }
    h
}

unsafe fn check(text: &str, x: i32, y: i32, wd: i32, id: i32) -> HWND {
    ctl("BUTTON", text, BS_AUTOCHECKBOX as u32 | WS_TABSTOP, x, y, wd, 22, id)
}

// ===== 灵动岛设置：按字段路径读写原版 settings.json =====
fn is_get<'a>(v: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut cur = v;
    for seg in path.split('.') {
        cur = cur.get(seg)?;
    }
    Some(cur)
}

fn is_bool(path: &str, d: bool) -> bool {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path).and_then(|x| x.as_bool()).unwrap_or(d),
            None => d,
        }
    }
}

fn is_i64(path: &str, d: i64) -> i64 {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path).and_then(|x| x.as_i64()).unwrap_or(d),
            None => d,
        }
    }
}

fn is_f64(path: &str, d: f64) -> f64 {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path).and_then(|x| x.as_f64()).unwrap_or(d),
            None => d,
        }
    }
}

fn is_str(path: &str, d: &str) -> String {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path).and_then(|x| x.as_str()).unwrap_or(d).to_string(),
            None => d.to_string(),
        }
    }
}

fn is_primary(path: &str) -> bool {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path).and_then(|x| x.as_str()).map_or(true, |s| s == "Primary"),
            None => true,
        }
    }
}

fn is_list(path: &str) -> Vec<String> {
    unsafe {
        match &*std::ptr::addr_of!(IS_CFG) {
            Some(v) => is_get(v, path)
                .and_then(|x| x.as_array())
                .map(|a| a.iter().filter_map(|s| s.as_str().map(|t| t.to_string())).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        }
    }
}

/// 在补丁里按 "a.b.c" 路径建立嵌套对象并写值
fn patch_set(patch: &mut serde_json::Value, path: &str, val: serde_json::Value) {
    let segs: Vec<&str> = path.split('.').collect();
    let mut cur = patch;
    for seg in &segs[..segs.len() - 1] {
        let obj = cur.as_object_mut().expect("patch must be object");
        cur = obj.entry(*seg).or_insert_with(|| serde_json::json!({}));
        if !cur.is_object() {
            *cur = serde_json::json!({});
        }
    }
    if let Some(obj) = cur.as_object_mut() {
        obj.insert(segs[segs.len() - 1].to_string(), val);
    }
}

unsafe fn next_is_id() -> i32 {
    let id = *std::ptr::addr_of!(BUILD_IS_ID);
    *std::ptr::addr_of_mut!(BUILD_IS_ID) = id + 1;
    id
}

/// 登记一个灵动岛设置控件：创建 + 从 IS_CFG 回填 + 记录字段路径
unsafe fn field_ctl(class: &str, text: &str, style: u32, x: i32, y: i32, wd: i32, ht: i32, field: Field) -> HWND {
    let id = next_is_id();
    let hw = ctl(class, text, style, x, y, wd, ht, id);
    match field {
        Field::Bool(p) => set_check(id, is_bool(p, false)),
        Field::Int(p, _, _) => set_text(hw, &is_i64(p, 0).to_string()),
        Field::Float(p, _, _) => set_text(hw, &format!("{:.3}", is_f64(p, 0.0))),
        Field::Str(p) => set_text(hw, &is_str(p, "")),
        Field::StrList(p) => set_text(hw, &is_list(p).join(", ")),
        Field::Percent(p, _, _) => set_text(hw, &((is_f64(p, 1.0) * 100.0).round() as i64).to_string()),
        Field::Enum(p, vals, labels) => {
            for &o in labels {
                SendMessageW(hw, CB_ADDSTRING, 0, w(o).as_ptr() as isize);
            }
            let cur = is_str(p, vals.first().copied().unwrap_or(""));
            let sel = vals.iter().position(|&o| o == cur).unwrap_or(0);
            SendMessageW(hw, CB_SETCURSEL, sel, 0);
        }
        Field::Language => {
            for o in ["跟随系统", "English", "Español", "中文"] {
                SendMessageW(hw, CB_ADDSTRING, 0, w(o).as_ptr() as isize);
            }
            let chosen = is_bool("language_chosen", true);
            let sel = if !chosen {
                0
            } else {
                match is_str("language", "Zh").as_str() {
                    "En" => 1,
                    "Es" => 2,
                    _ => 3,
                }
            };
            SendMessageW(hw, CB_SETCURSEL, sel, 0);
        }
        Field::PrimaryIfTrue(p) => set_check(id, is_primary(p)),
    }
    (*std::ptr::addr_of_mut!(IS_FIELDS)).push((id, field));
    hw
}

/// 复选框快捷构造（自动分配 ID + 字段登记）
unsafe fn f_check(text: &str, x: i32, y: i32, wd: i32, path: &'static str) -> HWND {
    field_ctl("BUTTON", text, BS_AUTOCHECKBOX as u32 | WS_TABSTOP, x, y, wd, 22, Field::Bool(path))
}

/// 数字/文本输入框 + 左侧标签
unsafe fn f_edit(label: &str, lx: i32, y: i32, lw: i32, ex: i32, ew: i32, field: Field) -> HWND {
    let _ = ctl("STATIC", label, 0, lx, y + 3, lw, 18, -1);
    field_ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, ex, y, ew, 24, field)
    // 注：field_ctl 的第 2 个参数是初始文本，填值在回填分支里统一做
}

/// 下拉框 + 左侧标签
unsafe fn f_combo(
    label: &str,
    lx: i32,
    y: i32,
    lw: i32,
    ex: i32,
    ew: i32,
    vals: &'static [&'static str],
    labels: &'static [&'static str],
    path: &'static str,
) -> HWND {
    let _ = ctl("STATIC", label, 0, lx, y + 3, lw, 18, -1);
    field_ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, ex, y, ew, 200, Field::Enum(path, vals, labels))
}

/// 收集灵动岛所有控件的值，生成递归补丁
unsafe fn collect_island_patch() -> serde_json::Value {
    let mut patch = serde_json::json!({});
    let fields = (*std::ptr::addr_of!(IS_FIELDS)).clone();
    for (id, f) in fields {
        let hw = GetDlgItem(h(), id);
        match f {
            Field::Bool(p) => patch_set(&mut patch, p, serde_json::json!(get_check(id))),
            Field::Int(p, lo, hi) => {
                let v = get_text(hw).trim().parse::<i64>().unwrap_or(lo).clamp(lo, hi);
                patch_set(&mut patch, p, serde_json::json!(v));
            }
            Field::Float(p, lo, hi) => {
                let v = get_text(hw).trim().parse::<f64>().unwrap_or(lo).clamp(lo, hi);
                patch_set(&mut patch, p, serde_json::json!(v));
            }
            Field::Str(p) => patch_set(&mut patch, p, serde_json::json!(get_text(hw))),
            Field::StrList(p) => {
                let arr: Vec<String> = get_text(hw)
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                patch_set(&mut patch, p, serde_json::json!(arr));
            }
            Field::Enum(p, vals, _) => {
                let i = SendMessageW(hw, CB_GETCURSEL, 0, 0);
                let s = if i < 0 { vals.first().copied().unwrap_or("") } else { vals.get(i as usize).copied().unwrap_or("") };
                patch_set(&mut patch, p, serde_json::json!(s));
            }
            Field::Percent(p, lo, hi) => {
                let v = get_text(hw).trim().parse::<i32>().unwrap_or(100).clamp(lo, hi);
                patch_set(&mut patch, p, serde_json::json!(v as f64 / 100.0));
            }
            Field::Language => {
                let i = SendMessageW(hw, CB_GETCURSEL, 0, 0);
                let (chosen, lang) = match i {
                    0 => (false, "Zh"),
                    1 => (true, "En"),
                    2 => (true, "Es"),
                    _ => (true, "Zh"),
                };
                patch_set(&mut patch, "language_chosen", serde_json::json!(chosen));
                patch_set(&mut patch, "language", serde_json::json!(lang));
            }
            Field::PrimaryIfTrue(p) => {
                if get_check(id) {
                    patch_set(&mut patch, p, serde_json::json!("Primary"));
                }
            }
        }
    }
    // 页面顺序（上移/下移按钮直接改 IS_ORDER）
    patch_set(&mut patch, "pages.order", serde_json::json!(*std::ptr::addr_of!(IS_ORDER)));
    patch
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
    store.s_set_int(
        "float.double.layout",
        SendMessageW(GetDlgItem(h(), IDC_FL_LAYOUT), CB_GETCURSEL, 0, 0).clamp(0, 1) as i64,
    );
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
    // 4 个自定义文字颜色：空串 = 跟随配色方案（"恢复预设"清空）
    for i in 0..4 {
        let s = FL_COLORS[i].map(crate::float::color_hex).unwrap_or_default();
        store.s_set_str(crate::float::COLOR_KEYS[i], &s);
    }
    // 灵动岛：开关键在 profiles.json，其余全部字段生成补丁下发到同进程内置 notchi
    let island_patch = collect_island_patch();
    store.s_set_bool("island.enabled", get_check(IDC_IS_ON));
    let sel = SendMessageW(GetDlgItem(h(), IDC_DISPLAY_SCALE), CB_GETCURSEL, 0, 0);
    let scale_key = SCALE_OPTIONS.get(sel as usize).map(|(_, k)| *k).unwrap_or("auto");
    store.s_set_str("settings.displayScale", scale_key);
    if let Err(e) = store.save() {
        MessageBoxW(h(), w(&e).as_ptr(), w("保存失败").as_ptr(), 0x10);
        return;
    }
    crate::island::apply_patch(&island_patch);
    // 界面缩放：保存后即时重排主窗/设置窗/工具窗，无需重启
    let old_dpi = crate::dpi::current();
    let new_dpi = crate::dpi::scale_from_store(crate::dpi::system_dpi());
    if new_dpi != old_dpi {
        crate::dpi::set(new_dpi);
        let wp = (((old_dpi & 0xFFFF) << 16) | (new_dpi & 0xFFFF)) as usize;
        PostMessageW(crate::ui_main::main_hwnd(), WM_DPICHANGED, wp, 0);
        PostMessageW(h(), WM_DPICHANGED, wp, 0);
        crate::dpi::relayout();
    }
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
    // 界面缩放：高分屏（如 4K 175%）字体过小时，用户可手动指定更大比例
    let slbl = ctl("STATIC", "界面缩放:", SS_RIGHT as u32, 14, 112, 70, 22, -1);
    let _ = slbl;
    let scl = ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, 92, 110, 130, 220, IDC_DISPLAY_SCALE);
    for (label, _) in SCALE_OPTIONS {
        SendMessageW(scl, CB_ADDSTRING, 0, w(label).as_ptr() as isize);
    }
    let cur_scale = crate::store::Store::load().s_str("settings.displayScale", "auto");
    let sel = SCALE_OPTIONS.iter().position(|(_, k)| *k == cur_scale).unwrap_or(0);
    SendMessageW(scl, CB_SETCURSEL, sel as usize, 0);
    let stip = ctl(
        "STATIC",
        "自动=跟随系统缩放；高分屏字小时可手动选更大比例（保存后立即生效）",
        0,
        236,
        114,
        CW - 250,
        32,
        -1,
    );
    let _ = stip;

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
    let lv_y = 232 + *std::ptr::addr_of!(BUILD_DY);
    let lv = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("SysListView32").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | LVS_REPORT | WS_TABSTOP as u32,
        sc(220),
        sc(lv_y),
        sc(234),
        sc(180),
        h(),
        IDC_NICLIST as *mut c_void,
        GetModuleHandleW(null()),
        null() as *const c_void,
    );
    crate::dpi::register_with_dpi(lv, 220, lv_y, 234, 180, SCALE_DPI);
    apply_font(lv, crate::ui_main::ui_font());
    // ListView 不走 ctl()，手动登记到第 1 页
    (*std::ptr::addr_of_mut!(PAGE_CTRLS))[1].push(lv);
    let mut col: windows_sys::Win32::UI::Controls::LVCOLUMNW = zeroed();
    col.mask = (windows_sys::Win32::UI::Controls::LVCF_TEXT | windows_sys::Win32::UI::Controls::LVCF_WIDTH) as u32;
    let mut ct = w("网卡");
    col.pszText = ct.as_mut_ptr();
    col.cx = sc(224);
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
    check("双行显示", 14, 64, 100, IDC_FL_DOUBLE);
    ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP as u32, 120, 62, 346, 200, IDC_FL_LAYOUT);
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

    flat_header("文字颜色（点色块自定义，留空跟随上方配色方案）", 14, 514, CW - 28, bold);
    for (i, name) in ["名称", "数值", "↑上传", "↓下载"].iter().enumerate() {
        ctl(
            "BUTTON",
            name,
            BS_OWNERDRAW as u32 | WS_TABSTOP as u32,
            14 + i as i32 * 94,
            540,
            88,
            28,
            IDC_FL_COLOR_BASE + i as i32,
        );
    }
    ctl("BUTTON", "恢复预设", BS_PUSHBUTTON as u32 | WS_TABSTOP as u32, 390, 540, 76, 28, IDC_FL_COLOR_RESET);
    let _ = ctl(
        "STATIC",
        "点色块取色，带 * 为自定义；名称 = 标签文字，数值 = 百分比/网速。保存后立即生效。",
        0,
        14,
        574,
        CW - 28,
        18,
        -1,
    );

    let fc = crate::float::cfg_now();
    FL_COLORS = fc.colors;
    let cb = GetDlgItem(h(), IDC_FL_LAYOUT);
    for t in [
        "第一行 上传/下载 · 第二行 系统指标（默认）",
        "第一行 上传·内存·磁盘 / 第二行 下载·CPU·GPU",
    ] {
        SendMessageW(cb, CB_ADDSTRING, 0, w(t).as_ptr() as LPARAM);
    }
    SendMessageW(cb, CB_SETCURSEL, fc.double_layout.clamp(0, 1) as usize, 0);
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

    // ===== 第 3 页：灵动岛（内置 notchi 源码，原版全部设置平铺到 8 个子页） =====
    build_island_pages(bold);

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

/// 灵动岛设置：把 notchi 原版 12 个 Section 的全部字段平铺到 8 个子页。
/// 字段路径与 `%APPDATA%\Notchi\settings.json` 一一对应，保存时生成递归补丁
/// 通过 WM_APP_NP_SETTINGS 即时下发给同进程内的灵动岛。
unsafe fn build_island_pages(bold: HFONT) {
    const V_HOVER: &[&str] = &["Fast", "Normal", "Slow", "ClickOnly"];
    const L_HOVER: &[&str] = &["快速", "正常", "缓慢", "仅点击"];
    const V_CLICK: &[&str] = &["Minimal", "NextMonitor"];
    const L_CLICK: &[&str] = &["精简显示", "下一块屏幕"];
    const V_STYLE: &[&str] = &["Classic", "Smoke", "Frost", "Liquid", "Light"];
    const L_STYLE: &[&str] = &["经典", "烟熏", "磨砂", "液态", "浅色"];
    const V_DATE: &[&str] = &["Full", "Short", "DayMonth", "Numeric"];
    const L_DATE: &[&str] = &["完整", "简短", "日和月", "纯数字"];
    const V_TIME: &[&str] = &["System", "H24", "H12"];
    const L_TIME: &[&str] = &["跟随 Windows", "24 小时", "12 小时"];
    const V_GMODE: &[&str] = &["Auto", "Dark", "Light"];
    const L_GMODE: &[&str] = &["自动", "深色", "浅色"];
    const V_FLU: &[&str] = &["Saver", "Normal", "High", "Max"];
    const L_FLU: &[&str] = &["省电", "正常", "高", "最高"];
    const V_QUA: &[&str] = &["Fast", "Balanced", "Best"];
    const L_QUA: &[&str] = &["快速", "均衡", "最佳"];
    const V_KEEP: &[&str] = &["off", "card", "pill"];
    const L_KEEP: &[&str] = &["不常驻", "展开音乐卡片", "灵动岛胶囊"];
    const PAGE_KEYS: [&str; 7] = ["music", "pomodoro", "water", "shelf", "todo", "devices", "clipboard"];
    const PAGE_NAMES: [&str; 7] = ["音乐与视频", "番茄钟", "喝水", "暂存架", "任务", "设备", "剪贴板"];

    *std::ptr::addr_of_mut!(BUILDING) = Some(3);
    *std::ptr::addr_of_mut!(BUILD_DY) = TOPBAR_H;
    *std::ptr::addr_of_mut!(IS_CFG) = Some(crate::island::cfg_json());
    *std::ptr::addr_of_mut!(IS_FIELDS) = Vec::new();
    *std::ptr::addr_of_mut!(BUILD_IS_ID) = IDC_IS_BASE;

    // ---- 全局：标题、总开关、二级平铺子页签（所有子页可见） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = None;
    flat_header("灵动岛", 14, 8, CW - 28, bold);
    let _ = check("启用灵动岛（屏幕正上方）", 14, 34, 300, IDC_IS_ON);
    set_check(IDC_IS_ON, crate::island::enabled());
    let sub_w = (CW - 28) / IS_SUB_PAGES as i32;
    for (i, name) in ["基础", "外观", "玻璃", "页面", "通知", "媒体", "工具", "关于"].iter().enumerate() {
        let _ = ctl(
            "BUTTON",
            name,
            BS_PUSHBUTTON as u32 | BS_OWNERDRAW as u32 | WS_TABSTOP,
            14 + i as i32 * sub_w,
            62,
            sub_w,
            26,
            IDC_IS_SUB_BASE + i as i32,
        );
    }

    // ---- 子页 0：基础（General + Display） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(0);
    flat_header("常规", 14, 96, CW - 28, bold);
    f_combo("展开方式", 14, 124, 76, 94, 126, V_HOVER, L_HOVER, "hover");
    f_check("悬停时上浮", 248, 124, 210, "lift_on_hover");
    f_combo("右键单击", 14, 154, 76, 94, 126, V_CLICK, L_CLICK, "right_click");
    let _ = ctl("STATIC", "界面语言", 0, 248, 157, 70, 18, -1);
    let _ = field_ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, 322, 154, 140, 200, Field::Language);
    flat_header("显示", 14, 190, CW - 28, bold);
    {
        let id = next_is_id();
        let _ = check("跟随主屏幕", 14, 216, 210, id);
        (*std::ptr::addr_of_mut!(IS_FIELDS)).push((id, Field::PrimaryIfTrue("monitor")));
        set_check(id, is_primary("monitor"));
    }
    f_edit("大小 %（80-160）", 248, 214, 104, 356, 60, Field::Percent("scale", 80, 160));
    f_check("截图 / 录屏时隐藏", 14, 244, 210, "hide_in_capture");
    f_check("全屏应用时隐藏", 248, 244, 210, "hide_fullscreen");
    let _ = ctl("STATIC", "说明：开机启动由 NetProfiles 的「常规 → 开机自动启动」统一接管；\r\n灵动岛不再单独写自启动项。", 0, 14, 282, CW - 28, 40, -1);

    // ---- 子页 1：外观（Appearance） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(1);
    flat_header("外观样式", 14, 96, CW - 28, bold);
    f_combo("岛样式", 14, 124, 70, 88, 130, V_STYLE, L_STYLE, "style");
    f_check("精简（收起成细线）", 14, 152, 210, "minimal");
    f_check("收起态显示完整日期", 248, 152, 218, "clock_date");
    f_combo("日期格式", 14, 180, 70, 88, 130, V_DATE, L_DATE, "date_format");
    f_combo("时间格式", 248, 180, 70, 322, 140, V_TIME, L_TIME, "time_format");
    flat_header("隐藏灵动岛", 14, 216, CW - 28, bold);
    f_check("截屏和共享屏幕时隐藏", 14, 244, 210, "hide_in_capture");
    f_check("全屏时隐藏", 248, 244, 210, "hide_fullscreen");
    let _ = ctl("STATIC", "玻璃材质（磨砂 / 液态）的模糊、透视、镜片、边缘、色散、\r\n饱和度、阴影等参数见「玻璃」子页。", 0, 14, 282, CW - 28, 40, -1);

    // ---- 子页 2：玻璃（frost_glass / liquid_glass 全参数，两列并排） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(2);
    flat_header("磨砂玻璃（Frost）", 14, 96, 218, bold);
    flat_header("液态玻璃（Liquid）", 248, 96, 218, bold);
    let floats: [(&str, &str, f64, f64); 7] = [
        ("模糊", "blur", 0.25, 3.0),
        ("透视", "see_through", 0.40, 1.0),
        ("镜片", "lens", 0.0, 1.15),
        ("边缘", "rim", 0.0, 2.0),
        ("色散", "dispersion", 0.0, 0.08),
        ("饱和", "saturation", 0.5, 2.2),
        ("阴影", "shadow", 0.0, 2.0),
    ];
    for (col, prefix) in [(0i32, "frost_glass"), (234i32, "liquid_glass")] {
        let x = 14 + col;
        f_combo("模式", x, 124, 40, x + 42, 88, V_GMODE, L_GMODE, Box::leak(format!("{prefix}.mode").into_boxed_str()));
        f_combo("流畅", x, 150, 40, x + 42, 88, V_FLU, L_FLU, Box::leak(format!("{prefix}.fluency").into_boxed_str()));
        f_combo("质量", x, 176, 40, x + 42, 88, V_QUA, L_QUA, Box::leak(format!("{prefix}.blur_quality").into_boxed_str()));
        for (i, (label, key, lo, hi)) in floats.iter().enumerate() {
            let row = i / 2;
            let half = i % 2;
            let lx = x + half as i32 * 106;
            f_edit(label, lx, 206 + row as i32 * 26, 46, lx + 48, 50,
                Field::Float(Box::leak(format!("{prefix}.{key}").into_boxed_str()), *lo, *hi));
        }
        f_check("静止时冻结", x, 318, 200, Box::leak(format!("{prefix}.freeze_in_rest").into_boxed_str()));
    }
    let _ = ctl("STATIC", "数值范围由 notchi 原版 GlassPrefs 限定，超出会自动截断。\r\n只有「磨砂 / 液态」样式会使用对应的那一组参数。", 0, 14, 360, CW - 28, 40, -1);

    // ---- 子页 3：页面（Pages 开关 + 顺序 + 剪贴板） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(3);
    flat_header("启用页面", 14, 96, CW - 28, bold);
    for (i, key) in PAGE_KEYS.iter().enumerate() {
        let col = (i % 2) as i32;
        let row = (i / 2) as i32;
        f_check(PAGE_NAMES[i], 14 + col * 234, 124 + row * 26, 210,
            Box::leak(format!("pages.{key}").into_boxed_str()));
    }
    f_check("保留剪贴板历史", 14, 228, 210, "keep_clipboard");
    flat_header("页面顺序（选中后上移 / 下移）", 14, 258, CW - 28, bold);
    let lb = ctl("LISTBOX", "", LBS_NOTIFY as u32 | WS_VSCROLL as u32 | WS_BORDER as u32 | WS_TABSTOP as u32,
        14, 286, 286, 150, IDC_IS_ORDER);
    // 按 settings.json 的 pages.order 回填（缺失项按默认顺序补在末尾）
    let mut order = is_list("pages.order");
    for k in PAGE_KEYS {
        if !order.iter().any(|s| s == k) {
            order.push(k.to_string());
        }
    }
    order.retain(|s| PAGE_KEYS.contains(&s.as_str()));
    *std::ptr::addr_of_mut!(IS_ORDER) = order.clone();
    for k in &order {
        let i = PAGE_KEYS.iter().position(|p| p == k).unwrap_or(0);
        SendMessageW(lb, LB_ADDSTRING as u32, 0, w(PAGE_NAMES[i]).as_ptr() as LPARAM);
    }
    ctl("BUTTON", "上移", BS_PUSHBUTTON as u32 | WS_TABSTOP, 312, 286, 76, 28, IDC_IS_ORDER_UP);
    ctl("BUTTON", "下移", BS_PUSHBUTTON as u32 | WS_TABSTOP, 312, 320, 76, 28, IDC_IS_ORDER_DOWN);
    let _ = ctl("STATIC", "页面开关与顺序对应原版「页面」设置页，\r\n保存后立即生效。", 0, 312, 360, 150, 40, -1);

    // ---- 子页 4：通知与 HUD + 宠物 ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(4);
    flat_header("系统通知", 14, 96, CW - 28, bold);
    let notices: [(&str, &str); 5] = [
        ("充电器接入提醒", "notices.charger"),
        ("耳机连接提醒", "notices.headphones"),
        ("网络断开提醒", "notices.network"),
        ("系统通知提醒", "notices.push"),
        ("微信消息提醒", "notices.wechat"),
    ];
    for (i, (label, key)) in notices.iter().enumerate() {
        f_check(label, 14 + (i % 2) as i32 * 234, 124 + (i / 2) as i32 * 26, 210, key);
    }
    f_edit("通知停留秒数（2-30）", 14, 204, 160, 178, 60, Field::Int("notices.notice_secs", 2, 30));
    flat_header("HUD 提示", 14, 240, CW - 28, bold);
    let huds: [(&str, &str); 4] = [
        ("音量 HUD", "huds.volume"),
        ("亮度 HUD", "huds.brightness"),
        ("大写锁定 HUD", "huds.caps_lock"),
        ("输入法切换 HUD", "huds.language"),
    ];
    for (i, (label, key)) in huds.iter().enumerate() {
        f_check(label, 14 + (i % 2) as i32 * 234, 268 + (i / 2) as i32 * 26, 210, key);
    }
    flat_header("宠物", 14, 330, CW - 28, bold);
    f_check("启用宠物", 14, 358, 210, "mascot");
    f_edit("出现等待秒数（30-180）", 248, 356, 150, 402, 60, Field::Int("mascot_after_s", 30, 180));

    // ---- 子页 5：音乐与视频 + 设备 ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(5);
    flat_header("音乐与视频", 14, 96, CW - 28, bold);
    f_check("展开时显示歌词", 14, 124, 210, "lyrics_mode");
    f_check("在线搜索歌词", 248, 124, 210, "lyrics_online");
    f_check("收起态显示均衡器", 14, 150, 210, "equalizer");
    f_check("收起态显示视频缩略图", 248, 150, 210, "video_thumb");
    f_combo("播放时常驻显示", 14, 180, 120, 138, 180, V_KEEP, L_KEEP, "media_keep");
    flat_header("外设电量", 14, 216, CW - 28, bold);
    f_check("启用外设电量服务", 14, 244, 210, "devices.enabled");
    f_check("在收起态电量条显示", 248, 244, 210, "devices.in_bar");
    f_check("低电量提醒", 14, 270, 210, "devices.low_alert");
    f_edit("低电量阈值 %（5-50）", 248, 268, 150, 402, 60, Field::Int("devices.low_threshold", 5, 50));
    let _ = ctl("STATIC", "隐藏的设备 ID（逗号分隔）", 0, 14, 304, 200, 18, -1);
    let _ = field_ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, 14, 326, CW - 28, 24, Field::StrList("devices.hidden"));
    let _ = ctl("STATIC", "设备页开关在「页面」子页；此处只管电量服务与提醒参数。", 0, 14, 360, CW - 28, 20, -1);

    // ---- 子页 6：工具（番茄钟 / 喝水 / 任务） ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(6);
    flat_header("番茄钟", 14, 96, CW - 28, bold);
    let pomo_ints: [(&str, &str, i64, i64); 4] = [
        ("专注分钟", "pomodoro.focus_min", 1, 120),
        ("短休分钟", "pomodoro.short_min", 1, 60),
        ("长休分钟", "pomodoro.long_min", 1, 60),
        ("长休间隔", "pomodoro.long_every", 0, 20),
    ];
    for (i, (label, key, lo, hi)) in pomo_ints.iter().enumerate() {
        f_edit(label, 14 + (i % 2) as i32 * 234, 122 + (i / 2) as i32 * 26, 76,
            94 + (i % 2) as i32 * 234, 60, Field::Int(key, *lo, *hi));
    }
    let pomo_bools: [(&str, &str); 5] = [
        ("自动开始休息", "pomodoro.auto_breaks"),
        ("休息后自动专注", "pomodoro.auto_focus"),
        ("启动时开始专注", "pomodoro.start_on_launch"),
        ("阶段结束展开岛", "pomodoro.open_on_end"),
        ("阶段提示音", "pomodoro.sound"),
    ];
    for (i, (label, key)) in pomo_bools.iter().enumerate() {
        f_check(label, 14 + (i % 2) as i32 * 234, 178 + (i / 2) as i32 * 26, 210, key);
    }
    let pomo_names: [(&str, &str); 3] = [
        ("专注名称", "pomodoro.focus_name"),
        ("短休名称", "pomodoro.short_name"),
        ("长休名称", "pomodoro.long_name"),
    ];
    for (i, (label, key)) in pomo_names.iter().enumerate() {
        f_edit(label, 14 + (i % 2) as i32 * 234, 262 + (i / 2) as i32 * 26, 70,
            88 + (i % 2) as i32 * 234, 120, Field::Str(key));
    }
    flat_header("喝水提醒", 14, 318, CW - 28, bold);
    let water_ints: [(&str, &str, i64, i64); 5] = [
        ("目标毫升", "water.goal_ml", 100, 5000),
        ("每口毫升", "water.sip_ml", 50, 1000),
        ("间隔分钟", "water.every_min", 5, 240),
        ("起始小时", "water.from_hour", 0, 23),
        ("结束小时", "water.to_hour", 0, 23),
    ];
    for (i, (label, key, lo, hi)) in water_ints.iter().enumerate() {
        f_edit(label, 14 + (i % 2) as i32 * 234, 344 + (i / 2) as i32 * 26, 70,
            88 + (i % 2) as i32 * 234, 60, Field::Int(key, *lo, *hi));
    }
    f_check("开启喝水提醒", 14, 418, 210, "water.reminders");
    flat_header("任务", 14, 446, CW - 28, bold);
    f_check("任务到期提醒", 14, 472, 210, "todo.alerts");
    f_edit("稍后提醒分钟", 248, 470, 100, 352, 60, Field::Int("todo.snooze_min", 1, 120));

    // ---- 子页 7：关于 ----
    *std::ptr::addr_of_mut!(BUILDING_SUB) = Some(7);
    flat_header("关于灵动岛", 14, 96, CW - 28, bold);
    let _ = ctl(
        "STATIC",
        "采用 notchi 中文版源码（MIT）同进程内置，非外部 exe。\r\n原版 12 个设置分组已全部平铺到「基础 / 外观 / 玻璃 / 页面 /\r\n通知 / 媒体 / 工具 / 关于」8 个子页，保存后立即生效。",
        0, 14, 124, CW - 28, 66, -1,
    );
    let cfg_path = crate::island::notchi_settings_path()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let _ = ctl("STATIC", &format!("配置文件：{}", cfg_path), 0, 14, 200, CW - 28, 20, -1);
    ctl("BUTTON", "打开数据目录", BS_PUSHBUTTON as u32 | WS_TABSTOP, 14, 232, 130, 28, IDC_IS_OPEN_DIR);
    ctl("BUTTON", "打开日志", BS_PUSHBUTTON as u32 | WS_TABSTOP, 154, 232, 130, 28, IDC_IS_OPEN_LOG);
    ctl("BUTTON", "打开设置文件", BS_PUSHBUTTON as u32 | WS_TABSTOP, 294, 232, 172, 28, IDC_IS_OPEN_CFG);
    let _ = ctl(
        "STATIC",
        "已完整迁移：常规与显示 / 外观样式 / 玻璃材质 / 页面开关与顺序 /\r\n通知与 HUD / 音乐与视频 / 外设电量 / 番茄钟 / 喝水 /\r\n任务 / 宠物 / 剪贴板，共 70 余个字段，与原版\r\nsettings.json 一一对应，保存后立即生效，无需重启。",
        0, 14, 278, CW - 28, 120, -1,
    );

    *std::ptr::addr_of_mut!(BUILDING_SUB) = None;
}

/// 切灵动岛子页：在第 3 页整页可见的前提下，再按子页切显隐
unsafe fn show_island_sub(p: usize) {
    *std::ptr::addr_of_mut!(IS_SUB) = p;
    for i in 0..IS_SUB_PAGES {
        let show = i == p;
        for &hw in (*std::ptr::addr_of!(IS_SUB_CTRLS))[i].iter() {
            ShowWindow(hw, if show { SW_SHOW } else { SW_HIDE });
        }
    }
    for i in 0..IS_SUB_PAGES as i32 {
        let hb = GetDlgItem(h(), IDC_IS_SUB_BASE + i);
        if !hb.is_null() {
            InvalidateRect(hb, null(), 0);
        }
    }
}

/// 页面顺序：上移 / 下移选中项并重建 LISTBOX
unsafe fn shift_island_order(delta: isize) {
    let lb = GetDlgItem(h(), IDC_IS_ORDER);
    let sel = SendMessageW(lb, LB_GETCURSEL, 0, 0);
    let n = (*std::ptr::addr_of!(IS_ORDER)).len() as isize;
    if sel < 0 || sel + delta < 0 || sel + delta >= n {
        return;
    }
    let a = sel as usize;
    let b = (sel + delta) as usize;
    (*std::ptr::addr_of_mut!(IS_ORDER)).swap(a, b);
    const KEYS: [&str; 7] = ["music", "pomodoro", "water", "shelf", "todo", "devices", "clipboard"];
    const NAMES: [&str; 7] = ["音乐与视频", "番茄钟", "喝水", "暂存架", "任务", "设备", "剪贴板"];
    SendMessageW(lb, LB_RESETCONTENT as u32, 0, 0);
    for k in &*std::ptr::addr_of!(IS_ORDER) {
        let i = KEYS.iter().position(|p| p == k).unwrap_or(0);
        SendMessageW(lb, LB_ADDSTRING as u32, 0, w(NAMES[i]).as_ptr() as LPARAM);
    }
    SendMessageW(lb, LB_SETCURSEL as u32, (sel + delta) as WPARAM, 0);
}

/// 关于页：用资源管理器打开 notchi 的数据目录 / 日志 / 设置文件
unsafe fn open_island_path(which: i32) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let path = match which {
        IDC_IS_OPEN_DIR => notchi_app_settings_dir(),
        IDC_IS_OPEN_LOG => Some(notchi_log_path()),
        _ => crate::island::notchi_settings_path(),
    };
    let Some(p) = path else { return };
    ShellExecuteW(std::ptr::null_mut(), w("open").as_ptr(), w(&p.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
}

fn notchi_app_settings_dir() -> Option<std::path::PathBuf> {
    crate::island::notchi_settings_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

fn notchi_log_path() -> std::path::PathBuf {
    // 与 notchi_app::paths::log_path() 一致（缓存目录）
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("Notchi")
        .join("notchi.log")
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
    if p == 3 {
        // 灵动岛页内部还有 8 个平铺子页
        show_island_sub(*std::ptr::addr_of!(IS_SUB));
    }
}

/// DPI 变化时按控件角色刷新字体（保存按钮与页签用粗体）
unsafe extern "system" fn refresh_font_child(h: HWND, _: LPARAM) -> i32 {
    let id = GetDlgCtrlID(h);
    let bold = id == IDC_SAVE
        || (IDC_TAB_BASE..IDC_TAB_BASE + TOP_PAGES as i32).contains(&id)
        || (IDC_IS_SUB_BASE..IDC_IS_SUB_BASE + IS_SUB_PAGES as i32).contains(&id);
    let f = if bold {
        crate::util::make_bold_font()
    } else {
        crate::ui_main::ui_font()
    };
    SendMessageW(h, WM_SETFONT, f as usize, 1);
    if bold {
        DeleteObject(f as HGDIOBJ);
    }
    1
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DPICHANGED => {
            crate::dpi::set((wp & 0xFFFF) as u32);
            SCALE_DPI = calc_scale_dpi();
            crate::dpi::set_dpi_for_root(hwnd, SCALE_DPI);
            let _ = crate::ui_main::ui_font();
            EnumChildWindows(hwnd, Some(refresh_font_child), 0);
            crate::dpi::relayout();
            let rc = lp as *const RECT;
            if !rc.is_null() {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    (*rc).left,
                    (*rc).top,
                    (*rc).right - (*rc).left,
                    (*rc).bottom - (*rc).top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            InvalidateRect(hwnd, null(), 1);
            0
        }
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
                // 灵动岛二级平铺子页
                _ if (IDC_IS_SUB_BASE..IDC_IS_SUB_BASE + IS_SUB_PAGES as i32).contains(&id) => {
                    show_island_sub((id - IDC_IS_SUB_BASE) as usize);
                }
                IDC_IS_ORDER_UP => shift_island_order(-1),
                IDC_IS_ORDER_DOWN => shift_island_order(1),
                IDC_IS_OPEN_DIR | IDC_IS_OPEN_LOG | IDC_IS_OPEN_CFG => open_island_path(id),
                IDC_FL_NIC_AUTO => {
                    // 点「自动」= 清空网卡列表选中
                    SendMessageW(GetDlgItem(hwnd, IDC_FL_NIC_LIST), LB_SETCURSEL as u32, (-1isize) as WPARAM, 0);
                }
                // 点色块 → 系统取色器；只改设置窗内的待保存状态，保存时统一落盘
                _ if (IDC_FL_COLOR_BASE..IDC_FL_COLOR_BASE + 4).contains(&id) => {
                    let i = (id - IDC_FL_COLOR_BASE) as usize;
                    let pal = (0..3).find(|&n| get_check(IDC_FL_PAL_BASE + n)).unwrap_or(0) as i32;
                    let cur = FL_COLORS[i].unwrap_or(crate::float::color_defaults(pal)[i]);
                    if let Some(c) = pick_color(hwnd, cur) {
                        FL_COLORS[i] = Some(c);
                        InvalidateRect(GetDlgItem(hwnd, id), null(), 0);
                    }
                }
                IDC_FL_COLOR_RESET => {
                    FL_COLORS = [None; 4];
                    for i in 0..4 {
                        InvalidateRect(GetDlgItem(hwnd, IDC_FL_COLOR_BASE + i), null(), 0);
                    }
                }
                // 换配色方案时，"跟随预设"的色块要跟着重画
                _ if (IDC_FL_PAL_BASE..IDC_FL_PAL_BASE + 3).contains(&id) => {
                    for i in 0..4 {
                        InvalidateRect(GetDlgItem(hwnd, IDC_FL_COLOR_BASE + i), null(), 0);
                    }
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
            } else if (IDC_FL_COLOR_BASE..IDC_FL_COLOR_BASE + 4).contains(&id) {
                unsafe { draw_color_swatch(dis, (id - IDC_FL_COLOR_BASE) as usize) };
                1
            } else if (IDC_IS_SUB_BASE..IDC_IS_SUB_BASE + IS_SUB_PAGES as i32).contains(&id)
                && *std::ptr::addr_of!(TOP) == 3
            {
                let selected = (id - IDC_IS_SUB_BASE) as usize == *std::ptr::addr_of!(IS_SUB);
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
