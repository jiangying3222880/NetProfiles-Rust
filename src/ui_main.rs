//! 主窗口：分区布局 + 树 + 编辑区（含多 IP 列表）+ 工具 + 日志

use crate::dpi;
use crate::netinfo::{self};
use crate::theme;
use std::os::windows::process::CommandExt;
use crate::store::{Profile, Store};
use crate::util::*;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, InvalidateRect, ScreenToClient, SelectObject, SetTextColor, UpdateWindow, HGDIOBJ, HFONT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_ENDELLIPSIS, SS_ETCHEDFRAME, SS_ETCHEDVERT, SS_RIGHT};
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, CDRF_DODEFAULT, CDRF_NEWFONT, CDRF_NOTIFYITEMDRAW, CDDS_ITEMPREPAINT, CDDS_PREPAINT, EM_REPLACESEL,
    EM_SETSEL, HDM_GETITEMRECT, LVCFMT_LEFT, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_PARAM, LVIF_TEXT,
    LVIR_BOUNDS, LVITEMW, LVM_DELETEALLITEMS, LVM_GETHEADER, LVM_GETITEMRECT, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM, LVNI_SELECTED, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, LVS_SINGLESEL, NMITEMACTIVATE, NM_CUSTOMDRAW, NM_DBLCLK,
    NMCUSTOMDRAW, NMTREEVIEWW, TVHITTESTINFO, TVE_EXPAND, TVGN_CARET, TVGN_CHILD, TVGN_DROPHILITE, TVGN_LASTVISIBLE,
    TVGN_NEXT, TVGN_ROOT, TVIF_PARAM, TVIF_TEXT, TVI_LAST, TVI_ROOT, TVINSERTSTRUCTW, TVIS_EXPANDED, TVITEMW,
    TVM_DELETEITEM, TVM_EXPAND, TVM_GETITEMRECT, TVM_GETITEMSTATE, TVM_GETITEMW, TVM_GETNEXTITEM, TVM_HITTEST,
    TVM_INSERTITEMW, TVM_SELECTITEM, TVM_SETINSERTMARK, TVM_SETITEMW, TVN_BEGINDRAGW, TVS_FULLROWSELECT,
    TVS_HASBUTTONS, TVS_HASLINES, TVS_LINESATROOT, TVS_SHOWSELALWAYS, TVN_SELCHANGEDW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_RETURN, VK_TAB,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_DEVICECHANGE_V: u32 = 0x0219;
/// windows-sys 0.59 未导出这些 Win32 常量/函数，直接按 user32 声明
const WM_DPICHANGED: u32 = 0x02E0;
const RDW_INVALIDATE: u32 = 0x0001;
const RDW_ERASE: u32 = 0x0004;
const RDW_ALLCHILDREN: u32 = 0x0080;
#[link(name = "user32")]
extern "system" {
    fn RedrawWindow(hwnd: HWND, lprcUpdate: *const RECT, hrgnUpdate: isize, flags: u32) -> i32;
}
const DBT_DEVNODES_CHANGED: usize = 0x0007;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;

/// 网卡热插拔补刷定时器（与托盘提示定时器 1 区分）
const TIMER_NIC: usize = 2;
/// 公网 IP 定时刷新（10 分钟一次，够用且不打扰接口）
const TIMER_PUBIP: usize = 4;
/// 补刷阶段：0=800ms 1=2500ms 2=6000ms，覆盖 USB 网卡驱动加载/注册表条目生成的时间差
static mut NIC_STAGE: u8 = 0;
/// 上次刷新时的网卡签名（名字|连接|禁用），用于判定是否真的变化
static mut LAST_NIC_SIG: String = String::new();
/// 上次刷新时的网卡名列表（用于日志区分新增/移除）
static mut LAST_NIC_NAMES: Vec<String> = Vec::new();
/// 首次枚举不算"变化"
static mut FIRST_NIC_REFRESH: bool = true;
const EN_CHANGE_CODE: i32 = 0x0300;

// ---------- 控件 ID ----------
const IDC_REFRESH: i32 = 100;
const IDC_SETTINGS: i32 = 101;
const IDC_SEARCH: i32 = 110;
const IDC_TREE: i32 = 111;
const IDC_NEW: i32 = 120;
/// "在此分组新建配置"专用命令：只有真正点了它才写入 NEW_IN_GROUP，
/// 避免右键分组后点普通"新建配置"或按 ESC 取消时分组名残留、污染下一次新建
const IDC_NEW_IN_GROUP: i32 = 125;
const IDC_RENAME: i32 = 121;
const IDC_DEL: i32 = 122;
const IDC_NEWGROUP: i32 = 124;
const IDC_GROUP: i32 = 130;
/// 分组下拉里的"不分组"选项：选中它 = 该配置不进入任何分组
const GROUP_NONE: &str = "（不分组）";
const IDC_NAME: i32 = 131;
const IDC_ADAPTER: i32 = 132;
const IDC_MODE: i32 = 133;
const IDC_IPS: i32 = 134;
const IDC_MASK: i32 = 135;
const IDC_GW: i32 = 136;
const IDC_DNS: i32 = 137;
const IDC_NOTE: i32 = 138;
const IDC_APPLY: i32 = 140;
const IDC_SAVE: i32 = 141;
const IDC_PROBE: i32 = 142;
const IDC_UNDO: i32 = 143;
const IDC_MASKCALC: i32 = 150;
const IDC_MULTIPING: i32 = 151;
const IDC_PINGGW: i32 = 152;
const IDC_PORTSCAN: i32 = 153;
const IDC_CAMFIND: i32 = 156;
const IDC_ROUTE: i32 = 164;
const IDC_CHECKUP: i32 = 165;
const IDC_MEMO: i32 = 166;
const IDC_ABOUT: i32 = 154;
const IDC_IPSUM: i32 = 155;
/// 顶部右侧的公网 IP 标签
const IDC_PUBIP: i32 = 157;
const IDC_NCPA: i32 = 160;
const IDC_SHARE: i32 = 161;
const IDC_CTRL: i32 = 162;
const IDC_DEVMGR: i32 = 163;
const IDC_LOG: i32 = 170;
const IDC_TOGGLE: i32 = 180;
const IDC_NICREF: i32 = 199; // 网卡下拉右侧的刷新按钮
/// 「多 IP」勾选框 + 额外 IP 列表（一块网卡同时挂多个网段时用）
const IDC_MULTI: i32 = 190;
const IDC_IPLIST: i32 = 191;
const IDC_IPDEL: i32 = 192;
const APP_CLASS: &str = "NetProfilesRustWnd";
const GROUP_FLAG: usize = 0x4000_0000;

// ---------- 布局网格（客户区 980×770，窗口 996×809） ----------
const CLIENT_W: i32 = 980;
const PAD: i32 = 14;
const GAP_X: i32 = 12;
const LABEL_W: i32 = 64;
const BTN_H: i32 = 30;
const LEFT_W: i32 = 288;
/// 右列起点 / 宽度 / 左字段起点 / 右字段起点
const RX: i32 = PAD + LEFT_W + GAP_X;
const RW: i32 = CLIENT_W - PAD - RX;
const CX: i32 = RX + LABEL_W + 10;
const FIELD_W: i32 = 246;
const LX2: i32 = CX + FIELD_W + GAP_X;
const CX2: i32 = LX2 + LABEL_W + 10;
const FIELD2_W: i32 = CLIENT_W - PAD - CX2;

/// 表单标签句柄（次级文字色），构建时登记，着色时比对
static mut LABELS: Vec<HWND> = Vec::new();
/// 分组标题句柄（粗体主文字色）
static mut TITLES: Vec<HWND> = Vec::new();

// ---------- 多 IP 列表（一块网卡同时挂多个网段） ----------

/// 「多 IP」列表的草稿：每行 (IP, 掩码)。点「保存修改」才落盘。
static mut EXTRA_IPS: Vec<(String, String)> = Vec::new();
/// 正在原地编辑的单元格编辑框（None = 没有在编辑）
static mut CELL_EDIT: Option<HWND> = None;
static mut CELL_ROW: usize = 0;
static mut CELL_COL: usize = 0;
/// 提交中标志：DestroyWindow 会触发 WM_KILLFOCUS，不加闸会重入再提交一次
static mut CELL_COMMITTING: bool = false;

/// 子网掩码是否合法。
///
/// `mask_to_bits` 返回 Option：None = 非法（用户填错），Some(n) = 合法前缀长度。
/// **Some(0) 是合法的 /0**，不能当成非法 —— 旧实现写的是
/// `mask_to_bits(&p.mask) == 0`，把 /0 和"用户填错了"混成同一个 0，
/// 结果合法的 /0 会被判成"子网掩码不合法"，配置根本应用不下去。
fn mask_is_valid(mask: &str) -> bool {
    crate::tools::mask_to_bits(mask).is_some()
}

pub struct MainUi {
    pub hwnd: HWND,
    pub store: Store,
    pub font: HFONT,
    pub current: Option<usize>,
}

static mut UI: Option<*mut MainUi> = None;

unsafe fn ui() -> &'static mut MainUi {
    match &mut *std::ptr::addr_of_mut!(UI) {
        Some(p) => &mut **p,
        // 绝不用 unreachable_unchecked：一旦时序异常，UB 比崩溃更难排查；
        // panic 会被 panic hook 记录到 panic_log.txt
        None => panic!("MainUi 尚未初始化就收到了 UI 调用"),
    }
}

pub fn create() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = w(APP_CLASS);
        let mut wc: WNDCLASSW = zeroed();
        wc.style = CS_HREDRAW | CS_VREDRAW;
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        let hicon = LoadIconW(hinst, 1 as *const u16); // 资源 ID 1 = app.ico
        wc.hIcon = if hicon.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { hicon };
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        // 版本号来自 crate::version（单一来源 = Cargo.toml 的 package.version）
        let title = w(&format!("{}  v{}", crate::version::TITLE, crate::version::VERSION));
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            dpi::s(996),
            dpi::s(809),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        if hwnd.is_null() {
            return std::ptr::null_mut();
        }
        // Win11 圆角窗口（旧系统自动忽略）
        theme::round_corners(hwnd);
        // 禁用最大化按钮 + 宽度锁死（布局为 980x770 绝对坐标）
        let style = GetWindowLongW(hwnd, GWL_STYLE) & !(WS_MAXIMIZEBOX as i32);
        SetWindowLongW(hwnd, GWL_STYLE, style);
        // startMinimized：已用过且设了启动即托盘则不显示主窗（/shot 调试和首次运行仍显示）
        let minimize = ui().store.data.startMinimized
            && !ui().store.data.profiles.is_empty()
            && !std::env::args().any(|a| a == "/shot" || a == "/list");
        if !minimize {
            ShowWindow(hwnd, SW_SHOW);
        }
        hwnd
    }
}

unsafe fn ctl(class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, wd: i32, ht: i32, id: i32) -> HWND {
    let hinst = GetModuleHandleW(null());
    let h = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        dpi::s(x),
        dpi::s(y),
        dpi::s(wd),
        dpi::s(ht),
        ui().hwnd,
        id as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    dpi::register(h, x, y, wd, ht);
    apply_font(h, ui().font);
    h
}

unsafe fn button(x: i32, y: i32, wd: i32, text: &str, id: i32) -> HWND {
    ctl("BUTTON", text, WS_TABSTOP | BS_PUSHBUTTON as u32, 0, x, y, wd, BTN_H, id)
}

/// 主操作按钮：owner-draw 实心蓝底 + 粗体白字，与次操作拉开层级
unsafe fn primary_button(x: i32, y: i32, wd: i32, text: &str, id: i32) -> HWND {
    let h = ctl("BUTTON", text, WS_TABSTOP | BS_OWNERDRAW as u32, 0, x, y, wd, BTN_H, id);
    apply_font(h, bold_font());
    h
}

/// 表单标签：固定标签列宽、右对齐，登记后用次级文字色着色
unsafe fn label(x: i32, y: i32, wd: i32, text: &str) {
    let h = ctl("STATIC", text, SS_RIGHT as u32, 0, x, y + 4, wd, 18, -1);
    unsafe { (*std::ptr::addr_of_mut!(LABELS)).push(h) };
}

/// 分组标题：粗体主文字色，登记后在 WM_CTLCOLORSTATIC 里比对
unsafe fn section_title(x: i32, y: i32, wd: i32, text: &str) {
    let h = ctl("STATIC", text, 0, 0, x, y, wd, 20, -1);
    apply_font(h, bold_font());
    unsafe { (*std::ptr::addr_of_mut!(TITLES)).push(h) };
}

unsafe fn separator(x: i32, y: i32, wd: i32, ht: i32) {
    ctl("STATIC", "", SS_ETCHEDFRAME, 0, x, y, wd, ht, -1);
}

unsafe fn build_controls() {
    unsafe {
        (*std::ptr::addr_of_mut!(LABELS)) = Vec::new();
        (*std::ptr::addr_of_mut!(TITLES)) = Vec::new();
    }

    // ===== 顶部信息条 =====
    // "当前网络"保持原宽度：双网卡时这行本来就长，压窄它会提前裁掉后半段。
    ctl("STATIC", "", 0, 0, PAD, 12, 580, 20, IDC_IPSUM);
    apply_font(GetDlgItem(ui().hwnd, IDC_IPSUM), make_bold_font());
    ctl("STATIC", "", SS_RIGHT | SS_ENDELLIPSIS, 0, 596, 15, 116, 18, IDC_PUBIP);
    // 右侧按钮组：等宽等距，整体右对齐
    let bw = 74;
    let mut bx = CLIENT_W - PAD - bw;
    button(bx, 9, bw, "关于", IDC_ABOUT);
    bx -= bw + GAP_X;
    button(bx, 9, bw, "刷新", IDC_REFRESH);
    bx -= bw + GAP_X;
    button(bx, 9, bw, "设置", IDC_SETTINGS);

    separator(PAD, 40, CLIENT_W - PAD * 2, 1);
    ctl("STATIC", "", SS_ETCHEDVERT, 0, RX - 6, 56, 1, 690, -1);

    // ===== 左列：配置列表 =====
    section_title(PAD, 54, LEFT_W, "配置列表（双击应用 • 右键更多）");
    let search = ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, PAD, 78, LEFT_W, 25, IDC_SEARCH);
    set_cue(search, "搜索配置名、分组、IP、备注");

    let tree = ctl(
        "SysTreeView32",
        "",
        // TVS_HASBUTTONS：分组前显示 +/−，点击即可收起/展开（两者互斥由树控件自带）
        TVS_HASBUTTONS | TVS_HASLINES | TVS_LINESATROOT | TVS_SHOWSELALWAYS | TVS_FULLROWSELECT | WS_TABSTOP,
        WS_EX_CLIENTEDGE,
        PAD,
        110,
        LEFT_W,
        606,
        IDC_TREE,
    );
    // 子类化：拖动分组时接管鼠标消息（树控件本身不支持拖放排序）
    let old = SetWindowLongPtrW(tree, GWLP_WNDPROC, tree_proc as *const () as isize);
    SetWindowLongPtrW(tree, GWLP_USERDATA, old);

    let lb_w = (LEFT_W - 2 * GAP_X) / 3;
    button(PAD, 726, lb_w, "新建配置", IDC_NEW);
    button(PAD + lb_w + GAP_X, 726, lb_w, "重命名", IDC_RENAME);
    button(PAD + 2 * (lb_w + GAP_X), 726, LEFT_W - 2 * (lb_w + GAP_X), "删除配置", IDC_DEL);

    // ===== 右列：配置编辑 =====
    section_title(RX, 54, RW, "配置编辑");

    // 第 1 行：分组 / 名称
    label(RX, 78, LABEL_W, "分组");
    // CBS_DROPDOWN（可编辑）：既能选已有分组，也能直接输入新分组名（与 C# 版一致）
    ctl("COMBOBOX", "", CBS_DROPDOWN as u32 | CBS_AUTOHSCROLL as u32 | WS_TABSTOP, 0, CX, 74, 170, 200, IDC_GROUP);
    label(582, 78, 40, "名称");
    ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, 622, 74, 330, 25, IDC_NAME);

    // 第 2 行：网卡 + 刷新
    label(RX, 112, LABEL_W, "网卡");
    // 下拉收窄给右侧刷新按钮让位；下拉展开宽度在 refresh_adapters 里用 CB_SETDROPPEDWIDTH 补回
    ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP, 0, CX, 108, 520, 200, IDC_ADAPTER);
    ctl("BUTTON", "↻", WS_TABSTOP | BS_PUSHBUTTON as u32, 0, CLIENT_W - PAD - 30, 107, 30, 25, IDC_NICREF);

    // 第 3 行：获取方式 / 禁用网卡
    label(RX, 146, LABEL_W, "获取方式");
    ctl("COMBOBOX", "", CBS_DROPDOWNLIST as u32 | WS_TABSTOP, 0, CX, 142, 180, 200, IDC_MODE);
    button(CX + 180 + GAP_X, 142, 100, "禁用网卡", IDC_TOGGLE);

    // 第 4 行：主 IP / 主掩码（单值）。同一网卡还要挂别的网段 → 勾下面的「多 IP」
    label(RX, 180, LABEL_W, "主 IP");
    let ip_ed = ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, CX, 176, FIELD_W, 25, IDC_IPS);
    crate::util::set_cue(ip_ed, "如 192.168.1.10");
    label(LX2, 180, LABEL_W, "掩码");
    let mask_ed =
        ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, CX2, 176, FIELD2_W, 25, IDC_MASK);
    crate::util::set_cue(mask_ed, "如 255.255.255.0");

    // 第 5 行：网关 / DNS
    label(RX, 214, LABEL_W, "网关");
    ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, CX, 210, FIELD_W, 25, IDC_GW);
    label(LX2, 214, LABEL_W, "DNS");
    ctl("EDIT", "", ES_AUTOHSCROLL as u32 | WS_TABSTOP, WS_EX_CLIENTEDGE, CX2, 210, FIELD2_W, 25, IDC_DNS);

    // 备注
    label(RX, 248, LABEL_W, "备注");
    ctl(
        "EDIT",
        "",
        ES_MULTILINE as u32 | ES_WANTRETURN as u32 | WS_VSCROLL,
        WS_EX_CLIENTEDGE,
        CX,
        244,
        CX2 + FIELD2_W - CX,
        44,
        IDC_NOTE,
    );

    // ===== 多 IP：一块网卡同时挂多个网段（管理网 + 业务网） =====
    // 勾选后才启用下面的列表；列表只管 IP + 掩码，网关/DNS 仍走上面的主字段。
    ctl(
        "BUTTON",
        "多 IP（同一网卡同时挂多个网段）",
        WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        0,
        RX,
        296,
        250,
        24,
        IDC_MULTI,
    );
    ctl("STATIC", "双击单元格修改，双击空白处新增一行", 0, 0, RX + 254, 300, 330, 18, -1);
    button(CX2 + FIELD2_W - 96, 294, 96, "删除 IP", IDC_IPDEL);
    let lv = ctl(
        "SysListView32",
        "",
        (LVS_REPORT | LVS_SINGLESEL | WS_TABSTOP) as u32,
        WS_EX_CLIENTEDGE,
        RX,
        326,
        RW,
        104,
        IDC_IPLIST,
    );
    for (i, (name, cx)) in [("IP 地址", 300), ("掩码", 300)].iter().enumerate() {
        let mut col: LVCOLUMNW = zeroed();
        col.mask = (LVCF_TEXT | LVCF_WIDTH | LVCF_FMT) as u32;
        col.fmt = LVCFMT_LEFT;
        col.cx = dpi::s(*cx);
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
    // 默认未勾选：列表与删除按钮先置灰
    EnableWindow(lv, 0);
    EnableWindow(GetDlgItem(ui().hwnd, IDC_IPDEL), 0);

    // 主操作：应用 / 保存为默认按钮，占用为次操作
    primary_button(RX, 444, 92, "应用配置", IDC_APPLY);
    primary_button(RX + 92 + GAP_X, 444, 92, "保存修改", IDC_SAVE);
    button(RX + 2 * (92 + GAP_X), 444, 96, "查 IP 占用", IDC_PROBE);
    button(RX + 2 * (92 + GAP_X) + 96 + GAP_X, 444, 96, "撤销上次", IDC_UNDO);

    // ===== 快捷工具 =====
    section_title(RX, 490, RW, "快捷工具");
    button(RX, 514, 92, "掩码计算", IDC_MASKCALC);
    button(RX + 102, 514, 92, "多 Ping", IDC_MULTIPING);
    button(RX + 204, 514, 92, "Ping 网关", IDC_PINGGW);
    button(RX + 306, 514, 92, "端口扫描", IDC_PORTSCAN);
    button(RX + 408, 514, 100, "监控设备扫描", IDC_CAMFIND);
    // 第二排：现场排障三件套
    button(RX, 548, 92, "路由跟踪", IDC_ROUTE);
    button(RX + 102, 548, 96, "网络体检", IDC_CHECKUP);
    button(RX + 204, 548, 96, "地址备忘", IDC_MEMO);

    // ===== 系统位置 =====
    section_title(RX, 586, RW, "系统位置");
    button(RX, 610, 92, "网络连接", IDC_NCPA);
    button(RX + 102, 610, 124, "网络和共享中心", IDC_SHARE);
    button(RX + 236, 610, 92, "控制面板", IDC_CTRL);
    button(RX + 338, 610, 92, "设备管理器", IDC_DEVMGR);

    // ===== 运行日志 =====
    section_title(RX, 646, RW, "运行日志");
    let log = ctl(
        "EDIT",
        "",
        ES_MULTILINE as u32 | ES_READONLY as u32 | ES_AUTOVSCROLL as u32 | WS_VSCROLL,
        WS_EX_CLIENTEDGE,
        RX,
        668,
        RW,
        70,
        IDC_LOG,
    );
    apply_font(log, make_mono_font());

    // 模式下拉
    let mode = GetDlgItem(ui().hwnd, IDC_MODE);
    SendMessageW(mode, CB_ADDSTRING, 0, w("手动指定（静态 IP）").as_ptr() as isize);
    SendMessageW(mode, CB_ADDSTRING, 0, w("自动获取（DHCP）").as_ptr() as isize);
    SendMessageW(mode, CB_SETCURSEL, 0, 0);
}

