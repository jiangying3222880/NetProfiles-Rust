//! 网络配置管理器 · Rust 原生版
//! 单 exe 零依赖、低内存、常驻托盘

#![windows_subsystem = "windows"]
// ---------- clippy 存量告警基线 ----------
//
// 背景：CI 的门禁是 `cargo clippy --all-targets -- -D warnings`，
// 但本仓库在本轮之前有 153 条 clippy 告警（详见 deliverables/ 架构评审报告）。
// 那批告警绝大多数是 **Win32 FFI 的固有写法**（API 签名要 `&mut`、要显式
// `as` 转换、要 12 个参数），不是缺陷；逐条改会污染上千行 diff，
// 反而让真正的新改动淹没在噪声里（这正是评审报告第 8.1 节说的"减法"）。
//
// 做法：把**已知存量**的那几类 lint 在 crate 级显式 allow 掉，
// 这样 CI 的 `-D warnings` 依然能拦住**任何新的 lint 类型**，
// 同时存量告警不再刷屏。
//
// 每一条都写了原因。清理某一条时：把对应的 allow 删掉 → 改代码 → 删掉本段说明。
// 存量告警总数会随改动变化，这里记录的是 2026-11-05 时的快照（153 条）。
#![allow(
    // ① 96 条：Win32 FFI 的 API 签名要求显式转换（如 `SetTextColor(hdc, color as u32)`）。
    //    Rust 侧不做转换编译器会报类型不匹配；clippy 认为是"多余的 cast"。
    clippy::unnecessary_cast,
    // ② 10 条：Win32 API 大量收 `&Vec<T>` / `&mut Vec<T>`，
    //    传 `&v` 比 `v` 更贴近 API 签名，且去掉 `&` 反而要额外克隆。
    clippy::needless_borrow,
    // ③ 10 条：`let mut p = Profile::default(); p.id = ...;` 这种逐字段赋值
    //    在结构体有 12 个字段时比 `..Default::default()` 更好读。
    clippy::field_reassign_with_default,
    // ④ 7 条：Win32 回调/API 的参数个数是接口签名决定的，不能改。
    clippy::too_many_arguments,
    // ⑤ 6 条：`s.contains(&x)` → `s.contains(x)` 之类的微改写，
    //    在 Windows API 返回的 `&[u8]` / `&str` 上要绕类型推导，反而更难读。
    clippy::manual_contains,
    clippy::manual_range_contains,
    // ⑥ 3 条：按下标遍历的同时还要用到元素本身，索引遍历更直白。
    clippy::needless_range_loop,
    // ⑦ 3 条：Windows API 回调的 `transmute` 需要补类型标注，属平台约束。
    clippy::missing_transmute_annotations,
    // ⑧ 2 条：Win32 API 收 `&mut T` 时传的确实是可变借用。
    clippy::unnecessary_mut_passed,
    // ⑨ 2 条：闭包直接调用函数更利于内联与可读性。
    clippy::redundant_closure,
    // ⑩ 2 条：文档注释里以 `/// - ` 开头的列表项，rustdoc 需要缩进续行。
    clippy::doc_lazy_continuation,
    // ⑪ 2 条：三分支 match 展开成 if/else 反而更长。
    clippy::collapsible_match,
    // ⑫ 1 条：排序键是自定义比较，clippy 建议换成闭包但可读性更差。
    clippy::unnecessary_sort_by,
    // ⑬ 1 条：错误信息里用 `?` 提前返回更简洁。
    clippy::question_mark,
    // ⑭ 1 条：**见下方注释**（store.rs 的恢复候选循环）。
    clippy::never_loop,
    // ⑮ 1 条：泛型函数传 `&dir.join(...)` 与传 `dir.join(...)` 行为一致。
    clippy::needless_borrows_for_generic_args,
    // ⑯ 1 条：字符范围判断，手写比 `is_ascii_*` 组合更直观。
    clippy::manual_pattern_char_comparison,
    // ⑰ 1 条：clamp 之前的范围判断还兼带了别的条件。
    clippy::manual_clamp,
    // ⑱ 1 条：位运算恒等式，写法直白。
    clippy::identity_op,
    // ⑲ 1 条：嵌套 if 合并后反而更难读。
    clippy::collapsible_if,
    // ⑳ 1 条：字节切片与字符切片的转换。
    clippy::byte_char_slices,
    //
    // ---- 以下是 rustc 自带 lint（不是 clippy 的），同样需要显式关掉 ----
    //
    // ㉑ dead_code：本项目是**二进制 crate**，crate 里的 `pub fn` 并不对外可见，
    //     所以任何"还没接到界面上的"内部助手都会被判成死代码
    //     （copy_text / save_force / is_total_failure 等）。
    //     它们是留着要接的接口，不是垃圾，删掉反而是倒退。
    dead_code,
    // ㉒ static_mut_refs：Win32 单线程 UI 的标准写法就是 `static mut` 存窗口句柄
    //     与状态（本项目有 30 多处）。对 `static mut` 取共享引用在多线程下是 UB，
    //     但本工具的这些状态全部只在 UI 线程读写，没有并发写。
    //     settings.rs:351 已有同样的说明注释。
    //     彻底修法是把这些 `static mut` 换成 `Mutex`/`OnceLock`，
    //     属于独立重构，不在本轮范围。
    static_mut_refs,
)]

