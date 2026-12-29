//! 托盘：悬停信息窗 + 左右键菜单分派 + tooltip 实时更新
//! 内容编号（与 C# 一致）：0=配置切换 1=网卡详情 2=快捷入口

use crate::store::ContentCfg;
use crate::util::*;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null;
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 1;

/// 菜单命令 ID（发给主窗口统一处理）
/// 配置项命令占 3001..4999，固定命令从 5000 起——
/// 旧布局 3001+100 会撞上 3100（打开主界面），第 100 条配置会变成"打开主界面"
pub const CMD_PROFILE_BASE: i32 = 3001;
pub const CMD_PROFILE_END: i32 = 4999;
pub const CMD_MAIN: i32 = 5000;
pub const CMD_MULTIPING: i32 = 5001;
pub const CMD_MASK: i32 = 5002;
pub const CMD_PORTSCAN: i32 = 5003;
pub const CMD_NCPA: i32 = 5004;
pub const CMD_SHARE: i32 = 5005;
pub const CMD_PANEL: i32 = 5006;
pub const CMD_DEVMGR: i32 = 5007;
pub const CMD_ABOUT: i32 = 5008;
pub const CMD_EXIT: i32 = 5009;
pub const CMD_CAM: i32 = 5010;
pub const CMD_IPSCAN: i32 = 5011;
static mut SUPPRESS_UNTIL: u64 = 0;

/// 左键单击延迟弹菜单的定时器 ID。
/// 不能一收到 LBUTTONUP 就弹模态菜单——它会吞掉第二次点击，
/// 导致 WM_LBUTTONDBLCLK 永远到不了，"双击显示主界面"形同虚设。
/// 与 ui_main 的 TIMER_NIC=2、traytip 的 TIMER_HOVER_WATCH=1 区分。
pub const TIMER_TRAY_CLICK: usize = 3;
/// 双击判定时限（Windows 默认 500ms）。单击菜单延迟这么久再弹，
/// 给 DBLCLK 一个到达的机会；用常量避免依赖未必导出的 GetDoubleClickTime。
const TRAY_DOUBLECLICK_MS: u32 = 500;
/// 最近一次双击时刻，用来忽略双击后紧随的那次 LBUTTONUP
/// （Windows 典型序列：DOWN, UP, DBLCLK, UP——第二次 UP 若再起定时器会误弹菜单）
static mut LAST_DBLCLK_MS: u64 = 0;

/// 左键单击定时器到点：双击时限内没等到第二次点击，按单击弹菜单
pub unsafe fn on_click_timer(hwnd: HWND) {
    KillTimer(hwnd, TIMER_TRAY_CLICK);
    run_menu("left");
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid: NOTIFYICONDATAW = zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        // ⚠️ 不带 NIF_TIP：原生托盘气泡会压住我们自己的悬停信息窗（见 set_tip 的注释）
        nid.uFlags = NIF_ICON | NIF_MESSAGE;
        nid.uCallbackMessage = WM_TRAY;
        let hinst = GetModuleHandleW(null());
        let hicon = LoadIconW(hinst, 1 as *const u16);
        nid.hIcon = if hicon.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { hicon };
        nid
    }
}

pub unsafe fn add(hwnd: HWND) {
    let nid = data(hwnd);
    Shell_NotifyIconW(NIM_ADD, &nid);
}

pub unsafe fn remove(hwnd: HWND) {
    let nid = data(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &nid);
}

// ---------- 内容构建 ----------

