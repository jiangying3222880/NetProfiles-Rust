//! 全局高 DPI 缩放层。
//!
//! `app.manifest` 声明了 PerMonitorV2：Windows 不再替程序做整体位图放大，
//! 所有 GDI 坐标与字体都必须由程序自己按显示器 DPI 缩放。主窗口、设置窗口
//! 和工具窗口的布局全部以 96 DPI（100%）为设计基准，经本模块统一换算。
//!
//! 例外：`float.rs`（任务栏数据条）用 `GetDpiForWindow` 独立缩放，
//! 不调用本模块，避免二次缩放；`traytip.rs` 走本模块以跟随用户「界面缩放」。
//!
//! 控件创建时通过 [`register`] 登记 96 基准矩形；显示器缩放变化
//! （`WM_DPICHANGED`）时先 [`set`] 新 DPI，再 [`relayout`] 即可把所有子控件
//! 一次性搬到正确位置与大小。

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, IsWindow, SetWindowPos, GA_ROOT, SWP_NOACTIVATE, SWP_NOZORDER};

#[link(name = "user32")]
extern "system" {
    fn GetDpiForWindow(hwnd: HWND) -> u32;
    fn GetDpiForSystem() -> u32;
}

/// 当前全局 DPI（96 = 100%，168 = 175%，192 = 200%）
static DPI: AtomicU32 = AtomicU32::new(96);

/// 已登记控件的 96 基准坐标：(HWND, x, y, width, height, 专用DPI>0 或 0=跟随全局)
static LAYOUTS: Mutex<Vec<(isize, i32, i32, i32, i32, u32)>> = Mutex::new(Vec::new());

/// 开发期用 NP_DPI=168 模拟 175% 缩放，便于在 100% 屏上核对高分屏布局
#[cfg(feature = "devtools")]
fn dev_override() -> Option<u32> {
    std::env::var("NP_DPI").ok().and_then(|v| v.parse::<u32>().ok()).filter(|&d| d >= 96)
}
#[cfg(not(feature = "devtools"))]
fn dev_override() -> Option<u32> {
    None
}

/// 系统 DPI（开发期受 NP_DPI 覆盖）
pub fn system_dpi() -> u32 {
    if let Some(d) = dev_override() {
        return d;
    }
    unsafe { GetDpiForSystem() }.max(96)
}

/// 读取用户在「常规 → 界面缩放」中的选择：auto = 跟随系统，其余为百分比
pub fn scale_from_store(system: u32) -> u32 {
    let st = crate::store::Store::load_from(crate::store::Store::resolve_data_file());
    let v = st.s_str("settings.displayScale", "auto");
    if let Ok(pct) = v.trim().trim_end_matches('%').parse::<u32>() {
        if (50..=400).contains(&pct) {
            return ((pct * 96 + 50) / 100).max(96);
        }
    }
    system
}

/// 程序启动时取系统 DPI 并叠加用户缩放选择（窗口尚未创建时）
pub fn init_system() {
    set(scale_from_store(system_dpi()));
}

/// 从窗口读取实际 DPI 并更新全局基准；取不到时保持原值
pub fn sync_from_window(hwnd: HWND) {
    if let Some(d) = dev_override() {
        set(d);
        return;
    }
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d >= 96 {
        set(scale_from_store(d));
    }
}

/// 更新归属于 root 窗口的所有已登记控件的专用 DPI（设置窗工作区自适应用）
pub fn set_dpi_for_root(root: HWND, dpi: u32) {
    if let Ok(mut list) = LAYOUTS.lock() {
        for e in list.iter_mut() {
            if unsafe { GetAncestor(e.0 as HWND, GA_ROOT) } == root {
                e.5 = dpi;
            }
        }
    }
}

pub fn set(dpi: u32) {
    DPI.store(dpi.clamp(96, 480), Ordering::Relaxed);
}

pub fn current() -> u32 {
    DPI.load(Ordering::Relaxed)
}

/// 96 基准像素 → 指定 DPI 像素（四舍五入，保持正负号）
pub fn scale_with(px: i32, dpi: u32) -> i32 {
    if px == 0 {
        return 0;
    }
    let d = dpi as i64;
    let v = px as i64;
    if v >= 0 {
        ((v * d + 48) / 96) as i32
    } else {
        -(((-v) * d + 48) / 96) as i32
    }
}

/// 96 基准像素 → 当前 DPI 像素（四舍五入，保持正负号）
pub fn s(px: i32) -> i32 {
    scale_with(px, current())
}

/// 登记控件的设计基准矩形（96 DPI 像素，跟随全局 DPI）
pub fn register(hwnd: HWND, x: i32, y: i32, wd: i32, ht: i32) {
    register_with_dpi(hwnd, x, y, wd, ht, 0);
}

/// 登记控件并指定专用 DPI（0 = 跟随全局；设置窗受工作区高度限制时使用）
pub fn register_with_dpi(hwnd: HWND, x: i32, y: i32, wd: i32, ht: i32, dpi: u32) {
    if hwnd.is_null() {
        return;
    }
    let key = hwnd as isize;
    let Ok(mut list) = LAYOUTS.lock() else { return };
    list.retain(|e| e.0 != key);
    list.push((key, x, y, wd, ht, dpi));
}

/// 控件销毁时移除登记（HWND 复用时避免旧坐标串台）
pub fn unregister(hwnd: HWND) {
    let key = hwnd as isize;
    if let Ok(mut list) = LAYOUTS.lock() {
        list.retain(|e| e.0 != key);
    }
}

/// 清空登记（主窗口重建时）
pub fn clear() {
    if let Ok(mut list) = LAYOUTS.lock() {
        list.clear();
    }
}

/// 按当前全局 DPI 重排所有已登记控件（调用前应先 [`set`] 新 DPI）
pub fn relayout() {
    let Ok(list) = LAYOUTS.lock() else { return };
    for &(key, x, y, wd, ht, dpi) in list.iter() {
        let h = key as HWND;
        if unsafe { IsWindow(h) } == 0 {
            continue;
        }
        let d = if dpi == 0 { current() } else { dpi };
        unsafe {
            SetWindowPos(
                h,
                std::ptr::null_mut(),
                scale_with(x, d),
                scale_with(y, d),
                scale_with(wd, d),
                scale_with(ht, d),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}