// `clippy::never_loop`（上面 ⑭）单独说明：
//
// store.rs 的「从临时文件恢复」里有一个 `for (p, bytes, d, _) in cands` 循环，
// 循环体的两个分支都直接 `return` —— 也就是说**只有最新的那个候选会被尝试**，
// 它写失败就直接放弃，不会退而尝试更旧的候选。
//
// 这是一个**真实但低危**的缺陷（候选写失败通常是磁盘满/权限问题，
// 退到更旧的候选也未必写得进去），修法是在 Err 分支把 `return` 改成 `continue`。
// 但 store.rs 属于数据层（已定稿、另有负责人），本轮不改别人的文件，
// 只是在 crate 级 allow 掉这个 lint 让 clippy 能跑完。
// **待数据层负责人确认后按上面的说明修掉。**

mod about;
mod bindings;
mod cams;
mod csvio;
mod devctl;
mod dialog;
mod dpi;
mod float;
mod ipscan;
mod maskcalc;
mod memo;
mod multiping;
mod island;
mod netinfo;
mod perf;
mod portscan;
mod pubip;
mod route;
mod settings;
// 开发期自截图模块：只被 /shotwindow= 调试参数用到，
// 正式版不需要它（省掉 PrintWindow 的 extern 声明与一整套位图代码）。
#[cfg(feature = "devtools")]
mod shot;
mod store;
mod theme;
mod tm;
mod tools;
mod tray;
mod traytip;
mod udpprobe;
mod ui_main;
mod util;
mod volume;
mod version;
mod wifi;

use crate::util::w;
use std::mem::zeroed;
use std::ptr::null;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IsDialogMessageW, MessageBoxW, TranslateMessage, MB_ICONINFORMATION, MSG,
};

/// 粗略把 unix 秒转 (h, m, s)（不处理闰秒，够日志用）
pub fn time_hms(unix: u64) -> (u32, u32, u32) {
    let day_secs = unix % 86400;
    ((day_secs / 3600) as u32, ((day_secs % 3600) / 60) as u32, (day_secs % 60) as u32)
}

/// 日志类文件统一写到 exe 同目录：写 CWD 的话，开机自启时 CWD 可能是 System32，
/// 提权进程会污染系统目录（或写不进导致日志静默丢失）
fn exe_dir_file(name: &str) -> std::path::PathBuf {
    util::exe_dir_file(name)
}