/// 配置切换条目（悬停窗用）
unsafe fn switch_items(cs: &ContentCfg) -> Vec<crate::traytip::TipItem> {
    use crate::traytip::TipItem;
    let mut items: Vec<TipItem> = Vec::new();
    let store = crate::ui_main::store();
    let profiles = &store.data.profiles;
    if profiles.is_empty() {
        items.push(TipItem { text: "（还没有保存的配置）".into(), disabled: true, cmd: None, bold: false });
        return items;
    }
    let nics = crate::netinfo::get_nics();
    let max_total = cs.sw_max as usize;
    let mut shown = 0usize;
    let push = |items: &mut Vec<TipItem>,
                idx: usize,
                p: &crate::store::Profile,
                nics: &[crate::netinfo::NicInfo],
                shown: &mut usize| {
        // 配置命令 ID 有上限，超出部分不进悬停窗（避免溢进固定命令区）
        if (CMD_PROFILE_BASE + idx as i32) >= CMD_PROFILE_END {
            return;
        }
        // 激活判定走实测比对（网卡实际 IP/掩码/网关 vs 配置），见 netinfo::is_profile_active
        let active = crate::netinfo::is_profile_active(p, nics);
        let mark = if active { "● " } else { "  " };
        let ip = if p.ips.is_empty() { "未设置 IP".to_string() } else { p.ips.join(", ") };
        items.push(TipItem {
            text: format!("{}{}    {}", mark, p.name, ip),
            disabled: false,
            cmd: Some(CMD_PROFILE_BASE + idx as i32),
            bold: active,
        });
        *shown += 1;
    };

    if cs.sw_grouped {
        let mut order: Vec<String> = Vec::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, p) in profiles.iter().enumerate() {
            let g = p.group.clone();
            match order.iter().position(|x| x == &g) {
                Some(gi) => groups[gi].push(i),
                None => {
                    order.push(g);
                    groups.push(vec![i]);
                }
            }
        }
        for (gi, g) in order.iter().enumerate() {
            if max_total > 0 && shown >= max_total {
                break;
            }
            // 未分组配置不显示任何分组标题，直接平铺
            if !g.is_empty() {
                items.push(TipItem { text: format!("【{}】", g), disabled: true, cmd: None, bold: false });
            }
            let ps = &groups[gi];
            let cap = cs.sw_per as usize;
            let mut take = if cap > 0 { cap.min(ps.len()) } else { ps.len() };
            if max_total > 0 {
                take = take.min(max_total - shown);
            }
            for &i in ps.iter().take(take) {
                push(&mut items, i, &profiles[i], &nics, &mut shown);
            }
            if take < ps.len() {
                items.push(TipItem {
                    text: format!("… 其余 {} 条在主界面查看", ps.len() - take),
                    disabled: true,
                    cmd: None,
                    bold: false,
                });
            }
        }
    } else {
        let take = if max_total > 0 { max_total.min(profiles.len()) } else { profiles.len() };
        for i in 0..take {
            push(&mut items, i, &profiles[i], &nics, &mut shown);
        }
    }
    if shown < profiles.len() {
        items.push(TipItem {
            text: format!("… 其余 {} 条在主界面查看", profiles.len() - shown),
            disabled: true,
            cmd: None,
            bold: false,
        });
    }
    items
}

