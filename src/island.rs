//! 灵动岛：notchi 中文版源码（`vendor/notchi-zh`，MIT）直接作为库链接进
//! NetProfiles，在同一个进程的专用线程里运行完整灵动岛。
//!
//! 为什么不再单独拉起 notchi.exe：
//! - 独立 exe 会被 UAC 提权后的宿主以高完整性级别启动，WinRT / D2D /
//!   通知监听等组件在跨进程与高 IL 下不稳定，出现闪退；
//! - 同进程内嵌后窗口、Direct2D 渲染、媒体/通知/外设/番茄钟等服务 100%
//!   复用原版代码，但不再有第二进程、第二托盘图标、单实例互斥量与
//!   `--quit`/`--settings` 命令行通讯；
//! - 宿主 `panic = "unwind"`，灵动岛线程即使 panic 也只降级该线程，
//!   不会带崩 NetProfiles 主程序，并会通过日志留下现场。
//!
//! 开关持久化在 profiles.json 的 `island.enabled`（兼容旧键 noticard.enabled）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use notchi_app::Remote;

/// 灵动岛线程是否在跑（线程退出时置 false）
static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<bool>> = Mutex::new(None);
/// 串行化启停，防止设置页与启动流程同时操作
static LOCK: Mutex<()> = Mutex::new(());

/// 灵动岛设置寄宿在宿主主配置 `profiles.json` 的 `settings.rust.island`，
/// 因此这里返回的就是主配置文件路径（设置页「打开设置文件」直接打开它）。
pub fn notchi_settings_path() -> Option<std::path::PathBuf> {
    Some(notchi_app::config_doc::host_config_path())
}

/// 读取 notchi 原版完整设置（不裁剪字段）：设置页 8 个平铺子页直接按
/// 字段路径读写这份 JSON，这样新增字段不用再改 Rust 结构体。
pub fn cfg_json() -> serde_json::Value {
    notchi_app::config_doc::read_embedded(notchi_app::config_doc::KEY_ISLAND)
        .unwrap_or(serde_json::Value::Null)
}

/// 把设置页的补丁同步到同进程运行中的 notchi：
/// 优先走 WM_APP_NP_SETTINGS 即时生效并落盘；未运行时直接合并写 settings.json。
pub fn apply_patch(patch: &serde_json::Value) {
    if !patch.as_object().map_or(false, |o| !o.is_empty()) {
        return;
    }
    if !notchi_app::apply_settings(patch) {
        merge_settings_file(patch);
    }
}

/// 灵动岛未运行时，把补丁递归合并进 `profiles.json` 的 `settings.rust.island`（保留其余字段）
fn merge_settings_file(patch: &serde_json::Value) {
    use notchi_app::config_doc as cd;
    let _g = cd::lock();
    let mut doc = cd::read_doc();
    let mut cur = doc
        .get("settings")
        .and_then(|s| s.get(cd::NS_KEY))
        .and_then(|n| n.get(cd::KEY_ISLAND))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({ "settings_version": 6, "autostart": false, "autostart_asked": true, "language": "Zh", "language_chosen": true }));
    fn merge(dst: &mut serde_json::Value, src: &serde_json::Value) {
        match (dst.as_object_mut(), src.as_object()) {
            (Some(d), Some(s)) => {
                for (k, v) in s {
                    match (d.get_mut(k), v) {
                        (Some(dv), sv) if dv.is_object() && sv.is_object() => merge(dv, sv),
                        _ => { d.insert(k.clone(), v.clone()); }
                    }
                }
            }
            _ => *dst = src.clone(),
        }
    }
    merge(&mut cur, patch);
    if let Some(obj) = doc.as_object_mut() {
        let settings = obj.entry("settings").or_insert_with(|| serde_json::json!({}));
        let settings = settings.as_object_mut().unwrap();
        let ns = settings.entry(cd::NS_KEY).or_insert_with(|| serde_json::json!({}));
        let ns = ns.as_object_mut().unwrap();
        ns.insert(cd::KEY_ISLAND.into(), cur);
        let _ = cd::write_doc(&doc);
    }
}