fn now() -> String {
    crate::util::now_hm()
}

/// "yyyy-MM-dd HH:mm"（东八区）
pub fn now_full() -> String {
    crate::util::now_full_min()
}

// ---------- 模块间访问器（settings / tray / 工具窗共用） ----------

/// 当前 DPI 对应的主 UI 字体；DPI 变化时自动重建（供设置页/工具窗共用）
pub fn ui_font() -> HFONT {
    unsafe {
        let d = crate::dpi::current();
        if ui().font.is_null() || UI_FONT_DPI != d {
            if !ui().font.is_null() {
                DeleteObject(ui().font as HGDIOBJ);
            }
            ui().font = make_font();
            UI_FONT_DPI = d;
        }
        ui().font
    }
}
static mut UI_FONT_DPI: u32 = 96;

pub fn main_hwnd() -> HWND {
    unsafe { ui().hwnd }
}

/// 共享 Store 的可变引用（单线程 UI 使用）
pub fn store() -> &'static mut Store {
    unsafe { &mut ui().store }
}

/// 导入前备份当前数据文件
pub fn backup_current() -> Result<String, String> {
    let src = store().data_file.clone();
    let bak = std::path::PathBuf::from(format!("{}.bak-{}", src.display(), now_full().replace(['-', ' ', ':'], "")));
    std::fs::copy(&src, &bak).map_err(|e| e.to_string())?;
    Ok(bak.display().to_string())
}

/// 设置保存后：刷新托盘 tooltip
pub fn on_settings_saved() {
    unsafe {
        log_append(&format!("[{}] 设置已保存。", now()));
    }
}

/// 导入数据后：整体刷新界面
pub fn on_data_imported() {
    unsafe {
        refresh_adapters();
        refresh_tree("");
        log_append(&format!("[{}] 配置数据已导入并刷新。", now()));
    }
}

// ---------- 快照 / 撤销 ----------

fn snap_file() -> std::path::PathBuf {
    let f = store().data_file.clone();
    match f.parent() {
        Some(p) => p.join("last_snapshot.json"),
        None => std::path::PathBuf::from("last_snapshot.json"),
    }
}

/// 原子写：同目录临时文件 + rename 覆盖。
/// 原来直接 `std::fs::write`，进程在写到一半被杀就会留下半截 JSON，
/// 下次读快照直接解析失败 → "没有可撤销的快照"，用户再也撤销不了。
///
/// TODO(P0-3b)：数据层成员正在 store.rs 实现统一的原子写 helper，
/// 交付后此处应改为调用 `crate::store::atomic_write(path, bytes)`，
/// 接口签名见本次交付报告。
fn atomic_write(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let stem = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "snapshot".into());
    // 临时名带 PID：并发/重入不会互相覆盖
    let tmp = dir.join(format!("{}.tmp-{}", stem, std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?; // 先落盘再 rename，避免 rename 后内容还没写完
    }
    std::fs::rename(&tmp, path)
}

/// 把应用前的网卡状态写成快照（"撤销上次"的数据来源）。
/// state 来自 netinfo::capture_state —— 与回滚用的是同一份数据，
/// 保证"撤销"能还原成与回滚一致的状态。
unsafe fn write_snapshot(state: &netinfo::NicState) {
    let s = serde_json::json!({
        "time": now_full(),
        "adapter": state.adapter,
        "gateway": state.gateway,
        "dhcp": state.dhcp,
        "ips": state.ips,
        "masks": state.masks,
        "dns": state.dns,
    });
    let body = serde_json::to_string_pretty(&s).unwrap_or_default();
    if let Err(e) = atomic_write(&snap_file(), body.as_bytes()) {
        log_append(&format!("[{}] ⚠ 写入快照失败：{}", now(), e));
    }
}

/// 从快照 JSON 构造一条 Profile —— 撤销走与"应用"完全相同的事务路径。
fn profile_from_snapshot(snap: &serde_json::Value) -> Profile {
    let mut p = Profile::default();
    let get_str = |k: &str| -> String { snap.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string() };
    let get_vec = |k: &str| -> Vec<String> {
        snap.get(k)
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    };
    p.adapter = get_str("adapter");
    p.name = format!("撤销到 {}", get_str("time"));
    let ips = get_vec("ips");
    let masks = get_vec("masks");
    let dns = get_vec("dns");
    // 快照里 dhcp 字段可能缺失（旧版本快照），用 ips 是否为空兜底
    let dhcp = snap.get("dhcp").and_then(|x| x.as_bool()).unwrap_or(ips.is_empty());
    p.dhcp = dhcp;
    p.ips = ips;
    // 保存完整的一一对应掩码，撤销多 IP 不同掩码时能各自还原。
    // 快照里 masks 可能缺失/为空（畸形快照直接索引 masks[0] 会 panic，panic=abort 下静默退出）
    p.masks = masks.clone();
    let mask0 = masks.first().cloned().unwrap_or_default();
    p.mask = if mask_is_valid(&mask0) { mask0 } else { "255.255.255.0".into() };
    p.gateway = get_str("gateway");
    // 多个 DNS 用 `;` 串起来 —— 执行层会拆开并按 index 递增写入
    p.dns1 = dns.join(";");
    p.dns2 = String::new();
    p
}

/// 撤销上次修改（读快照 → 构造 Profile → 走同一条应用事务路径）
fn do_undo() {
    unsafe {
        if !try_begin_net_job() {
            return;
        }
        // 下面任何一个提前 return 分支都要释放槽位，否则界面永久卡在"忙碌"
        if !undo_prechecks_ok() {
            NET_JOB_BUSY = false;
        }
        // undo_prechecks_ok 成功时已投递工作线程，槽位由 on_net_job_done 释放；
        // 失败/取消时上面已释放。这里无需再做任何事。
    }
}

/// 撤销的前置校验（读快照 + 确认框），通过后直接投递工作线程。
/// 返回 false 表示用户取消或数据不可用——调用方据此释放忙碌槽位。
unsafe fn undo_prechecks_ok() -> bool {
    let snap: serde_json::Value =
        match std::fs::read_to_string(snap_file()).ok().and_then(|t| serde_json::from_str(&t).ok()) {
            Some(v) => v,
            None => {
                MessageBoxW(ui().hwnd, w("没有可撤销的快照。").as_ptr(), w("撤销上次").as_ptr(), MB_ICONINFORMATION);
                return false;
            }
        };
    let p = profile_from_snapshot(&snap);
    let adapter = p.adapter.clone();
    if adapter.is_empty() {
        MessageBoxW(ui().hwnd, w("快照缺少网卡信息。").as_ptr(), w("撤销上次").as_ptr(), MB_ICONINFORMATION);
        return false;
    }
    let time = snap.get("time").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let r = MessageBoxW(
        ui().hwnd,
        w(&format!("撤销网卡【{}】到 {} 的状态？\n\n网络会短暂中断几秒。", adapter, time)).as_ptr(),
        w("撤销上次").as_ptr(),
        MB_OKCANCEL | MB_ICONQUESTION,
    );
    if r != IDOK {
        return false;
    }
    log_append(&format!("[{}] 正在撤销到快照状态 ...", now()));
    // 与"应用配置"走同一条路径：同样的超时、同样的三态、同样的回滚
    spawn_net_job(JOB_UNDO, usize::MAX, format!("撤销到 {}", time), adapter, p);
    true
}

unsafe fn log_append(s: &str) {
    let log = GetDlgItem(ui().hwnd, IDC_LOG);
    let t = w(s);
    let len = SendMessageW(log, WM_GETTEXTLENGTH, 0, 0) as i32;
    SendMessageW(log, EM_SETSEL, len as usize, len as isize);
    SendMessageW(log, EM_REPLACESEL, 0, t.as_ptr() as isize);
}

/// 当前"单位"提示串：取最近一次应用过的配置，拼成「名称 分组」。
///
/// 用途是把地址备忘和配置绑定起来：配置叫「XX林业局-办公网」，
/// 备忘里 site 填「XX林业局」，悬停/应用结果就能自动带出该单位的常用地址。
/// 选"最近一次应用"而不是"树上当前选中"，因为托盘悬停时窗口通常是关着的，
/// 没有"选中项"这回事，只有"上次切到了哪套配置"才有意义。
pub fn current_site_hint() -> String {
    unsafe {
        let st = &*std::ptr::addr_of!(UI);
        let Some(p) = st else {
            return String::new();
        };
        let u = &**p;
        let best =
            u.store.data.profiles.iter().filter(|x| !x.lastUsed.is_empty()).max_by(|a, b| a.lastUsed.cmp(&b.lastUsed));
        match best {
            Some(x) => format!("{} {}", x.name, x.group).trim().to_string(),
            None => String::new(),
        }
    }
}

/// 结果弹框里追加的"该单位常用地址"段落（没有匹配就返回空串）
fn site_memo_block(hint: &str) -> String {
    let ms = crate::memo::memos_for_site(hint, 4);
    if ms.is_empty() {
        return String::new();
    }
    let mut s = String::from("\n\n【该单位常用地址】");
    for m in ms {
        s.push_str(&format!("\n{}   {}", m.name, m.first_addr()));
    }
    s
}

/// 刷新网卡下拉。返回 true 表示网卡集合/状态相对上次确实发生了变化。
/// 变化判定只比"名字+连接状态+禁用状态"，避免无意义的定时轮询造成下拉闪烁、选中项跳动。
///
/// ## 为什么不能在刷新时重置用户的选择（2026-11-19 严重 bug）
/// 8 秒兜底定时器会周期性走到这里。旧实现**无条件** RESETCONTENT 重建下拉，
/// 再 `select_adapter(lastAdapter)` 强制选回上次应用的网卡（通常是默认以太网）。
/// 用户选好 WiFi、IP 填到一半时，下拉被偷偷跳回以太网——点应用时
/// `collect_editor` 从下拉读到的是以太网，IP 就改错了对象（WiFi 没改到、
/// 改到别的网卡上）。修法：重填前记住用户当前选中的网卡，重填后恢复它；
/// 且网卡集合没变化时不重填，用户的焦点/输入完全不受影响。
unsafe fn refresh_adapters() -> bool {
    let cbo = GetDlgItem(ui().hwnd, IDC_ADAPTER);
    // 重填前记住用户当前选中的网卡裸名（adapter_name 内部已去掉状态后缀）
    let cur_sel = adapter_name();
    let nics = netinfo::get_nics();
    let sig =
        nics.iter().map(|n| format!("{}|{}|{}", n.name, n.up as u8, n.disabled as u8)).collect::<Vec<_>>().join(";");
    let changed = sig != LAST_NIC_SIG;
    LAST_NIC_SIG = sig;
    // 差异写日志（新增/移除），首次加载不记
    if changed && !FIRST_NIC_REFRESH {
        let names: Vec<String> = nics.iter().map(|n| n.name.clone()).collect();
        // 旧写法是 `let removed: Vec<&String> = LAST_NIC_NAMES.iter()...collect()`，
        // 收集的引用**指向 static mut 本体**，而下面第 500 行又要给 LAST_NIC_NAMES
        // 赋值（= 制造可变引用）—— 可变引用与仍存活的共享引用指向同一块内存，
        // 按 Stacked Borrows 就是 UB（rustc 的 static_mut_refs 判定的正是这个）。
        // 改成"先拷一份快照、再只读快照"，跨语句存活的就只有普通 Vec 了。
        let last_names: Vec<String> = (*std::ptr::addr_of!(LAST_NIC_NAMES)).clone();
        let added: Vec<String> = names.iter().filter(|n| !last_names.contains(n)).cloned().collect();
        let removed: Vec<String> = last_names.iter().filter(|n| !names.contains(n)).cloned().collect();
        let mut msg = format!("[{}] 检测到网卡变化，已自动刷新", now());
        if !added.is_empty() {
            msg.push_str(&format!("；新增：{}", added.join("、")));
        }
        if !removed.is_empty() {
            msg.push_str(&format!("；移除：{}", removed.join("、")));
        }
        msg.push('。');
        log_append(&msg);
        LAST_NIC_NAMES = names;
    } else if changed {
        LAST_NIC_NAMES = nics.iter().map(|n| n.name.clone()).collect();
    }
    FIRST_NIC_REFRESH = false;
    // 只有网卡集合"确实变了"才重建下拉；没变就一个控件都不碰——
    // 用户正在填 IP 时，下拉的焦点/选中项/展开状态必须保持原样。
    if changed {
        SendMessageW(cbo, CB_RESETCONTENT, 0, 0);
        for n in &nics {
            let mut text = n.name.clone();
            if n.disabled {
                text.push_str("  [已禁用]");
            } else if !n.up {
                text.push_str("  [未连接]");
            }
            SendMessageW(cbo, CB_ADDSTRING, 0, w(&text).as_ptr() as isize);
        }
        // 下拉列表按收窄后的控件宽度展开会被截断，这里把展开宽度补回 620
        SendMessageW(cbo, 0x0160 /* CB_SETDROPPEDWIDTH */, 620, 0);
        // 恢复选中：优先用户当前选的那块网卡（改名前后的裸名都能匹配），
        // 只有它不在新列表里（真被拔掉了）才退回上次应用的 lastAdapter。
        // ui() 返回 &'static mut，两次调用会有别名 UB——先 clone 再判断。
        let last = ui().store.data.lastAdapter.clone();
        if !select_adapter(&cur_sel) && !last.is_empty() {
            select_adapter(&last);
        }
    }
    if SendMessageW(cbo, CB_GETCURSEL, 0, 0) == -1 && SendMessageW(cbo, CB_GETCOUNT, 0, 0) > 0 {
        SendMessageW(cbo, CB_SETCURSEL, 0, 0);
    }
    // 顶部「当前网络」信息条（与 C# 版口径一致）
    let mut parts: Vec<String> = Vec::new();
    for n in &nics {
        if !n.up || n.ips.is_empty() {
            continue;
        }
        let mut s = format!("{}  {}", n.name, n.ips[0]);
        // mask_to_bits 返回 Option：None = 拿不到/非法，Some(0) = 合法的 /0。
        // 旧写法 `unwrap_or(0)` 把两者压成同一个 0，/0 的网卡会显示成"没有前缀"。
        let bits = n.masks.first().and_then(|m| crate::tools::mask_to_bits(m));
        if let Some(b) = bits {
            s.push_str(&format!("/{}", b));
        }
        if !n.gateway.is_empty() {
            s.push_str(&format!(" → {}", n.gateway));
        }
        parts.push(s);
    }
    let text = if parts.is_empty() {
        "当前网络：无已连接的网络".to_string()
    } else {
        format!("当前网络:   {}", parts.join("    ｜    "))
    };
    set_text(GetDlgItem(ui().hwnd, IDC_IPSUM), &text);
    changed
}

