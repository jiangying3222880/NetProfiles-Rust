//! TrafficMonitor 式任务栏数据条：嵌进任务栏，显示网速/CPU/内存/GPU/磁盘/电池。
//! 只放系统指标——音乐与通知属于灵动岛（island.rs），不在这里出现。
//!
//! 实现（照抄 TrafficMonitor 的成熟路线）：顶层窗口创建后 `SetParent` 进
//! `Shell_TrayWnd`，时钟/托盘区左缘定位，每秒刷新数据与位置；explorer 重启后经
//! "TaskbarCreated" 广播重新挂靠。SetParent 失败的受限环境退化为贴任务栏
//! 上方的顶层窗口，功能不受影响。
//!
//! 交互：滚轮 = 音量 ±，中键 = 静音，右键 = 隐藏并记住（设置里可再打开）。
//! 全屏应用（看视频/游戏）时自动隐藏。
//!
//! 显示项/布局/字号配置在 profiles.json 的 float.* 键（设置窗口的「任务栏数据条」页写）。

use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GetDC, GetTextExtentPoint32W, InvalidateRect,
    MapWindowPoints, RedrawWindow, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ValidateRect,
    CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS,
    RDW_INVALIDATE, RDW_UPDATENOW, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::perf;
use crate::volume;

/// 每秒刷新定时器（按窗口隔离，与其他窗口的定时器 ID 互不冲突）
const TIMER_REFRESH: usize = 1;
/// 贴托盘左边缘的间隙（TrafficMonitor 的 "+2" 同款）
const GAP: i32 = 2;

static mut HWND: Option<HWND> = None;
static mut FONT: isize = 0;
static mut FONT_DPI: u32 = 0;
/// "TaskbarCreated" 注册消息号（>0xC000），explorer 重启广播；0 = 尚未注册
static mut MSG_TASKBAR_CREATED: u32 = 0;
/// 字号基准（96 DPI 像素）：绘制线程读，设置界面写
static CFG_FONT: AtomicI32 = AtomicI32::new(13);
/// 悬浮窗开关缓存：绘制/定时器路径只读它，绝不读盘
static ENABLED: AtomicBool = AtomicBool::new(true);
/// 独立悬浮窗是否已被用户拖动过（拖动后不再每秒复位到默认角）
static DRAGGED: AtomicBool = AtomicBool::new(false);
/// 任务栏内嵌是否成功（提权进程对 explorer 可能 SetParent 失败，失败时退化为顶层窗）
static EMBEDDED: AtomicBool = AtomicBool::new(false);
/// 拖动起点：(鼠标屏幕 x, y, 窗口 left, top)
static mut DRAG: Option<(i32, i32, i32, i32)> = None;

/// windows-sys 0.59 没有导出 RGB 宏（traytip.rs 同款）
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// 透明背景色键（COLORREF）：极冷门组合，不会与任何文字颜色冲突。
/// 透明模式下用这个颜色填背景，再由 SetLayeredWindowAttributes(LWA_COLORKEY) 抠掉。
const COLOR_KEY: u32 = rgb(1, 2, 3);

/// 自定义文字颜色槽：0 标签(CPU/GPU/内存/磁盘…) / 1 数值 / 2 上传↑ / 3 下载↓。
/// None = 跟随配色方案；存 profiles.json 的 `float.color.*`，格式 "#RRGGBB"。
pub type Colors = [Option<u32>; 4];
pub const COLOR_KEYS: [&str; 4] = [
    "float.color.label",
    "float.color.value",
    "float.color.up",
    "float.color.down",
];

/// "#RRGGBB" → COLORREF(0x00BBGGRR)；空串或非法值 = None（跟随配色）
fn parse_color(s: &str) -> Option<u32> {
    let t = s.trim().trim_start_matches('#');
    if t.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(t, 16).ok()?;
    Some(((v >> 16) & 0xFF) | (((v >> 8) & 0xFF) << 8) | ((v & 0xFF) << 16))
}

/// COLORREF(0x00BBGGRR) → "#RRGGBB"
pub fn color_hex(v: u32) -> String {
    format!("#{:02X}{:02X}{:02X}", v & 0xFF, (v >> 8) & 0xFF, (v >> 16) & 0xFF)
}

/// 按配置开/关色键透明（Win8+ 支持子窗口 WS_EX_LAYERED）
unsafe fn apply_transparency(h: HWND, on: bool) {
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    let new_ex = if on { ex | WS_EX_LAYERED } else { ex & !WS_EX_LAYERED };
    if new_ex != ex {
        SetWindowLongW(h, GWL_EXSTYLE, new_ex as i32);
    }
    if on {
        SetLayeredWindowAttributes(h, COLOR_KEY, 0, LWA_COLORKEY);
    }
}

#[link(name = "user32")]
extern "system" {
    fn GetDpiForWindow(hwnd: HWND) -> u32;
}

/// 窗口所在显示器的 DPI；取不到退回 96（=100%）
unsafe fn dpi(hwnd: HWND) -> u32 {
    let d = GetDpiForWindow(hwnd);
    if d == 0 { 96 } else { d }
}

/// 按 DPI 把 96 基准像素缩放到当前显示器（traytip.rs 同款）
unsafe fn scale_for(hwnd: HWND, px: i32) -> i32 {
    (px * dpi(hwnd) as i32 + 48) / 96
}

