//! 系统通知转发服务（v7-zh）：轮询 Windows 通知中心（UserNotificationListener），
//! 把微信的 toast 转成 AppEvent::Notice 送进灵动岛，走和本地推送同一条管道。
//!
//! 设计要点（探测工具 toast_probe 实测结论）：
//! * 桌面应用可以直接拿到 listener 权限（AccessStatus=Allowed，无需弹窗）。
//! * 事件订阅 NotificationChanged 在部分机器返回 0x80070490，改用轮询：
//!   每 2 秒拉一次通知列表，按 Id（u32 递增）识别新通知，不会漏。
//! * 未打包应用（微信也是）的 AppInfo.Id 可能为空，靠 AUMID 关键字
//!   （wechat / weixin）过滤，认不出的应用一律不转发。
//! * 通知中心里可能有个别损坏项（读取报 0x80070490），逐条容错跳过。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::events::{AppEvent, EventSink};
use windows::UI::Notifications::{NotificationKinds, UserNotification};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};

/// 微信消息转发总开关（设置里"微信消息"开关写这里）。
static WECHAT_ON: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    WECHAT_ON.store(on, Ordering::Relaxed);
}

/// WorkBuddy 任务通知转发总开关（跟随"应用推送通知"开关，v7-zh）。
static WORKBUDDY_ON: AtomicBool = AtomicBool::new(true);

pub fn set_workbuddy_enabled(on: bool) {
    WORKBUDDY_ON.store(on, Ordering::Relaxed);
}

/// 轮询间隔：新消息最多延迟 2 秒上岛。
const POLL: Duration = Duration::from_millis(2000);
/// 单次异步操作等待上限：op.get() 会无限阻塞，实测出现过轮询线程卡死后
/// 监听静默失效（22:25 后再无转发，诊断确认过滤器无问题）。超时放弃本轮。
const OP_TIMEOUT: Duration = Duration::from_secs(5);

