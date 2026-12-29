//! 灵动岛：直接运行内置的 notchi 中文版源码组件（`vendor/notchi-zh`，MIT）。
//!
//! 为什么用原版源码而不是自己画一颗胶囊：notchi 是一套完整的灵动岛应用
//! （专辑封面、歌词、进度条、播放控制、国产播放器适配、番茄钟、喝水提醒、
//! 剪贴板、文件架、通知中心监听、外设电量、全屏隐藏、中文设置页），
//! 118 个 .rs 文件、743 项测试。自绘胶囊只能复刻外观，复刻不了这些能力，
//! 所以按主人选定的方案把它作为 NetProfiles 的内置随行组件：
//!
//! * 源码归档在 `vendor/notchi-zh`（含 MIT LICENSE），编译产物随 NetProfiles
//!   部署到 `Notchi/notchi.exe`；
//! * 本模块只做生命周期控制：按 `island.enabled` 启停 notchi，提供打开
//!   notchi 原生中文设置页的入口；
//! * 启停走 notchi 自己的单实例命令（`--quit` / `--settings`），不硬杀进程，
//!   保证它的配置与缓存正常落盘；
//! * 关掉 notchi 的自启开关（改为由 NetProfiles 统一拉起），避免重复写
//!   HKCU Run 自启动。
//!
//! 开关持久化在 profiles.json 的 `island.enabled`（兼容旧键 noticard.enabled）。

use std::mem::zeroed;
use std::ptr::null;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateProcessW, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTF_USESHOWWINDOW,
    STARTUPINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// notchi 的单实例互斥量名（见 vendor/notchi-zh/app/src/main.rs:79）
const MUTEX_NAME: &str = "Local\\Notchi.Island";
/// 组件相对 NetProfiles.exe 的路径
const COMPONENT_DIR: &str = "Notchi";
const COMPONENT_EXE: &str = "notchi.exe";

static LAST: Mutex<Option<bool>> = Mutex::new(None);
/// 串行化启停，防止设置页与启动流程同时拉起
static LOCK: Mutex<()> = Mutex::new(());

/// 设置页回填用
pub struct IslandCfg {
    pub enabled: bool,
}

pub fn cfg_now() -> IslandCfg {
    IslandCfg { enabled: enabled() }
}

/// 灵动岛开关（读 profiles.json；兼容旧键 noticard.enabled）
pub fn enabled() -> bool {
    let st = crate::store::Store::load();
    st.s_bool("island.enabled", st.s_bool("noticard.enabled", true))
}

/// 进程启动时调用：按配置拉起内置 notchi。
pub fn init() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    reload_cfg();
}

/// 设置页保存后调用：开关变化时立即启动或退出 notchi。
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

/// 打开 notchi 自带的中文设置窗口（音乐/歌词/通知/番茄钟/外观等全部在这里）。
pub fn open_settings() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !running() {
        let mut st = crate::store::Store::load();
        st.s_set_bool("island.enabled", true);
        let _ = st.save();
        if let Ok(mut last) = LAST.lock() {
            *last = Some(true);
        }
        start();
    }
    let _ = run("--settings");
}

/// 组件 exe 路径（NetProfiles.exe 同目录的 Notchi/notchi.exe）
fn component_exe() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(dir.join(COMPONENT_DIR).join(COMPONENT_EXE))
}