// ---------- 显示项配置 ----------

/// 数据条的显示配置（profiles.json 的 float.* 键）。
#[derive(Clone, Copy)]
struct Cfg {
    /// 形态：0=任务栏内嵌，1=独立悬浮窗（可拖动）
    mode: i32,
    /// 配色：0=深色，1=浅色，2=蓝色
    palette: i32,
    /// 左键动作：0=无，1=网络详情，2=历史流量，3=设置
    left_action: i32,
    /// 双行显示：任务栏高度不够两行时自动降级单行
    double: bool,
    /// 双行布局：0 = 网速行/系统指标行；1 = 上传·内存·磁盘 / 下载·CPU·GPU
    double_layout: i32,
    show_net: bool,
    show_cpu: bool,
    show_mem: bool,
    show_gpu: bool,
    show_disk: bool,
    show_battery: bool,
    /// 透明背景：只显示文字，背景透出任务栏（TrafficMonitor 同款色键透明）
    transparent: bool,
    /// 字号基准（96 DPI 像素，默认 13）
    font_px: i32,
    /// 自定义文字颜色（None = 跟随配色方案）
    colors: Colors,
}

impl Cfg {
    fn load() -> Self {
        let st = crate::store::Store::load();
        Self {
            mode: st.s_int("float.mode", 0).clamp(0, 1) as i32,
            palette: st.s_int("float.palette", 0).clamp(0, 2) as i32,
            left_action: st.s_int("float.action.left", 1).clamp(0, 3) as i32,
            double: st.s_bool("float.double", false),
            double_layout: st.s_int("float.double.layout", 0).clamp(0, 1) as i32,
            show_net: st.s_bool("float.show.net", true),
            show_cpu: st.s_bool("float.show.cpu", true),
            show_mem: st.s_bool("float.show.mem", true),
            show_gpu: st.s_bool("float.show.gpu", true),
            show_disk: st.s_bool("float.show.disk", true),
            show_battery: st.s_bool("float.show.battery", false),
            transparent: st.s_bool("float.transparent", false),
            font_px: st.s_int("float.font", 13).clamp(10, 20) as i32,
            colors: [
                parse_color(&st.s_str(COLOR_KEYS[0], "")),
                parse_color(&st.s_str(COLOR_KEYS[1], "")),
                parse_color(&st.s_str(COLOR_KEYS[2], "")),
                parse_color(&st.s_str(COLOR_KEYS[3], "")),
            ],
        }
    }
    /// 第一行（网速）有没有东西。
    fn net_on(&self) -> bool {
        self.show_net
    }
    /// 第二行（其余系统指标）有没有东西。
    fn metrics_on(&self) -> bool {
        self.show_cpu || self.show_mem || self.show_gpu || self.show_disk || self.show_battery
    }
    /// 当前布局下第一行有没有内容
    fn first_on(&self) -> bool {
        match self.double_layout {
            1 => self.show_net || self.show_mem || self.show_disk,
            _ => self.net_on(),
        }
    }
    /// 当前布局下第二行有没有内容
    fn second_on(&self) -> bool {
        match self.double_layout {
            1 => self.show_net || self.show_cpu || self.show_gpu || self.show_battery,
            _ => self.metrics_on(),
        }
    }
}

/// 配置缓存。绘制/定时器路径每秒要读 6 次以上配置，原先每次都走
/// `Store::load()`（读盘 + 解析 JSON + 损坏时弹 MessageBox），实测部署版
/// 每秒往日志刷 13 行"加载配置"。现在整个进程只在启动和保存设置时读盘。
static CFG_CACHE: OnceLock<Mutex<Cfg>> = OnceLock::new();

/// 读缓存配置（绘制/定时器路径用；绝不碰磁盘）。
fn cfg_cached() -> Cfg {
    let m = CFG_CACHE.get_or_init(|| Mutex::new(Cfg::load()));
    m.lock().map(|g| *g).unwrap_or_else(|e| *e.into_inner())
}