/// 去掉下拉里附加的状态后缀，得到裸连接名
fn strip_nic_suffix(s: &str) -> String {
    s.replace("  [未连接]", "").replace("  [已禁用]", "").trim().to_string()
}

/// 按裸连接名选中下拉项：项文本可能带 [未连接]/[已禁用] 后缀，
/// 所以不能用 CB_FINDSTRINGEXACT（永远匹配不上，配置里的网卡会"丢"）。
/// 返回是否找到了并选中——刷新时靠它判断用户当前选的网卡是否还在列表里。
unsafe fn select_adapter(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let cbo = GetDlgItem(ui().hwnd, IDC_ADAPTER);
    let cnt = SendMessageW(cbo, CB_GETCOUNT, 0, 0);
    for i in 0..cnt {
        let len = SendMessageW(cbo, CB_GETLBTEXTLEN, i as usize, 0) as usize;
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; len + 2];
        SendMessageW(cbo, CB_GETLBTEXT, i as usize, buf.as_mut_ptr() as isize);
        if strip_nic_suffix(&from_wide(buf.as_ptr())) == name {
            SendMessageW(cbo, CB_SETCURSEL, i as usize, 0);
            return true;
        }
    }
    false
}

unsafe fn adapter_name() -> String {
    let cbo = GetDlgItem(ui().hwnd, IDC_ADAPTER);
    let i = SendMessageW(cbo, CB_GETCURSEL, 0, 0);
    if i == -1 {
        return String::new();
    }
    let len = SendMessageW(cbo, CB_GETLBTEXTLEN, i as usize, 0) as usize;
    if len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len + 2];
    SendMessageW(cbo, CB_GETLBTEXT, i as usize, buf.as_mut_ptr() as isize);
    strip_nic_suffix(&from_wide(buf.as_ptr()))
}

/// 当前"已应用"的配置下标（实测比对结论，见 netinfo::is_profile_active）。
/// 缓存下来供逐帧绘制用：NM_CUSTOMDRAW 每画一行都会问一次，
/// 不能在那儿调 get_nics()（SetupAPI 枚举 + 前缀表），否则树一动就卡
static mut ACTIVE_MARKS: Option<Vec<usize>> = None;

/// 重算"激活"集合（每次刷新列表 / 应用配置后 / 8 秒兜底轮询时调用）
unsafe fn compute_active_marks() -> Vec<usize> {
    let nics = netinfo::get_nics();
    let mut v: Vec<usize> = Vec::new();
    for (i, p) in ui().store.data.profiles.iter().enumerate() {
        if netinfo::is_profile_active(p, &nics) {
            v.push(i);
        }
    }
    v
}

fn is_marked_active(idx: usize) -> bool {
    unsafe {
        match &*std::ptr::addr_of!(ACTIVE_MARKS) {
            Some(v) => v.iter().any(|x| *x == idx),
            None => false,
        }
    }
}

/// 列表文字：激活的加「● 」前缀，与托盘菜单/悬停窗同一标记语义
fn profile_text(p: &Profile, active: bool) -> String {
    if active {
        format!("● {}", p.name)
    } else {
        p.name.clone()
    }
}

/// 就地改写树里所有配置行的文字（不重建树：分组展开状态与选中项都不动）
unsafe fn apply_active_marks(tree: HWND, marks: &[usize]) {
    let mut root = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    while !root.is_null() {
        let p = item_param(tree, root as isize);
        if p & GROUP_FLAG != 0 {
            let mut c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, root as isize) as HWND;
            while !c.is_null() {
                set_node_mark(tree, c, marks);
                c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, c as isize) as HWND;
            }
        } else {
            set_node_mark(tree, root, marks);
        }
        root = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, root as isize) as HWND;
    }
}

unsafe fn set_node_mark(tree: HWND, node: HWND, marks: &[usize]) {
    let idx = item_param(tree, node as isize);
    // 根级未分组配置与分组子项都是普通配置行，越界说明节点已被删掉，跳过
    if idx >= ui().store.data.profiles.len() {
        return;
    }
    let text = profile_text(&ui().store.data.profiles[idx], marks.contains(&idx));
    let mut t = w(&text);
    let mut item: TVITEMW = zeroed();
    item.mask = TVIF_TEXT as u32;
    item.hItem = node as isize;
    item.pszText = t.as_mut_ptr();
    item.cchTextMax = t.len() as i32;
    SendMessageW(tree, TVM_SETITEMW, 0, &item as *const _ as isize);
}

/// 重新判定并刷新"激活"标记。用于应用配置之后、以及 8 秒兜底轮询
/// （用户在 ncpa.cpl 里手改 IP 时，即使不动本程序，标记也会在一个轮询周期内跟上）
pub unsafe fn refresh_active_marks() {
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    if tree.is_null() {
        return;
    }
    let marks = compute_active_marks();
    let changed = match &*std::ptr::addr_of!(ACTIVE_MARKS) {
        Some(old) => *old != marks,
        None => true,
    };
    if !changed {
        return;
    }
    *std::ptr::addr_of_mut!(ACTIVE_MARKS) = Some(marks.clone());
    apply_active_marks(tree, &marks);
    InvalidateRect(tree, std::ptr::null(), 0);
}

/// 重建配置树（按搜索过滤）
unsafe fn refresh_tree(filter: &str) {
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    // 重建前记住当前选中的配置。旧实现无条件 `ui().current = None`，
    // 导致编辑区明明显示着配置 A，点"应用/保存"却弹"请先双击左侧配置"——
    // selected_cfg() 读树的选中项，树被清空后就是 None，ui().current 也没了。
    // 重建后按同一 index 恢复选中节点；若该配置被搜索过滤掉了（树里找不到），
    // 保留 ui().current 兜底，仍符合"所见即所改"。
    let keep = selected_cfg().or_else(|| ui().current);
    // 重建前记下哪些分组是收起的，重建后原样恢复——
    // 否则任何一次保存/刷新都会把用户手动收起的分组重新展开
    let mut collapsed: Vec<String> = Vec::new();
    let mut had_prev = false;
    let mut prev = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    while !prev.is_null() {
        // 根级现在既有分组也有未分组配置，只有分组节点才有展开状态
        if item_param(tree, prev as isize) & GROUP_FLAG != 0 {
            had_prev = true;
            let st = SendMessageW(tree, TVM_GETITEMSTATE, prev as usize, TVIS_EXPANDED as isize);
            if st & TVIS_EXPANDED as isize == 0 {
                collapsed.push(tree_item_text(tree, prev));
            }
        }
        prev = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, prev as isize) as HWND;
    }

    SendMessageW(tree, WM_SETREDRAW, 0, 0);
    SendMessageW(tree, TVM_DELETEITEM, 0, TVI_ROOT as isize);

    // 建树前先算一次"激活"集合：条目文字里的「● 」前缀与后面逐帧绘制的颜色都吃它
    let marks = compute_active_marks();
    *std::ptr::addr_of_mut!(ACTIVE_MARKS) = Some(marks.clone());

    let f = filter.to_lowercase();
    let groups = ui().store.groups();
    for (gi, g) in groups.iter().enumerate() {
        let kids: Vec<usize> = ui()
            .store
            .data
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| p.group == *g && profile_matches(p, &f))
            .map(|(i, _)| i)
            .collect();
        let gmatch = !f.is_empty() && g.to_lowercase().contains(&f);
        if !gmatch && kids.is_empty() {
            continue;
        }
        let gnode = insert_item(tree, std::ptr::null_mut(), g, GROUP_FLAG | gi);
        for ki in kids {
            let p = &ui().store.data.profiles[ki];
            let text = profile_text(p, marks.contains(&ki));
            insert_item(tree, gnode, &text, ki);
        }
        // 首次构建：全部展开；之后沿用用户当前的收起/展开状态
        let expand = !had_prev || !collapsed.iter().any(|x| x == g);
        if expand {
            SendMessageW(tree, TVM_EXPAND, TVE_EXPAND as usize, gnode as isize);
        }
    }
    // 未分组的配置直接作为根级条目，不额外造"未分组"分组节点
    for (ki, p) in ui().store.data.profiles.iter().enumerate() {
        if !p.group.is_empty() || !profile_matches(p, &f) {
            continue;
        }
        let text = profile_text(p, marks.contains(&ki));
        insert_item(tree, std::ptr::null_mut(), &text, ki);
    }
    SendMessageW(tree, WM_SETREDRAW, 1, 0);
    // 必须主动作废并立即重画：ValidateRect 是"声明已画完"（阻止重绘），
    // 结果旧像素残留，新条目和别的分组文字叠在一起
    InvalidateRect(tree, std::ptr::null(), 0);
    UpdateWindow(tree);

    // 恢复重建前的选中项：树里能找到就重新选中并同步 current；
    // 被搜索过滤掉时保留 ui().current 不动（编辑区内容不变）。
    if let Some(i) = keep {
        if i < ui().store.data.profiles.len() {
            let n = find_cfg_node(tree, i);
            if !n.is_null() {
                SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, n as isize);
                ui().current = Some(i);
            }
            // 找不到（被过滤掉）时不改 ui().current——编辑区仍显示这条配置
        } else {
            ui().current = None;
        }
    } else {
        ui().current = None;
    }
}

/// 搜索过滤：名称/分组/IP/备注/网卡任一命中
fn profile_matches(p: &Profile, f: &str) -> bool {
    f.is_empty()
        || p.name.to_lowercase().contains(f)
        || p.group.to_lowercase().contains(f)
        || p.ip_text().to_lowercase().contains(f)
        || p.note.to_lowercase().contains(f)
        || p.adapter.to_lowercase().contains(f)
}

/// 读树节点的显示文字（用于按名字记住分组的展开状态）
unsafe fn tree_item_text(tree: HWND, h: HWND) -> String {
    let mut buf = [0u16; 512];
    let mut item: TVITEMW = zeroed();
    item.hItem = h as isize;
    item.mask = TVIF_TEXT as u32;
    item.pszText = buf.as_mut_ptr();
    item.cchTextMax = buf.len() as i32;
    SendMessageW(tree, TVM_GETITEMW, 0, &mut item as *mut _ as isize);
    from_wide(buf.as_ptr())
}

unsafe fn insert_item(tree: HWND, parent: HWND, text: &str, param: usize) -> HWND {
    let mut t = w(text);
    let mut item: TVITEMW = zeroed();
    item.mask = (TVIF_TEXT | TVIF_PARAM) as u32;
    item.pszText = t.as_mut_ptr();
    item.cchTextMax = t.len() as i32;
    item.lParam = param as isize;
    let mut ins: TVINSERTSTRUCTW = zeroed();
    ins.hParent = parent as isize;
    ins.hInsertAfter = TVI_LAST;
    ins.Anonymous.item = item;
    SendMessageW(tree, TVM_INSERTITEMW, 0, &ins as *const _ as isize) as HWND
}

unsafe fn item_param(tree: HWND, h: isize) -> usize {
    let mut item: TVITEMW = zeroed();
    item.hItem = h;
    item.mask = TVIF_PARAM as u32;
    SendMessageW(tree, TVM_GETITEMW, 0, &mut item as *mut _ as isize);
    item.lParam as usize
}

/// 当前选中的配置下标
unsafe fn selected_cfg() -> Option<usize> {
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    let sel = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CARET as usize, 0) as HWND;
    if sel.is_null() {
        return None;
    }
    let p = item_param(tree, sel as isize);
    if p & GROUP_FLAG != 0 {
        None
    } else {
        Some(p)
    }
}

// ---------- 树拖拽：分组调序 / 配置进出分组 / 配置同级调位 ----------
// windows-sys 0.59 的 WindowsAndMessaging 模块不导出 WM_CAPTURECHANGED（0x0215），
// 必须自定义：若直接写 `WM_CAPTURECHANGED =>` 会被当成变量绑定吞掉后续所有消息
// （同 traytip.rs 里 WM_MOUSELEAVE 的坑）
const WM_CAPTURECHANGED: u32 = 0x0215;
static mut DRAG_SRC: isize = 0; // 正在拖动的节点 HTREEITEM
static mut DRAG_IS_GROUP: bool = false; // 拖的是分组节点还是配置节点
static mut DRAG_TGT: isize = 0; // 悬停目标节点（0 = 无）
static mut DRAG_AFTER: bool = false; // 目标下半区 = 插到目标之后
static mut DRAG_INTO: bool = false; // 配置拖到分组行上 = 移入该分组
static mut DRAG_OUT: bool = false; // 配置拖到列表空白处 = 移出分组（到未分组末尾）

unsafe fn drag_reset(tree: HWND) {
    DRAG_SRC = 0;
    DRAG_TGT = 0;
    DRAG_IS_GROUP = false;
    DRAG_INTO = false;
    DRAG_OUT = false;
    // 清掉拖动源高亮和插入线
    SendMessageW(tree, TVM_SELECTITEM, TVGN_DROPHILITE as usize, 0);
    SendMessageW(tree, TVM_SETINSERTMARK, 0, 0);
    ReleaseCapture();
}

unsafe fn drag_cancel(tree: HWND) {
    if DRAG_SRC != 0 {
        drag_reset(tree);
    }
}

/// 分组节点的插入线锚点：展开且有子项 → 最后一个子项下方；
/// 收起或空组 → 分组行自身下方。配合 DRAG_INTO 表达"移入该分组"。
unsafe fn drag_into_anchor(tree: HWND, g: HWND) -> HWND {
    let expanded =
        SendMessageW(tree, TVM_GETITEMSTATE, g as usize, TVIS_EXPANDED as isize) & TVIS_EXPANDED as isize != 0;
    if !expanded {
        return g;
    }
    let mut c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, g as isize) as HWND;
    if c.is_null() {
        return g;
    }
    let mut last = c;
    loop {
        c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, last as isize) as HWND;
        if c.is_null() {
            break;
        }
        last = c;
    }
    last
}

/// 目标行的竖直中点（客户端坐标）。TVM_GETITEMRECT 要求 rc.left 先置 1。
unsafe fn item_mid_y(tree: HWND, h: HWND) -> i32 {
    let mut rc: RECT = zeroed();
    rc.left = 1;
    SendMessageW(tree, TVM_GETITEMRECT, h as usize, &mut rc as *mut RECT as isize);
    (rc.top + rc.bottom) / 2
}