/// 带超时的 WinRT 异步等待：轮询 Status()，完成才 get()，超时返回 None。
fn wait_for<T: windows::core::RuntimeType + 'static>(
    op: &windows::Foundation::IAsyncOperation<T>,
) -> Option<T> {
    let deadline = std::time::Instant::now() + OP_TIMEOUT;
    while std::time::Instant::now() < deadline {
        match op.Status() {
            Ok(windows::Foundation::AsyncStatus::Completed) => return op.get().ok(),
            Ok(_) => {}
            Err(_) => return None,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}
/// 标题与正文的字符上限：peek 卡片放得下。
const MAX_TITLE: usize = 60;
const MAX_TEXT: usize = 160;

pub struct ToastWatch {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ToastWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn start(sink: EventSink) -> std::io::Result<ToastWatch> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new().name("notchi-toast".into()).spawn(move || {
        crate::services::background_thread();
        worker(sink, &stop2);
    })?;
    Ok(ToastWatch { stop, thread: Some(thread) })
}

/// 线程名 → AppInfo.Id 关键字匹配（小写）。
fn is_wechat(app_id: &str) -> bool {
    let a = app_id.to_lowercase();
    a.contains("wechat") || a.contains("weixin")
}

/// WorkBuddy 桌面版的通知（v7-zh）：实测（toast_probe 22:17）未打包应用的
/// AppInfo.Id() 为空串，AppId 匹配不上；但它的任务 toast 标题指纹固定
/// （「任务已完成」「任务中断，请重试」），AppId 为空时按标题认。
fn is_workbuddy(app_id: &str, title: &str) -> bool {
    if app_id.to_lowercase().contains("workbuddy") {
        return true;
    }
    if app_id.is_empty() {
        return title.contains("任务已完成") || title.contains("任务中断");
    }
    false
}

/// 取一条通知的 (AppId, 标题, 正文)。
fn read_notification(n: &UserNotification) -> Option<(String, String, String)> {
    let app_id = n.AppInfo().ok()?.Id().ok()?.to_string();
    let mut texts: Vec<String> = Vec::new();
    let vis = n.Notification().ok()?.Visual().ok()?;
    let generic = windows::UI::Notifications::KnownNotificationBindings::ToastGeneric().ok()?;
    let binding = vis.GetBinding(&generic).ok()?;
    let items = binding.GetTextElements().ok()?;
    if let Ok(sz) = items.Size() {
        for i in 0..sz {
            if let Ok(t) = items.GetAt(i) {
                if let Ok(s) = t.Text() {
                    let s = s.to_string();
                    if !s.is_empty() {
                        texts.push(s);
                    }
                }
            }
        }
    }
    Some((app_id, texts.first().cloned().unwrap_or_default(), texts[1.min(texts.len())..].join(" ")))
}

fn clamp_str(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn worker(sink: EventSink, stop: &Arc<AtomicBool>) {
    // COM：MTA，和媒体服务一致。
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let listener = match UserNotificationListener::Current() {
        Ok(l) => l,
        Err(e) => {
            crate::pwarn!("toast-watch: no listener ({e})");
            return;
        }
    };
    let status = match listener.RequestAccessAsync() {
        Ok(op) => match wait_for(&op) {
            Some(s) => s,
            None => {
                crate::pwarn!("toast-watch: access request timed out");
                return;
            }
        },
        Err(e) => {
            crate::pwarn!("toast-watch: access request failed ({e})");
            return;
        }
    };
    if status != UserNotificationListenerAccessStatus::Allowed {
        crate::pwarn!("toast-watch: access denied ({status:?})");
        return;
    }
    crate::pinfo!("toast-watch: listening for WeChat toasts");

    // 从当前存量出发：已有的不转发，只报之后新来的。
    let mut max_seen: u32 = 0;
    if let Some(list) = listener.GetNotificationsAsync(NotificationKinds::Toast).ok().as_ref().and_then(wait_for) {
        if let Ok(sz) = list.Size() {
            for i in 0..sz {
                if let Ok(n) = list.GetAt(i) {
                    max_seen = max_seen.max(n.Id().unwrap_or(0));
                }
            }
        }
    }

    let mut poll_fails: u32 = 0;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(POLL);
        if !WECHAT_ON.load(Ordering::Relaxed) && !WORKBUDDY_ON.load(Ordering::Relaxed) {
            continue;
        }
        let list = match listener.GetNotificationsAsync(NotificationKinds::Toast) {
            Ok(op) => match wait_for(&op) {
                Some(l) => l,
                None => {
                    poll_fails += 1;
                    // 卡死/超时告警：每 15 次失败（约 30 秒）记一条，便于事后诊断。
                    if poll_fails == 1 || poll_fails % 15 == 0 {
                        crate::pwarn!("toast-watch: poll timed out ({} consecutive)", poll_fails);
                    }
                    continue;
                }
            },
            Err(_) => continue,
        };
        let sz = match list.Size() {
            Ok(s) => s,
            Err(_) => continue,
        };
        // 清空检测（v7-zh）：通知中心被清空后 Id 会回退/复用（实测 22:37 后
        // 新通知 Id 小于旧基准被静默跳过）。本轮最大 Id 小于基准即视为清空，
        // 基准归零，本轮所有通知都按新通知处理。
        let mut list_max: u32 = 0;
        for i in 0..sz {
            if let Ok(n) = list.GetAt(i) {
                list_max = list_max.max(n.Id().unwrap_or(0));
            }
        }
        if list_max < max_seen {
            crate::pwarn!("toast-watch: center cleared (max id {max_seen} -> {list_max}), re-baselining");
            max_seen = 0;
        }
        for i in 0..sz {
            // 逐条容错：坏项跳过，不影响别的。
            let Ok(n) = list.GetAt(i) else { continue };
            let id = n.Id().unwrap_or(0);
            if id == 0 || id <= max_seen {
                continue;
            }
            max_seen = id;
            let Some((app_id, title, body)) = read_notification(&n) else { continue };
            // 来源分流：微信走"微信消息"开关，WorkBuddy 走"应用推送通知"开关。
            let allowed = if is_wechat(&app_id) {
                WECHAT_ON.load(Ordering::Relaxed)
            } else if is_workbuddy(&app_id, &title) {
                WORKBUDDY_ON.load(Ordering::Relaxed)
            } else {
                false
            };
            if !allowed {
                continue;
            }
            let (title, body) = (clamp_str(&title, MAX_TITLE), clamp_str(&body, MAX_TEXT));
            if title.is_empty() && body.is_empty() {
                continue;
            }
            crate::pinfo!("toast-watch: notice forwarded [{app_id}]");
            sink.send(AppEvent::Notice { title, body });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_keys_match() {
        assert!(is_wechat("WeChat"));
        assert!(is_wechat("Tencent.WeChat"));
        assert!(is_wechat("Weixin"));
        assert!(is_wechat("com.tencent.weixin"));
        assert!(!is_wechat("WorkBuddy.WorkBuddy"));
        assert!(!is_wechat(""));
    }

    #[test]
    fn workbuddy_keys_match() {
        assert!(is_workbuddy("WorkBuddy.WorkBuddy", ""));
        assert!(is_workbuddy("", "任务已完成"));
        assert!(is_workbuddy("", "任务中断，请重试"));
        assert!(!is_workbuddy("", "操作已完成"));
        assert!(!is_workbuddy("WeChat", ""));
        assert!(!is_workbuddy("", ""));
        assert!(!is_workbuddy("其他应用", "任务已完成"));
    }

    #[test]
    fn clamps_on_char_boundary() {
        let s = "一".repeat(10);
        assert_eq!(clamp_str(&s, 5), "一".repeat(5));
    }
}
