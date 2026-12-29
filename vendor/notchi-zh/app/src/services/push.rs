//! 通知推送服务（v7-zh）：本机回环 HTTP 接口。POST /notify 收一条通知，
//! 送进灵动岛的提醒管道（PeekKind::Notice）。只监听 127.0.0.1，供 AI 助手
//! 等本机程序调用，例如：
//!
//! ```text
//! curl -X POST http://127.0.0.1:27124/notify \
//!   -H "Content-Type: application/json" \
//!   -d '{"title":"任务完成","body":"小说第 12 章已生成"}'
//! ```

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::events::{AppEvent, EventSink};

/// 固定端口：本机通知推送。
pub const PUSH_PORT: u16 = 27124;
/// 单条请求的正文上限（字节）。
const MAX_BODY: usize = 8192;
/// 标题与正文的字符上限：peek 卡片放得下。
const MAX_TITLE: usize = 60;
const MAX_TEXT: usize = 160;

pub struct PushService {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for PushService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn start(sink: EventSink) -> std::io::Result<PushService> {
    let listener = TcpListener::bind(("127.0.0.1", PUSH_PORT))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = std::thread::Builder::new().name("notchi-push".into()).spawn(move || {
        crate::services::background_thread();
        listener.set_nonblocking(true).ok();
        while !stop2.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => serve(stream, &sink),
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(120));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(400)),
            }
        }
    })?;
    Ok(PushService { stop, thread: Some(thread) })
}

/// 处理一条连接：读完请求（小正文，超时兜底），回答后送事件。
fn serve(mut stream: std::net::TcpStream, sink: &EventSink) {
    stream.set_read_timeout(Some(Duration::from_millis(900))).ok();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_BODY * 2 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let ok = text.starts_with("POST /notify");
    let reply = if ok { "HTTP/1.1 200 OK\r" } else { "HTTP/1.1 404 Not Found\r" };
    let _ = stream.write_all(
        format!("{reply}\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}", if ok { "ok" } else { "no" }).as_bytes(),
    );
    let _ = stream.flush();
    if !ok {
        return;
    }
    // 正文在空行之后；只取前 MAX_BODY 字节解析。
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or_default();
    let body = &body[..body.len().min(MAX_BODY)];
    let (title, text_body) = match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => (
            clamp_str(v.get("title").and_then(|x| x.as_str()).unwrap_or_default(), MAX_TITLE),
            clamp_str(v.get("body").and_then(|x| x.as_str()).unwrap_or_default(), MAX_TEXT),
        ),
        Err(_) => (String::new(), String::new()),
    };
    if title.is_empty() && text_body.is_empty() {
        crate::pwarn!("push: empty notice");
        return;
    }
    sink.send(AppEvent::Notice { title, body: text_body });
}

/// 截到 `max` 个字符（按字符边界，不切半个字）。
fn clamp_str(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_on_char_boundary() {
        let s = "一".repeat(10);
        assert_eq!(clamp_str(&s, 5), "一".repeat(5));
        assert_eq!(clamp_str("abc", 10), "abc");
        assert_eq!(clamp_str("", 5), "");
    }
}