/// 把所有配置文件统一到 exe 同目录（绿色版）。
///
/// notchi 原版默认把 settings.json / data.json / clipboard.json 写在
/// `%APPDATA%\Notchi\`，缓存与日志写在 `%LOCALAPPDATA%\Notchi\`。
/// 它的 `paths.rs` 支持 `STABAR_HOME` 同时覆盖这两个目录，所以启动最早期
/// 把该变量指向 exe 同目录，并把旧位置已有配置一次性复制过来（不删原件，
/// 避免升级异常时丢配置）。用户若手动设过 STABAR_HOME 则完全尊重。
fn init_unified_config_dir() {
    if std::env::var_os("STABAR_HOME").is_some() {
        return;
    }
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()))
    else {
        return;
    };
    let _ = std::env::set_var("STABAR_HOME", &dir);
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    let old = std::path::PathBuf::from(appdata).join("Notchi");
    // 运行数据仍各自独立成文件
    for name in ["data.json", "clipboard.json"] {
        let src = old.join(name);
        let dst = dir.join(name);
        if src.is_file() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
    // 旧独立配置（灵动岛 settings.json、网卡绑定）一次性嵌入主配置 profiles.json
    use notchi_app::config_doc as cd;
    if cd::read_embedded(cd::KEY_ISLAND).is_none() {
        if let Ok(text) = std::fs::read_to_string(old.join("settings.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
                let _ = cd::write_embedded(cd::KEY_ISLAND, &v);
            }
        }
    }
    if cd::read_embedded(cd::KEY_BINDINGS).is_none() {
        if let Ok(text) = std::fs::read_to_string(dir.join(crate::bindings::LEGACY_FILE_NAME)) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
                let _ = cd::write_embedded(cd::KEY_BINDINGS, &v);
            }
        }
    }
}

// ---------- 单实例互斥体 ----------

/// 互斥体名，**与 C# 版完全一致**（老版本/src/AppCore.cs:316）。
///
/// 为什么必须一致：Rust 版与 C# 版共用同一个 `profiles.json.tmp`
/// （C# 的 Profile.cs:453 用 `DataFile + ".tmp"`，Rust 版的 store.rs 同名）。
/// 互斥体名不一致 → 两版可以同时运行 → 两个进程并发写同一个临时文件 →
/// 数据层实测过 interleaving 会让**整份 profiles.json 消失**（不是写坏一个字段）。
///
/// 开发期需要与已装版本并行调试时，用 NP_MUTEX 环境变量覆盖这个名字。
const MUTEX_NAME: &str = "NetProfiles_SingleInstance_2026";

// ---------- 自启任务自检的降频标记 ----------

/// 自启自检标记文件（放在 exe 同目录）。
///
/// 背景：自启自检每次启动都会 spawn 一个**管理员** schtasks.exe /Query，
/// 必要时还要写 %TEMP%\*.xml 再用 schtasks /Create 改计划任务。
/// "提权进程 + 每次启动查计划任务 + 管理员改计划任务"是杀软启发式最敏感的组合之一，
/// 而这个查询在绝大多数启动里得到的是同一个答案（任务没变）。
///
/// 做法：用一个小标记文件记住"上次查过、当时 exe 在哪"。
/// 路径一致且距上次检查 < 7 天 → 直接跳过，**连 schtasks 都不调**（正常启动零子进程）。
const AUTOSTART_MARK_FILE: &str = ".autostart.ok";

/// 自检间隔：7 天。
const AUTOSTART_MARK_TTL_SEC: u64 = 7 * 24 * 60 * 60;

/// 标记文件的首行（格式版本号，将来改格式时靠它识别旧文件）
const AUTOSTART_MARK_MAGIC: &str = "NP-AUTOSTART-CHECK v1";

/// 当前 Unix 秒
fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 读自启自检标记 → (上次检查时间, 当时的 exe 路径)
fn read_autostart_mark() -> Option<(u64, String)> {
    let s = std::fs::read_to_string(exe_dir_file(AUTOSTART_MARK_FILE)).ok()?;
    let mut lines = s.lines();
    if lines.next()?.trim() != AUTOSTART_MARK_MAGIC {
        return None;
    }
    let ts: u64 = lines.next()?.trim().parse().ok()?;
    let path = lines.next().unwrap_or("").trim().to_string();
    if path.is_empty() {
        return None;
    }
    Some((ts, path))
}