unsafe fn drag_finish(tree: HWND) {
    let (src, tgt, after) = (DRAG_SRC, DRAG_TGT, DRAG_AFTER);
    let isg = DRAG_IS_GROUP;
    let out = DRAG_OUT;
    drag_reset(tree);
    if src == 0 {
        return;
    }
    let src_param = item_param(tree, src);
    if isg {
        // —— 分组间排序（拖到另一组上/下半区 = 插到它前/后）——
        if tgt == 0 || src == tgt {
            return;
        }
        let src_name = tree_item_text(tree, src as HWND);
        let tgt_name = tree_item_text(tree, tgt as HWND);
        let keep = ui().current;
        let mut order = ui().store.groups();
        let (Some(si), Some(mut ti)) =
            (order.iter().position(|x| *x == src_name), order.iter().position(|x| *x == tgt_name))
        else {
            return;
        };
        order.remove(si);
        // 源在目标前面时，移除后目标下标左移一位
        if ti > si {
            ti -= 1;
        }
        let at = (if after { ti + 1 } else { ti }).min(order.len());
        order.insert(at, src_name.clone());
        ui().store.set_group_order(order);
        let _ = ui().store.save();
        refresh_tree("");
        if let Some(i) = keep {
            let n = find_cfg_node(tree, i);
            if !n.is_null() {
                SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, n as isize);
            }
        }
        log_append(&format!(
            "[{}] 已调整分组顺序：「{}」移到「{}」{}",
            now(),
            src_name,
            tgt_name,
            if after { "之后" } else { "之前" }
        ));
        return;
    }
    // —— 配置拖动 ——（数据操作抽成纯函数，/dragtest 调试参数直接复用同一条路径）
    if src_param & GROUP_FLAG != 0 {
        return; // 参数校验：必须是配置节点
    }
    let src_i = src_param;
    let v = &mut ui().store.data.profiles;
    if src_i >= v.len() {
        return;
    }
    let src_name = v[src_i].name.clone();
    let outcome: Option<usize>;
    if out {
        // 拖出分组 → 设为未分组，放到未分组段末尾（未分组按数组序显示在根级）
        outcome = Some(profile_move_out(v, src_i));
        log_append(&format!("[{}] 已把「{}」移出分组（未分组末尾）", now(), src_name));
    } else if tgt != 0 {
        let tp = item_param(tree, tgt);
        if tp & GROUP_FLAG != 0 {
            // 拖到分组行 = 移入该分组，追加到该组现有成员之后
            let gname = tree_item_text(tree, tgt as HWND);
            outcome = profile_move_into(v, src_i, &gname);
            if outcome.is_none() {
                return; // 已在该分组，就地不动（防误碰重排组内顺序）
            }
            log_append(&format!("[{}] 已把「{}」移入分组「{}」", now(), src_name, gname));
        } else {
            // 拖到某配置行 = 插到它前/后（归属跟随目标：拖到分组内配置旁自动进组，
            // 拖到未分组配置旁自动出组）
            let tg_group = v[tp].group.clone();
            match profile_move_adjacent(v, src_i, tp, after) {
                Some(at) => outcome = Some(at),
                None => return,
            }
            let dest = if tg_group.is_empty() { "未分组".to_string() } else { format!("分组「{}」", tg_group) };
            let neighbor = &ui().store.data.profiles[outcome.unwrap()];
            log_append(&format!(
                "[{}] 已把「{}」移到 {} 的{}「{}」",
                now(),
                src_name,
                dest,
                if after { "后面" } else { "前面" },
                neighbor.name
            ));
        }
    } else {
        return; // 无有效落点
    }
    let new_idx = outcome.unwrap_or_else(|| ui().store.data.profiles.len() - 1);
    let _ = ui().store.save();
    refresh_tree("");
    let n = find_cfg_node(tree, new_idx);
    if !n.is_null() {
        SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, n as isize);
    }
    ui().current = Some(new_idx);
}

// ---------- 拖拽数据操作（纯函数，drag_finish 与 /dragtest 共用） ----------

/// 拖出分组：设为未分组并移到未分组段末尾。返回该配置的新下标。
fn profile_move_out(v: &mut Vec<Profile>, src_i: usize) -> usize {
    let mut p = v.remove(src_i);
    p.group = String::new();
    v.push(p);
    v.len() - 1
}

/// 拖入分组：归属改为 g 并移到该组现有成员之后。返回新下标；
/// 已在组内返回 None（无操作，防误碰重排组内顺序）。
fn profile_move_into(v: &mut Vec<Profile>, src_i: usize, g: &str) -> Option<usize> {
    if v[src_i].group == g {
        return None;
    }
    let mut p = v.remove(src_i);
    p.group = g.to_string();
    let last = (0..v.len()).rev().find(|&i| v[i].group == p.group);
    match last {
        Some(i) => {
            v.insert(i + 1, p);
            Some(i + 1)
        }
        None => {
            v.push(p);
            Some(v.len() - 1)
        }
    }
}

/// 拖到某配置前/后：归属跟随目标（可跨组、可出组），插到目标相邻位置。
/// 返回新下标；目标下标非法返回 None。
fn profile_move_adjacent(v: &mut Vec<Profile>, src_i: usize, tgt_i: usize, after: bool) -> Option<usize> {
    if tgt_i >= v.len() || tgt_i == src_i {
        return None;
    }
    let tg = v[tgt_i].group.clone();
    v[src_i].group = tg;
    let mut t_i = tgt_i;
    let p = v.remove(src_i);
    if t_i > src_i {
        t_i -= 1; // 源在目标前面时，移除后目标下标左移一位
    }
    let at = (t_i + if after { 1 } else { 0 }).min(v.len());
    v.insert(at, p);
    Some(at)
}

/// /dragtest=cmd 调试支持：无窗口环境下直接驱动拖拽数据操作并落盘，
/// 结果写 dragtest_result.txt（与 /nicdump 同风格）。
/// cmd 形如 out:1 / into:2:A / adj:0,3,1（src,tgt,after）
pub fn drag_test(cmd: &str) {
    let mut store = Store::load();
    let (kind, rest) = cmd.split_once(':').unwrap_or(("", ""));
    let v = &mut store.data.profiles;
    let res: Result<String, String> = match kind {
        "out" => rest.parse::<usize>().map_err(|e| e.to_string()).map(|i| {
            let ni = profile_move_out(v, i);
            format!("out {} -> new_idx={}", i, ni)
        }),
        "into" => match rest.split_once(':') {
            None => Err("格式应为 into:源下标:分组名".to_string()),
            Some((si, g)) => match si.parse::<usize>() {
                Err(e) => Err(e.to_string()),
                Ok(i) => match profile_move_into(v, i, g) {
                    Some(ni) => Ok(format!("into {} -> {} new_idx={}", i, g, ni)),
                    None => Ok(format!("into {} -> {} 已在组内，无操作", i, g)),
                },
            },
        },
        "adj" => {
            let parts: Vec<&str> = rest.split(',').collect();
            if parts.len() != 3 {
                Err("格式应为 adj:源下标,目标下标,after(0/1)".to_string())
            } else {
                let parsed = (|| {
                    let si = parts[0].parse::<usize>().map_err(|e| e.to_string())?;
                    let ti = parts[1].parse::<usize>().map_err(|e| e.to_string())?;
                    let af = parts[2].parse::<usize>().map_err(|e| e.to_string())? != 0;
                    Ok((si, ti, af))
                })();
                match parsed {
                    Err(e) => Err(e),
                    Ok((si, ti, af)) => match profile_move_adjacent(v, si, ti, af) {
                        Some(ni) => Ok(format!("adj {},{},{} -> new_idx={}", si, ti, af as u8, ni)),
                        None => Ok(format!("adj {},{},{} -> 无操作", si, ti, af as u8)),
                    },
                }
            }
        }
        _ => Err(format!("未知子命令：{}", kind)),
    };
    let mut out = match res {
        Ok(msg) => match store.save() {
            Ok(_) => msg,
            Err(e) => format!("ERROR: 保存失败: {}", e),
        },
        Err(e) => format!("ERROR: {}", e),
    };
    out.push_str("\r\n\r\n当前顺序：\r\n");
    for (i, p) in store.data.profiles.iter().enumerate() {
        out.push_str(&format!("[{}] {} (group={})\r\n", i, p.name, if p.group.is_empty() { "-" } else { &p.group }));
    }
    let dir =
        Store::resolve_data_file().parent().map(|d| d.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from("."));
    let _ = std::fs::write(dir.join("dragtest_result.txt"), out);
}

/// 树控件子类化：拖动时接管鼠标消息，画插入线/高亮源节点并落位
unsafe extern "system" fn tree_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if DRAG_SRC != 0 {
        match msg {
            WM_MOUSEMOVE => {
                let pt = POINT { x: (lp as i16) as i32, y: ((lp >> 16) as i16) as i32 };
                let mut hti: TVHITTESTINFO = zeroed();
                hti.pt = pt;
                SendMessageW(hwnd, TVM_HITTEST, 0, &mut hti as *mut TVHITTESTINFO as isize);
                // TVHT_ONITEM = ICON|LABEL|STATEICON = 0x0046
                // TVHT_NOWHERE = 0x0001（客户区但在最后一条之下）、TVHT_BELOW = 0x0200
                let mut tgt: isize = 0;
                let mut after = false;
                let mut into = false;
                let mut out = false;
                let on_item = hti.hItem != 0 && hti.hItem != DRAG_SRC && (hti.flags & 0x0046) != 0;
                if on_item {
                    let tgt_is_group = item_param(hwnd, hti.hItem) & GROUP_FLAG != 0;
                    if DRAG_IS_GROUP {
                        // 分组只跟分组换序
                        if tgt_is_group {
                            tgt = hti.hItem;
                            after = pt.y > item_mid_y(hwnd, hti.hItem as HWND);
                        }
                    } else if tgt_is_group {
                        // 配置拖到分组行 = 移入该分组
                        tgt = hti.hItem;
                        into = true;
                    } else {
                        // 配置拖到配置行 = 插到它前/后（归属跟随目标）
                        tgt = hti.hItem;
                        after = pt.y > item_mid_y(hwnd, hti.hItem as HWND);
                    }
                } else if !DRAG_IS_GROUP && hti.hItem == 0 && (hti.flags & (0x0001 | 0x0200)) != 0 {
                    // 配置拖到列表空白处 = 移出分组（未分组末尾）
                    out = true;
                }
                DRAG_TGT = tgt;
                DRAG_AFTER = after;
                DRAG_INTO = into;
                DRAG_OUT = out;
                if into {
                    let anchor = drag_into_anchor(hwnd, tgt as HWND);
                    SendMessageW(hwnd, TVM_SETINSERTMARK, 1, anchor as isize);
                } else if tgt != 0 {
                    SendMessageW(hwnd, TVM_SETINSERTMARK, after as usize, tgt as isize);
                } else if out {
                    let last = SendMessageW(hwnd, TVM_GETNEXTITEM, TVGN_LASTVISIBLE as usize, 0) as HWND;
                    if !last.is_null() {
                        SendMessageW(hwnd, TVM_SETINSERTMARK, 1, last as isize);
                    } else {
                        SendMessageW(hwnd, TVM_SETINSERTMARK, 0, 0);
                    }
                } else {
                    SendMessageW(hwnd, TVM_SETINSERTMARK, 0, 0);
                }
                return 0;
            }
            WM_LBUTTONUP => {
                drag_finish(hwnd);
                return 0;
            }
            WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
                drag_cancel(hwnd);
                return 0;
            }
            WM_CAPTURECHANGED => {
                // 捕获被别的窗口抢走（lp=0 是自己 ReleaseCapture 触发的，此时标志已清）
                if DRAG_SRC != 0 {
                    drag_cancel(hwnd);
                }
                return 0;
            }
            _ => {}
        }
    }
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
}

unsafe fn find_cfg_node(tree: HWND, cfg_index: usize) -> HWND {
    let mut g = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    while !g.is_null() {
        let gp = item_param(tree, g as isize);
        // 根级也可能是未分组配置（不是分组节点）
        if gp & GROUP_FLAG == 0 {
            if gp == cfg_index {
                return g;
            }
        } else {
            let mut c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, g as isize) as HWND;
            while !c.is_null() {
                if item_param(tree, c as isize) == cfg_index {
                    return c;
                }
                c = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, c as isize) as HWND;
            }
        }
        g = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_NEXT as usize, g as isize) as HWND;
    }
    std::ptr::null_mut()
}

/// 配置 → 输入框
unsafe fn load_profile(i: usize) {
    if i >= ui().store.data.profiles.len() {
        return;
    }
    ui().current = Some(i);
    let p = ui().store.data.profiles[i].clone();
    let cbo = GetDlgItem(ui().hwnd, IDC_GROUP);
    SendMessageW(cbo, CB_RESETCONTENT, 0, 0);
    // 首项固定为"不分组"：可显式选择让配置不进入任何分组
    SendMessageW(cbo, CB_ADDSTRING, 0, w(GROUP_NONE).as_ptr() as isize);
    for g in ui().store.groups() {
        SendMessageW(cbo, CB_ADDSTRING, 0, w(&g).as_ptr() as isize);
    }
    // 可编辑下拉：直接设文本（含已有分组与新输入都能显示）
    set_text(cbo, if p.group.is_empty() { GROUP_NONE } else { &p.group });
    set_text(GetDlgItem(ui().hwnd, IDC_NAME), &p.name);
    if !p.adapter.is_empty() {
        let picked = select_adapter(&p.adapter);
        // 旧名找不到（网卡改名/换口）时，下拉还停在上次那块卡上。
        // 若直接保存/应用，会把这块"错误的网卡"写回配置并改错对象。
        // 先按 GUID 绑定反查当前名字；仍找不到就清空选择，强制用户重新选。
        if !picked {
            let bind_key = if p.id.is_empty() { p.name.clone() } else { p.id.clone() };
            let data_file = ui().store.data_file.clone();
            let resolved = crate::bindings::resolve_adapter(&data_file, &bind_key, &p.adapter);
            if resolved.matched_by == crate::bindings::MatchKind::Guid && select_adapter(&resolved.name) {
                log_append(&format!(
                    "[{}] 配置「{}」原网卡「{}」已改名，按网卡身份对应到「{}」",
                    now(),
                    p.name,
                    p.adapter,
                    resolved.name
                ));
            } else {
                // 下拉清空：adapter_name() 返回空，保存会写空网卡、应用会明确提示"请选择网卡"，
                // 都比带着上次那块错误网卡去改对象安全。
                SendMessageW(GetDlgItem(ui().hwnd, IDC_ADAPTER), CB_SETCURSEL, usize::MAX, 0);
                log_append(&format!(
                    "[{}] 配置「{}」的网卡「{}」已不在，请重新选择网卡后再保存/应用",
                    now(),
                    p.name,
                    p.adapter
                ));
            }
        }
    }
    SendMessageW(GetDlgItem(ui().hwnd, IDC_MODE), CB_SETCURSEL, if p.dhcp { 1 } else { 0 }, 0);
    // 主 IP / 主掩码只放第一个；第二个起进「多 IP」列表
    set_text(GetDlgItem(ui().hwnd, IDC_IPS), &p.main_ip());
    set_text(GetDlgItem(ui().hwnd, IDC_MASK), &p.main_mask());
    set_text(GetDlgItem(ui().hwnd, IDC_GW), &p.gateway);
    set_text(GetDlgItem(ui().hwnd, IDC_DNS), &p.dns1);
    set_text(GetDlgItem(ui().hwnd, IDC_NOTE), &p.note);
    // 多 IP：有额外 IP 就自动勾上并铺进列表，没有就取消勾选并清空
    commit_cell_edit();
    let extra = p.extra_ips();
    let has_extra = !extra.is_empty();
    *extras() = extra;
    SendMessageW(GetDlgItem(ui().hwnd, IDC_MULTI), BM_SETCHECK, if has_extra { 1 } else { 0 }, 0);
    refresh_ip_list();
    update_toggle_text();
    sync_mode_inputs(ui().hwnd);
}

/// 获取方式与输入框的联动：
/// DHCP 模式下 IP/掩码/网关是静态参数、根本不生效，置灰避免误导用户以为"填了就能改"。
/// DNS 框保持可编辑——本程序支持"IP 自动获取 + DNS 手工指定"（如 114.114.114.114）。
unsafe fn sync_mode_inputs(hwnd: HWND) {
    let dhcp = SendMessageW(GetDlgItem(hwnd, IDC_MODE), CB_GETCURSEL, 0, 0) == 1;
    let en = if dhcp { 0 } else { 1 };
    for id in [IDC_IPS, IDC_MASK, IDC_GW, IDC_MULTI] {
        EnableWindow(GetDlgItem(hwnd, id), en);
    }
    EnableWindow(GetDlgItem(hwnd, IDC_DNS), 1);
    // 多 IP 列表/删除按钮：DHCP 下整体置灰，否则跟勾选框走
    if dhcp {
        EnableWindow(GetDlgItem(hwnd, IDC_IPLIST), 0);
        EnableWindow(GetDlgItem(hwnd, IDC_IPDEL), 0);
    } else {
        sync_multi_state();
    }
}

unsafe fn update_toggle_text() {
    let btn = GetDlgItem(ui().hwnd, IDC_TOGGLE);
    let name = adapter_name();
    if name.is_empty() {
        set_text(btn, "禁用网卡");
        EnableWindow(btn, 0);
        return;
    }
    // 用"是否被禁用"决定按钮，而不是"是否已连接"：
    // 网线没插时 OperStatus 也是 down，拿它判断会永远显示"启用网卡"，
    // 点了只是在启用一块已经启用的网卡 —— 用户看到的"启用/禁用不互斥"就是这么来的
    let present = netinfo::adapter_present(&name);
    let disabled = netinfo::adapter_disabled(&name);
    set_text(
        btn,
        if !present {
            "网卡未在位"
        } else if disabled {
            "启用网卡"
        } else {
            "禁用网卡"
        },
    );
    // 设备都不在位（USB 网卡已拔）时按钮置灰，避免点了只弹一句"无法操作"
    EnableWindow(btn, if present { 1 } else { 0 });
}

// ---------- 多 IP 列表：草稿 ↔ 列表控件 ----------

fn extras() -> &'static mut Vec<(String, String)> {
    unsafe { &mut *std::ptr::addr_of_mut!(EXTRA_IPS) }
}

/// 「多 IP」是否勾选
unsafe fn multi_checked() -> bool {
    SendMessageW(GetDlgItem(ui().hwnd, IDC_MULTI), BM_GETCHECK, 0, 0) == BST_CHECKED as isize
}

/// 用草稿重建列表（两列：IP / 掩码）
unsafe fn refresh_ip_list() {
    // 重建会打乱控件，先把正在编辑的单元格收尾，否则丢掉刚敲的内容
    commit_cell_edit();
    let lv = GetDlgItem(ui().hwnd, IDC_IPLIST);
    if lv.is_null() {
        return;
    }
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    for (i, (ip, mask)) in extras().iter().enumerate() {
        let mut it: LVITEMW = zeroed();
        it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
        it.iItem = i as i32;
        it.lParam = i as isize;
        let mut t0 = w(ip);
        it.pszText = t0.as_mut_ptr();
        let row = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        let mut t1 = w(mask);
        let mut sub: LVITEMW = zeroed();
        sub.mask = LVIF_TEXT as u32;
        sub.iItem = row as i32;
        sub.iSubItem = 1;
        sub.pszText = t1.as_mut_ptr();
        SendMessageW(lv, LVM_SETITEM, 0, &sub as *const _ as isize);
    }
}