/// 灵动岛开关（读 profiles.json；兼容旧键 noticard.enabled）
pub fn enabled() -> bool {
    let st = crate::store::Store::load();
    st.s_bool("island.enabled", st.s_bool("noticard.enabled", true))
}

/// 进程启动时调用：按配置在同进程启动 notchi 灵动岛线程。
pub fn init() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    reload_cfg();
}

/// 设置页保存后调用：开关变化时立即启动或退出灵动岛线程。
pub fn reload_cfg() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let on = enabled();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(on) {
        return;
    }
    if on {
        start();
    } else {
        stop();
    }
    *last = Some(on);
}

/// 在专用线程里启动完整 notchi 灵动岛（同一进程，无外部 exe）。
fn start() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    // 让灵动岛的设置按钮把请求发回 NetProfiles 主窗口，而不是弹 Notchi 独立设置窗
    let main_hwnd = crate::ui_main::main_hwnd() as isize;
    notchi_app::HOST_MAIN_HWND.store(main_hwnd, Ordering::SeqCst);
    disable_notchi_autostart();
    let spawned = std::thread::Builder::new()
        .name("notchi-island".into())
        .spawn(|| {
            let result = std::panic::catch_unwind(|| notchi_app::start_shared());
            match result {
                Ok(code) => write_log(&format!("灵动岛线程正常退出 code={code}")),
                Err(_) => write_log("灵动岛线程 panic，宿主 NetProfiles 继续运行"),
            }
            RUNNING.store(false, Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        RUNNING.store(false, Ordering::SeqCst);
        write_log(&format!("启动灵动岛线程失败：{e}"));
        return;
    }
    write_log("已在同进程启动内置灵动岛（notchi_app）");
}

/// 优雅退出灵动岛线程：向 notchi 的 helper 窗口发 Remote::Quit，
/// 让它正常保存设置/数据并走出消息循环（不硬杀线程）。
fn stop() {
    if !RUNNING.load(Ordering::SeqCst) {
        // 兜底：即使状态不同步，也把本进程可能残留的 helper 关掉
        let _ = notchi_app::signal_self(Remote::Quit);
        return;
    }
    if notchi_app::signal_self(Remote::Quit).is_some() {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !RUNNING.load(Ordering::SeqCst) {
                write_log("已退出内置灵动岛线程");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    write_log("灵动岛线程未在 3 秒内退出，保留其自行收尾");
}

/// 把 notchi 的 autostart 关掉：由 NetProfiles 统一按 island.enabled 拉起，
/// 防止它自己往 HKCU Run 里再写一条自启动。只改这一个字段，其余中文设置全保留。
fn disable_notchi_autostart() {
    use notchi_app::config_doc as cd;
    let _g = cd::lock();
    let mut doc = cd::read_doc();
    let Some(root) = doc.as_object_mut() else { return };
    let settings = root.entry("settings").or_insert_with(|| serde_json::json!({}));
    let Some(settings) = settings.as_object_mut() else { return };
    let ns = settings.entry(cd::NS_KEY).or_insert_with(|| serde_json::json!({}));
    let Some(ns) = ns.as_object_mut() else { return };
    let island = ns.entry(cd::KEY_ISLAND).or_insert_with(|| {
        // 首次运行：预置最小配置，避免弹"Start with Windows?"问询
        serde_json::json!({"settings_version":6,"autostart":false,"autostart_asked":true,"language":"Zh","language_chosen":true,"hide_fullscreen":true})
    });
    if let Some(obj) = island.as_object_mut() {
        if obj.get("autostart").and_then(|v| v.as_bool()) == Some(true) {
            obj.insert("autostart".into(), serde_json::Value::Bool(false));
            let _ = cd::write_doc(&doc);
        }
    }
}

fn write_log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::util::log_file("netprofiles-runtime.log"))
    {
        use std::io::Write;
        let _ = writeln!(f, "island: {}", msg);
    }
}
