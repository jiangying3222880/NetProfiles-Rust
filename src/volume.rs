//! 主音量控制：IAudioEndpointVolume（Windows Core Audio）。
//!
//! 数据条上滚轮 = 调音量，点滚轮 = 静音开关。COM 对象在专用小线程里创建
//! 并持有（MTA），UI 线程经 channel 发指令——避免在主线程上碰 COM 初始化
//! 的模式问题。对象创建失败（极少见）时指令静默丢弃，不影响其他功能。

use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
use std::time::Duration;

enum Cmd {
    /// 滚一格：+1 上 / -1 下，每格 2%
    Step(i32),
    ToggleMute,
    /// 查询：(音量 0-100, 是否静音)。查不到发 None。
    Query(Sender<Option<(i32, bool)>>),
}

static TX: OnceLock<Sender<Cmd>> = OnceLock::new();

/// 音量 ±`dir` 格（dir = +1/-1），每格 2%。
pub fn step(dir: i32) {
    send(Cmd::Step(dir));
}

/// 静音开/关。
pub fn toggle_mute() {
    send(Cmd::ToggleMute);
}

/// 当前 (音量 %, 静音)。拿不到返回 None。
pub fn state() -> Option<(i32, bool)> {
    let (tx, rx) = mpsc::channel();
    send(Cmd::Query(tx));
    rx.recv_timeout(Duration::from_millis(200)).ok()?
}

fn send(c: Cmd) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(c);
    }
}

/// 启动音量工作线程（进程生命期一次）。
pub fn init() {
    let (tx, rx) = mpsc::channel::<Cmd>();
    if TX.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("np-volume".into())
        .spawn(move || {
            let Some(ep) = endpoint() else { return };
            while let Ok(c) = rx.recv() {
                match c {
                    Cmd::Step(dir) => {
                        if let Ok(v) = unsafe { ep.GetMasterVolumeLevelScalar() } {
                            let next = (v + dir as f32 * 0.02).clamp(0.0, 1.0);
                            unsafe {
                                let _ = ep.SetMasterVolumeLevelScalar(next, &GUID_NULL_LOCAL);
                            }
                        }
                    }
                    Cmd::ToggleMute => unsafe {
                        if let Ok(m) = ep.GetMute() {
                            // m: BOOL（windows crate）；取反就是"m 为真则设假"
                            let _ = ep.SetMute(!m.as_bool(), &GUID_NULL_LOCAL);
                        }
                    },
                    Cmd::Query(reply) => {
                        let s = unsafe {
                            if let (Ok(v), Ok(m)) = (ep.GetMasterVolumeLevelScalar(), ep.GetMute()) {
                                Some(((v * 100.0).round() as i32, m.as_bool()))
                            } else {
                                None
                            }
                        };
                        let _ = reply.send(s);
                    }
                }
            }
        })
        .ok();
}

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};

use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx};

/// GUID_NULL 的借用形态（SetMute/SetVolume 的事件上下文参数，不用事件通知）
const GUID_NULL_LOCAL: windows::core::GUID = windows::core::GUID::from_u128(0);

/// 拿默认输出设备的音量控制接口。
fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        // 工作线程专属：MTA 初始化（重复调无害）
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumr: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = enumr
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()?;
        dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}