/// 勾选/取消「多 IP」：列表与删除按钮跟着启用/置灰。
/// 取消勾选会清空草稿——不勾选却留着行，下次勾上会冒出用户以为已删掉的 IP。
unsafe fn sync_multi_state() {
    let on = multi_checked();
    EnableWindow(GetDlgItem(ui().hwnd, IDC_IPLIST), if on { 1 } else { 0 });
    EnableWindow(GetDlgItem(ui().hwnd, IDC_IPDEL), if on { 1 } else { 0 });
    if !on {
        extras().clear();
        refresh_ip_list();
    }
}

/// 单元格矩形（相对列表客户区）。LVM_GETITEMRECT 只给整行，
/// 子项左右边界要靠表头控件的 HDM_GETITEMRECT 拿。
unsafe fn cell_rect(lv: HWND, row: i32, col: i32) -> Option<(i32, i32, i32, i32)> {
    let mut rc: RECT = zeroed();
    rc.left = LVIR_BOUNDS as i32;
    if SendMessageW(lv, LVM_GETITEMRECT, row as usize, &mut rc as *mut _ as isize) == 0 {
        return None;
    }
    let hdr = SendMessageW(lv, LVM_GETHEADER, 0, 0) as HWND;
    if hdr.is_null() {
        return None;
    }
    let mut hr: RECT = zeroed();
    if SendMessageW(hdr, HDM_GETITEMRECT, col as usize, &mut hr as *mut _ as isize) == 0 {
        return None;
    }
    Some((hr.left, rc.top, hr.right, rc.bottom))
}

/// 在 (row, col) 上盖一个编辑框直接改这一格。提交：回车/Tab/失焦；取消：Esc。
unsafe fn begin_cell_edit(row: usize, col: usize) {
    let lv = GetDlgItem(ui().hwnd, IDC_IPLIST);
    if lv.is_null() {
        return;
    }
    commit_cell_edit();
    let Some((ip, mask)) = extras().get(row).cloned() else {
        return;
    };
    let text = if col == 0 { ip } else { mask };
    let Some((l, t, r, b)) = cell_rect(lv, row as i32, col as i32) else {
        return;
    };
    let hinst = GetModuleHandleW(null());
    let ed = CreateWindowExW(
        0,
        w("EDIT").as_ptr(),
        w(&text).as_ptr(),
        WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
        l,
        t,
        (r - l).max(20),
        (b - t).max(16),
        lv,
        std::ptr::null_mut(),
        hinst,
        null() as *const c_void,
    );
    if ed.is_null() {
        return;
    }
    apply_font(ed, ui_font());
    let old = SetWindowLongPtrW(ed, GWLP_WNDPROC, cell_edit_proc as *const () as isize);
    SetWindowLongPtrW(ed, GWLP_USERDATA, old);
    CELL_EDIT = Some(ed);
    CELL_ROW = row;
    CELL_COL = col;
    SendMessageW(ed, EM_SETSEL, 0, -1isize);
    SetFocus(ed);
}

/// 提交当前单元格编辑：写回草稿并收起编辑框
unsafe fn commit_cell_edit() {
    let Some(ed) = *std::ptr::addr_of!(CELL_EDIT) else {
        return;
    };
    let row = CELL_ROW;
    let col = CELL_COL;
    // 先摘掉再销毁：DestroyWindow 会触发 WM_KILLFOCUS，不加闸会顺着回调再提交一次
    CELL_COMMITTING = true;
    CELL_EDIT = None;
    let mut buf = vec![0u16; 256];
    let n = SendMessageW(ed, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize);
    let text = String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string();
    if let Some(e) = extras().get_mut(row) {
        if col == 0 {
            e.0 = text;
        } else {
            e.1 = text;
        }
    }
    DestroyWindow(ed);
    CELL_COMMITTING = false;
}

/// 取消当前单元格编辑（Esc）：丢弃刚敲的内容
unsafe fn cancel_cell_edit() {
    let Some(ed) = *std::ptr::addr_of!(CELL_EDIT) else {
        return;
    };
    CELL_COMMITTING = true;
    CELL_EDIT = None;
    DestroyWindow(ed);
    CELL_COMMITTING = false;
}

/// 单元格编辑框的键盘处理：回车提交并下移一行，Tab 提交并右移一列，Esc 取消
unsafe extern "system" fn cell_edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    let call =
        |h: HWND, m: u32, w: WPARAM, l: LPARAM| -> LRESULT { CallWindowProcW(std::mem::transmute(old), h, m, w, l) };
    match msg {
        // 主消息循环用 IsDialogMessageW 做对话框式焦点切换，Tab/回车/Esc 会先被它吃掉，
        // 根本到不了这个编辑框。声明"这些键我自己处理"，它们才会真正送进来。
        WM_GETDLGCODE => return (DLGC_WANTALLKEYS | DLGC_WANTTAB) as LRESULT,
        WM_KEYDOWN => {
            let vk = wp as u32;
            if vk == VK_RETURN as u32 {
                let row = CELL_ROW;
                let col = CELL_COL;
                commit_cell_edit();
                refresh_ip_list();
                // 回车：跳到下一行同一列；没有下一行就右移到掩码列接着填
                if row + 1 < extras().len() {
                    begin_cell_edit(row + 1, col);
                } else if col == 0 {
                    begin_cell_edit(row, 1);
                }
                return 0;
            }
            if vk == VK_TAB as u32 {
                let row = CELL_ROW;
                let col = CELL_COL;
                commit_cell_edit();
                refresh_ip_list();
                if col == 0 {
                    begin_cell_edit(row, 1);
                } else if row + 1 < extras().len() {
                    begin_cell_edit(row + 1, 0);
                }
                return 0;
            }
            if vk == VK_ESCAPE as u32 {
                cancel_cell_edit();
                refresh_ip_list();
                return 0;
            }
        }
        WM_KILLFOCUS => {
            if !*std::ptr::addr_of!(CELL_COMMITTING) {
                commit_cell_edit();
                // 点别处 = 提交并把值刷回列表（和 Excel 一致）
                refresh_ip_list();
                return 0;
            }
        }
        _ => {}
    }
    call(hwnd, msg, wp, lp)
}

/// 在列表末尾追加一条空 IP，并直接进入第一格编辑（双击空白处的效果）
unsafe fn append_blank_ip() {
    if !multi_checked() {
        return;
    }
    commit_cell_edit();
    extras().push((String::new(), String::new()));
    refresh_ip_list();
    let row = extras().len() - 1;
    begin_cell_edit(row, 0);
}

/// 删除列表里选中的那一行
unsafe fn do_ip_del() {
    commit_cell_edit();
    let lv = GetDlgItem(ui().hwnd, IDC_IPLIST);
    let row = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) as i32;
    if row < 0 || row as usize >= extras().len() {
        MessageBoxW(ui().hwnd, w("先在列表里选中一行。").as_ptr(), w("多 IP").as_ptr(), MB_ICONINFORMATION);
        return;
    }
    extras().remove(row as usize);
    refresh_ip_list();
}

/// 输入框 → 配置
/// 把编辑区内容收集进任意 Profile（不动 id / dns2）
unsafe fn collect_editor(p: &mut Profile) -> Result<(), String> {
    // 只取一次 ui()。
    // ui() 是从裸指针解引用出 &'static mut MainUi —— 编译器看不见它与
    // 第二次 ui() 拿到的是同一块内存。第二次调用会制造第二个 &mut，
    // 按 Stacked Borrows 第一个 &mut 立刻失效，而第一个 u 后面还在用 → 别名 UB。
    // UB 比崩溃更难排查（作者原注释说得对），所以这里老老实实只取一次。
    let u = ui();
    let g = get_text(GetDlgItem(u.hwnd, IDC_GROUP));
    // 选中"（不分组）"就存空分组名；万一用户真建了同名分组则按原名保留
    p.group = if g.trim() == GROUP_NONE && !u.store.groups().iter().any(|x| x == GROUP_NONE) {
        String::new()
    } else {
        g.trim().to_string()
    };
    p.name = get_text(GetDlgItem(u.hwnd, IDC_NAME));
    p.adapter = adapter_name();
    p.dhcp = SendMessageW(GetDlgItem(u.hwnd, IDC_MODE), CB_GETCURSEL, 0, 0) == 1;
    // 主 IP / 主掩码 / 网关仍是单值；多 IP 走勾选框 + 列表，两者合成一份 ips/masks
    let main_ip = get_text(GetDlgItem(u.hwnd, IDC_IPS));
    let main_mask = get_text(GetDlgItem(u.hwnd, IDC_MASK));
    let extra = if multi_checked() { extras().clone() } else { Vec::new() };
    p.set_ip_plan(&main_ip, &main_mask, &extra);
    p.gateway = get_text(GetDlgItem(u.hwnd, IDC_GW));
    p.dns1 = get_text(GetDlgItem(u.hwnd, IDC_DNS));
    p.note = get_text(GetDlgItem(u.hwnd, IDC_NOTE));
    Ok(())
}

unsafe fn read_profile(i: usize) -> Result<(), String> {
    let mut p = Profile::default();
    collect_editor(&mut p)?;
    // 编辑区没有这些字段，必须从原条目原样保留，否则一次"保存修改"就悄悄抹掉：
    // - id：网卡 GUID 绑定的 key，丢了绑定漂移
    // - dns2：第二 DNS 输入框不存在于编辑区
    // - lastUsed：最近使用时间（应用后显示/排序用）
    // masks 不在这里保留：掩码框现在能显示多值（mask_text），collect_editor 已按
    // 框里的内容重建，再拿旧 masks 覆盖会把用户刚改的掩码冲掉。
    let old = &ui().store.data.profiles[i];
    p.id = old.id.clone();
    p.dns2 = old.dns2.clone();
    p.lastUsed = old.lastUsed.clone();
    ui().store.data.profiles[i] = p;
    Ok(())
}

/// 编辑区是否填了足以自动新建配置的内容。
///
/// 只填备注、只改了网卡下拉不算——那更像误点保存；名称或 IP 填了就算，
/// 现场工程师常先填内容再想起来没点"新建配置"，不应该被弹窗赶回去重来。
fn editor_has_new_content(name: &str, ips: &str) -> bool {
    if !name.trim().is_empty() {
        return true;
    }
    // IP 框里只剩分隔符（"; ；"）不算填了内容——trim 之后仍有分号
    ips.split([';', '；']).any(|s| !s.trim().is_empty())
}

unsafe fn save_current() -> Result<(), String> {
    // 树里选中分组节点（或搜索刷新后）时，编辑区可能仍载着某条配置——
    // 此时按当前编辑区内容保存那条配置，而不是死板地要求"必须选中叶子"。
    // 左侧完全没有选中项时，不再弹"请先双击左侧配置"：右侧填了内容就直接
    // 自动新建一条，省掉"先建空壳 → 再填 → 再保存"三步。
    let (i, auto_new) = match selected_cfg() {
        Some(i) => (i, false),
        None => match ui().current {
            Some(i) => (i, false),
            None => {
                let name = get_text(GetDlgItem(ui().hwnd, IDC_NAME));
                let ips = get_text(GetDlgItem(ui().hwnd, IDC_IPS));
                if !editor_has_new_content(&name, &ips) {
                    return Err("右侧还没填写配置名称或 IP，没有内容可保存".into());
                }
                let mut p = Profile::default();
                p.id = Profile::new_id();
                collect_editor(&mut p)?;
                ui().store.data.profiles.push(p);
                (ui().store.data.profiles.len() - 1, true)
            }
        },
    };
    // 名称改了 = 另存新配置（对齐 C# 版）：不覆盖原条目，
    // 以编辑区内容新建一条，归入编辑区当前填的分组。
    // 自动新建的那条已经是新对象，别再走一次"另存为"。
    let orig_name =
        if auto_new { get_text(GetDlgItem(ui().hwnd, IDC_NAME)) } else { ui().store.data.profiles[i].name.clone() };
    let new_name = get_text(GetDlgItem(ui().hwnd, IDC_NAME));
    let (idx, as_new) = if !new_name.is_empty() && new_name != orig_name {
        let mut p = Profile::default();
        p.id = Profile::new_id();
        collect_editor(&mut p)?;
        // 另存为也应继承原条目的非编辑区字段，否则新建的那条 dns2/lastUsed 全空
        // （先克隆出原条目，避免 push 后再借 ui() 造成别名 UB）
        let src = ui().store.data.profiles[i].clone();
        p.dns2 = src.dns2;
        p.lastUsed = src.lastUsed;
        ui().store.data.profiles.push(p);
        (ui().store.data.profiles.len() - 1, true)
    } else {
        read_profile(i)?;
        (i, false)
    };
    // 老配置可能没有 id（C# 早期版本写的）。补一个再保存：
    // 「配置 → 网卡」绑定用 id 作 key，id 为空就只能退回用名字，
    // 而用户改配置名后 key 会漂移 → 绑定丢失。
    if ui().store.data.profiles[idx].id.is_empty() {
        ui().store.data.profiles[idx].id = Profile::new_id();
    }
    ui().store.save()?;
    // P1-1：保存时记录「配置 → 网卡 GUID」绑定。
    //
    // 为什么必须在这里记，而不是等应用成功后再记：
    // 用户的典型路径是**先建好一批配置、很久以后才把网卡改名**。
    // 如果只在"应用成功"时记，那份配置在改名前从未成功应用过 → 永远没有绑定
    // → 改名后照样报「此网络连接不存在」，功能等于没生效。
    //
    // 主配置写成功之后才写 sidecar（顺序不能反：主配置失败时不该留下绑定）。
    {
        let saved_adapter = ui().store.data.profiles[idx].adapter.clone();
        if !saved_adapter.is_empty() {
            if let Some(guid) = netinfo::adapter_guid(&saved_adapter) {
                let (key, data_file) = {
                    let st = &ui().store;
                    let p = &st.data.profiles[idx];
                    let key = if p.id.is_empty() { p.name.clone() } else { p.id.clone() };
                    (key, st.data_file.clone())
                };
                crate::bindings::remember(&data_file, &key, &guid, &saved_adapter);
            }
        }
    }
    refresh_tree("");
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    let node = find_cfg_node(tree, idx);
    if !node.is_null() {
        SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, node as isize);
    }
    load_profile(idx);
    if auto_new {
        log_append(&format!("[{}] 已按右侧填写的内容新建配置「{}」", now(), ui().store.data.profiles[idx].name));
    } else if as_new {
        log_append(&format!(
            "[{}] 名称已改动，已另存为新配置「{}」（原「{}」保留）",
            now(),
            ui().store.data.profiles[idx].name,
            orig_name
        ));
    } else {
        log_append(&format!("[{}] 已保存「{}」", now(), ui().store.data.profiles[idx].name));
    }
    Ok(())
}

// ---------- 公网 IP：后台查询 + PostMessage 回传 ----------

/// 公网 IP 结果消息（WM_APP + 21）
const WM_PUBIP_RESULT: u32 = WM_APP + 21;
/// 当前显示的公网 IP（None = 还没查到 / 查不到）
static mut PUB_IP: Option<crate::pubip::PubIp> = None;
/// 是否已有一次查询在飞，避免刷新按钮连点把接口打爆
static mut PUBIP_BUSY: bool = false;
/// 是否已经把完整结果（含归属地）写过日志，避免每 10 分钟刷一条
static mut PUBIP_LOGGED: bool = false;
/// 上次写进日志的 IP，变化了才再记一条（换网络、换出口时才有价值）
static mut PUBIP_LOGGED_IP: String = String::new();

/// 查一次公网 IP（后台线程）。**永不阻塞、永不弹框**：查不到就当没有。
unsafe fn refresh_pubip() {
    if PUBIP_BUSY {
        return;
    }
    PUBIP_BUSY = true;
    let hwnd = ui().hwnd as usize;
    std::thread::spawn(move || {
        let r = crate::pubip::query();
        // 结果交给 UI 线程处理：HWND 只是数值，跨线程传递安全
        PostMessageW(hwnd as HWND, WM_PUBIP_RESULT, 0, Box::into_raw(Box::new(r)) as LPARAM);
    });
}

/// 把公网 IP 写进顶部右侧标签。查不到时标签留空——不显示"查询失败"，
/// 现场工程师看到一句红字报错只会更困惑。
unsafe fn render_pubip() {
    let lbl = GetDlgItem(ui().hwnd, IDC_PUBIP);
    let text = match &*std::ptr::addr_of!(PUB_IP) {
        Some(v) => v.short_text(),
        None => String::new(),
    };
    set_text(lbl, &text);
}

/// UI 线程侧处理查询结果
unsafe fn on_pubip_done(r: Option<crate::pubip::PubIp>) {
    PUBIP_BUSY = false;
    PUB_IP = r.clone();
    render_pubip();
    if let Some(v) = r {
        // 只在第一次查到、或出口 IP 变化时记日志（含归属地/运营商）
        let last = std::ptr::addr_of!(PUBIP_LOGGED_IP);
        let changed = !PUBIP_LOGGED || (*last) != v.ip;
        if changed {
            log_append(&format!("[{}] {}", now(), v.full_text()));
            PUBIP_LOGGED = true;
            PUBIP_LOGGED_IP = v.ip.clone();
        }
    }
}

// ---------- 网络体检：网关 → 外网 → DNS 三步定性 ----------

/// 体检结果消息（WM_APP + 22）
const WM_CHECKUP_RESULT: u32 = WM_APP + 22;
/// 体检是否在跑（连点保护）
static mut CHECKUP_BUSY: bool = false;