/// 重新读盘刷新缓存 + 回填字号/开关（启动时、设置对话框保存后各调一次）。
///
/// 开关必须在这里同步：设置页把 `float.enabled` 写盘后调用 `reload_cfg()` + `apply()`，
/// 但 `enabled()` 读的是 ENABLED 原子缓存。旧版只在 init/set_enabled 里更新它，
/// 于是"启用任务栏数据条"勾上保存后，配置明明是 true，窗口却不出现、重开设置
/// 又显示未勾选 —— 看上去就是"启用不了"。
pub fn reload_cfg() {
    let fresh = Cfg::load();
    ENABLED.store(store_enabled(), Ordering::Relaxed);
    let old_mode = cfg_cached().mode;
    CFG_FONT.store(fresh.font_px, Ordering::Relaxed);
    let m = CFG_CACHE.get_or_init(|| Mutex::new(fresh));
    if let Ok(mut g) = m.lock() {
        *g = fresh;
    }
    // 颜色/显示项改了要立刻重绘，别等下一次 1 秒定时器
    unsafe {
        if let Some(hh) = *std::ptr::addr_of!(HWND) {
            if !hh.is_null() {
                RedrawWindow(hh, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
            }
        }
    }
    // 形态变了：重建窗口（任务栏子窗口 ↔ 顶层悬浮窗的样式不同）
    if old_mode != fresh.mode {
        DRAGGED.store(false, Ordering::Relaxed);
        unsafe {
            if let Some(h) = *std::ptr::addr_of!(HWND) {
                if !h.is_null() {
                    DestroyWindow(h);
                }
            }
            HWND = None;
            if enabled() {
                show_window();
            }
        }
    }
}

/// 读盘取开关（只在 init / set_enabled 里用）。
fn store_enabled() -> bool {
    crate::store::Store::load().s_bool("float.enabled", true)
}

/// 设置对话框读当前配置用（float.rs 的 Cfg 对外快照）。
pub struct FloatCfgPub {
    pub mode: i32,
    pub palette: i32,
    pub left_action: i32,
    pub double: bool,
    pub double_layout: i32,
    pub show_net: bool,
    pub show_cpu: bool,
    pub show_mem: bool,
    pub show_gpu: bool,
    pub show_disk: bool,
    pub show_battery: bool,
    pub transparent: bool,
    pub font_px: i32,
    /// 自定义文字颜色（None = 跟随配色方案）
    pub colors: Colors,
}

/// 读当前悬浮条配置（设置界面回填用）。
pub fn cfg_now() -> FloatCfgPub {
    let c = cfg_cached();
    FloatCfgPub {
        mode: c.mode,
        palette: c.palette,
        left_action: c.left_action,
        double: c.double,
        double_layout: c.double_layout,
        show_net: c.show_net,
        show_cpu: c.show_cpu,
        show_mem: c.show_mem,
        show_gpu: c.show_gpu,
        show_disk: c.show_disk,
        show_battery: c.show_battery,
        transparent: c.transparent,
        font_px: c.font_px,
        colors: c.colors,
    }
}

// ---------- 开关（持久化走 profiles.json） ----------

/// 悬浮窗开关（读缓存，默认开）
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 显示/隐藏悬浮窗并持久化。重复调用同一状态是安全的（幂等）。
pub fn set_enabled(on: bool) {
    unsafe {
        let mut st = crate::store::Store::load();
        st.s_set_bool("float.enabled", on);
        let _ = st.save();
        ENABLED.store(on, Ordering::Relaxed);
        if on {
            show_window();
        } else if let Some(h) = *std::ptr::addr_of!(HWND) {
            KillTimer(h, TIMER_REFRESH);
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// 按当前缓存开关同步窗口显隐（设置页保存后调用）。
pub fn apply() {
    unsafe {
        if enabled() {
            show_window();
        } else if let Some(h) = *std::ptr::addr_of!(HWND) {
            KillTimer(h, TIMER_REFRESH);
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// 启动入口：开采集线程 + 按设置决定是否嵌进任务栏。在 ui_main::create() 之后调用
/// （此刻 Store 已可用，窗口已建立，托盘也已就位）。
pub fn init() {
    perf::spawn();
    // 整个进程只读这一次盘：填配置缓存 + 回填字号 + 回填开关（reload_cfg 内部完成）。
    // 之后绘制/定时器路径一律走缓存。
    reload_cfg();
    let c = cfg_cached();
    float_log(&format!(
        "init: enabled={} mode={} double={} font={}",
        enabled(), c.mode, c.double, c.font_px
    ));
    if enabled() {
        unsafe { show_window() };
    }
}

/// 启动诊断日志（只写少量关键节点，不随刷新刷屏）
fn float_log(msg: &str) {
    use std::io::Write;
    let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("netprofiles-runtime.log")))
    else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "float: {}", msg);
    }
}

// ---------- 窗口生命周期 ----------

unsafe fn show_window() {
    build_window();
    let h = match *std::ptr::addr_of!(HWND) {
        Some(x) if !x.is_null() => x,
        _ => return,
    };
    embed_and_place(h);
    ShowWindow(h, SW_SHOWNOACTIVATE);
    SetTimer(h, TIMER_REFRESH, 1000, None);
    InvalidateRect(h, null(), 0);
}

unsafe fn build_window() {
    if (*std::ptr::addr_of!(HWND)).is_some() {
        return;
    }
    // explorer 重启后的重挂靠要用到这个消息号，注册一次存全局
    let name = w("TaskbarCreated");
    MSG_TASKBAR_CREATED = RegisterWindowMessageW(name.as_ptr());
    let hinst = GetModuleHandleW(null());
    let class = w("NPFloatWnd");
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.lpszClassName = class.as_ptr();
    let atom = RegisterClassW(&wc);
    // 先按顶层窗口创建（TrafficMonitor 同款：创建后再 SetParent 进任务栏）
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class.as_ptr(),
        w("").as_ptr(),
        WS_POPUP,
        0,
        0,
        10,
        10,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    float_log(&format!(
        "build_window: RegisterClass={} CreateWindowEx={:?} err={}",
        atom, hwnd, GetLastError()
    ));
    HWND = Some(hwnd);
}

/// 挂进任务栏并摆到时钟/托盘区左边。
/// **铁律**：只有 GetParent(h) == tray 才能把样式改成 WS_CHILD；
/// 否则无父的 WS_CHILD 窗口会被 Windows 彻底隐藏（EnumWindows 都找不到），
/// 这是提权进程 SetParent 失败时"数据条凭空消失"的根因。
/// 失败时保持顶层置顶窗，视觉上贴在任务栏上方，功能不受影响。
unsafe fn embed_and_place(h: HWND) {
    if cfg_cached().mode == 1 {
        EMBEDDED.store(false, Ordering::Relaxed);
        SetParent(h, null_mut());
        SetWindowLongW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as i32);
        SetWindowLongW(h, GWL_EXSTYLE, (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE) as i32);
    } else {
        let tray = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
        let ok = if !tray.is_null() {
            SetParent(h, tray);
            let err = GetLastError();
            // 跨进程（提权 NetProfiles → 普通权限 explorer）时 GetParent 会返回 NULL，
            // 必须用 GetAncestor(GA_PARENT) 才能拿到真实父窗口。
            let ancestor = GetAncestor(h, GA_PARENT);
            let embedded = ancestor == tray;
            if embedded {
                SetWindowLongW(h, GWL_STYLE, (WS_CHILD | WS_VISIBLE) as i32);
            } else {
                SetWindowLongW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE) as i32);
                SetWindowLongW(h, GWL_EXSTYLE, (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE) as i32);
            }
            float_log(&format!(
                "embed: SetParent embedded={} err={} GetParent={:?} GetAncestor={:?}",
                embedded, err, GetParent(h), ancestor
            ));
            embedded
        } else {
            float_log("embed: Shell_TrayWnd 未找到");
            false
        };
        EMBEDDED.store(ok, Ordering::Relaxed);
    }
    apply_transparency(h, cfg_cached().transparent);
    place(h);
}