/// 快捷入口条目（悬停窗用）
unsafe fn entry_items(cs: &ContentCfg) -> Vec<crate::traytip::TipItem> {
    use crate::traytip::TipItem;
    let mut items: Vec<TipItem> = Vec::new();
    // 组不单设开关：任一子项勾选就显示该组（全部取消则整组消失）
    let show_tools = cs.menu_multiping || cs.menu_mask || cs.menu_portscan || cs.menu_cam || cs.menu_ipscan;
    let show_win = cs.menu_ncpa || cs.menu_netsharing || cs.menu_panel || cs.menu_devmgr;
    // 「网络状态摘要」已下线：网卡状态改由「网卡详情」展示（含 IP/掩码/网关/DNS/MAC），
    // 这里不再渲染任何网卡行
    if cs.menu_main {
        items.push(TipItem { text: "▸ 打开主界面".into(), disabled: false, cmd: Some(CMD_MAIN), bold: true });
    }
    if show_tools {
        items.push(TipItem { text: "▸ 快捷工具".into(), disabled: true, cmd: None, bold: false });
        if cs.menu_multiping {
            items.push(TipItem {
                text: "     · 多 Ping（网段扫描）".into(),
                disabled: false,
                cmd: Some(CMD_MULTIPING),
                bold: false,
            });
        }
        if cs.menu_mask {
            items.push(TipItem {
                text: "     · 子网掩码计算器".into(),
                disabled: false,
                cmd: Some(CMD_MASK),
                bold: false,
            });
        }
        if cs.menu_portscan {
            items.push(TipItem {
                text: "     · TCP / UDP 端口扫描".into(),
                disabled: false,
                cmd: Some(CMD_PORTSCAN),
                bold: false,
            });
        }
        if cs.menu_cam {
            items.push(TipItem {
                text: "     · 摄像头 / 设备发现".into(),
                disabled: false,
                cmd: Some(CMD_CAM),
                bold: false,
            });
        }
        if cs.menu_ipscan {
            items.push(TipItem {
                text: "     · 现场找 IP（ARP 扫描）".into(),
                disabled: false,
                cmd: Some(CMD_IPSCAN),
                bold: false,
            });
        }
    }
    if show_win {
        items.push(TipItem { text: "▸ Windows 位置".into(), disabled: true, cmd: None, bold: false });
        if cs.menu_ncpa {
            items.push(TipItem {
                text: "     · 网络连接".into(), disabled: false, cmd: Some(CMD_NCPA), bold: false
            });
        }
        if cs.menu_netsharing {
            items.push(TipItem {
                text: "     · 网络和共享中心".into(),
                disabled: false,
                cmd: Some(CMD_SHARE),
                bold: false,
            });
        }
        if cs.menu_panel {
            items.push(TipItem {
                text: "     · 控制面板".into(), disabled: false, cmd: Some(CMD_PANEL), bold: false
            });
        }
        if cs.menu_devmgr {
            items.push(TipItem {
                text: "     · 设备管理器".into(),
                disabled: false,
                cmd: Some(CMD_DEVMGR),
                bold: false,
            });
        }
    }
    if cs.menu_about {
        items.push(TipItem {
            text: format!("▸ 关于（v{}）", crate::version::VERSION),
            disabled: false,
            cmd: Some(CMD_ABOUT),
            bold: false,
        });
    }
    if cs.menu_exit {
        items.push(TipItem { text: "▸ 退出".into(), disabled: false, cmd: Some(CMD_EXIT), bold: false });
    }
    if items.is_empty() {
        items.push(TipItem {
            text: "（快捷入口已在设置中全部关闭）".into(), disabled: true, cmd: None, bold: false
        });
    }
    items
}

/// 悬停窗末尾追加"当前单位常用地址"。
///
/// 只在能匹配到备忘时才出现（最多 3 条）：没配备忘的用户什么都看不到，
/// 不会平白多出一块空白区域。
unsafe fn append_site_memos(items: &mut Vec<crate::traytip::TipItem>) {
    use crate::traytip::TipItem;
    let hint = crate::ui_main::current_site_hint();
    if hint.is_empty() {
        return;
    }
    let ms = crate::memo::memos_for_site(&hint, 3);
    if ms.is_empty() {
        return;
    }
    let site = if ms[0].site.trim().is_empty() { hint } else { ms[0].site.clone() };
    items.push(TipItem { text: format!("【{} · 常用地址】", site), disabled: true, cmd: None, bold: true });
    for m in ms {
        items.push(TipItem {
            text: format!("     · {}  {}", m.name, m.first_addr()),
            disabled: false,
            cmd: None,
            bold: false,
        });
    }
}

unsafe fn show_hover() {
    let store = crate::ui_main::store();
    let content = store.content_of(0) as usize;
    let cs = ContentCfg::load(&store, "hover");
    let hidden = store.hidden_nics();
    match content {
        0 => {
            let mut items = switch_items(&cs);
            append_site_memos(&mut items);
            crate::traytip::show_items(items)
        }
        1 => crate::traytip::show_text(&crate::netinfo::nic_detail_text(&cs, &hidden)),
        _ => {
            let mut items = entry_items(&cs);
            append_site_memos(&mut items);
            crate::traytip::show_items(items)
        }
    }
}

// ---------- 菜单 ----------

unsafe fn popup_menu() -> *mut c_void {
    CreatePopupMenu()
}

/// 加一条菜单项。bold 传 true = 该项为"当前激活的配置"：
/// MF_DEFAULT 让系统把它画成粗体，和文字里的「● 」前缀是同一层语义（不是两个标记打架）；
/// 粗体负责扫一眼就能定位，● 负责在粗体不明显的高对比主题/远程桌面里也能辨认
unsafe fn add_item(menu: *mut c_void, text: &str, id: i32, bold: bool) {
    let flags = MF_STRING | if bold { MF_DEFAULT } else { 0 };
    AppendMenuW(menu, flags, id as usize, w(text).as_ptr());
}

unsafe fn add_disabled(menu: *mut c_void, text: &str) {
    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w(text).as_ptr());
}