/// 三步结果 → 一句人话结论。
///
/// 现场真正要回答的是"问题出在哪一段"，所以结论必须指向段落，
/// 而不是丢一堆"通/不通"让用户自己判断。
pub fn checkup_verdict(gw_ok: bool, net_ok: bool, dns_ok: bool) -> &'static str {
    match (gw_ok, net_ok, dns_ok) {
        (true, true, true) => "一切正常：本机到外网、DNS 解析都通。",
        (true, true, false) => "外网通但域名解析失败：重点查 DNS 设置（或上级 DNS 被拦）。",
        (true, false, _) => "网关通、外网不通：问题在网关以上——宽带线路、上级路由或运营商。",
        (false, true, _) => "网关不通但能上外网：多半是本机网关填错，或网关禁 Ping（先看能不能上网）。",
        (false, false, _) => "网关和外网都不通：先查本机网线/交换机/VLAN 与 IP 是否同网段。",
    }
}

/// 跑完三步，返回可展示的整段文本。**阻塞**，只在后台线程调用。
fn run_checkup() -> String {
    use crate::netinfo::{get_nics, ping_host, PingOutcome};
    use std::net::ToSocketAddrs;
    use std::time::Instant;

    let nics = get_nics();
    let gw = nics.iter().find(|n| n.up && !n.gateway.is_empty()).map(|n| n.gateway.clone());

    let mut lines: Vec<String> = Vec::new();
    let gw_ok = match &gw {
        Some(g) => {
            let t = Instant::now();
            match ping_host(g, 1000) {
                PingOutcome::Reachable(ms) => {
                    lines.push(format!("网关  {:<16} 通    {} ms", g, ms));
                    true
                }
                _ => {
                    lines.push(format!("网关  {:<16} 无回应（{} ms）", g, t.elapsed().as_millis()));
                    false
                }
            }
        }
        None => {
            lines.push("网关  未配置默认网关（DHCP 可能没拿到地址）".to_string());
            false
        }
    };

    // 外网判定**不能用 ICMP**：国内运营商大量限制/丢弃 ICMP，ping 不通但网页照开。
    // 实测本机就是这种网络（ping 223.5.5.5 无回应，tracert/DNS/公网 IP 全正常），
    // 用 ICMP 判会得出"外网不通"的错误结论——拿到客户现场就是误判。
    // 改用 TCP 443 建连：阿里/腾讯 DNS 的 DoH 端口，两家同时挂的概率极低。
    let pubip = crate::pubip::query();
    let mut net_ok = false;
    for target in ["223.5.5.5", "119.29.29.29"] {
        if crate::tools::tcp_probe(target, 443, 1500) {
            lines.push(format!("外网  {:<16} TCP 443 通", target));
            net_ok = true;
            break;
        } else {
            lines.push(format!("外网  {:<16} TCP 443 不通", target));
        }
    }
    // 兜底：能查到公网 IP，说明本机确实出得去（HTTP 已经通了）
    if !net_ok && pubip.is_some() {
        lines.push("外网  公网 IP 查询成功（HTTP 出网正常）".to_string());
        net_ok = true;
    }

    // DNS：走系统解析器（getaddrinfo），和浏览器/软件的行为一致
    let dns_ok = match ("www.baidu.com", 0u16).to_socket_addrs() {
        Ok(mut it) => match it.next() {
            Some(a) => {
                lines.push(format!("DNS   www.baidu.com  解析成功 → {}", a.ip()));
                true
            }
            None => {
                lines.push("DNS   www.baidu.com  解析结果为空".to_string());
                false
            }
        },
        Err(e) => {
            lines.push(format!("DNS   www.baidu.com  解析失败：{}", e));
            false
        }
    };

    // 公网 IP：复用上面那次查询结果
    if let Some(v) = &pubip {
        lines.push(format!("公网  {}", v.ip));
    }

    format!("{}\n\n结论：{}", lines.join("\n"), checkup_verdict(gw_ok, net_ok, dns_ok))
}

unsafe fn do_checkup() {
    if CHECKUP_BUSY {
        return;
    }
    CHECKUP_BUSY = true;
    log_append(&format!("[{}] 开始网络体检…", now()));
    let hwnd = ui().hwnd as usize;
    std::thread::spawn(move || {
        // 三步串行最坏 3.4 秒，只在这条后台线程里等，界面照常响应
        let text = run_checkup();
        PostMessageW(hwnd as HWND, WM_CHECKUP_RESULT, 0, Box::into_raw(Box::new(text)) as LPARAM);
    });
}

// ---------- 改网卡：工作线程 + PostMessage 回传 ----------

/// 应用/撤销结果消息（WM_APP + 20）。
/// 与既有常量不冲突：tray=+1、multiping=+5/+6、portscan=+7/+8。
const WM_APPLY_RESULT: u32 = WM_APP + 20;
/// 任务类型：应用配置
const JOB_APPLY: u8 = 1;
/// 任务类型：撤销上次
const JOB_UNDO: u8 = 2;

/// 是否有 netsh 作业正在执行。netsh 在工作线程跑，UI 仍可点，
/// 若不拦 repeats，连点两次"应用"就会两个线程同时改同一网卡，
/// 命令交错、快照互相覆盖。应用/撤销入口一律先过这一关，结果回来再清。
static mut NET_JOB_BUSY: bool = false;

/// 尝试占用 netsh 作业槽位；已在跑则弹提示并返回 false。
unsafe fn try_begin_net_job() -> bool {
    if NET_JOB_BUSY {
        MessageBoxW(
            ui().hwnd,
            w("上一次修改还在进行中，请等它完成后再操作。").as_ptr(),
            w("请稍候").as_ptr(),
            MB_ICONINFORMATION,
        );
        return false;
    }
    NET_JOB_BUSY = true;
    true
}

/// 工作线程回传给 UI 线程的结果
struct NetJob {
    kind: u8,
    /// 配置下标（撤销时为 usize::MAX）
    idx: usize,
    /// 日志/标题用的名字
    label: String,
    /// 实际作用的网卡连接名（应用成功后用它记录 GUID 绑定）
    adapter: String,
    outcome: netinfo::ApplyOutcome,
}

/// 把"改网卡"整条链路放到工作线程执行，结果用 PostMessage 回传 UI 线程。
///
/// 为什么必须移出 UI 线程：netsh 挂起（DHCP 服务卡住、杀软扫描 netsh.exe、
/// 网卡驱动正忙）会让消息泵停摆 —— 托盘悬停不响应、界面假死、连关窗都做不到。
/// 对"常驻托盘 + 开机自启 + 用户不在电脑前"的工具这是最坏的失败模式。
/// 模式沿用 multiping.rs 的 worker + PostMessageW(hwnd, WM_XXX_RESULT, ...) 套路。
fn spawn_net_job(kind: u8, idx: usize, label: String, adapter: String, p: Profile) {
    unsafe {
        let hwnd = ui().hwnd as usize;
        std::thread::spawn(move || {
            let outcome = netinfo::apply_profile(&adapter, &p);
            let job = Box::new(NetJob { kind, idx, label, adapter, outcome });
            PostMessageW(hwnd as HWND, WM_APPLY_RESULT, 0, Box::into_raw(job) as LPARAM);
        });
    }
}

/// UI 线程侧处理结果：落快照 + 三态渲染 + 刷新
unsafe fn on_net_job_done(job: NetJob) {
    let o = &job.outcome;
    // 快照用"应用前"状态（工作线程抓的），与回滚目标是同一份数据
    if job.kind == JOB_APPLY {
        write_snapshot(&o.pre_state);
    }
    let title = if job.kind == JOB_UNDO {
        format!("撤销上次 - {}", job.label)
    } else {
        format!("应用配置 - {}", job.label)
    };
    if o.is_success() {
        // 切换成功后把该单位的常用地址一并带出来：现场切完网卡，下一步往往就是找 NTP/设备 IP
        let hint = if job.idx < ui().store.data.profiles.len() {
            let p = &ui().store.data.profiles[job.idx];
            format!("{} {}", p.name, p.group)
        } else {
            job.label.clone()
        };
        // 应用成功后把备忘树切到该单位并展开（窗口关着就存起来，打开时兑现）
        crate::memo::reveal_site(&hint);
        let body = format!("{}{}", o.summary(), site_memo_block(&hint));
        log_append(&format!("[{}] ✔ {}", now(), o.summary().replace('\n', " ")));
        MessageBoxW(ui().hwnd, w(&body).as_ptr(), w(&title).as_ptr(), MB_ICONINFORMATION);
        // P1-1：应用成功后记录「配置 → 网卡 GUID」绑定。
        //
        // 只在成功时写：失败/回滚时网卡可能压根没变，记下来的身份未必对。
        // 不批量迁移老配置（批量写盘有风险），而是"用一次就补一条"——
        // 用户常用的配置会自然完成绑定，不常用的保持原状也不影响使用。
        if job.kind == JOB_APPLY && job.idx < ui().store.data.profiles.len() {
            if let Some(guid) = netinfo::adapter_guid(&job.adapter) {
                let (key, data_file) = {
                    let st = &ui().store;
                    let p = &st.data.profiles[job.idx];
                    let key = if p.id.is_empty() { p.name.clone() } else { p.id.clone() };
                    (key, st.data_file.clone())
                };
                crate::bindings::remember(&data_file, &key, &guid, &job.adapter);
            }
        }
    } else if o.is_partial() {
        // 部分成功 ≠ 失败：绝不能再弹红色"应用失败"
        log_append(&format!("[{}] ⚠ {}", now(), o.summary().replace('\n', " ")));
        MessageBoxW(ui().hwnd, w(&o.summary()).as_ptr(), w(&title).as_ptr(), MB_ICONWARNING);
    } else {
        log_append(&format!("[{}] ✘ {}", now(), o.summary().replace('\n', " ")));
        MessageBoxW(ui().hwnd, w(&o.summary()).as_ptr(), w(&title).as_ptr(), MB_ICONERROR);
    }
    if job.kind == JOB_APPLY && job.idx < ui().store.data.profiles.len() {
        ui().store.data.profiles[job.idx].lastUsed = now_full();
        let _ = ui().store.save();
    }
    refresh_adapters();
    // 应用后立即重算"激活"标记：不等 8 秒轮询，用户点完确认框就能看到条目变绿加 ●
    refresh_active_marks();
    // 刚换完网段，出口很可能也变了——顺手重查公网 IP（后台跑，不拖慢收尾）
    refresh_pubip();
    // 作业彻底结束（含弹框、绑定记录），释放槽位，允许下一次应用/撤销
    NET_JOB_BUSY = false;
}

/// 完整应用流程（主界面双击/按钮与托盘菜单共用）：确认 → 快照 → netsh → 记录
fn apply_profile_flow(idx: usize) {
    unsafe {
        // 忙碌检查放在最前面（确认框之前）：netsh 作业在工作线程跑时界面仍可点，
        // 连点两次会两个线程同时改同一网卡，命令交错、快照互相覆盖。
        if !try_begin_net_job() {
            return;
        }
        // 下面任何提前 return 分支都要释放槽位，否则界面永久卡在"忙碌"。
        // 走到 spawn_net_job 的分支由 on_net_job_done 在结果回来时释放。
        if !apply_profile_prechecks_ok(idx) {
            NET_JOB_BUSY = false;
        }
    }
}