/// 摆位：按形态走任务栏内嵌定位或独立悬浮窗定位。
unsafe fn place(h: HWND) {
    if cfg_cached().mode == 1 {
        let wd = measure_window_width(h);
        let (ht, _) = window_height(h);
        let mut wa: RECT = zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut c_void, 0) == 0 {
            wa = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
        }
        // 默认贴主屏工作区右上角；用户拖动后不再强行复位（DRAGGED 标记）
        if !DRAGGED.load(Ordering::Relaxed) {
            MoveWindow(h, wa.right - wd - 16, wa.bottom - ht - 16, wd, ht, 0);
        } else {
            let mut rc: RECT = zeroed();
            GetWindowRect(h, &mut rc);
            MoveWindow(h, rc.left, rc.top, wd, ht, 0);
        }
        return;
    }
    place_taskbar(h);
}

/// 任务栏内嵌摆位：时钟（Win11）/托盘区（Win10）左边 - 窗宽，垂直居中任务栏。
/// 子窗口坐标是任务栏客户区坐标，MoveWindow 相对父窗口客户区。
/// 都找不到就贴主屏右边缘（注意 Win11 的 Shell_TrayWnd 客户区宽 = 整个虚拟屏宽，
/// 拿 cr.right 当任务栏宽会把条子算到主屏外）。
unsafe fn place_taskbar(h: HWND) {
    let wd = measure_window_width(h);
    let (ht, _) = window_height(h);
    let tray = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
    if tray.is_null() {
        return;
    }
    let mut cr: RECT = zeroed();
    GetClientRect(tray, &mut cr);
    let embedded = EMBEDDED.load(Ordering::Relaxed);
    // 锚点：Win10/11 都有 TrayNotifyWnd，其内部有 TrayClockWClass
    let hnotify = FindWindowExW(tray, null_mut(), w("TrayNotifyWnd").as_ptr(), null());
    let hclock = FindWindowExW(tray, null_mut(), w("TrayClockWClass").as_ptr(), null());
    let (mut x, y) = if embedded {
        // 兜底：主屏宽度（多屏时虚拟屏 > 主屏，不能用 cr.right）
        let mut x = GetSystemMetrics(SM_CXSCREEN) - wd - scale_for(h, 4);
        let anchor = if !hnotify.is_null() {
            hnotify
        } else if !hclock.is_null() {
            hclock
        } else {
            null_mut()
        };
        if !anchor.is_null() {
            // (0,0) 从锚点客户区映射到 tray 客户区 = 它左上角在任务栏客户区的位置
            let mut pt = POINT { x: 0, y: 0 };
            MapWindowPoints(anchor, tray, &mut pt, 1);
            x = pt.x - wd - GAP;
        }
        (x, (cr.bottom - ht) / 2)
    } else {
        // 顶层模式：全部用屏幕坐标，贴在任务栏上沿、锚点左边
        let mut x = GetSystemMetrics(SM_CXSCREEN) - wd - scale_for(h, 4);
        let anchor = if !hnotify.is_null() {
            hnotify
        } else if !hclock.is_null() {
            hclock
        } else {
            null_mut()
        };
        if !anchor.is_null() {
            let mut ar: RECT = zeroed();
            GetWindowRect(anchor, &mut ar);
            x = ar.left - wd - GAP;
        }
        let mut tr: RECT = zeroed();
        GetWindowRect(tray, &mut tr);
        (x, tr.top - ht)
    };
    if x < 0 { x = 0; }
    MoveWindow(h, x, y, wd, ht, 0);
    static LOG_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !LOG_ONCE.swap(true, Ordering::Relaxed) {
        float_log(&format!("place: embedded={} x={} y={} wd={} ht={} tray_cr={}", embedded, x, y, wd, ht, cr.bottom));
    }
}