unsafe fn add_sep(menu: *mut c_void) {
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
}

/// 配置切换菜单（分组/平铺 + ● 活动标记）
unsafe fn add_switch_items(menu: *mut c_void, cs: &ContentCfg) {
    let store = crate::ui_main::store();
    let profiles = &store.data.profiles;
    if profiles.is_empty() {
        add_disabled(menu, "（还没有配置，双击图标新建）");
    } else {
        let nics = crate::netinfo::get_nics();
        let max_total = cs.sw_max as usize;
        let mut shown = 0usize;
        add_profiles_to_menu(&profiles, &nics, cs, menu, &mut shown, max_total);
        if shown < profiles.len() {
            add_disabled(menu, &format!("… 其余 {} 条在主界面查看", profiles.len() - shown));
        }
    }
    add_sep(menu);
    if cs.menu_about {
        add_item(menu, &format!("关于 NetProfiles v{}", crate::version::VERSION), CMD_ABOUT, false);
    }
    if cs.sw_show_exit {
        add_item(menu, "退出", CMD_EXIT, false);
    }
}

/// 追加全部配置项（分组=子菜单；平铺=直列）
unsafe fn add_profiles_to_menu(
    profiles: &[crate::store::Profile],
    nics: &[crate::netinfo::NicInfo],
    cs: &ContentCfg,
    menu: *mut c_void,
    shown: &mut usize,
    max_total: usize,
) {
    if cs.sw_grouped {
        let mut order: Vec<String> = Vec::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, p) in profiles.iter().enumerate() {
            let g = p.group.clone();
            match order.iter().position(|x| x == &g) {
                Some(gi) => groups[gi].push(i),
                None => {
                    order.push(g);
                    groups.push(vec![i]);
                }
            }
        }
        for (gi, g) in order.iter().enumerate() {
            if max_total > 0 && *shown >= max_total {
                break;
            }
            // 未分组：不造"未分组"子菜单，条目直接挂主菜单
            let sub: *mut c_void = if g.is_empty() { std::ptr::null_mut() } else { popup_menu() };
            let target = if sub.is_null() { menu } else { sub };
            let ps = &groups[gi];
            let cap = cs.sw_per as usize;
            let mut take = if cap > 0 { cap.min(ps.len()) } else { ps.len() };
            if max_total > 0 {
                take = take.min(max_total - *shown);
            }
            for &i in ps.iter().take(take) {
                if (CMD_PROFILE_BASE + i as i32) >= CMD_PROFILE_END {
                    break; // 配置命令 ID 有上限，超出部分不进菜单
                }
                let active = crate::netinfo::is_profile_active(&profiles[i], nics);
                let mark = if active { "● " } else { "  " };
                let ip =
                    if profiles[i].ips.is_empty() { "未设置 IP".to_string() } else { profiles[i].ips.join(", ") };
                add_item(
                    target,
                    &format!("{}{}    {}", mark, profiles[i].name, ip),
                    CMD_PROFILE_BASE + i as i32,
                    active,
                );
                *shown += 1;
            }
            if take < ps.len() {
                add_disabled(target, &format!("… 其余 {} 条在主界面查看", ps.len() - take));
            }
            if !sub.is_null() {
                AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, w(&format!("【{}】", g)).as_ptr());
            }
        }
    } else {
        let take = if max_total > 0 { max_total.min(profiles.len()) } else { profiles.len() };
        for i in 0..take {
            if (CMD_PROFILE_BASE + i as i32) >= CMD_PROFILE_END {
                break; // 配置命令 ID 有上限
            }
            let active = crate::netinfo::is_profile_active(&profiles[i], nics);
            let mark = if active { "● " } else { "  " };
            let ip = if profiles[i].ips.is_empty() { "未设置 IP".to_string() } else { profiles[i].ips.join(", ") };
            add_item(menu, &format!("{}{}    {}", mark, profiles[i].name, ip), CMD_PROFILE_BASE + i as i32, active);
            *shown += 1;
        }
    }
}

