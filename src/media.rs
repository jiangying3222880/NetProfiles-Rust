//! ♪ 正在播放：媒体会话采集（GSMTC，`Windows.Media.Control`）。
//!
//! 后台 MTA 线程每 2 秒轮询一次（NetProfiles 只要"歌名-歌手-播放状态"，
//! 不需要 notchi 那套事件订阅/专辑图/时间线），读到的快照放进全局锁，
//! float.rs 渲染时取 `latest()`。
//!
//! GSMTC 跨进程通信，播放器抽风时 async 调用可能挂死：每个异步操作都走
//! `wait_for` 轮询超时（notchi toast_watch 验证过的模式），超时就当失败，
//! 绝不阻塞线程。
//!
//! 开关持久化在 profiles.json 的 `float.show.media`（默认开）。

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;

use windows::Foundation::AsyncStatus;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlayStatus,
};

/// 一条"正在播放"快照；`title` 为空 = 当前没有播放会话。
#[derive(Clone, Debug, Default)]
pub struct Now {
    /// 歌名（已裁剪到 40 字符，防超长撑爆条子）
    pub title: String,
    /// 歌手（可空）
    pub artist: String,
    /// 正在播放（非暂停/停止）
    pub playing: bool,
}

static NOW: OnceLock<Mutex<Option<Now>>> = OnceLock::new();

/// 最近一次采集的快照。没有会话时返回 None。
pub fn latest() -> Option<Now> {
    NOW.get_or_init(|| Mutex::new(None)).lock().ok()?.clone().filter(|n| !n.title.is_empty())
}

/// 启动采集线程。整个进程生命期只调一次。
pub fn init() {
    std::thread::Builder::new()
        .name("np-media".into())
        .spawn(|| {
            // WinRT 只能在已初始化 COM 的线程上调用。漏了这一步，
            // RequestAsync 直接返回 CO_E_NOTINITIALIZED，随后被下面
            // `Err(_) => store(Now::default())` 静默吞掉 —— ♪ 永远不显示。
            com_init();
            loop {
                match poll_once() {
                    Ok(n) => store(n),
                    // 管理器拿不到（服务抽风）：清空显示，等下轮
                    Err(_) => store(Now::default()),
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
        .ok();
}

/// 线程级 COM 初始化（MTA）。整条采集线程只调一次。
fn com_init() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
}

fn store(n: Now) {
    let cell = NOW.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        // 歌名空 = 没会话
        *g = if n.title.is_empty() { None } else { Some(n) };
    }
}

/// 带超时等待一个 WinRT 异步操作（`op.get()` 在播放器卡死时会永久阻塞，
/// 所以轮询 Status，超时返回 None）。
fn wait_for<T: windows::core::RuntimeType + Clone>(op: &windows::Foundation::IAsyncOperation<T>, d: Duration) -> Option<T> {
    let deadline = std::time::Instant::now() + d;
    while std::time::Instant::now() < deadline {
        // Ok(Completed) 才取结果；Canceled/Error 或还没完成都继续等
        if matches!(op.Status(), Ok(AsyncStatus::Completed)) {
            return op.get().ok();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    None
}

/// 选会话：优先"正在播放"的，否则第一个（最后激活的通常是它）。采集与控制共用。
fn pick_session(manager: &Manager) -> Option<Session> {
    let sessions = manager.GetSessions().ok()?;
    let n = sessions.Size().ok()? as u32;
    let mut chosen = None;
    for i in 0..n {
        let Ok(s) = sessions.GetAt(i) else { continue };
        let playing = s
            .GetPlaybackInfo()
            .and_then(|p| p.PlaybackStatus())
            .map(|st| st == PlayStatus::Playing)
            .unwrap_or(false);
        if playing {
            return Some(s);
        }
        if chosen.is_none() {
            chosen = Some(s);
        }
    }
    chosen
}

/// 播放控制命令（灵动岛上的三个按钮）。
#[derive(Clone, Copy)]
pub enum Ctrl {
    Prev,
    Toggle,
    Next,
}

/// 给当前会话发一条播放控制命令。拿不到会话 / 播放器不响应时静默失败，
/// 绝不阻塞 UI 线程：整条命令在独立线程里跑（WinRT 只能在已初始化 COM 的线程上调用）。
pub fn control(c: Ctrl) {
    std::thread::Builder::new()
        .name("np-media-ctl".into())
        .spawn(move || {
            com_init();
            let Ok(m) = Manager::RequestAsync() else { return };
            let Some(m) = wait_for(&m, Duration::from_secs(3)) else { return };
            let Some(session) = pick_session(&m) else { return };
            let op = match c {
                Ctrl::Prev => session.TrySkipPreviousAsync(),
                Ctrl::Toggle => session.TryTogglePlayPauseAsync(),
                Ctrl::Next => session.TrySkipNextAsync(),
            };
            if let Ok(op) = op {
                let _ = wait_for(&op, Duration::from_secs(3));
            }
        })
        .ok();
}

/// 一轮采集：管理器 → 选一个会话 → 歌名/歌手/状态。
fn poll_once() -> Result<Now, ()> {
    let manager = Manager::RequestAsync()
        .map_err(|_| ())?;
    let manager = wait_for(&manager, Duration::from_secs(5)).ok_or(())?;

    let Some(session) = pick_session(&manager) else { return Ok(Now::default()) };

    let playing = session
        .GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .map(|st| st == PlayStatus::Playing)
        .unwrap_or(false);

    let props = session
        .TryGetMediaPropertiesAsync()
        .map_err(|_| ())?;
    let props = wait_for(&props, Duration::from_secs(2)).ok_or(())?;
    let title = props.Title().map(|t| clamp(t.to_string())).unwrap_or_default();
    let artist = props.Artist().map(|a| clamp(a.to_string())).unwrap_or_default();

    Ok(Now { title, artist, playing })
}

/// 裁剪超长文本（数据条宽度有限，按字符数粗裁）
fn clamp(mut s: String) -> String {
    if s.chars().count() > 40 {
        s = s.chars().take(38).collect::<String>() + "…";
    }
    s
}