/// 窗口高度：单行 = 任务栏高；双行 = 任务栏够高（按字号动态判定）才生效，否则降级单行。
unsafe fn window_height(h: HWND) -> (i32, bool) {
    let cfg = cfg_cached();
    if cfg.mode == 1 {
        let row = scale_for(h, cfg.font_px + 8);
        return if cfg.double && cfg.first_on() && cfg.second_on() {
            (row * 2, true)
        } else {
            (row, false)
        };
    }
    let tray = FindWindowW(w("Shell_TrayWnd").as_ptr(), null());
    let bar_h = if !tray.is_null() {
        let mut cr: RECT = zeroed();
        GetClientRect(tray, &mut cr);
        cr.bottom
    } else {
        scale_for(h, 44)
    };
    let want_double = cfg.double && cfg.first_on() && cfg.second_on();
    // 两行各自要容下"字号 + 少量上下留白"。默认 13px 字号 → 单行 17px →
    // 34px 即可，40px 的默认任务栏够用；之前按 +6 算（38px）在高 DPI 缩放后
    // 会超过任务栏高度而降级单行，用户勾了双行却看不到两行。
    let row_need = scale_for(h, cfg.font_px + 4);
    if want_double && bar_h >= row_need * 2 {
        (bar_h - 2, true)
    } else {
        ((bar_h - 2).max(scale_for(h, 22)), false)
    }
}

/// 每段数值的固定模板宽度：单行/非固定列模式也按模板分配槽位，
/// 宽度只由标签 + 模板决定，不随实时数字位数变化，避免窗口宽度抖动与重影。
fn val_template(label: &str) -> &'static str {
    match label {
        "↑" | "↓" => "999.99 GB/s",
        _ => "100%",
    }
}

/// 内容宽度：按标签 + 数值模板 + 间距计算，与实时数值位数无关
unsafe fn measure_window_width(h: HWND) -> i32 {
    let s = perf::latest();
    let cfg = cfg_cached();
    let (_, double) = window_height(h);
    let mem_dc = CreateCompatibleDC(null_mut());
    let old = SelectObject(mem_dc, font(h) as _);
    // 必须与 paint() 的 pad 一致（6），否则列布局下测量从 12 起、绘制从 6 起，
    // 两行列起点会整体偏移 6px，右侧留白也对不上。
    let pad = scale_for(h, 6);
    let gap = scale_for(h, 12);
    let (row1, row2) = row_segments(&s, &cfg);
    // 布局 1 走固定列规整：宽度只由标签 + 数值模板决定，与实时数值位数无关，
    // 窗口宽度不再随网速跳动（数据条右缘锚定，宽度一变左缘就跟著抖）。
    let w = if let Some(cl) = column_layout(mem_dc, pad, gap, double, &cfg, &row1, &row2) {
        cl.total
    } else {
        let mut w1 = pad;
        for (label, _) in &row1 {
            w1 += measure_dc(mem_dc, label) + measure_dc(mem_dc, val_template(label)) + gap;
        }
        let mut w2 = pad;
        for (label, _) in &row2 {
            w2 += measure_dc(mem_dc, label) + measure_dc(mem_dc, val_template(label)) + gap;
        }
        // 双行：两行各自独立，取较宽者；单行：两段接在同一行尾部，宽度必须相加。
        // 都按固定模板算，宽度恒定；"画什么就量什么"保证内容不被右缘裁掉。
        if double { w1.max(w2) } else { w1 + (w2 - pad) }
    };
    SelectObject(mem_dc, old);
    DeleteDC(mem_dc);
    w
}

// ---------- 数据分段 ----------

/// 第一行：网速（↑ 上传 / ↓ 下载）。
fn net_segments(s: &perf::Snapshot, cfg: &Cfg) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if cfg.show_net {
        v.push(("↑".to_string(), perf::Snapshot::speed(s.tx_bps)));
        v.push(("↓".to_string(), perf::Snapshot::speed(s.rx_bps)));
    }
    v
}

/// 第二行：其余系统指标（CPU / 内存 / GPU / 磁盘 / 电池）。
/// 音乐与通知属于灵动岛，不在这里出现。
fn metric_segments(s: &perf::Snapshot, cfg: &Cfg) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if cfg.show_cpu {
        v.push(("CPU".to_string(), perf::Snapshot::pct(s.cpu)));
    }
    if cfg.show_mem {
        v.push(("内存".to_string(), perf::Snapshot::pct(s.mem)));
    }
    if cfg.show_gpu {
        v.push(("GPU".to_string(), perf::Snapshot::pct(s.gpu)));
    }
    if cfg.show_disk {
        v.push(("磁盘".to_string(), perf::Snapshot::pct(s.disk)));
    }
    if cfg.show_battery {
        if let Some(p) = s.battery {
            let label = if s.charging { "⚡" } else { "🔋" };
            v.push((label.to_string(), format!("{}%", p)));
        }
    }
    v
}