/// 快捷入口菜单
unsafe fn add_entry_items(menu: *mut c_void, cs: &ContentCfg) {
    let mut added = false;
    // 「网络状态摘要」已下线（见 entry_items 注释），菜单里不再有网卡状态区块
    let show_tools = cs.menu_multiping || cs.menu_mask || cs.menu_portscan || cs.menu_cam || cs.menu_ipscan;
    let show_win = cs.menu_ncpa || cs.menu_netsharing || cs.menu_panel || cs.menu_devmgr;
    if cs.menu_main {
        add_item(menu, "打开主界面", CMD_MAIN, true);
        added = true;
        // 任务栏数据条与灵动岛的开关、显示项都在主界面「设置」里，
        // 托盘菜单不再放入口（避免两处入口、状态不同步）。
    }
    if show_tools {
        let sub = popup_menu();
        if cs.menu_multiping {
            add_item(sub, "多 Ping（网段扫描）", CMD_MULTIPING, false);
        }
        if cs.menu_mask {
            add_item(sub, "子网掩码计算器", CMD_MASK, false);
        }
        if cs.menu_portscan {
            add_item(sub, "TCP / UDP 端口扫描", CMD_PORTSCAN, false);
        }
        if cs.menu_cam {
            add_item(sub, "摄像头 / 设备发现", CMD_CAM, false);
        }
        if cs.menu_ipscan {
            add_item(sub, "现场找 IP（ARP 扫描）", CMD_IPSCAN, false);
        }
        AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, w("快捷工具").as_ptr());
        added = true;
    }
    if show_win {
        let sub = popup_menu();
        if cs.menu_ncpa {
            add_item(sub, "网络连接 (ncpa.cpl)", CMD_NCPA, false);
        }
        if cs.menu_netsharing {
            add_item(sub, "网络和共享中心", CMD_SHARE, false);
        }
        if cs.menu_panel {
            add_item(sub, "控制面板", CMD_PANEL, false);
        }
        if cs.menu_devmgr {
            add_item(sub, "设备管理器", CMD_DEVMGR, false);
        }
        AppendMenuW(menu, MF_POPUP | MF_STRING, sub as usize, w("Windows 位置").as_ptr());
        added = true;
    }
    if cs.menu_about {
        if added {
            add_sep(menu);
        }
        add_item(menu, &format!("关于 NetProfiles v{}", crate::version::VERSION), CMD_ABOUT, false);
        added = true;
    }
    if cs.menu_exit {
        if added {
            add_sep(menu);
        }
        add_item(menu, "退出", CMD_EXIT, false);
        added = true;
    }
    if !added {
        add_disabled(menu, "（菜单内容已在设置中全部关闭）");
    }
}

/// 弹菜单并直接返回选中的命令 ID（TPM_RETURNCMD）
unsafe fn track_menu(menu: *mut c_void) -> i32 {
    let hwnd = crate::ui_main::main_hwnd();
    let mut pt: windows_sys::Win32::Foundation::POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null());
    PostMessageW(hwnd, WM_NULL, 0, 0);
    cmd as i32
}

unsafe fn run_menu(kind: &'static str) {
    let store = crate::ui_main::store();
    let (content, prefix) = match kind {
        "left" => (store.content_of(1), "left"),
        _ => (store.content_of(2), "right"),
    };
    if content == 1 {
        // 网卡详情：不弹菜单，弹信息窗
        let cs = ContentCfg::load(&store, prefix);
        let hidden = store.hidden_nics();
        crate::traytip::show_text(&crate::netinfo::nic_detail_text(&cs, &hidden));
        return;
    }
    let cs = ContentCfg::load(&store, prefix);
    let menu = popup_menu();
    if content == 0 {
        add_switch_items(menu, &cs);
    } else {
        add_entry_items(menu, &cs);
    }
    let cmd = track_menu(menu);
    DestroyMenu(menu);
    if cmd > 0 {
        crate::ui_main::handle_tray_cmd(cmd);
    }
    // 菜单关闭后压住悬停窗一会儿，避免它立刻弹出遮挡。
    // 取 max：不要把调用方（单击/右键）刚设的 4000ms 缩短成 500ms——
    // 否则菜单一关悬停窗就贴上来，正是用户反馈的"两个窗口打架"。
    let until = now_ms() + 500;
    if until > SUPPRESS_UNTIL {
        SUPPRESS_UNTIL = until;
    }
}

