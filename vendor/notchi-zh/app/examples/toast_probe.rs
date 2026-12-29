//! 通知中心探测工具：验证桌面应用能否用 UserNotificationListener 读系统通知。
//!
//! 用法：`cargo run --release --example toast_probe`（在项目目录下）。
//! 先列出通知中心当前所有通知（AUMID + 文本），再监听 60 秒新通知，
//! 期间在微信里给自己发条消息就能看到它的 AUMID 和文本结构。

use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationBinding, NotificationKinds, UserNotification, UserNotificationChangedKind,
};

fn texts_of(n: &UserNotification) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(vis) = n.Notification().and_then(|no| no.Visual()) {
        let binding: Option<NotificationBinding> = vis
            .GetBinding(&KnownNotificationBindings::ToastGeneric().unwrap())
            .ok();
        if let Some(b) = binding {
            if let Ok(items) = b.GetTextElements() {
                for i in 0..items.Size().unwrap_or(0) {
                    if let Ok(t) = items.GetAt(i) {
                        let s = t.Text().unwrap_or_default();
                        if !s.is_empty() {
                            out.push(s.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

fn dump(tag: &str, n: &UserNotification) {
    // 模拟 toast_watch 服务完整判定链路：AppInfo → 文本 → 过滤结论。
    let app_id = match n.AppInfo() {
        Ok(a) => a.Id().map(|s| s.to_string()).unwrap_or_default(),
        Err(e) => format!("ERR {e}"),
    };
    let texts = texts_of(n);
    let title = texts.first().cloned().unwrap_or_default();
    let body = if texts.len() > 1 { texts[1..].join(" ") } else { String::new() };
    let a = app_id.to_lowercase();
    let verdict = if a.contains("wechat") || a.contains("weixin") {
        "FORWARD(微信)"
    } else if a.contains("workbuddy") || (app_id.is_empty() && (title.contains("任务已完成") || title.contains("任务中断")))
    {
        "FORWARD(WorkBuddy)"
    } else {
        "skip"
    };
    println!("{tag} id=[{app_id}] {verdict} :: {} :: {}", title, body);
}

fn main() -> windows::core::Result<()> {
    let listener = UserNotificationListener::Current()?;
    let status = listener
        .RequestAccessAsync()?
        .get()?;
    println!("access status = {status:?}");
    if status != UserNotificationListenerAccessStatus::Allowed {
        println!("没有权限，后续读取会失败。");
        return Ok(());
    }

    // 当前通知中心里的存量。逐条容错：通知中心里可能有损坏的项，
    // 一条读不出来就跳过，别让整个探测死掉（实测 0x80070490 出现过）。
    let existing = listener
        .GetNotificationsAsync(NotificationKinds::Toast)?
        .get()?;
    let size = existing.Size()?;
    println!("当前通知数 = {size}");
    for i in 0..size {
        match existing.GetAt(i) {
            Ok(n) => dump("existing", &n),
            Err(e) => println!("existing [{i}] 读取失败: {e}"),
        }
    }

    // 轮询方案：事件订阅在这台机器上返回 0x80070490，不纠缠。
    // 每秒拉一次通知列表，按 Id（u32 递增）识别新通知。
    let mut max_seen: u32 = 0;
    for i in 0..size {
        if let Ok(n) = existing.GetAt(i) {
            max_seen = max_seen.max(n.Id().unwrap_or(0));
        }
    }
    println!("监听中（90 秒，轮询）……现在往微信里发一条消息试试。当前 max_seen={max_seen}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        match listener.GetNotificationsAsync(NotificationKinds::Toast).and_then(|op| op.get()) {
            Ok(list) => {
                if let Ok(sz) = list.Size() {
                    for i in 0..sz {
                        if let Ok(n) = list.GetAt(i) {
                            let id = n.Id().unwrap_or(0);
                            if id > max_seen {
                                max_seen = id;
                                dump("NEW", &n);
                            }
                        }
                    }
                }
            }
            Err(e) => println!("poll error: {e}"),
        }
    }
    println!("探测结束。");
    Ok(())
}