/// 组件是否在跑（查单实例命名互斥量；CreateMutexW + ERROR_ALREADY_EXISTS
/// 不需要打开权限，跨权限级别也能准确判断）
fn running() -> bool {
    let name: Vec<u16> = w(MUTEX_NAME);
    unsafe {
        // Win32 铁律：CreateMutexW 成功时**不会**清零 LastError。
        // float::init 刚在线程里留下 183(ERROR_ALREADY_EXISTS)，不先清零会把
        // "首次创建成功"误判成"notchi 已在运行"，导致灵动岛永远不被拉起。
        SetLastError(0);
        let h: HANDLE = CreateMutexW(null(), 0, name.as_ptr());
        if h.is_null() {
            return false;
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        CloseHandle(h);
        exists
    }
}

/// 启动 notchi（无窗口句柄，静默后台）。
fn start() {
    if running() {
        return;
    }
    let Some(exe) = component_exe() else { return };
    if !exe.is_file() {
        write_log("notchi.exe 不存在，跳过灵动岛启动");
        return;
    }
    disable_notchi_autostart();
    match run("") {
        Ok(()) => write_log("已启动内置灵动岛组件 notchi.exe"),
        Err(e) => write_log(&format!("启动 notchi.exe 失败 GetLastError={}", e)),
    }
}

/// 通过 notchi 的 --quit 命令优雅退出（等最多 3 秒），不硬杀。
fn stop() {
    if !running() {
        return;
    }
    if run("--quit").is_ok() {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !running() {
                write_log("已退出内置灵动岛组件 notchi.exe");
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    write_log("notchi.exe 未在 3 秒内退出，保留其自行收尾");
}

/// 运行组件：`args` 为空 = 启动，支持 `--quit` / `--settings`。
fn run(args: &str) -> Result<(), u32> {
    let Some(exe) = component_exe() else { return Err(2) };
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut cmd: Vec<u16> = w("\"");
    cmd.extend(exe.to_string_lossy().encode_utf16());
    cmd.push('"' as u16);
    if !args.is_empty() {
        cmd.push(' ' as u16);
        cmd.extend(args.encode_utf16());
    }
    cmd.push(0);

    let dir_w: Vec<u16> = dir.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESHOWWINDOW;
    si.wShowWindow = SW_HIDE as u16;
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let ok = unsafe {
        // 同样先清零，失败时才能拿到本次 CreateProcessW 的真实错误码
        SetLastError(0);
        CreateProcessW(
            null(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            // 注意：CREATE_NO_WINDOW 与 DETACHED_PROCESS 互斥，同时传会返回
            // ERROR_INVALID_PARAMETER(87)，导致 CreateProcessW 直接失败。
            CREATE_NO_WINDOW,
            null(),
            dir_w.as_ptr(),
            &si,
            &mut pi,
        ) != 0
    };
    if ok {
        unsafe {
            let _ = CloseHandle(pi.hProcess);
            let _ = CloseHandle(pi.hThread);
        }
        Ok(())
    } else {
        Err(unsafe { GetLastError() })
    }
}

/// 把 notchi 的 autostart 关掉：由 NetProfiles 统一按 island.enabled 拉起，
/// 防止它自己往 HKCU Run 里再写一条自启动。只改这一个字段，其余中文设置全保留。
fn disable_notchi_autostart() {
    let Ok(appdata) = std::env::var("APPDATA") else { return };
    let file = std::path::PathBuf::from(appdata).join("Notchi").join("settings.json");
    let text = match std::fs::read_to_string(&file) {
        Ok(s) => s,
        Err(_) => {
            // 首次运行：预置最小配置，避免弹"Start with Windows?"问询
            let _ = std::fs::create_dir_all(file.parent().unwrap_or(std::path::Path::new(".")));
            let _ = std::fs::write(
                &file,
                r#"{"settings_version":6,"autostart":false,"autostart_asked":true,"language":"Zh","language_chosen":true,"hide_fullscreen":true}"#,
            );
            return;
        }
    };
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    if let Some(obj) = val.as_object_mut() {
        if obj.get("autostart").and_then(|v| v.as_bool()) == Some(true) {
            obj.insert("autostart".into(), serde_json::Value::Bool(false));
            if let Ok(pretty) = serde_json::to_string_pretty(&val) {
                let _ = std::fs::write(&file, pretty);
            }
        }
    }
}

fn write_log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("netprofiles-runtime.log")
    {
        use std::io::Write;
        let _ = writeln!(f, "island: {}", msg);
    }
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