/// 开发期自检：把托盘各页实际渲染出来的文字逐行输出（/menudump 参数调用）。
/// 弹出菜单和悬停窗都截不了图，只能把「真正要显示的内容」导出来核对：
/// 某区块是否已被删除、● 激活标记是否打在正确的配置上，看这个文件最直接。
pub unsafe fn debug_dump() -> String {
    let store = crate::ui_main::store();
    let mut s = String::new();
    for (title, prefix) in [("悬停", "hover"), ("左键", "left"), ("右键", "right")] {
        let cs = ContentCfg::load(&store, prefix);
        s.push_str(&format!("=== {} · 快捷入口（悬停窗条目）===\r\n", title));
        for it in entry_items(&cs) {
            s.push_str(&format!("{}{}\r\n", if it.bold { "* " } else { "  " }, it.text));
        }
        s.push_str(&format!("=== {} · 快捷入口（弹出菜单）===\r\n", title));
        let m = popup_menu();
        add_entry_items(m, &cs);
        s.push_str(&dump_menu(m, 0));
        DestroyMenu(m);
        s.push_str(&format!("=== {} · 配置切换（弹出菜单）===\r\n", title));
        let m = popup_menu();
        add_switch_items(m, &cs);
        s.push_str(&dump_menu(m, 0));
        DestroyMenu(m);
    }
    s
}

/// 递归读出菜单里每一项的文字（-[标题] 表示子菜单）
unsafe fn dump_menu(menu: *mut c_void, depth: usize) -> String {
    let mut s = String::new();
    if menu.is_null() {
        return s;
    }
    let pad = "  ".repeat(depth);
    let n = GetMenuItemCount(menu);
    for i in 0..n {
        let sub = GetSubMenu(menu, i);
        let id = GetMenuItemID(menu, i);
        if sub.is_null() && id == 0 && GetMenuState(menu, i as u32, MF_BYPOSITION) & MF_SEPARATOR != 0 {
            s.push_str(&format!("{}----\r\n", pad));
            continue;
        }
        let mut buf = [0u16; 512];
        let len = GetMenuStringW(menu, i as u32, buf.as_mut_ptr(), buf.len() as i32 - 1, MF_BYPOSITION);
        let text = if len > 0 { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() };
        if sub.is_null() {
            let state = GetMenuState(menu, i as u32, MF_BYPOSITION);
            let tag = if state & MF_GRAYED != 0 { "（灰）" } else { "" };
            s.push_str(&format!("{}{}{}\r\n", pad, text, tag));
        } else {
            s.push_str(&format!("{}[{}]\r\n", pad, text));
            s.push_str(&dump_menu(sub, depth + 1));
        }
    }
    s
}

pub unsafe fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let _ = (msg, wp, hwnd);
    let ev = lp as u32;
    match ev {
        WM_MOUSEMOVE => {
            if now_ms() >= SUPPRESS_UNTIL && !crate::traytip::is_visible() {
                show_hover();
            }
        }
        WM_LBUTTONUP => {
            // 双击后的那次 UP 不再处理（否则会再起一次定时器，菜单在双击后弹出）
            if now_ms().saturating_sub(LAST_DBLCLK_MS) < 500 {
                return 0;
            }
            crate::traytip::hide();
            SUPPRESS_UNTIL = now_ms() + 4000;
            // 延迟到"双击时限"后再弹菜单：期间若收到 DBLCLK 就取消定时器、开主界面。
            // 这样单击弹菜单（略延迟）与双击开界面不再互斥。
            KillTimer(hwnd, TIMER_TRAY_CLICK);
            SetTimer(hwnd, TIMER_TRAY_CLICK, TRAY_DOUBLECLICK_MS + 80, None);
        }
        WM_RBUTTONUP => {
            crate::traytip::hide();
            KillTimer(hwnd, TIMER_TRAY_CLICK); // 右键来了，取消待弹的左键菜单
            SUPPRESS_UNTIL = now_ms() + 4000;
            run_menu("right");
        }
        WM_LBUTTONDBLCLK => {
            KillTimer(hwnd, TIMER_TRAY_CLICK); // 双击：取消待弹的左键菜单
            LAST_DBLCLK_MS = now_ms();
            ShowWindow(crate::ui_main::main_hwnd(), SW_SHOW);
            SetForegroundWindow(crate::ui_main::main_hwnd());
        }
        _ => {}
    }
    0
}
