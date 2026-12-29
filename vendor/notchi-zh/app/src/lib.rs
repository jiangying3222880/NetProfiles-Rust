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
mod paths;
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