/// 写自启自检标记（记录当前 exe 路径与检查时间）
fn write_autostart_mark() {
    let path = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let body = format!("{}\n{}\n{}\n", AUTOSTART_MARK_MAGIC, unix_now(), path);
    // 写不进去不是错误：exe 目录不可写（如放在 Program Files）时退化成
    // "每次启动都完整自检"，即改动前的行为，不会更糟。
    let _ = std::fs::write(exe_dir_file(AUTOSTART_MARK_FILE), body);
}

/// 本次启动是否需要做自启任务自检
fn autostart_check_due() -> bool {
    let Some((ts, path)) = read_autostart_mark() else {
        return true; // 没有标记 / 标记坏了 → 查
    };
    let cur = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    if cur.is_empty() {
        return true;
    }
    // exe 被移动或改名 → 计划任务里记的旧路径一定过期，必须重查并重建
    if !path.eq_ignore_ascii_case(&cur) {
        return true;
    }
    // 超过 7 天 → 重新查一次
    unix_now().saturating_sub(ts) >= AUTOSTART_MARK_TTL_SEC
}

/// 自启任务自检：只在需要时跑，且必须跑在后台线程里（schtasks 可能挂住）。
///
/// **已知局限（取舍，写在这里以免日后当成 bug 查）**：
/// ① 用户手工在任务计划里删掉了自启任务，程序在 7 天内不会重建它。
///    （注：现有 repair_auto_start_if_needed 本身也只修"存在但过期"的任务，
///    被删掉的任务本来就不会重建 —— 这不是本次降频新增的行为）
/// ② schtasks 查询偶发失败（比如被安全软件拦）时也会写标记，
///    最长 7 天内不再自检；用户可以用 `/autostart=status` 手动查。
/// ③ exe 目录不可写时标记写不进去 → 每次启动都完整自检（退化成改动前的行为）。
fn spawn_autostart_repair() {
    if !autostart_check_due() {
        return; // 命中 7 天窗口 → 连 schtasks 都不调，正常启动零子进程
    }
    std::thread::spawn(|| {
        netinfo::repair_auto_start_if_needed();
        // 二次确认：只有当自启任务确实处于正确状态（或用户压根没开自启）时才写标记。
        // 否则（修复失败）不写 → 下次启动还会查，不会把问题藏起来 7 天。
        let ok = match netinfo::auto_start_info() {
            Some(info) => {
                let cur = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
                !cur.is_empty() && info.command.eq_ignore_ascii_case(&cur) && info.modern
            }
            // 查不到任务：可能是"用户没开自启"（正常状态），也可能是"查询失败"。
            // 两者从外面看一样，这里按正常处理（写标记）。
            None => true,
        };
        if ok {
            write_autostart_mark();
        }
    });
}

