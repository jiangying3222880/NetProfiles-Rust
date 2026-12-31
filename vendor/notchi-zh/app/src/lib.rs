//! Notchi 作为库嵌入 NetProfiles 进程的入口。
//!
//! 原版 `main.rs` 以独立 exe 运行（自己的单实例互斥量、托盘图标、命令行
//! `--quit`/`--settings`、`std::process::exit`）。NetProfiles 把这里编译成
//! `notchi_app` 库，在同一进程的专用线程里调用 [`start_shared`]，从而：
//! - 100% 复用原版窗口、Direct2D 渲染、媒体/通知/外设/番茄钟等服务；
//! - 不再 `CreateProcessW` 拉起第二个 exe，避免跨进程完整性级别与闪退问题；
//! - 由 NetProfiles 的 `island.enabled` 统一控制启停，不显示第二个托盘图标。
#![allow(dead_code)] // 库模式：部分独立 exe 才用的入口函数不参与宿主构建

pub use notchi_core::addon::Remote;

#[macro_use]
mod plog;
mod activities;
pub mod addon;
pub mod app;
mod autostart;
mod clock;
mod commands;
pub mod config_doc;
mod dragdrop;
mod events;
mod gfx;
mod glass;
#[cfg(test)]
mod i18n_guard;
mod icons;
mod island;
mod language;
mod mascot;
mod pages;
pub mod paths;
mod saver;
pub mod services;
mod settings_window;
mod shell;
mod sim;
mod state;
mod tray;
mod ui;
mod window;
mod winfmt;

/// 是否由 NetProfiles 同进程承载（`app::try_add_tray` 据此跳过托盘图标）。
pub static SHARED_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 宿主 NetProfiles 主窗口 HWND（isize，由 `island::start` 在启动前写入）。
/// SHARED_MODE 下点击灵动岛的「设置」按钮时不再弹 Notchi 自己的设置窗口，
/// 而是向宿主发 [`WM_APP_NP_OPEN_SETTINGS`]，由宿主打开自己的设置页（灵动岛标签）。
pub static HOST_MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 灵动岛请求宿主打开 NetProfiles 设置页（PostMessage，无参数）。
pub const WM_APP_NP_OPEN_SETTINGS: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 50;

/// 向同进程运行中的灵动岛下发设置补丁（同步等待应用完成并落盘）。
/// 返回 false 表示灵动岛未运行或超时；调用方应回退为直接写 settings.json。
pub fn apply_settings(patch: &serde_json::Value) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG};
    unsafe {
        let Ok(hwnd) = FindWindowW(crate::window::HELPER_CLASS, PCWSTR::null()) else {
            return false;
        };
        // 只操作本进程的 helper 窗口，避免误伤同机上另一个 notchi 实例
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != std::process::id() {
            return false;
        }
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(
            hwnd,
            crate::events::WM_APP_NP_SETTINGS,
            WPARAM(0),
            LPARAM(patch as *const serde_json::Value as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut result),
        );
        ok.0 != 0 && result == 1
    }
}

/// 向本进程内的灵动岛发远程命令（Quit / Settings），带 PID 校验。
pub fn signal_self(remote: Remote) -> Option<bool> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG};
    unsafe {
        let hwnd = FindWindowW(crate::window::HELPER_CLASS, PCWSTR::null()).ok()?;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != std::process::id() {
            return None;
        }
        let version = notchi_core::addon::pack_version(env!("CARGO_PKG_VERSION"));
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(
            hwnd,
            crate::events::WM_APP_REMOTE,
            WPARAM(remote as usize),
            LPARAM(version as isize),
            SMTO_ABORTIFHUNG,
            2000,
            Some(&mut result),
        );
        (ok.0 != 0).then_some(result == 1)
    }
}

/// 在专用线程内启动完整 notchi 灵动岛；消息循环退出后返回。
/// 调用方应包一层 `catch_unwind`，避免工作线程 panic 影响宿主进程。
pub fn start_shared() -> i32 {
    use std::sync::atomic::Ordering;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

    SHARED_MODE.store(true, Ordering::Relaxed);
    let moved = paths::migrate_from_stabar();
    plog::init(paths::log_path());
    for m in &moved {
        pinfo!("rename: {m}");
    }
    pinfo!("Notchi {} starting (shared in NetProfiles)", env!("CARGO_PKG_VERSION"));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    if let Err(e) = unsafe { OleInitialize(None) } {
        perror!("OleInitialize failed: {e}");
        return 2;
    }
    let code = app::main_entry();
    unsafe { OleUninitialize() };
    pinfo!("Notchi exiting with code {code}");
    code
}