/// 按布局生成两行内容；单行模式下两段会接在同一行。
/// 布局 0（默认）：第一行网速 ↑↓，第二行系统指标。
/// 布局 1（用户指定）：第一行 上传·内存·磁盘，第二行 下载·CPU·GPU。
/// 各显示项的开关仍然生效；电池（若开启）归到第二行。
fn row_segments(s: &perf::Snapshot, cfg: &Cfg) -> (Vec<(String, String)>, Vec<(String, String)>) {
    if cfg.double_layout != 1 {
        return (net_segments(s, cfg), metric_segments(s, cfg));
    }
    let mut a = Vec::new();
    let mut b = Vec::new();
    if cfg.show_net {
        a.push(("↑".to_string(), perf::Snapshot::speed(s.tx_bps)));
        b.push(("↓".to_string(), perf::Snapshot::speed(s.rx_bps)));
    }
    if cfg.show_mem {
        a.push(("内存".to_string(), perf::Snapshot::pct(s.mem)));
    }
    if cfg.show_disk {
        a.push(("磁盘".to_string(), perf::Snapshot::pct(s.disk)));
    }
    if cfg.show_cpu {
        b.push(("CPU".to_string(), perf::Snapshot::pct(s.cpu)));
    }
    if cfg.show_gpu {
        b.push(("GPU".to_string(), perf::Snapshot::pct(s.gpu)));
    }
    if cfg.show_battery {
        if let Some(p) = s.battery {
            let label = if s.charging { "⚡" } else { "🔋" };
            b.push((label.to_string(), format!("{}%", p)));
        }
    }
    (a, b)
}

/// 布局 1 的固定列规整（测量与绘制共用，保证"画什么就量什么"）。
/// 每列 = 标签最大宽 + 数值模板宽 + gap；模板宽度是常量，
/// 因此实时数值变成 1 位或 4 位都不会改变列起点，也不会改变窗口宽度。
/// 布局 0 用 None 走原来的顺序拼接（两行内容组不同，无需对齐）。
struct ColumnLayout {
    /// 每列标签起点
    col_x: Vec<i32>,
    /// 每列数值起点（标签起点 + 该列标签最大宽）
    val_x: Vec<i32>,
    /// 总宽
    total: i32,
}

unsafe fn column_layout(
    dc: HDC,
    pad: i32,
    gap: i32,
    double: bool,
    cfg: &Cfg,
    row1: &[(String, String)],
    row2: &[(String, String)],
) -> Option<ColumnLayout> {
    if cfg.double_layout != 1 || !double {
        return None;
    }
    // 覆盖 speed() 的全部输出形态：999 B/s / 999.9 KB/s / 999.9 MB/s / 999.99 GB/s
    const NET_TMPL: &str = "999.99 GB/s";
    const PCT_TMPL: &str = "100%";
    let n = row1.len().max(row2.len());
    let mut cl = ColumnLayout { col_x: Vec::with_capacity(n), val_x: Vec::with_capacity(n), total: pad };
    for j in 0..n {
        let l1 = row1.get(j).map(|(l, _)| measure_dc(dc, l)).unwrap_or(0);
        let l2 = row2.get(j).map(|(l, _)| measure_dc(dc, l)).unwrap_or(0);
        let lw = l1.max(l2);
        let lab = row1
            .get(j)
            .or_else(|| row2.get(j))
            .map(|(l, _)| l.as_str())
            .unwrap_or("");
        let tmpl = if lab == "↑" || lab == "↓" { NET_TMPL } else { PCT_TMPL };
        cl.col_x.push(cl.total);
        cl.val_x.push(cl.total + lw);
        cl.total += lw + measure_dc(dc, tmpl) + gap;
    }
    Some(cl)
}

/// 配色方案（0 深色 / 1 浅色 / 2 蓝色）
struct Palette {
    bg: u32,
    label: u32,
    val: u32,
    up: u32,
    down: u32,
    bat: u32,
}

fn palette(i: i32, colors: &Colors) -> Palette {
    let mut p = match i {
        1 => Palette {
            bg: rgb(245, 245, 248),
            label: rgb(90, 90, 100),
            val: rgb(28, 28, 34),
            up: rgb(205, 95, 28),
            down: rgb(20, 110, 200),
            bat: rgb(20, 140, 70),
        },
        2 => Palette {
            bg: rgb(26, 42, 74),
            label: rgb(150, 180, 220),
            val: rgb(235, 245, 255),
            up: rgb(255, 200, 110),
            down: rgb(120, 220, 255),
            bat: rgb(130, 235, 170),
        },
        _ => Palette {
            bg: rgb(24, 24, 28),
            label: rgb(150, 150, 150),
            val: rgb(240, 240, 240),
            up: rgb(255, 176, 92),
            down: rgb(110, 200, 255),
            bat: rgb(120, 220, 140),
        },
    };
    // 自定义颜色覆盖预设配色（标签名、数值、↑、↓ 各自独立）
    if let Some(c) = colors[0] { p.label = c; }
    if let Some(c) = colors[1] { p.val = c; }
    if let Some(c) = colors[2] { p.up = c; }
    if let Some(c) = colors[3] { p.down = c; }
    p
}

/// 某套配色的默认四色：设置窗色块在"跟随预设"时显示的底色
pub fn color_defaults(i: i32) -> [u32; 4] {
    let p = palette(i, &[None; 4]);
    [p.label, p.val, p.up, p.down]
}

// ---------- 字体 ----------

unsafe fn font(h: HWND) -> HFONT {
    let d = dpi(h);
    if FONT_DPI != d {
        if FONT != 0 {
            DeleteObject(FONT as windows_sys::Win32::Foundation::HANDLE);
        }
        FONT = 0;
        FONT_DPI = d;
    }
    if FONT == 0 {
        let px = scale_for(h, CFG_FONT.load(Ordering::Relaxed) as i32);
        FONT = make_font_px(px, false) as isize;
    }
    FONT as HFONT
}