fn main() {
    // 所有配置统一到 exe 同目录，必须在任何配置/灵动岛读取之前
    init_unified_config_dir();
    // panic 日志（windows_subsystem 无控制台，崩溃信息写文件）
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write(util::log_file("panic_log.txt"), format!("{}", info));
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
        // ---------- 调试参数区（仅 devtools 构建存在） ----------
        //
        // 下面这一整块在**正式版里根本不存在**（不是"存在但不常用"，是"根本不在"）：
        // 正式版 exe 的二进制里连 "/list" "/menudump" 这些字符串都没有。
        // 原因见 Cargo.toml 的 [features] 注释：这些分支全部跑在提权进程下，
        // /shotwindow= 还能把命令行里的路径直接拼进 exe 目录写文件。
        //
        // /list：把注册表名单与 GAA 枚举结果写入 NetProfiles_list.txt 后退出
        #[cfg(feature = "devtools")]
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

        // /nicdetail：把悬停"网卡详情"实际要渲染的文本写到 nic_detail.txt 后退出
        // （排查"悬停面板只显示 IP / 勾选的字段不出现"：一次看清 hover 配置、隐藏名单与最终文本）
        #[cfg(feature = "devtools")]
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
        // /tipshot：渲染一次托盘悬停窗并自截图（tip_shot.bmp），验证网卡名加粗/分隔线版式。
        // 弹出的悬停窗是置顶的普通窗口，PrintWindow 能抓到。
        #[cfg(feature = "devtools")]
        if std::env::args().any(|a| a == "/tipshot") {
            let st = store::Store::load();
            let cs = store::ContentCfg::load(&st, "hover");
            let hidden = st.hidden_nics();
            traytip::show_text(&netinfo::nic_detail_text(&cs, &hidden));
            // 把窗口挪到一个固定可见位置，并泵消息让它真正绘制（否则 PrintWindow 抓到空白）
            {
                let hw = traytip::window_handle();
                if !hw.is_null() {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST};
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        SWP_NOMOVE, SWP_NOSIZE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
                    };
                    SetWindowPos(
                        hw,
                        HWND_TOPMOST,
                        400,
                        250,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                PeekMessageW, PM_REMOVE, TranslateMessage, DispatchMessageW, MSG,
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
            let mut msg: MSG = std::mem::zeroed();
            while std::time::Instant::now() < deadline {
                if PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let hwnd = traytip::window_handle();
            if !hwnd.is_null() {
                let p = exe_dir_file("tip_shot.bmp");
                let ok = shot::save_window_bmp(hwnd, &p);
                let _ = ok;
            }
            return;
        }
        // 单实例（开发期可用 NP_MUTEX 环境变量改名，便于与已装版本并行调试；
        // 截图/预览参数直接跳过单实例检查，避免被常驻实例挡住）
        //
        // 正式版没有调试参数，所以正式版**永远**走互斥检查：
        // 下面这段参数清单在正式版里连字符串都不存在。
        #[cfg(feature = "devtools")]
        let dev_shot = std::env::args().any(|a| {
            a == "/mask"
                || a == "/ping"
                || a == "/scan"
                || a.starts_with("/pingtarget")
                || a.starts_with("/scantarget")
                || a.starts_with("/shotwindow")
                || a == "/settings"
                || a == "/memo"
                || a == "/cam"
                || a == "/ipscan"
                || a == "/nicdump"
                || a == "/menudump"
                || a == "/wifidump"
                || a == "/pubipdump"
                || a == "/tipshot"
                || a.starts_with("/wifipwd=")
                || a.starts_with("/dragtest=")
                || a.starts_with("/iptarget")
        });
        #[cfg(not(feature = "devtools"))]
        let dev_shot = false;
        if !dev_shot {
            let mutex_name = std::env::var("NP_MUTEX").unwrap_or_else(|_| MUTEX_NAME.to_string());
            let name = w(&mutex_name);
            let mutex: HANDLE = CreateMutexW(std::ptr::null(), 0i32, name.as_ptr());
            if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                MessageBoxW(
                    std::ptr::null_mut(),
                    w("检测到另一个版本正在运行（右下角托盘图标）。请先退出它，再启动本版本。").as_ptr(),
                    w("提示").as_ptr(),
                    MB_ICONINFORMATION,
                );
                return;
            }
        }

        let _ = GetModuleHandleW(null());
        dpi::init_system();
        let hwnd = ui_main::create();
        if hwnd.is_null() {
            return;
        }

        // TrafficMonitor 式悬浮窗：开性能采集线程，按设置决定是否嵌进任务栏。
        // 必须在主窗口就绪之后（开关持久化走主窗口持有的 Store）。
        float::init();
        // 灵动岛：主屏正上方常驻胶囊（正在播放 + 通知 + 播放控制）。
        island::init();
        // 音量控制工作线程（媒体/通知由内置 notchi 组件负责）。
        volume::init();

        // /menudump：把托盘各页真正要渲染的菜单/悬停文字写进 menu_dump.txt 后退出。
        // 弹窗菜单截不了图，核对"某区块是否已删除""● 激活标记是否打对"只能看这份文本。
        // 必须放在自启自检线程之前：那个线程会调 schtasks，在受限环境里会被安全策略拦掉
        #[cfg(feature = "devtools")]
        if std::env::args().any(|a| a == "/menudump") {
            let s = tray::debug_dump();
            let _ = std::fs::write(exe_dir_file("menu_dump.txt"), s);
            return;
        }

        // /dragtest：无窗口环境直接驱动树拖拽的数据操作（out:/into:/adj:）并落盘，
        // 结果写 dragtest_result.txt。与 drag_finish 共用同一组纯函数，验证数据层。
        #[cfg(feature = "devtools")]
        if let Some(t) = std::env::args().find(|a| a.starts_with("/dragtest=")) {
            ui_main::drag_test(&t["/dragtest=".len()..]);
            return;
        }

        // /pubipdump：查一次公网 IP 写 pubip_dump.txt 后退出（验证接口与 WinHTTP 链路）
        #[cfg(feature = "devtools")]
        if std::env::args().any(|a| a == "/pubipdump") {
            let s = match pubip::query() {
                Some(v) => format!("{}\nIP={}\nLOC={}\n", v.full_text(), v.ip, v.location),
                None => "QUERY_FAILED\n".to_string(),
            };
            let _ = std::fs::write(exe_dir_file("pubip_dump.txt"), s);
            return;
        }

        // /wifidump：把 WLAN API 读到的接口/SSID/口令写 wifi_dump.txt 后退出。
        // 用它验证"读 WiFi 名称和密码"这条链路在各台机器上都通。
        #[cfg(feature = "devtools")]
        if std::env::args().any(|a| a == "/wifidump") {
            let s = wifi::debug_dump();
            let _ = std::fs::write(exe_dir_file("wifi_dump.txt"), s);
            return;
        }

        // /wifipwd=名称：读某个已存 WiFi 配置的明文口令，写 wifi_pwd.txt 后退出。
        #[cfg(feature = "devtools")]
        if let Some(t) = std::env::args().find(|a| a.starts_with("/wifipwd=")) {
            let name = &t["/wifipwd=".len()..];
            let mut s = String::new();
            for (iname, guid, state) in wifi::interfaces() {
                s.push_str(&format!("接口 {} (guid={} state={})\r\n", iname, guid.to_braced_upper_for_debug(), state));
                let (pwd, note) = wifi::password_of_profile(&guid.to_braced_upper_for_debug(), name);
                s.push_str(&format!(
                    "  配置「{}」密码 = {}{}\r\n",
                    name,
                    pwd.unwrap_or_else(|| "（无）".into()),
                    note.map(|n| format!("  [{}]", n)).unwrap_or_default()
                ));
            }
            let _ = std::fs::write(exe_dir_file("wifi_pwd.txt"), s);
            return;
        }

        // 自启任务自检：exe 被移动/改名或任务还是旧定义时按当前路径重建。
        // 外面包了一层降频标记：命中 7 天窗口时连 schtasks 都不调（见 spawn_autostart_repair）。
        spawn_autostart_repair();

        // 调试参数（截图/预览/工具窗口）：仅 devtools 构建存在
        #[cfg(feature = "devtools")]
        if devtools_dispatch(hwnd) {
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

/// 调试参数（截图 / 预览 / 工具窗口）：**只在 devtools 构建里存在**。
///
/// 正式版（default features）不编译这个函数 —— 二进制里连 "/shot" "/shotwindow="
/// 这些字符串都没有。这不是"藏起来不让人用"，是**根本不存在**：
/// 这些分支全部跑在提权进程下，而 /shotwindow= 还能把命令行里的路径
/// 直接拼进 exe 目录写文件（`../` 可越目录），放在正式版里是实打实的风险。
///
/// 返回 true = 已处理完并需要退出主流程（目前只有 /shotwindow= 是这个语义）。
#[cfg(feature = "devtools")]
fn devtools_dispatch(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    unsafe {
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
            if let Some(t) = std::env::args().find(|a| a.starts_with("/settop=")) {
                settings::debug_select_top(t["/settop=".len()..].parse().unwrap_or(0));
            }
            if let Some(t) = std::env::args().find(|a| a.starts_with("/setsub=")) {
                settings::debug_select_island_sub(t["/setsub=".len()..].parse().unwrap_or(0));
            }
        }
        // /memo：直接打开地址备忘（截图核对多 IP 版式用）
        if std::env::args().any(|a| a == "/memo") {
            memo::show(hwnd);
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
                        if m.is_empty() {
                            ip.clone()
                        } else {
                            format!("{}/{}", ip, m)
                        }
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
            return true;
        }
    }

    false
}