/// 应用的全部前置校验（回读编辑框 → 解析网卡 → 字段白名单 → 确认框 → 快照 → 投递线程）。
/// 返回 false 表示取消/校验失败/数据不可用，调用方负责释放忙碌槽位。
unsafe fn apply_profile_prechecks_ok(idx: usize) -> bool {
    if idx >= ui().store.data.profiles.len() {
        return false;
    }
    // 仅当主窗口当前选中的就是这条配置时才从编辑框回读。
    // 无条件回读会把编辑框里"另一条配置"的内容写进本条并保存——
    // 托盘应用配置 B 时编辑框里是配置 A，结果 A 的数据覆盖 B（已实测复现的严重 bug）。
    if ui().current == Some(idx) {
        // 回读失败（掩码与 IP 数量对不上）必须中止：拿旧数据去应用会让
        // 用户以为改生效了，实际网卡上还是老配置。
        if let Err(e) = read_profile(idx) {
            MessageBoxW(
                ui().hwnd,
                w(&format!("配置内容有问题，已取消应用：\n\n{}", e)).as_ptr(),
                w("应用配置").as_ptr(),
                MB_ICONERROR,
            );
            return false;
        }
    }
    let p = ui().store.data.profiles[idx].clone();
    let data_file = ui().store.data_file.clone();
    // P1-1：优先用「配置 → 网卡 GUID」的绑定反查**当前**连接名。
    //
    // 背景：配置里存的是连接名，用户改名 / USB 网卡换口（Windows 会生成
    // 「以太网 3」这种新名字）之后，所有旧配置一起报「此网络连接不存在」。
    // GUID 随硬件不变，所以按 GUID 反查能跨改名继续工作。
    //
    // 绑定 key 用 Profile.id；老配置 id 为空时退回 name（名字本身可能变，
    // 但这类配置本来也没有绑定，行为与改动前一致）。
    let bind_key = if p.id.is_empty() { p.name.clone() } else { p.id.clone() };
    let resolved = if p.adapter.is_empty() {
        crate::bindings::ResolvedAdapter { name: adapter_name(), matched_by: crate::bindings::MatchKind::SavedName }
    } else {
        crate::bindings::resolve_adapter(&data_file, &bind_key, &p.adapter)
    };
    let adapter = resolved.name.clone();
    if adapter.is_empty() {
        MessageBoxW(
            ui().hwnd,
            w("这条配置没有指定网卡，请先在编辑区选择网卡。").as_ptr(),
            w("应用配置").as_ptr(),
            MB_ICONINFORMATION,
        );
        return false;
    }
    // 应用前白名单校验全部字段：确认框显示什么就应用什么，畸形值一律挡在 netsh 之前
    let mut errs: Vec<String> = Vec::new();
    for ip in &p.ips {
        if crate::tools::parse_ipv4(ip).is_none() {
            errs.push(format!("IP 地址不合法: {}", ip));
        }
    }
    if !p.dhcp {
        // 逐条校验：多 IP 时每个 IP 可以有自己的掩码，只查 p.mask 会漏掉其余几条
        let masks: Vec<&String> = if p.masks.len() == p.ips.len() { p.masks.iter().collect() } else { vec![&p.mask] };
        for m in masks {
            if !mask_is_valid(m) {
                errs.push(format!("子网掩码不合法: {}", m));
            }
        }
        if !p.masks.is_empty() && p.masks.len() != p.ips.len() {
            errs.push(format!("掩码 {} 个与 IP {} 个数量不一致", p.masks.len(), p.ips.len()));
        }
    }
    if !p.gateway.is_empty() && crate::tools::parse_ipv4(&p.gateway).is_none() {
        errs.push(format!("网关不合法: {}", p.gateway));
    }
    // DNS 拆分必须与执行层共用同一个函数（netinfo::split_dns_list），
    // 否则"8.8.8.8;8.8.4.4"这里能过、netsh 却收到带分号的非法参数
    for d in netinfo::split_dns_list(&p.dns1).into_iter().chain(netinfo::split_dns_list(&p.dns2)) {
        if crate::tools::parse_ipv4(&d).is_none() {
            errs.push(format!("DNS 不合法: {}", d));
        }
    }
    if !errs.is_empty() {
        MessageBoxW(
            ui().hwnd,
            w(&format!("配置内容有问题，已取消应用：\n\n{}", errs.join("\n"))).as_ptr(),
            w("应用配置").as_ptr(),
            MB_ICONERROR,
        );
        return false;
    }
    // 确认框必须包含 DNS 与获取方式——此前不显示 DNS，
    // 配合导入零校验可被静默把 DNS 指向恶意解析器（所见即所改）
    let dns_all =
        netinfo::split_dns_list(&p.dns1).into_iter().chain(netinfo::split_dns_list(&p.dns2)).collect::<Vec<_>>();
    let dns_show = if dns_all.is_empty() { "无".to_string() } else { dns_all.join(" / ") };
    let ip_sum = if p.ips.is_empty() { "未设置 IP".to_string() } else { p.ips.join(", ") };
    // 多 IP 时逐条列出「IP / 掩码」，让用户一眼确认每个网段都对得上
    let ip_lines = if p.ips.is_empty() {
        "未设置 IP".to_string()
    } else if p.ips.len() > 1 {
        p.ips
            .iter()
            .enumerate()
            .map(|(i, ip)| {
                let m = p.masks.get(i).map(|s| s.as_str()).unwrap_or(p.mask.as_str());
                format!("  {}. {} / {}", i + 1, ip, m)
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        ip_sum.clone()
    };
    let mask_show = if p.ips.len() > 1 { "见上（逐条对应）".to_string() } else { p.mask.clone() };
    let detail = if p.dhcp {
        format!("获取方式: 自动获取（DHCP）\nDNS: {}", dns_show)
    } else {
        format!(
            "获取方式: 手动指定（静态）\nIP: {}\n掩码: {}\n网关: {}\nDNS: {}",
            ip_lines,
            mask_show,
            if p.gateway.is_empty() { "无" } else { p.gateway.as_str() },
            dns_show
        )
    };
    // 网卡被改过名时明确告诉用户对应关系，否则用户看到的是一个
    // 自己没选过的网卡名，会怀疑程序搞错了对象
    let renamed_hint = if resolved.matched_by == crate::bindings::MatchKind::Guid && resolved.name != p.adapter {
        format!("\n（该配置原绑定「{}」，网卡已改名，现按网卡身份自动对应到「{}」）", p.adapter, resolved.name)
    } else {
        String::new()
    };
    let r = MessageBoxW(
        ui().hwnd,
        w(&format!("即将修改网卡【{}】{}\n\n{}\n\n网络会短暂中断几秒，确定继续？", adapter, renamed_hint, detail))
            .as_ptr(),
        w(&format!("应用配置 - {}", p.name)).as_ptr(),
        MB_OKCANCEL | MB_ICONQUESTION,
    );
    if r != IDOK {
        return false;
    }
    ui().store.data.lastAdapter = adapter.clone();
    log_append(&format!("[{}] 正在应用「{}」到 {} ...", now(), p.name, adapter));
    let _ = ui().store.save();
    // netsh 整段放到工作线程：UI 线程只负责弹确认框与收结果
    spawn_net_job(JOB_APPLY, idx, p.name.clone(), adapter, p);
    true
}

unsafe fn apply_current() {
    // 分组节点选中时回退到编辑区当前载入的配置（与所见即所改一致）
    let i = match selected_cfg() {
        Some(i) => i,
        None => match ui().current {
            Some(i) => i,
            None => {
                MessageBoxW(
                    ui().hwnd,
                    w("请先双击左侧一条配置，把内容载入右侧编辑区。").as_ptr(),
                    w("应用配置").as_ptr(),
                    MB_ICONINFORMATION,
                );
                return;
            }
        },
    };
    apply_profile_flow(i);
}

/// 托盘菜单命令分派（配置应用 + 快捷入口）
pub fn handle_tray_cmd(cmd: i32) {
    unsafe {
        let hwnd = ui().hwnd;
        if cmd >= crate::tray::CMD_PROFILE_BASE && cmd < crate::tray::CMD_PROFILE_END {
            apply_profile_flow((cmd - crate::tray::CMD_PROFILE_BASE) as usize);
            return;
        }
        match cmd {
            crate::tray::CMD_MAIN => {
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            }
            crate::tray::CMD_MULTIPING => crate::multiping::show(hwnd),
            crate::tray::CMD_MASK => crate::maskcalc::show(hwnd),
            crate::tray::CMD_PORTSCAN => crate::portscan::show(hwnd),
            crate::tray::CMD_CAM => crate::cams::show(hwnd),
            crate::tray::CMD_IPSCAN => crate::ipscan::show(hwnd),
            crate::tray::CMD_NCPA => open_path("::{7007ACC7-3202-11D1-AAD2-00805FC1270E}"),
            crate::tray::CMD_SHARE => open_control("/name Microsoft.NetworkAndSharingCenter"),
            crate::tray::CMD_PANEL => open_control(""),
            crate::tray::CMD_DEVMGR => open_path("devmgmt.msc"),
            crate::tray::CMD_ABOUT => crate::about::show(hwnd),
            crate::tray::CMD_EXIT => {
                DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

unsafe fn do_new() {
    let mut p = Profile::default();
    p.id = Profile::new_id();
    p.name = "新配置".into();
    p.group = (*std::ptr::addr_of_mut!(NEW_IN_GROUP)).take().unwrap_or_default();
    p.adapter = adapter_name();
    p.mask = "255.255.255.0".into();
    ui().store.data.profiles.push(p);
    if let Err(e) = ui().store.save() {
        MessageBoxW(ui().hwnd, w(&e).as_ptr(), w("提示").as_ptr(), MB_ICONERROR);
        return;
    }
    refresh_tree("");
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    let idx = ui().store.data.profiles.len() - 1;
    let node = find_cfg_node(tree, idx);
    if !node.is_null() {
        SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, node as isize);
    }
    load_profile(idx);
    SetFocus(GetDlgItem(ui().hwnd, IDC_NAME));
    log_append(&format!("[{}] 已新建配置，改名后点「保存修改」", now()));
}

unsafe fn do_delete() {
    let Some(i) = selected_cfg() else {
        MessageBoxW(ui().hwnd, w("先在左侧选中一条配置").as_ptr(), w("删除配置").as_ptr(), MB_ICONINFORMATION);
        return;
    };
    let name = ui().store.data.profiles[i].name.clone();
    let r = MessageBoxW(
        ui().hwnd,
        w(&format!("确定删除「{}」吗？", name)).as_ptr(),
        w("删除配置").as_ptr(),
        MB_YESNO | MB_ICONQUESTION,
    );
    if r != IDYES {
        return;
    }
    ui().store.data.profiles.remove(i);
    let _ = ui().store.save();
    refresh_tree("");
    log_append(&format!("[{}] 已删除「{}」", now(), name));
}

unsafe fn do_rename_focus() {
    let name = GetDlgItem(ui().hwnd, IDC_NAME);
    SetFocus(name);
    let len = SendMessageW(name, WM_GETTEXTLENGTH, 0, 0);
    SendMessageW(name, EM_SETSEL, 0, len as isize);
}

unsafe fn do_toggle_nic() {
    let name = adapter_name();
    if name.is_empty() {
        return;
    }
    let disabled = netinfo::adapter_disabled(&name);
    let enable = disabled;
    log_append(&format!("[{}] 正在{} {} ...", now(), if enable { "启用" } else { "禁用" }, name));
    let verb = if enable { "启用" } else { "禁用" };
    match netinfo::set_adapter_enabled(&name, enable) {
        Ok(outcome) => {
            // 3010 是"已生效但需重启"，不是失败。原来它和真正的拒绝一起被
            // 归进 Err → 设备其实已启用，用户却看到"设备管理器拒绝该操作
            // （错误码 3010）"，然后反复重试。
            let needs_reboot = outcome == crate::devctl::DevChange::NeedsReboot;
            log_append(&format!(
                "[{}] ✔ 已{verb}「{}」{}",
                now(),
                name,
                if needs_reboot { "（需重启后完全生效）" } else { "" }
            ));
            // 立刻回读真实状态：设备状态切换有延迟，刷新一下按钮才能正确互斥
            refresh_adapters();
            select_adapter(&name);
            update_toggle_text();
            if needs_reboot {
                MessageBoxW(
                    ui().hwnd,
                    w("操作已生效。\n\nWindows 提示该设备的更改需要重启才能完全生效。").as_ptr(),
                    w("已生效，需重启").as_ptr(),
                    MB_ICONINFORMATION,
                );
            }
        }
        Err(e) => {
            log_append(&format!("[{}] ✘ {}", now(), e));
            MessageBoxW(ui().hwnd, w(&e).as_ptr(), w("操作失败").as_ptr(), MB_ICONERROR);
        }
    }
}

unsafe fn do_ping_gw() {
    let gw = get_text(GetDlgItem(ui().hwnd, IDC_GW));
    if gw.is_empty() {
        MessageBoxW(ui().hwnd, w("当前配置没有填网关").as_ptr(), w("Ping 网关").as_ptr(), MB_ICONINFORMATION);
        return;
    }
    // 网关通常是当前配置那块网卡的同网段地址：多网卡机器上必须从那块网卡发包，
    // 否则默认路由（WLAN / Tailscale）会把这个网关判成不可达。
    // ping_host_from 内部仍会把域名解析成 IPv4，解析不了单独给提示。
    let src = netinfo::source_ip_for_target(&gw);
    let msg = match netinfo::ping_host_from(&gw, 1000, src.as_deref()) {
        netinfo::PingOutcome::Reachable(ms) => format!("网关 {} 可达，耗时 {} ms", gw, ms),
        netinfo::PingOutcome::Unreachable => format!("网关 {} 不可达", gw),
        netinfo::PingOutcome::Unresolvable(why) => format!(
            "网关 {} 无法解析成 IPv4 地址。\n\n{}\n\n请在编辑区填写网关的 IPv4 地址（如 192.168.1.1）。",
            gw, why
        ),
    };
    MessageBoxW(ui().hwnd, w(&msg).as_ptr(), w("Ping 网关").as_ptr(), MB_ICONINFORMATION);
}

unsafe fn do_probe() {
    let ip = get_text(GetDlgItem(ui().hwnd, IDC_IPS));
    let ip = ip.split([';', '；']).next().unwrap_or("").trim().to_string();
    if crate::tools::parse_ipv4(&ip).is_none() {
        MessageBoxW(
            ui().hwnd,
            w("IP 地址栏不是合法的 IPv4 地址").as_ptr(),
            w("查 IP 占用").as_ptr(),
            MB_ICONINFORMATION,
        );
        return;
    }
    // 先 ping 一下把 IP 塞进 ARP 缓存（后面的 arp -a 才查得到）。
    // 必须从目标同网段的网卡发包：多网卡机器上走默认路由（WLAN/Tailscale）时，
    // 目标不会出现在目标网卡的 ARP 缓存里，arp -a 就永远查不到 MAC。
    let src = netinfo::source_ip_for_target(&ip);
    let _ = netinfo::ping_cmd_src(&ip, 1000, src.as_deref());
    // arp 必须用绝对路径（防同名 exe 劫持）；匹配按第一列精确比对，
    // 子串匹配会把 .1 命中到 .10/.1xx 行，还会命中"接口:"头部行
    let out = std::process::Command::new(crate::netinfo::sys_exe("arp.exe"))
        .args(["-a", &ip])
        .creation_flags(0x0800_0000)
        .output();
    let mac = match out {
        Ok(o) => {
            let text = crate::util::os_bytes_to_string(&o.stdout);
            text.lines()
                .filter_map(|l| {
                    let mut it = l.split_whitespace();
                    let first = it.next()?;
                    if first == ip {
                        it.next().map(|m| m.to_string())
                    } else {
                        None
                    }
                })
                .next()
                .unwrap_or_default()
        }
        Err(_) => String::new(),
    };
    let msg = if mac.is_empty() {
        format!("{} 未在 ARP 缓存中命中。\n\n注意：这只是缓存为空/刚 ping 过但未回应，\n不能证明该 IP 无人占用。", ip)
    } else {
        format!("{} 已被占用！MAC = {}", ip, mac)
    };
    MessageBoxW(ui().hwnd, w(&msg).as_ptr(), w("查 IP 占用").as_ptr(), MB_ICONINFORMATION);
}

unsafe fn open_path(path: &str) {
    let p = w(path);
    ShellExecuteW(ui().hwnd, null(), p.as_ptr(), null(), null(), SW_SHOWNORMAL);
}

/// control.exe 带参数打开（ShellExecuteW 需要拆开文件与参数）；用绝对路径防同名劫持
unsafe fn open_control(args: &str) {
    let f = w(&crate::netinfo::sys_exe("control.exe"));
    let a = w(args);
    ShellExecuteW(
        ui().hwnd,
        null(),
        f.as_ptr(),
        if args.is_empty() { null() } else { a.as_ptr() },
        null(),
        SW_SHOWNORMAL,
    );
}

pub unsafe fn init_after_show() {
    dpi::sync_from_window(ui().hwnd);
    ui_font();
    build_controls();
    refresh_adapters();
    refresh_tree("");
    // 启动即选中第一条配置：TVN_SELCHANGED 会触发 load_profile，
    // 分组下拉/网卡/IP 全部就位，不用再手动点一下树
    let tree = GetDlgItem(ui().hwnd, IDC_TREE);
    let root = SendMessageW(tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    if !root.is_null() {
        // 第一个根节点可能是未分组配置本身，也可能是有子项的分组
        let target = if item_param(tree, root as isize) & GROUP_FLAG == 0 {
            root
        } else {
            SendMessageW(tree, TVM_GETNEXTITEM, TVGN_CHILD as usize, root as isize) as HWND
        };
        if !target.is_null() {
            SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, target as isize);
        }
    }
    log_append("网络配置管理器已启动（Rust 原生版）。双击树里的配置即可应用；窗口关闭会缩到托盘。");
    SetTimer(ui().hwnd, 1, 8000, None);
    // 公网 IP：启动时查一次（后台线程，界面不等它），之后每 10 分钟自动对一次
    refresh_pubip();
    SetTimer(ui().hwnd, TIMER_PUBIP, 10 * 60 * 1000, None);
}

pub unsafe fn new_instance(hwnd: HWND) {
    let store = Store::load();
    let u = Box::new(MainUi { hwnd, store, font: std::ptr::null_mut(), current: None });
    *std::ptr::addr_of_mut!(UI) = Some(Box::leak(u));
}

unsafe fn on_tree_notify(nm: *const NMTREEVIEWW) -> LRESULT {
    let code = (*nm).hdr.code;
    if code == TVN_BEGINDRAGW {
        // 分组和配置都能拖：分组=组间调序；配置=进/出分组、同级调位
        // （配置拖动时归属跟随落点：拖到分组行进组，拖到未分组旁出组）
        let h = (*nm).itemNew.hItem;
        let tree = GetDlgItem(ui().hwnd, IDC_TREE);
        let isg = item_param(tree, h) & GROUP_FLAG != 0;
        if isg && ui().store.groups().len() <= 1 {
            return 0; // 只有一个分组时调序无意义
        }
        *std::ptr::addr_of_mut!(DRAG_SRC) = h;
        DRAG_IS_GROUP = isg;
        DRAG_TGT = 0;
        DRAG_INTO = false;
        DRAG_OUT = false;
        // 拖动源加高亮框，让"已经拖起来了"有可见反馈
        SendMessageW(tree, TVM_SELECTITEM, TVGN_DROPHILITE as usize, h as isize);
        SetCapture(tree);
        return 0;
    }
    if code == NM_CUSTOMDRAW {
        // 分组行与配置行做视觉区分：分组加粗 + 蓝色
        let cd = nm as *const NMCUSTOMDRAW;
        return match (*cd).dwDrawStage {
            CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW as LRESULT,
            CDDS_ITEMPREPAINT => {
                // 树的 dwItemSpec 就是 HTREEITEM，lParam 里编码了分组标志
                let tree = GetDlgItem(ui().hwnd, IDC_TREE);
                let param = item_param(tree, (*cd).dwItemSpec as isize);
                if param & GROUP_FLAG != 0 {
                    let bold = bold_font();
                    if !bold.is_null() {
                        SelectObject((*cd).hdc, bold);
                    }
                    SetTextColor((*cd).hdc, theme::CLR_ACCENT);
                    CDRF_NEWFONT as LRESULT
                } else if is_marked_active(param) {
                    // 当前激活的配置：粗体 + 绿色，配合文字里的「● 」前缀。
                    // 只靠颜色不行（色弱/高对比主题会把色差吃掉），只靠前缀又太细，
                    // 两者叠在一起才能在列表里一眼扫到"现在生效的是哪条"
                    let bold = bold_font();
                    if !bold.is_null() {
                        SelectObject((*cd).hdc, bold);
                    }
                    SetTextColor((*cd).hdc, theme::CLR_OK);
                    CDRF_NEWFONT as LRESULT
                } else {
                    CDRF_DODEFAULT as LRESULT
                }
            }
            _ => CDRF_DODEFAULT as LRESULT,
        };
    }
    if code == TVN_SELCHANGEDW {
        let param = (*nm).itemNew.lParam as usize;
        if param & GROUP_FLAG == 0 {
            load_profile(param);
            // 左边一选中配置，就让右边备忘树自动展开这个单位；
            // 备忘窗口没开也没关系，reveal_site 会记下来，下次打开时兑现。
            if param < ui().store.data.profiles.len() {
                let p = &ui().store.data.profiles[param];
                crate::memo::reveal_site(&format!("{} {}", p.name, p.group));
            }
        }
    } else if code == NM_DBLCLK {
        apply_current();
    }
    0
}

/// 分组标题用的粗体（按 DPI 缓存，避免每次绘制泄漏 GDI 对象）
static mut BOLD_FONT: HFONT = std::ptr::null_mut();
static mut BOLD_FONT_DPI: u32 = 96;

unsafe fn bold_font() -> HFONT {
    let d = crate::dpi::current();
    if BOLD_FONT.is_null() || BOLD_FONT_DPI != d {
        if !BOLD_FONT.is_null() {
            DeleteObject(BOLD_FONT as HGDIOBJ);
        }
        let nf = make_bold_font();
        *std::ptr::addr_of_mut!(BOLD_FONT) = nf;
        *std::ptr::addr_of_mut!(BOLD_FONT_DPI) = d;
        nf
    } else {
        BOLD_FONT
    }
}

/// "在此分组新建配置"时暂存的分组名（do_new 取走）
static mut NEW_IN_GROUP: Option<String> = None;

/// 树右键菜单：配置节点 / 分组节点 / 空白处 三种上下文（对齐 C# 版）
unsafe fn tree_menu(hwnd: HWND, x: i32, y: i32) {
    let tree = GetDlgItem(hwnd, IDC_TREE);
    let mut hit_group: Option<String> = None;
    let mut hit_cfg = false;
    if x != -1 || y != -1 {
        let mut pt = POINT { x, y };
        ScreenToClient(tree, &mut pt);
        let mut hti: TVHITTESTINFO = zeroed();
        hti.pt = pt;
        SendMessageW(tree, TVM_HITTEST, 0, &mut hti as *mut TVHITTESTINFO as isize);
        // TVHT_ONITEM(ICON|LABEL|STATEICON) = 0x46
        if hti.hItem != 0 && (hti.flags & 0x0046) != 0 {
            SendMessageW(tree, TVM_SELECTITEM, TVGN_CARET as usize, hti.hItem as isize);
            let p = item_param(tree, hti.hItem);
            if p & GROUP_FLAG != 0 {
                let gi = p & !GROUP_FLAG;
                // 树的节点顺序 = 真实分组 + 末尾可选的"未分组"伪节点；
                // 超出真实分组数量时说明点的是未分组，真实分组名是空串
                let gs = ui().store.groups();
                hit_group = if gi < gs.len() { Some(gs[gi].clone()) } else { Some(String::new()) };
            } else {
                hit_cfg = true;
            }
        }
    }
    let menu = CreatePopupMenu();
    if hit_cfg {
        AppendMenuW(menu, MF_STRING as u32, IDC_APPLY as usize, w("应用配置").as_ptr());
        AppendMenuW(menu, MF_STRING as u32, IDC_RENAME as usize, w("重命名").as_ptr());
        AppendMenuW(menu, MF_STRING as u32, IDC_DEL as usize, w("删除配置").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR as u32, 0, null());
        AppendMenuW(menu, MF_STRING as u32, IDC_NEW as usize, w("新建配置").as_ptr());
        AppendMenuW(menu, MF_STRING as u32, IDC_NEWGROUP as usize, w("新建分组…").as_ptr());
    } else if hit_group.is_some() {
        // 只用专用 ID 标记菜单项；分组名在下面 cmd 真正命中时才写入，
        // 避免"右键了分组但没点这项"时残留分组名污染下次新建
        AppendMenuW(menu, MF_STRING as u32, IDC_NEW_IN_GROUP as usize, w("在此分组新建配置").as_ptr());
        AppendMenuW(menu, MF_STRING as u32, IDC_NEWGROUP as usize, w("新建分组…").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR as u32, 0, null());
        AppendMenuW(menu, MF_STRING as u32, IDC_NEW as usize, w("新建配置").as_ptr());
    } else {
        AppendMenuW(menu, MF_STRING as u32, IDC_NEW as usize, w("新建配置").as_ptr());
        AppendMenuW(menu, MF_STRING as u32, IDC_NEWGROUP as usize, w("新建分组…").as_ptr());
    }
    // 缺 SetForegroundWindow 时点菜单外部菜单不消失
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x.max(0), y.max(0), 0, hwnd, null());
    DestroyMenu(menu);
    if cmd != 0 {
        // 只有真的点了"在此分组新建配置"才写入暂存分组名；
        // 点别的项/按 ESC 都不会污染下一次新建
        if cmd == IDC_NEW_IN_GROUP {
            *std::ptr::addr_of_mut!(NEW_IN_GROUP) = hit_group.clone();
        } else {
            *std::ptr::addr_of_mut!(NEW_IN_GROUP) = None;
        }
        let dispatch = if cmd == IDC_NEW_IN_GROUP { IDC_NEW } else { cmd };
        SendMessageW(hwnd, WM_COMMAND, (dispatch as usize) & 0xFFFF, 0);
    }
}

/// DPI 切换时给子控件换新字体（粗体/等宽按原角色保留）
static mut REFRESH_OLD_BOLD: HFONT = std::ptr::null_mut();
const GWLP_HFONT_: i32 = -16;

unsafe extern "system" fn refresh_font_child(h: HWND, _: LPARAM) -> i32 {
    let old = GetWindowLongPtrW(h, GWLP_HFONT_) as HFONT;
    let is_log = GetDlgCtrlID(h) == IDC_LOG;
    let f = if is_log {
        make_mono_font()
    } else if !REFRESH_OLD_BOLD.is_null() && old == REFRESH_OLD_BOLD {
        bold_font()
    } else {
        ui_font()
    };
    SendMessageW(h, WM_SETFONT, f as usize, 1);
    if is_log {
        DeleteObject(f as HGDIOBJ);
    }
    1
}

pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            new_instance(hwnd);
            init_after_show();
            tray::add(hwnd);
            0
        }
        // 灵动岛上的「设置」按钮：直接打开 NetProfiles 设置页的「灵动岛」标签
        _ if msg == notchi_app::WM_APP_NP_OPEN_SETTINGS => {
            crate::settings::show_island_tab(hwnd);
            0
        }
        WM_GETMINMAXINFO => {
            // 宽度锁 996（980 客户区 + 边框），高度可拉；按当前 DPI 等比缩放
            let mmi = lp as *mut MINMAXINFO;
            (*mmi).ptMinTrackSize.x = dpi::s(996);
            (*mmi).ptMinTrackSize.y = dpi::s(619);
            (*mmi).ptMaxTrackSize.x = dpi::s(996);
            (*mmi).ptMaxTrackSize.y = dpi::s(4000);
            0
        }
        WM_DPICHANGED => {
            // 系统缩放调整或窗口拖到不同缩放的显示器：全局 DPI、字体、控件坐标同步更新
            let new_dpi = (wp & 0xFFFF) as u32;
            let old_bold = bold_font();
            dpi::set(new_dpi);
            let _ = ui_font();
            let _ = bold_font();
            REFRESH_OLD_BOLD = old_bold;
            EnumChildWindows(hwnd, Some(refresh_font_child), 0);
            dpi::relayout();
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
            RedrawWindow(hwnd, null(), 0, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE);
            0
        }
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = (wp >> 16) as i32;
            // 搜索框实时过滤
            if id == IDC_SEARCH && code == EN_CHANGE_CODE {
                let f = get_text(GetDlgItem(hwnd, IDC_SEARCH));
                refresh_tree(&f);
                return 0;
            }
            // 获取方式切换：IP/掩码/网关框随之启用或置灰；DNS 框始终可编辑
            if id == IDC_MODE && code == CBN_SELCHANGE as i32 {
                sync_mode_inputs(hwnd);
                return 0;
            }
            // 「多 IP」勾选框：列表与删除按钮跟着启用/置灰；取消勾选清空草稿
            if id == IDC_MULTI && code == BN_CLICKED as i32 {
                sync_multi_state();
                // 刚勾上且列表是空的：直接给一行并进入编辑，省得用户对着空列表发呆
                if multi_checked() && extras().is_empty() {
                    append_blank_ip();
                }
                return 0;
            }
            // 网卡切换：联动"禁用/启用"按钮文案与可用状态。
            // 否则从启用的以太网切到已禁用的 WLAN，按钮还写"禁用网卡"，
            // 点下去实际执行启用——文案和动作相反。
            if id == IDC_ADAPTER && code == CBN_SELCHANGE as i32 {
                update_toggle_text();
                return 0;
            }
            // 托盘菜单命令区间（配置项 3001..4999，固定命令 5000+）
            if id >= crate::tray::CMD_PROFILE_BASE && id < crate::tray::CMD_PROFILE_END {
                handle_tray_cmd(id);
                return 0;
            }
            match id {
                IDC_REFRESH => {
                    refresh_adapters();
                    refresh_tree("");
                    // 顺手重查公网 IP：用户点"刷新"通常就是刚换完网络，想立刻看到新出口
                    refresh_pubip();
                    log_append(&format!("[{}] 已刷新", now()));
                }
                IDC_NEW => do_new(),
                IDC_NEWGROUP => {
                    if let Some(g) = crate::dialog::prompt_input(ui().hwnd, "新建分组", "分组名称：", "") {
                        if g.is_empty() {
                            log_append(&format!("[{}] 分组名不能为空", now()));
                        } else if ui().store.groups().iter().any(|x| *x == g) {
                            MessageBoxW(
                                ui().hwnd,
                                w(&format!("分组【{}】已存在。", g)).as_ptr(),
                                w("新建分组").as_ptr(),
                                MB_ICONINFORMATION,
                            );
                        } else {
                            *std::ptr::addr_of_mut!(NEW_IN_GROUP) = Some(g.clone());
                            do_new();
                            log_append(&format!("[{}] 已新建分组【{}】及其第一条配置，请继续填写右侧信息。", now(), g));
                        }
                    }
                }
                IDC_RENAME => do_rename_focus(),
                IDC_DEL => do_delete(),
                IDC_SAVE => {
                    if let Err(e) = save_current() {
                        MessageBoxW(ui().hwnd, w(&e).as_ptr(), w("保存").as_ptr(), MB_ICONINFORMATION);
                    }
                }
                IDC_APPLY => apply_current(),
                IDC_TOGGLE => do_toggle_nic(),
                IDC_IPDEL => do_ip_del(),
                IDC_NICREF => {
                    // 网卡下拉右侧的刷新按钮：只重读网卡列表，不动配置树
                    refresh_adapters();
                }
                IDC_PINGGW => do_ping_gw(),
                IDC_PROBE => do_probe(),
                IDC_UNDO => do_undo(),
                IDC_SETTINGS => crate::settings::show(hwnd),
                IDC_MASKCALC => crate::maskcalc::show(hwnd),
                IDC_MULTIPING => crate::multiping::show(hwnd),
                IDC_PORTSCAN => crate::portscan::show(hwnd),
                IDC_CAMFIND => crate::cams::show(hwnd),
                IDC_ROUTE => crate::route::show(hwnd),
                IDC_MEMO => crate::memo::show(hwnd),
                IDC_CHECKUP => do_checkup(),
                IDC_ABOUT => crate::about::show(hwnd),
                IDC_NCPA => open_path("::{7007ACC7-3202-11D1-AAD2-00805FC1270E}"),
                IDC_SHARE => open_control("/name Microsoft.NetworkAndSharingCenter"),
                IDC_CTRL => open_control(""),
                IDC_DEVMGR => open_path("devmgmt.msc"),
                _ => {}
            }
            0
        }
        WM_DRAWITEM => {
            // 自绘主操作按钮（实心蓝底）；其余按钮走默认绘制
            let dis = lp as *const theme::DRAWITEMSTRUCT;
            let id = unsafe { (*dis).CtlID } as i32;
            if matches!(id, IDC_APPLY | IDC_SAVE) {
                unsafe { theme::draw_primary_button(dis) };
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_CTLCOLORSTATIC => {
            // 静态文字着色：顶部信息条强调色，分组标题主文字色，表单标签次级色，其余主文字色
            let hdc = wp as windows_sys::Win32::Graphics::Gdi::HDC;
            let h = lp as HWND;
            let color = if h == GetDlgItem(hwnd, IDC_IPSUM) {
                theme::CLR_ACCENT
            } else if unsafe { (*std::ptr::addr_of!(TITLES)).contains(&h) } {
                theme::CLR_TEXT
            } else if unsafe { (*std::ptr::addr_of!(LABELS)).contains(&h) } {
                theme::CLR_SUBTEXT
            } else {
                theme::CLR_TEXT
            };
            theme::style_static(hdc, color);
            theme::bg_brush() as LRESULT
        }
        WM_NOTIFY => {
            let nm = lp as *const NMTREEVIEWW;
            if !nm.is_null() && (*nm).hdr.idFrom == IDC_TREE as usize {
                on_tree_notify(nm)
            } else if !nm.is_null() && (*nm).hdr.idFrom == IDC_IPLIST as usize && (*nm).hdr.code == NM_DBLCLK {
                // 双击单元格 → 原地编辑；双击空白处（iItem = -1）→ 追加一行并直接编辑
                let ia = lp as *const NMITEMACTIVATE;
                let item = (*ia).iItem;
                if item >= 0 {
                    let col = if (*ia).iSubItem == 1 { 1 } else { 0 };
                    begin_cell_edit(item as usize, col);
                } else {
                    append_blank_ip();
                }
                0
            } else {
                0
            }
        }
        WM_TIMER => {
            if wp == 1 {
                // 兜底轮询：漏收 WM_DEVICECHANGE（休眠唤醒、驱动级热插拔）也能在 8 秒内同步。
                // 下拉正在展开时不重填，否则会打断选择
                if SendMessageW(GetDlgItem(hwnd, IDC_ADAPTER), CB_GETDROPPEDSTATE, 0, 0) == 0 {
                    refresh_adapters();
                }
                // 主界面隐藏时回收工作集（任务管理器读数下降）
                if IsWindowVisible(hwnd) == 0 {
                    trim_memory();
                } else {
                    // 窗口可见时同步"激活"标记：用户在 ncpa.cpl / 系统设置里手改了 IP，
                    // 本程序没收到任何通知，靠这个周期把 ● 标记跟上真实网卡状态
                    refresh_active_marks();
                }
            } else if wp == TIMER_NIC {
                // 设备变化后的分阶段补刷：USB 网卡插入瞬间，"网络连接"条目往往还没建好
                KillTimer(hwnd, TIMER_NIC);
                if SendMessageW(GetDlgItem(hwnd, IDC_ADAPTER), CB_GETDROPPEDSTATE, 0, 0) == 0 {
                    refresh_adapters();
                }
                let next: u32 = match NIC_STAGE {
                    0 => 2500,
                    1 => 6000,
                    _ => 0,
                };
                if next > 0 {
                    NIC_STAGE += 1;
                    SetTimer(hwnd, TIMER_NIC, next, None);
                } else {
                    NIC_STAGE = 0;
                }
            } else if wp == crate::tray::TIMER_TRAY_CLICK {
                // 托盘左键单击的延迟弹菜单定时器（双击会在 DBLCLK 里取消它）
                crate::tray::on_click_timer(hwnd);
            } else if wp == TIMER_PUBIP {
                // 公网 IP 每 10 分钟对一次：换网络/换出口后能自动跟上，又不至于频繁打接口
                refresh_pubip();
            }
            0
        }
        WM_DEVICECHANGE_V => {
            // 设备变化（含 USB 网卡热插拔）：去抖后分阶段刷新网卡列表
            if wp == DBT_DEVNODES_CHANGED || wp == DBT_DEVICEARRIVAL || wp == DBT_DEVICEREMOVECOMPLETE {
                KillTimer(hwnd, TIMER_NIC);
                NIC_STAGE = 0;
                SetTimer(hwnd, TIMER_NIC, 800, None);
            }
            0
        }
        tray::WM_TRAY => crate::tray::handle(hwnd, msg, wp, lp),
        WM_APPLY_RESULT => {
            // 工作线程回传的应用/撤销结果（模式同 multiping 的 WM_PING_RESULT）
            let job = Box::from_raw(lp as *mut NetJob);
            on_net_job_done(*job);
            0
        }
        WM_PUBIP_RESULT => {
            // 公网 IP 查询结果。失败时传进来的是 None，安静地不显示
            let r = *Box::from_raw(lp as *mut Option<crate::pubip::PubIp>);
            on_pubip_done(r);
            0
        }
        WM_CHECKUP_RESULT => {
            // 网络体检结果：弹一次结论，同时整段写进日志备查
            let text = *Box::from_raw(lp as *mut String);
            CHECKUP_BUSY = false;
            log_append(&format!("[{}] 网络体检完成\n{}", now(), text));
            MessageBoxW(hwnd, w(&text).as_ptr(), w("网络体检").as_ptr(), MB_ICONINFORMATION);
            0
        }
        WM_CONTEXTMENU => {
            if wp as usize == GetDlgItem(hwnd, IDC_TREE) as usize {
                // 屏幕坐标是有符号数：左侧显示器 x/y 为负，按 u16 截断会变成 6 万多
                tree_menu(hwnd, (lp as i16) as i32, ((lp >> 16) as i16) as i32);
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, 1);
            tray::remove(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

use crate::tray;

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- P1-12d：/0 掩码不能被误判成非法 ----------

    #[test]
    fn mask_is_valid_accepts_legal_zero_prefix() {
        // 回归点：旧实现是 `mask_to_bits(&p.mask) == 0`，
        // 把合法的 /0 与"用户填错了掩码"混成同一个 0 ——
        // 结果合法的 /0 被判成"子网掩码不合法"，配置根本应用不下去。
        assert!(mask_is_valid("0.0.0.0"), "/0（0.0.0.0）是合法掩码，不能被判为非法");
        assert!(mask_is_valid("0"), "/0 是合法掩码");
        assert!(mask_is_valid(" 0.0.0.0 "), "前后空白应被容忍");
        assert!(mask_is_valid("255.255.255.0"));
        assert!(mask_is_valid("255.255.255.255"));
        assert!(mask_is_valid("24"));
    }

    #[test]
    fn mask_is_valid_rejects_illegal_masks() {
        assert!(!mask_is_valid(""), "空掩码非法");
        assert!(!mask_is_valid("   "), "空白掩码非法");
        assert!(!mask_is_valid("255.0.255.0"), "非连续掩码非法");
        assert!(!mask_is_valid("33"), "前缀长度越界非法");
        assert!(!mask_is_valid("abc"), "非数字非法");
    }

    // ---------- P1-8：版本号单一来源 ----------

    #[test]
    fn window_title_uses_version_constant() {
        // 主窗口标题必须由 crate::version 拼出来，不能再硬编码版本号
        let title = format!("{}  v{}", crate::version::TITLE, crate::version::VERSION);
        assert!(title.starts_with(crate::version::TITLE), "标题必须以程序名开头：{}", title);
        assert!(title.ends_with(crate::version::VERSION), "标题必须以当前版本号结尾：{}", title);
        assert_eq!(title.matches(crate::version::VERSION).count(), 1, "标题里版本号只能出现一次：{}", title);
    }
}

#[cfg(test)]
mod checkup_tests {
    /// 真跑一次三步体检（默认跳过）：验证网关/外网/DNS 三条链路在实机上都能出结论
    #[test]
    #[ignore]
    fn live_checkup_runs() {
        let text = super::run_checkup();
        eprintln!("{}", text);
        assert!(text.contains("结论："), "体检输出缺少结论行：{}", text);
    }

    #[test]
    fn verdict_points_to_the_broken_segment() {
        assert!(super::checkup_verdict(true, true, true).contains("一切正常"));
        assert!(super::checkup_verdict(true, true, false).contains("DNS"));
        assert!(super::checkup_verdict(true, false, false).contains("网关以上"));
        assert!(super::checkup_verdict(false, false, false).contains("网线"));
    }
}

#[cfg(test)]
mod save_tests {
    use super::editor_has_new_content;

    #[test]
    fn blank_editor_does_not_create_a_config() {
        assert!(!editor_has_new_content("", ""));
        assert!(!editor_has_new_content("   ", " ; ； "));
    }

    #[test]
    fn name_or_ip_creates_a_config() {
        assert!(editor_has_new_content("赣州银行-办公网", ""));
        assert!(editor_has_new_content("", "192.168.1.100"));
        assert!(editor_has_new_content("  ", " 192.168.1.1; 192.168.1.2 "));
    }
}
