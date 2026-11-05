//! 网络配置管理器 · Rust 原生版
//! 单 exe 零依赖、低内存、常驻托盘

#![windows_subsystem = "windows"]

mod about;
mod cams;
mod csvio;
mod devctl;
mod dialog;
mod ipscan;
mod maskcalc;
mod multiping;
mod netinfo;
mod portscan;
mod settings;
mod shot;
mod store;
mod theme;
mod tools;
mod tray;
mod traytip;
mod udpprobe;
mod ui_main;
mod util;

use crate::util::w;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IsDialogMessageW, MessageBoxW, TranslateMessage,
    MB_ICONINFORMATION, MSG,
};

/// 粗略把 unix 秒转 (h, m, s)（不处理闰秒，够日志用）
pub fn time_hms(unix: u64) -> (u32, u32, u32) {
    let day_secs = unix % 86400;
    ((day_secs / 3600) as u32, ((day_secs % 3600) / 60) as u32, (day_secs % 60) as u32)
}

/// 日志类文件统一写到 exe 同目录：写 CWD 的话，开机自启时 CWD 可能是 System32，
/// 提权进程会污染系统目录（或写不进导致日志静默丢失）
fn exe_dir_file(name: &str) -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| std::path::PathBuf::from(name))
}

fn main() {
    // panic 日志（windows_subsystem 无控制台，崩溃信息写文件）
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(exe_dir_file("panic_log.txt"), format!("{}", info));
    }));
    unsafe {
        // DLL 搜索策略收紧：只从 System32 加载系统 DLL，防 DLL 种植劫持
        windows_sys::Win32::System::LibraryLoader::SetDefaultDllDirectories(
            windows_sys::Win32::System::LibraryLoader::LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        // /autostart=on|off|status：命令行管理开机自启任务（便于排查自启问题、无需开界面）
        if let Some(t) = std::env::args().find(|a| a.starts_with("/autostart=")) {
            let v = &t["/autostart=".len()..];
            let msg = match v {
                "on" => netinfo::set_auto_start(true),
                "off" => netinfo::set_auto_start(false),
                _ => match netinfo::auto_start_info() {
                    Some(i) => format!(
                        "已开启\r\n路径: {}\r\n路径存在: {}\r\n新版任务定义: {}",
                        i.command,
                        std::path::Path::new(&i.command).exists(),
                        if i.modern { "是" } else { "否（有 72 小时时限/电池限制）" }
                    ),
                    None => "未开启".to_string(),
                },
            };
            let _ = std::fs::write(exe_dir_file("autostart_result.txt"), msg);
            return;
        }
        // /list 调试参数：把注册表名单与 GAA 枚举结果写入 NetProfiles_list.txt 后退出
        if std::env::args().any(|a| a == "/list") {
            let reg = netinfo::registry_adapter_names();
            let mut report = format!("[注册表名单（ncpa.cpl 口径）] {} 项:\r\n", reg.len());
            for n in &reg {
                report.push_str(&format!("  {}\r\n", n));
            }
            report.push_str(&netinfo::debug_list());
            let _ = std::fs::write(exe_dir_file("NetProfiles_list.txt"), report);
            return;
        }

        // /nicdetail 调试参数：把悬停"网卡详情"实际要渲染的文本写到 nic_detail.txt 后退出
        // （排查"悬停面板只显示 IP / 勾选的字段不出现"：一次看清 hover 配置、隐藏名单与最终文本）
        if std::env::args().any(|a| a == "/nicdetail") {
            let st = store::Store::load();
            let cs = store::ContentCfg::load(&st, "hover");
            let hidden = st.hidden_nics();
            let mut report = format!(
                "数据文件: {}\r\n隐藏名单: {:?}\r\nshowIp={} showMask={} showGw={} showDns={} showMac={} showDown={}\r\n--- 悬停文本 ---\r\n",
                st.data_file.display(),
                hidden,
                cs.show_ip,
                cs.show_mask,
                cs.show_gw,
                cs.show_dns,
                cs.show_mac,
                cs.show_down
            );
            report.push_str(&netinfo::nic_detail_text(&cs, &hidden));
            let _ = std::fs::write(exe_dir_file("nic_detail.txt"), report);
            return;
        }
        // 单实例（开发期可用 NP_MUTEX 环境变量改名，便于与已装版本并行调试；
        // 截图/预览参数直接跳过单实例检查，避免被常驻实例挡住）
        let dev_shot = std::env::args().any(|a| {
            a == "/mask"
                || a == "/ping"
                || a == "/scan"
                || a.starts_with("/pingtarget")
                || a.starts_with("/scantarget")
                || a.starts_with("/shotwindow")
                || a == "/settings"
                || a == "/cam"
                || a == "/ipscan"
                || a == "/nicdump"
                || a == "/menudump"
                || a.starts_with("/dragtest=")
                || a.starts_with("/iptarget")
        });
        if !dev_shot {
            let mutex_name = std::env::var("NP_MUTEX")
                .unwrap_or_else(|_| "NetProfiles_Rust_DevMutex".to_string());
            let name = w(&mutex_name);
            let mutex: HANDLE = CreateMutexW(std::ptr::null(), 0i32, name.as_ptr());
            if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                MessageBoxW(
                    std::ptr::null_mut(),
                    w("网络配置管理器已经在运行中（右下角托盘图标）。").as_ptr(),
                    w("提示").as_ptr(),
                    MB_ICONINFORMATION,
                );
                return;
            }
        }

        let _ = GetModuleHandleW(null());
        let hwnd = ui_main::create();
        if hwnd.is_null() {
            return;
        }

        // /menudump：把托盘各页真正要渲染的菜单/悬停文字写进 menu_dump.txt 后退出。
        // 弹窗菜单截不了图，核对"某区块是否已删除""● 激活标记是否打对"只能看这份文本。
        // 必须放在自启自检线程之前：那个线程会调 schtasks，在受限环境里会被安全策略拦掉
        if std::env::args().any(|a| a == "/menudump") {
            let s = tray::debug_dump();
            let _ = std::fs::write(exe_dir_file("menu_dump.txt"), s);
            return;
        }

        // /dragtest：无窗口环境直接驱动树拖拽的数据操作（out:/into:/adj:）并落盘，
        // 结果写 dragtest_result.txt。与 drag_finish 共用同一组纯函数，验证数据层。
        if let Some(t) = std::env::args().find(|a| a.starts_with("/dragtest=")) {
            ui_main::drag_test(&t["/dragtest=".len()..]);
            return;
        }

        // 自启任务自检：exe 被移动/改名或任务还是旧定义时按当前路径重建
        std::thread::spawn(|| netinfo::repair_auto_start_if_needed());

        // /shot 调试参数：置顶定位，便于自动化截图
        let shot = std::env::args().any(|a| a == "/shot");
        if shot {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                80,
                60,
                0,
                0,
                windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
            );
        }

        // /mask 调试参数：直接打开子网掩码计算器（截图核对版式用）
        if std::env::args().any(|a| a == "/mask") {
            maskcalc::show(hwnd);
        }
        if std::env::args().any(|a| a == "/settings") {
            settings::show(hwnd);
            if let Some(t) = std::env::args().find(|a| a.starts_with("/setpage=")) {
                settings::debug_select_page(t["/setpage=".len()..].parse().unwrap_or(0));
            }
        }
        if let Some(t) = std::env::args().find(|a| a.starts_with("/pingtarget=")) {
            multiping::show_with(hwnd, &t["/pingtarget=".len()..], true);
        } else if std::env::args().any(|a| a == "/ping") {
            multiping::show(hwnd);
        }
        // /nicdump：把网卡枚举结果写到 nic_dump.txt（排查"下拉与 ncpa.cpl 不同步"用）。
        // ip 与 mask 按 "ip/掩码" 逐个配对输出：一块网卡同时挂静态 IP 和 APIPA 时，
        // 只看第一个掩码会误判（"激活标记丢失"就是栽在这里）
        if std::env::args().any(|a| a == "/nicdump") {
            let mut s = String::from("name | up | dhcp | disabled | ip/掩码 | gateway\r\n");
            for n in netinfo::get_nics() {
                let pairs: Vec<String> = n
                    .ips
                    .iter()
                    .enumerate()
                    .map(|(i, ip)| {
                        let m = n.masks.get(i).cloned().unwrap_or_default();
                        if m.is_empty() { ip.clone() } else { format!("{}/{}", ip, m) }
                    })
                    .collect();
                s.push_str(&format!(
                    "{} | {} | {} | {} | {} | {}\r\n",
                    n.name,
                    if n.up { "up" } else { "down" },
                    if n.dhcp { "dhcp" } else { "static" },
                    if n.disabled { "disabled" } else { "ok" },
                    pairs.join(" + "),
                    n.gateway
                ));
            }
            let _ = std::fs::write(exe_dir_file("nic_dump.txt"), s);
        }
        if std::env::args().any(|a| a == "/cam") {
            cams::show_with(hwnd, true);
        }
        if let Some(t) = std::env::args().find(|a| a.starts_with("/iptarget=")) {
            ipscan::show_with(hwnd, false);
            ipscan::debug_start(&t["/iptarget=".len()..]);
        } else if std::env::args().any(|a| a == "/ipscan") {
            ipscan::show_with(hwnd, true);
        }
        if let Some(t) = std::env::args().find(|a| a.starts_with("/scantarget=")) {
            let spec = &t["/scantarget=".len()..];
            let (host, ports) = match spec.split_once(',') {
                Some((h, p)) => (h, p),
                None => (spec, "135,445,139,3389"),
            };
            portscan::show_with(hwnd, host, ports, true);
        } else if std::env::args().any(|a| a == "/scan") {
            portscan::show(hwnd);
        }

        // /shotwindow=类名,窗口标题,文件名：打开指定工具窗口、自截图后退出
        // （沙箱里没有桌面截图权限时的替代方案；例：/shotwindow=NPMultiPingWnd,多 Ping 工具 - 网段扫描,mp.bmp）
        if let Some(spec) = std::env::args().find(|a| a.starts_with("/shotwindow=")) {
            let parts: Vec<&str> = spec["/shotwindow=".len()..].split(',').collect();
            if parts.len() == 3 {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    DispatchMessageW as DM, GetDlgItemTextW, PeekMessageW, PM_REMOVE,
                };
                let start = std::time::Instant::now();
                while start.elapsed().as_millis() < 900 {
                    let mut m: MSG = zeroed();
                    while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&m);
                        DM(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                let w = shot::find_top(parts[0], parts[1]);
                let dbg = if w.is_null() {
                    format!("未找到窗口 class={} title={}", parts[0], parts[1])
                } else {
                    // 设备发现是定时 8 秒的扫描，直接等满再截；
                    // ARP 扫描等状态栏不再是"正在扫描"（状态栏 ID 各窗口不同）
                    let wait_ms: u64 = if parts[0] == "NPCamWnd" { 10_500 } else { 20_000 };
                    let stat_id: i32 = if parts[0] == "NPIPScanWnd" { 13 } else { 22 };
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
                    let t0 = std::time::Instant::now();
                    while std::time::Instant::now() < deadline {
                        let mut m: MSG = zeroed();
                        while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                            TranslateMessage(&m);
                            DM(&m);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(40));
                        if parts[0] != "NPCamWnd" && t0.elapsed().as_millis() > 900 {
                            let mut b = [0u16; 256];
                            let n = GetDlgItemTextW(w, stat_id, b.as_mut_ptr(), b.len() as i32);
                            let st = String::from_utf16_lossy(&b[..n as usize]);
                            if !st.starts_with("正在扫描") {
                                break;
                            }
                        }
                    }
                    if shot::save_window_bmp(w, &exe_dir_file(parts[2])) {
                        format!("已保存 {}", parts[2])
                    } else {
                        "截图失败".to_string()
                    }
                };
                let _ = std::fs::write(exe_dir_file("shot_debug.txt"), dbg);
            }
            return;
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            // 交给对话框管理器：Tab 在输入框间跳转、回车触发默认按钮、方向键操作下拉
            let main = ui_main::main_hwnd();
            if !main.is_null() && IsDialogMessageW(main, &mut msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