/// 按像素高建一个微软雅黑字体（traytip.rs 同款）
unsafe fn make_font_px(px: i32, bold: bool) -> HFONT {
    static mut CACHE: (i32, isize) = (0, 0);
    if CACHE.0 == px && CACHE.1 != 0 {
        return CACHE.1 as HFONT;
    }
    if CACHE.1 != 0 {
        DeleteObject(CACHE.1 as windows_sys::Win32::Foundation::HANDLE);
    }
    let face = w("Microsoft YaHei UI");
    let f = CreateFontW(
        -px,
        0,
        0,
        0,
        (if bold { FW_BOLD } else { FW_NORMAL }) as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        DEFAULT_PITCH as u32,
        face.as_ptr(),
    ) as isize;
    CACHE = (px, f);
    f as HFONT
}

// ---------- 绘制 ----------

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // TaskbarCreated（explorer 重启）：重新挂靠。注册消息号 > 0xC000，无法写进
    // match 字面量，放在 match 前判断。
    if msg == MSG_TASKBAR_CREATED && MSG_TASKBAR_CREATED >= 0xC000 {
        HWND = None; // 旧窗口的父任务栏已失效，重建再挂
        if enabled() {
            show_window();
        }
        return 0;
    }
    match msg {
        WM_TIMER if wp == TIMER_REFRESH => {
            // 全屏应用在前台：自动藏起来不挡画面（退回自动恢复）
            let hide = enabled() && perf::fullscreen_app();
            let visible = IsWindowVisible(hwnd) != 0;
            if hide == visible {
                ShowWindow(hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
            // 先重定位，再强制整窗同步重绘（消除宽度变化瞬间的旧字残留）
            place(hwnd);
            RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd);
            0
        }
        // 显示器/任务栏变化：重新摆位
        WM_DISPLAYCHANGE => {
            place(hwnd);
            0
        }
        // 点击条子：拿键盘焦点（滚轮消息只发给焦点窗口，先点一下才能滚轮调音量）
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            if cfg_cached().mode == 1 {
                let mut pt: POINT = zeroed();
                let mut rc: RECT = zeroed();
                GetCursorPos(&mut pt);
                GetWindowRect(hwnd, &mut rc);
                DRAG = Some((pt.x, pt.y, rc.left, rc.top));
                SetCapture(hwnd);
            }
            0
        }
        // 独立悬浮窗拖动
        WM_MOUSEMOVE => {
            if let Some((sx, sy, wx, wy)) = *std::ptr::addr_of!(DRAG) {
                let mut pt: POINT = zeroed();
                GetCursorPos(&mut pt);
                let dx = pt.x - sx;
                let dy = pt.y - sy;
                if dx.abs() + dy.abs() > 3 {
                    DRAGGED.store(true, Ordering::Relaxed);
                    let mut rc: RECT = zeroed();
                    GetWindowRect(hwnd, &mut rc);
                    MoveWindow(hwnd, wx + dx, wy + dy, rc.right - rc.left, rc.bottom - rc.top, 0);
                }
            }
            0
        }
        // 左键动作：0 无 / 1 网络详情 / 2 历史流量 / 3 打开设置
        WM_LBUTTONUP => {
            let was_drag = cfg_cached().mode == 1 && DRAGGED.load(Ordering::Relaxed);
            let had_drag = DRAG.take().is_some();
            if had_drag && cfg_cached().mode == 1 {
                ReleaseCapture();
            }
            if !was_drag {
                match cfg_cached().left_action {
                    1 => crate::tm::show_detail(),
                    2 => crate::tm::show_history(),
                    3 => crate::settings::show(crate::ui_main::main_hwnd()),
                    _ => {}
                }
            }
            0
        }
        // 滚轮：向上音量+ / 向下音量-
        WM_MOUSEWHEEL => {
            let up = ((wp >> 16) as i16) > 0;
            volume::step(if up { 1 } else { -1 });
            0
        }
        // 中键：静音开/关
        WM_MBUTTONDOWN => {
            volume::toggle_mute();
            0
        }
        // 右键 = 隐藏并记住（托盘菜单可再打开）
        WM_RBUTTONUP | WM_CONTEXTMENU => {
            // 走统一入口：写盘 + 同步缓存开关（否则托盘勾选状态会停在旧值）
            set_enabled(false);
            0
        }
        WM_DESTROY | WM_NCDESTROY => {
            KillTimer(hwnd, TIMER_REFRESH);
            HWND = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 双缓冲绘制：内存 DC 画完一次性 BitBlt 到屏幕。
/// 用 GetDC（无裁剪区）整窗覆盖 + ValidateRect，避免宽度自适应变化时
/// 只重绘局部失效区、旧文字 `↑`/`CP` 残留在左缘形成重影。
unsafe fn paint(hwnd: HWND) {
    let s = perf::latest();
    let cfg = cfg_cached();
    let (_, double) = window_height(hwnd);
    let hdc = GetDC(hwnd);
    if hdc.is_null() {
        return;
    }
    let mut cr: RECT = zeroed();
    GetClientRect(hwnd, &mut cr);
    let wd = cr.right;
    let ht = cr.bottom;

    let mem = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, wd, ht);
    let old_bmp = SelectObject(mem, bmp as _);
    let old_font = SelectObject(mem, font(hwnd) as _);
    SetBkMode(mem, TRANSPARENT as i32);

    let pal = palette(cfg.palette, &cfg.colors);
    // 透明模式下用色键填背景，稍后由 SetLayeredWindowAttributes(LWA_COLORKEY) 抠掉
    let bg = CreateSolidBrush(if cfg.transparent { COLOR_KEY } else { pal.bg }) as HBRUSH;
    let mut full: RECT = RECT { left: 0, top: 0, right: wd, bottom: ht };
    FillRect(mem, &mut full, bg);
    DeleteObject(bg as _);

    let line_h = if double { ht / 2 } else { ht };
    let pad = scale_for(hwnd, 6);
    let gap = scale_for(hwnd, 12);

    // 第一行：按布局生成。双行时第二行画另一组，单行时接在第一行尾部。
    let (row1, row2) = row_segments(&s, &cfg);
    let cl = column_layout(mem, pad, gap, double, &cfg, &row1, &row2);
    if let Some(cl) = cl {
        // 固定列对齐：两行同列从同一 x 起画，标签与数值各自对齐；
        // 列宽来自模板而非实时数值，数字位数变化时后面的列纹丝不动。
        for (j, (label, val)) in row1.iter().enumerate() {
            let (lc, vc) = match label.as_str() {
                "↑" => (pal.up, pal.val),
                "↓" => (pal.down, pal.val),
                _ => (pal.label, pal.val),
            };
            let mut x = cl.col_x[j];
            let mut vx = cl.val_x[j];
            SetTextColor(mem, lc);
            text_out(mem, &mut x, 0, line_h, label);
            SetTextColor(mem, vc);
            text_out(mem, &mut vx, 0, line_h, val);
        }
        for (j, (label, val)) in row2.iter().enumerate() {
            let (lc, vc) = match label.as_str() {
                "⚡" | "🔋" => (pal.bat, pal.val),
                _ => (pal.label, pal.val),
            };
            let mut x = cl.col_x[j];
            let mut vx = cl.val_x[j];
            SetTextColor(mem, lc);
            text_out(mem, &mut x, line_h, line_h, label);
            SetTextColor(mem, vc);
            text_out(mem, &mut vx, line_h, line_h, val);
        }
    } else {
        // 顺序拼接也按固定数值模板推进游标：窗口宽度恒定，不随数字位数抖动
        let mut x = pad;
        for (label, val) in &row1 {
            let (lc, vc) = match label.as_str() {
                "↑" => (pal.up, pal.val),
                "↓" => (pal.down, pal.val),
                _ => (pal.label, pal.val),
            };
            let lw = measure_dc(mem, label);
            let mut lx = x;
            SetTextColor(mem, lc);
            text_out(mem, &mut lx, 0, line_h, label);
            let mut vx = x + lw;
            SetTextColor(mem, vc);
            text_out(mem, &mut vx, 0, line_h, val);
            x += lw + measure_dc(mem, val_template(label)) + gap;
        }
        let (y2, mut x2) = if double { (line_h, pad) } else { (0, x) };
        for (label, val) in &row2 {
            let (lc, vc) = match label.as_str() {
                "⚡" | "🔋" => (pal.bat, pal.val),
                _ => (pal.label, pal.val),
            };
            let lw = measure_dc(mem, label);
            let mut lx = x2;
            SetTextColor(mem, lc);
            text_out(mem, &mut lx, y2, line_h, label);
            let mut vx = x2 + lw;
            SetTextColor(mem, vc);
            text_out(mem, &mut vx, y2, line_h, val);
            x2 += lw + measure_dc(mem, val_template(label)) + gap;
        }
    }

    BitBlt(hdc, 0, 0, wd, ht, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old_bmp);
    SelectObject(mem, old_font);
    DeleteObject(bmp as _);
    DeleteDC(mem);
    ReleaseDC(hwnd, hdc);
    ValidateRect(hwnd, null());
}

/// 文本绘制：垂直居中于 [top, top+line_h]，x 递增（调用方继续画下一段）
unsafe fn text_out(hdc: HDC, x: &mut i32, top: i32, line_h: i32, s: &str) {
    let mut rc: RECT = RECT { left: *x, top, right: *x + 4000, bottom: top + line_h };
    let ws = w(s);
    DrawTextW(hdc, ws.as_ptr(), ws.len() as i32, &mut rc, DT_SINGLELINE | DT_LEFT | DT_VCENTER);
    *x += measure_dc(hdc, s);
}

/// 文本宽度（自绘布局用）
unsafe fn measure_dc(hdc: HDC, s: &str) -> i32 {
    let mut sz: windows_sys::Win32::Foundation::SIZE = zeroed();
    let ws = w(s);
    GetTextExtentPoint32W(hdc, ws.as_ptr(), ws.len() as i32, &mut sz);
    sz.cx
}

/// UTF-16 编码（语义同 util::w；本模块自带一份避免与 UI 层相互依赖）
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 设置界面改字号后调用：重建字体 + 重摆位，下次绘制生效。
pub fn set_font_px(px: i32) {
    CFG_FONT.store(px.clamp(10, 20), Ordering::Relaxed);
    unsafe {
        if let Some(h) = *std::ptr::addr_of!(HWND) {
            if FONT != 0 {
                DeleteObject(FONT as windows_sys::Win32::Foundation::HANDLE);
            }
            FONT = 0;
            FONT_DPI = 0;
            InvalidateRect(h, null(), 0);
            place(h);
        }
    }
}
