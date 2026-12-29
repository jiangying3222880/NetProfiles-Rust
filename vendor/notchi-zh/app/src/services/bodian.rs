//! 波点音乐（bodian_pc.exe，Flutter 版）没有实现 Windows 系统媒体会话
//! （GlobalSystemMediaTransportControls），所以普通的媒体监听看不到它。
//!
//! 这个服务只读波点音乐自己的运行日志与本地缓存，把正在播放的歌包装成媒体
//! 会话交给 Notchi 的界面：歌名、歌手、专辑、封面、LRC 歌词和进度都有。
//! 播放控制通过 Windows 系统媒体键转发，和按键盘上的多媒体键等效。
//! 系统里有其他播放器的媒体会话时，由 `AppEvent::MediaFallback` 自动让位。

use crate::clock;
use crate::commands::MediaCmd;
use crate::events::{AppEvent, EventSink, LyricsResult};
use crate::state::MediaSession;
use crate::services::http;
use crate::services::lyrics_cn;
use notchi_core::timeline::Timeline;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, LPARAM};
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

const APP_ID: &str = "bodian_pc.exe";
const APP_NAME: &str = "波点音乐";
const LYRICS_SOURCE: &str = "波点音乐";
const TICK: Duration = Duration::from_millis(900);
/// 只看日志末尾，避免随着时间增长反复读整个文件。
const TAIL_BYTES: u64 = 256 * 1024;
/// 封面解码边长（与 240px 的 albumPic120 匹配）。
const ART_SIDE_PX: u32 = 240;
const ART_TIMEOUT: Duration = Duration::from_secs(8);
/// Windows 全局媒体键。
const VK_MEDIA_NEXT_TRACK: u8 = 0xB0;
const VK_MEDIA_PREV_TRACK: u8 = 0xB1;
const VK_MEDIA_PLAY_PAUSE: u8 = 0xB3;

pub struct BodianService {
    stop: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<MediaCmd>,
    thread: Option<JoinHandle<()>>,
}

impl BodianService {
    pub fn send(&self, cmd: MediaCmd) {
        let _ = self.cmd_tx.send(cmd);
    }
}

impl Drop for BodianService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl BodianService {
    pub fn start(sink: EventSink) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (cmd_tx, cmd_rx) = mpsc::channel::<MediaCmd>();
        let thread = std::thread::Builder::new()
            .name("notchi-bodian".into())
            .spawn(move || {
                crate::services::background_thread();
                let mut shown: Option<(String, i64, bool)> = None; // rid, play_tick, playing
                let mut art_try: Option<String> = None;
                let mut lyric_try: Option<String> = None;
                let mut had_process = false;
                while !flag.load(Ordering::Relaxed) {
                    // 系统媒体键：与用户按键盘上的「上一曲/播放暂停/下一曲」等效。
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        if matches!(cmd, MediaCmd::PlayPause | MediaCmd::Next | MediaCmd::Prev) {
                            send_media_key(&cmd);
                        }
                    }
                    if !bodian_running() {
                        // 酷我音乐（kwmusic.exe）与网易云音乐（cloudmusic.exe）都不
                        // 注册 SMTC：读窗口标题兜底，封面/时长/歌词走网易云公开接口。
                        let fallback = kwmusic_snapshot()
                            .map(|(title, artist)| ("kwmusic.exe", "酷我音乐", title, artist))
                            .or_else(|| {
                                netease_snapshot()
                                    .map(|(title, artist)| ("cloudmusic.exe", "网易云音乐", title, artist))
                            });
                        if let Some((exe, app_name, title, artist)) = fallback {
                            had_process = true;
                            let key = format!("{exe}|{title}|{artist}");
                            if shown.as_ref().map(|(k, _, _)| k) != Some(&key) {
                                shown = Some((key.clone(), 0, true));
                                crate::pinfo!("fallback: {app_name}: {title} - {artist}");
                                let track_key = MediaSession::make_track_key(&title, &artist, "");
                                let session = MediaSession {
                                    app_id: exe.into(),
                                    app_name: app_name.into(),
                                    track_key: track_key.clone(),
                                    title: title.clone(),
                                    artist: artist.clone(),
                                    album: String::new(),
                                    art: None,
                                    art_color: None,
                                    // 时长与进度由异步查询补齐；未知前不计时，避免乱跳。
                                    timeline: Timeline::new(0.0, 0.0, clock::mono(), false),
                                    can_prev: true,
                                    can_next: true,
                                    can_play_pause: true,
                                    can_seek: false,
                                    reported_video: false,
                                    untitled: false,
                                    video_pending: false,
                                };
                                sink.send(AppEvent::MediaFallback(Some(session)));
                                if art_try.as_deref() != Some(&key) {
                                    art_try = Some(key);
                                    fetch_kuwo_details(title, artist, track_key, sink.clone());
                                }
                            }
                        } else if had_process || shown.is_some() {
                            had_process = false;
                            shown = None;
                            art_try = None;
                            lyric_try = None;
                            sink.send(AppEvent::MediaFallback(None));
                        }
                        std::thread::sleep(TICK);
                        continue;
                    }
                    had_process = true;
                    if let Some(snap) = read_snapshot() {
                        let key = (snap.rid.clone(), snap.play_tick, snap.playing);
                        if shown.as_ref() != Some(&key) {
                            let is_new_track = shown.as_ref().map(|k| k.0 != snap.rid).unwrap_or(true);
                            shown = Some(key);
                            crate::pinfo!(
                                "bodian: {} - {} ({:.0}s, pos {:.0}s, playing={})",
                                snap.title, snap.artist, snap.duration, snap.position, snap.playing
                            );
                            let timeline = Timeline::new(
                                snap.position,
                                snap.duration,
                                clock::mono(),
                                snap.playing,
                            );
                            let track_key = MediaSession::make_track_key(&snap.title, &snap.artist, "");
                            let session = MediaSession {
                                app_id: APP_ID.into(),
                                app_name: APP_NAME.into(),
                                track_key: track_key.clone(),
                                title: snap.title,
                                artist: snap.artist,
                                album: snap.album.clone(),
                                art: None,
                                art_color: None,
                                timeline,
                                // 波点音乐响应 Windows 系统媒体键（实测通过）。
                                // 拖动进度条需要抢焦点，暂不开放。
                                can_prev: true,
                                can_next: true,
                                can_play_pause: true,
                                can_seek: false,
                                reported_video: false,
                                untitled: false,
                                video_pending: false,
                            };
                            sink.send(AppEvent::MediaFallback(Some(session)));
                            if is_new_track {
                                let art_key = format!("{}|{}", snap.rid, snap.art_url);
                                if art_try.as_deref() != Some(&art_key) {
                                    art_try = Some(art_key);
                                    if !snap.art_url.is_empty() {
                                        fetch_art(snap.art_url.clone(), track_key.clone(), sink.clone());
                                    }
                                }
                                let lyric_key = format!("{}|{}", snap.rid, snap.lyric_url);
                                if lyric_try.as_deref() != Some(&lyric_key) {
                                    lyric_try = Some(lyric_key);
                                    if !snap.lyric_url.is_empty() {
                                        fetch_lyrics(snap.lyric_url.clone(), track_key.clone(), sink.clone());
                                    }
                                }
                            }
                        }
                    }
                    let deadline = std::time::Instant::now() + TICK;
                    while !flag.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                        match cmd_rx.recv_timeout(deadline - std::time::Instant::now()) {
                            Ok(cmd) => {
                                if matches!(cmd, MediaCmd::PlayPause | MediaCmd::Next | MediaCmd::Prev) {
                                    send_media_key(&cmd);
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                }
            })?;
        Ok(Self { stop, cmd_tx, thread: Some(thread) })
    }
}

/// 当前正在播放的一首歌（从日志还原）。
struct Snapshot {
    rid: String,
    title: String,
    artist: String,
    album: String,
    art_url: String,
    /// 波点音乐官方歌词接口（日志里带 rid），返回 base64 编码的同步 LRC。
    lyric_url: String,
    duration: f64,
    playing: bool,
    position: f64,
    /// 识别「哪一次播放」的时间戳（毫秒级当天秒数），用于去重。
    play_tick: i64,
}

/// `歌曲的完整参数信息:{...}` 里的专辑与封面。
#[derive(Clone, Default)]
struct SongInfo {
    artist: String,
    album: String,
    art_url: String,
}

fn log_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let p = std::path::Path::new(&base)
        .join("cn.wenyu.bodian")
        .join("bodian_pc")
        .join("bdlog")
        .join("log_0.log");
    p.exists().then_some(p)
}

fn read_snapshot() -> Option<Snapshot> {
    let path = log_path()?;
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(&path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    // 第一行的开头可能被截断，丢掉它。
    let lines: Vec<&str> = text.lines().collect();
    let lines = if start > 0 && lines.len() > 1 { &lines[1..] } else { &lines[..] };
    parse_lines(lines)
}

fn parse_lines(lines: &[&str]) -> Option<Snapshot> {
    // parse_tick 只算当天秒数，跨天的旧日志混进来会让时间比较错乱。
    let today = lines
        .iter()
        .rev()
        .find_map(|l| l.get(..10).filter(|d| d.as_bytes().get(4) == Some(&b'-')))
        .unwrap_or("");

    // 歌词请求 URL 里带着 rid 和歌手；play/getPlayInfo 给出即将播放的 rid 和歌名；
    // _playSongInPlayer 全曲播放 才真正确认「这一首开始播了」。
    let mut lyric_artists: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut lyric_urls: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut song_infos: std::collections::HashMap<String, SongInfo> = std::collections::HashMap::new();
    let mut last_play_info: Option<(i64, String, String)> = None; // tick, rid, title
    let mut last_anti_name: Option<(i64, String)> = None;
    let mut current: Option<(i64, String, String, String, SongInfo, String, f64)> = None; // tick, rid, title, artist, info, lyric_url, duration
    let mut events: Vec<(f64, bool)> = Vec::new();

    for line in lines {
        if !line.starts_with(today) {
            continue;
        }
        let Some(tick) = parse_tick(line) else { continue };
        let t = tick as f64 / 1000.0;
        if let Some(pos) = line.find("mlyric.kuwo.cn/mobi.s?") {
            if let Some(q) = line.split("q=").nth(1) {
                let q = q.split(|c: char| c.is_whitespace() || c == '&').next().unwrap_or("");
                if let Some((rid, artist)) = parse_lyric_query(q) {
                    lyric_artists.insert(rid.clone(), artist);
                    let start = line[..pos].rfind("http").unwrap_or(0);
                    let url = line[start..]
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(',');
                    if url.starts_with("http") {
                        lyric_urls.insert(rid, url.to_string());
                    }
                }
            }
        }
        if let Some((rid, info)) = parse_song_info(line) {
            song_infos.insert(rid, info);
        }
        if let Some((rid, title)) = parse_play_info(line) {
            last_play_info = Some((tick, rid, title));
        }
        if let Some(name) = parse_anti_name(line) {
            last_anti_name = Some((tick, name));
        }
        if line.contains("_playSongInPlayer 全曲播放") {
            // 紧邻播放指令之前的 getPlayInfo 才是正在播的那首（后面几行往往是预取下一首）。
            let (rid, title, artist, info, lyric_url) = match &last_play_info {
                Some((info_tick, rid, title)) if tick - info_tick < 2000 => {
                    let info = song_infos.get(rid).cloned().unwrap_or_default();
                    let artist = if !info.artist.is_empty() {
                        info.artist.clone()
                    } else {
                        lyric_artists.get(rid).cloned().unwrap_or_default()
                    };
                    let lyric_url = lyric_urls.get(rid).cloned().unwrap_or_default();
                    (rid.clone(), title.clone(), artist, info, lyric_url)
                }
                _ => match &last_anti_name {
                    Some((name_tick, name)) if tick - name_tick < 2000 => {
                        (String::new(), name.clone(), String::new(), SongInfo::default(), String::new())
                    }
                    _ => (String::new(), String::new(), String::new(), SongInfo::default(), String::new()),
                },
            };
            if !title.is_empty() {
                let dur = parse_duration(line).unwrap_or(0.0);
                current = Some((tick, rid, title, artist, info, lyric_url, dur));
            }
        }
        if let Some(pos) = line.find("mpv playing event=") {
            let rest = &line[pos + "mpv playing event=".len()..];
            if rest.starts_with("true") {
                events.push((t, true));
            } else if rest.starts_with("false") {
                events.push((t, false));
            }
        }
    }

    let (play_tick, rid, title, artist, info, lyric_url, duration) = current?;
    let play_t = play_tick as f64 / 1000.0;
    // 累计每一个播放区间，一直算到当前时刻；之后由 Timeline 按单调时钟外推。
    // 注意终点必须取当前墙上时钟，不能用日志最后一行的时间（暂停时它可能很久不更新）。
    let mut playing = false;
    let mut pos = 0.0_f64;
    let mut last_event_t = play_t;
    let mut seen = false;
    for &(t, state) in events.iter().filter(|(t, _)| *t >= play_t) {
        if seen && playing {
            pos += (t - last_event_t).max(0.0);
        }
        playing = state;
        last_event_t = t;
        seen = true;
    }
    if !seen {
        playing = true;
    }
    if playing {
        let now = crate::clock::local_now();
        let now_t = now.hour as f64 * 3600.0 + now.minute as f64 * 60.0 + now.second as f64;
        pos += (now_t - last_event_t).max(0.0);
    }
    if duration > 0.0 {
        pos = pos.min(duration);
    }
    Some(Snapshot {
        rid,
        title,
        artist,
        album: info.album,
        art_url: info.art_url,
        lyric_url,
        duration,
        playing,
        position: pos.max(0.0),
        play_tick,
    })
}

/// `歌曲的完整参数信息:{id: 65397838, name: 九万字 (念白版), albumId: 8518846,
/// album: 人间不值得, albumPic: https://..., albumPic120: https://..., artist: 黄诗扶, ...}`
fn parse_song_info(line: &str) -> Option<(String, SongInfo)> {
    let p = line.find("歌曲的完整参数信息:{")? + "歌曲的完整参数信息:{".len();
    let rest = &line[p..];
    let body = rest.split('}').next().unwrap_or(rest);
    let mut fields = std::collections::HashMap::new();
    for pair in body.split(", ") {
        let Some((k, v)) = pair.split_once(": ") else { continue };
        fields.insert(k.trim(), v.trim());
    }
    let rid = fields.get("id")?.to_string();
    if rid.is_empty() || !rid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let art_url = fields
        .get("albumPic120")
        .or_else(|| fields.get("albumPic"))
        .filter(|u| u.starts_with("http"))
        .copied()
        .unwrap_or_default()
        .to_string();
    Some((
        rid,
        SongInfo {
            artist: fields.get("artist").copied().unwrap_or_default().to_string(),
            album: fields.get("album").copied().unwrap_or_default().to_string(),
            art_url,
        },
    ))
}

/// 波点音乐的歌词接口返回 `{"code":200,"data":{"content":"<base64 LRC>"}}`。
fn decode_kuwo_lrc(body: &str) -> Option<notchi_core::lrc::Lyrics> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    if v.get("code").and_then(|c| c.as_i64()) != Some(200) {
        return None;
    }
    let b64 = v.get("data")?.get("content")?.as_str()?;
    let raw = base64_decode(b64)?;
    let text = String::from_utf8_lossy(&raw);
    let lyrics = notchi_core::lrc::parse_lrc(&text);
    (!lyrics.is_empty()).then_some(lyrics)
}

/// 在独立线程取官方同步歌词，成功后交给 Notchi 的歌词状态机。
fn fetch_lyrics(url: String, track_key: String, sink: EventSink) {
    let _ = std::thread::Builder::new()
        .name("notchi-bodian-lrc".into())
        .spawn(move || {
            crate::services::background_thread();
            let _com = crate::services::imaging::ComInit::new(
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
            let Ok(client) = http::Client::new("Notchi/0.2.0 (bodian lyrics)") else {
                return;
            };
            match client.get(&url, Duration::from_secs(8)) {
                Ok(resp) if resp.status == 200 => {
                    if let Some(lyrics) = decode_kuwo_lrc(&resp.body) {
                        sink.send(AppEvent::Lyrics {
                            track_key,
                            result: LyricsResult::Found {
                                lyrics,
                                source: LYRICS_SOURCE.into(),
                            },
                        });
                    }
                }
                Ok(resp) => crate::pwarn!("bodian: lyrics HTTP {}", resp.status),
                Err(e) => crate::pwarn!("bodian: lyrics fetch failed ({e})"),
            }
        });
}

/// 在独立线程下载并解码封面，避免阻塞控制命令。
fn fetch_art(url: String, track_key: String, sink: EventSink) {
    let _ = std::thread::Builder::new()
        .name("notchi-bodian-art".into())
        .spawn(move || {
            crate::services::background_thread();
            let _com = crate::services::imaging::ComInit::new(
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
            let Ok(client) = http::Client::new("Notchi/0.2.0 (bodian art)") else {
                return;
            };
            match client.get_bytes(&url, ART_TIMEOUT) {
                Ok((200, bytes)) => match crate::services::imaging::decode_art(&bytes, ART_SIDE_PX) {
                    Ok(img) => sink.send(AppEvent::MediaArt { track_key, art: Some(img) }),
                    Err(e) => crate::pwarn!("bodian: art decode failed ({e})"),
                },
                Ok((status, _)) => crate::pwarn!("bodian: art HTTP {status}"),
                Err(e) => crate::pwarn!("bodian: art download failed ({e})"),
            }
        });
}

/// 发送 Windows 全局媒体键，波点音乐实测响应。
fn send_media_key(cmd: &MediaCmd) {
    use windows::Win32::UI::Input::KeyboardAndMouse::keybd_event;
    let vk = match cmd {
        MediaCmd::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaCmd::Next => VK_MEDIA_NEXT_TRACK,
        MediaCmd::Prev => VK_MEDIA_PREV_TRACK,
        MediaCmd::Seek(_) => return,
    };
    unsafe {
        keybd_event(vk, 0, windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS::default(), 0);
        keybd_event(vk, 0, windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_KEYUP, 0);
    }
}

/// 日志行开头 `2026-12-28 09:29:43.321` → 当天毫秒数（只用于同一天内比较）。
fn parse_tick(line: &str) -> Option<i64> {
    let b = line.as_bytes();
    if b.len() < 23 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |s: &str| s.parse::<i64>().ok();
    let hh = num(&line[11..13])?;
    let mm = num(&line[14..16])?;
    let ss = num(&line[17..19])?;
    let ms = num(&line[20..23])?;
    Some(((hh * 60 + mm) * 60 + ss) * 1000 + ms)
}

fn parse_duration(line: &str) -> Option<f64> {
    let p = line.find("xduration=")? + "xduration=".len();
    let rest = &line[p..];
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let ms: f64 = rest[..end].parse().ok()?;
    Some(ms / 1000.0)
}

/// 解码 `mlyric.kuwo.cn` 的 base64 `q` 参数，取 `rid` 与 `artist`。
fn parse_lyric_query(q: &str) -> Option<(String, String)> {
    let raw = base64_decode(q)?;
    let s = String::from_utf8_lossy(&raw);
    let mut rid = None;
    let mut artist = None;
    for pair in s.split('&') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        match k {
            "rid" => rid = Some(v.to_string()),
            "artist" => artist = Some(percent_decode(v)),
            _ => {}
        }
    }
    let rid = rid?;
    (!rid.is_empty()).then(|| (rid, artist.unwrap_or_default()))
}

/// `play/getPlayInfo [Song.getPlayInfo:1011] 451005008:万千花蕊慈母悲哀 (cover: 黄又又) quality=2 ...`
fn parse_play_info(line: &str) -> Option<(String, String)> {
    let p = line.find("play/getPlayInfo [")?;
    let rest = &line[p..];
    let start = rest.find("] ")? + 2;
    let body = &rest[start..];
    let colon = body.find(':')?;
    let rid = body[..colon].trim();
    if rid.is_empty() || !rid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let after = &body[colon + 1..];
    let end = after.find(" quality=").unwrap_or(after.len());
    let title = after[..end].trim();
    (!title.is_empty()).then(|| (rid.to_string(), title.to_string()))
}

/// `play_plugin/antiStealing [...] 播放 防盗链成功 name:你怎么舍得我难过 url:...`
fn parse_anti_name(line: &str) -> Option<String> {
    let p = line.find("播放 防盗链")?;
    let rest = &line[p..];
    let s = rest.find("name:")? + 5;
    let e = rest[s..].find(" url:").map(|i| s + i).unwrap_or(rest.len());
    let name = rest[s..e].trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push(h * 16 + l);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.bytes() {
        if c == b'=' || c == b'\r' || c == b'\n' {
            continue;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// 找指定 exe 的进程号（只读进程路径）。
fn find_pid(exe: &str) -> Option<u32> {
    let needle = format!("\\{exe}");
    let mut pids = vec![0u32; 1024];
    let mut needed = 0u32;
    let ok = unsafe {
        EnumProcesses(pids.as_mut_ptr(), (pids.len() * std::mem::size_of::<u32>()) as u32, &mut needed)
    }
    .is_ok();
    if !ok {
        return None;
    }
    let n = (needed as usize / std::mem::size_of::<u32>()).min(pids.len());
    for &pid in &pids[..n] {
        if pid == 0 {
            continue;
        }
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
            continue;
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let r = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
        };
        unsafe {
            let _ = CloseHandle(process);
        }
        if r.is_ok() {
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            if path.to_ascii_lowercase().contains(&needle) {
                return Some(pid);
            }
        }
    }
    None
}

fn bodian_running() -> bool {
    find_pid("bodian_pc.exe").is_some()
}

struct WindowCtx {
    pid: u32,
    title: Option<String>,
}

unsafe extern "system" fn enum_kwmusic_window(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: LPARAM,
) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut WindowCtx);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != ctx.pid {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let got = GetWindowTextW(hwnd, &mut buf);
    if got > 0 {
        let title = String::from_utf16_lossy(&buf[..got as usize]);
        if title.contains("酷我音乐") {
            ctx.title = Some(title);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// 从酷我窗口标题还原在播歌曲（歌名-歌手-酷我音乐）。
fn kwmusic_snapshot() -> Option<(String, String)> {
    let pid = find_pid("kwmusic.exe")?;
    let mut ctx = WindowCtx { pid, title: None };
    unsafe {
        let _ = EnumWindows(Some(enum_kwmusic_window), LPARAM(&mut ctx as *mut _ as isize));
    }
    parse_kwmusic_title(ctx.title?.as_str())
}

fn parse_kwmusic_title(title: &str) -> Option<(String, String)> {
    let t = title.trim();
    let body = t.strip_suffix("酷我音乐")?.trim_end();
    let body = body.trim_end_matches('-').trim_end();
    let (song, artist) = body.rsplit_once('-')?;
    let song = song.trim();
    let artist = artist.trim();
    (!song.is_empty() && !artist.is_empty()).then(|| (song.to_string(), artist.to_string()))
}

unsafe extern "system" fn enum_netease_window(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: LPARAM,
) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut WindowCtx);
    // 主窗口类名固定，桌面歌词等辅助窗口不是这个类。
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut cls);
    if n <= 0 || String::from_utf16_lossy(&cls[..n as usize]) != "OrpheusBrowserHost" {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; len as usize + 1];
    let got = GetWindowTextW(hwnd, &mut buf);
    if got > 0 {
        let title = String::from_utf16_lossy(&buf[..got as usize]);
        if parse_netease_title(&title).is_some() {
            ctx.title = Some(title);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// 从网易云主窗口标题还原在播歌曲（「歌名 - 歌手」）。
fn netease_snapshot() -> Option<(String, String)> {
    if find_pid("cloudmusic.exe").is_none() {
        return None;
    }
    let mut ctx = WindowCtx { pid: 0, title: None };
    unsafe {
        let _ = EnumWindows(Some(enum_netease_window), LPARAM(&mut ctx as *mut _ as isize));
    }
    parse_netease_title(ctx.title?.as_str())
}

fn parse_netease_title(title: &str) -> Option<(String, String)> {
    let t = title.trim();
    if t.is_empty() || t == "网易云音乐" {
        return None;
    }
    let (song, artist) = t.rsplit_once(" - ")?;
    let song = song.trim();
    let artist = artist.trim();
    (!song.is_empty() && !artist.is_empty()).then(|| (song.to_string(), artist.to_string()))
}

/// 用网易云公开接口补酷我的封面、时长和同步歌词。
fn fetch_kuwo_details(title: String, artist: String, track_key: String, sink: EventSink) {
    let _ = std::thread::Builder::new()
        .name("notchi-kuwo-detail".into())
        .spawn(move || {
            crate::services::background_thread();
            let _com = http::MtaGuard::new();
            let Ok(client) = http::Client::new("Notchi/0.2.0 (kuwo fallback)") else { return };
            let Some(info) = lyrics_cn::fetch_detail(&client, &title, &artist) else { return };
            if let Some(url) = info.art_url {
                fetch_art(url, track_key.clone(), sink.clone());
            }
            if let Some(dur) = info.duration_s {
                sink.send(AppEvent::MediaTimeline {
                    track_key: track_key.clone(),
                    timeline: Timeline::new(0.0, dur, clock::mono(), true),
                });
            }
            if let Some(lyrics) = notchi_core::lyrics_cache::lyrics_for(&info.record, info.duration_s.unwrap_or(0.0) as u32) {
                sink.send(AppEvent::Lyrics {
                    track_key,
                    result: LyricsResult::Found {
                        lyrics,
                        source: lyrics_cn::SOURCE.into(),
                    },
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kwmusic_title() {
        assert_eq!(
            parse_kwmusic_title("离别开出花-就是南方凯-酷我音乐"),
            Some(("离别开出花".into(), "就是南方凯".into()))
        );
        assert_eq!(
            parse_kwmusic_title("逆流成河 - 金南玲 - 酷我音乐"),
            Some(("逆流成河".into(), "金南玲".into()))
        );
        assert_eq!(parse_kwmusic_title("酷我音乐"), None);
    }

    #[test]
    fn parses_netease_title() {
        assert_eq!(
            parse_netease_title("With - RESCENE"),
            Some(("With".into(), "RESCENE".into()))
        );
        // 歌名自身带「 - 」时从右往左取歌手。
        assert_eq!(
            parse_netease_title("A - B - 林俊杰"),
            Some(("A - B".into(), "林俊杰".into()))
        );
        assert_eq!(parse_netease_title("网易云音乐"), None);
        assert_eq!(parse_netease_title(""), None);
    }

    #[test]
    fn decodes_lyric_query() {
        // type=lyric&req=2&lrcx=1&rid=220377&songname=%E4%BD%A0%E6%80%8E%E4%B9%88%E8%88%8D%E5%BE%97%E6%88%91%E9%9A%BE%E8%BF%87&artist=%E9%BB%84%E5%93%81%E6%BA%90
        let q = "dHlwZT1seXJpYyZyZXE9MiZscmN4PTEmcmlkPTIyMDM3NyZzb25nbmFtZT0lRTQlQkQlQTAlRTYlODAlOEUlRTQlQjklODglRTglODglOEQlRTUlQkUlOTclRTYlODglOTElRTklOUElQkUlRTglQkYlODcmYXJ0aXN0PSVFOSVCQiU4NCVFNSU5MyU4MSVFNiVCQSU5MCZjb3JwPWt1d28mZnJvbWNoYW5uZWw9Ym9kaWFu";
        assert_eq!(parse_lyric_query(q), Some(("220377".into(), "黄品源".into())));
    }

    #[test]
    fn parses_song_info() {
        let line = "2026-12-28 09:47:46.690 [I] 歌曲的完整参数信息:{id: 65397838, name: 九万字 (念白版), albumId: 8518846, album: 人间不值得, albumPic: https://img4.kuwo.cn/star/albumcover/800/38/17/3038540326.webp, albumPic120: https://img4.kuwo.cn/star/albumcover/240/38/17/3038540326.webp, artist: 黄诗扶, artistId: 3133317}";
        let (rid, info) = parse_song_info(line).unwrap();
        assert_eq!(rid, "65397838");
        assert_eq!(info.artist, "黄诗扶");
        assert_eq!(info.album, "人间不值得");
        assert_eq!(info.art_url, "https://img4.kuwo.cn/star/albumcover/240/38/17/3038540326.webp");
    }

    #[test]
    fn decodes_kuwo_lrc() {
        // [ti:九万字 (念白版)]\n[00:00.000]九万字
        let b64 = "W3RpOuS5neS4h+WtlyAo5b+155m954mIKV0KWzAwOjAwLjAwMF3kuZ3kuIflrZc=";
        let body = format!(r#"{{"code":200,"data":{{"content":"{b64}"}}}}"#);
        let lyrics = decode_kuwo_lrc(&body).unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "九万字");
    }

    #[test]
    fn parses_tick_and_duration() {
        let line = "2026-12-28 09:29:43.321 [I] _playSongInPlayer 全曲播放 http://127.0.0.1:58718/vod.p2p.com/...&xduration=292000&xvsdls=1";
        assert_eq!(parse_tick(line), Some((9 * 3600 + 29 * 60 + 43) * 1000 + 321));
        assert_eq!(parse_duration(line), Some(292.0));
    }

    #[test]
    fn picks_the_song_actually_playing_not_prefetched_lyrics() {
        let q1 = "dHlwZT1seXJpYyZyZXE9MiZscmN4PTEmcmlkPTIyMDM3NyZzb25nbmFtZT0lRTQlQkQlQTAlRTYlODAlOEUlRTQlQjklODglRTglODglOEQlRTUlQkUlOTclRTYlODglOTElRTklOUElQkUlRTglQkYlODcmYXJ0aXN0PSVFOSVCQiU4NCVFNSU5MyU4MSVFNiVCQSU5MCZjb3JwPWt1d28mZnJvbWNoYW5uZWw9Ym9kaWFu";
        let q2 = "dHlwZT1seXJpYyZyZXE9MiZscmN4PTEmcmlkPTQ1MTAwNTAwOCZzb25nbmFtZT0lRTQlQjglODclRTUlOEQlODMlRTglOEElQjElRTglOTUlOEElRTYlODUlODglRTYlQUYlOEQlRTYlODIlQjIlRTUlOTMlODArJTI4Y292ZXIlM0ErJUU5JUJCJTg0JUU1JThGJTg4JUU1JThGJTg4JTI5JmFydGlzdD0lRTYlQUYlOTIlRTglOEQlQUYmY29ycD1rdXdvJmZyb21jaGFubmVsPWJvZGlhbg==";
        let lines = vec![
            // 昨天的事件时间（23:59）比今天上午大，必须忽略
            "2026-12-27 23:59:59.000 [I] mpv playing event=true".into(),
            format!("2026-12-28 09:29:42.575 [I] uri: http://mlyric.kuwo.cn/mobi.s?f=bodian&q={q1}"),
            format!("2026-12-28 09:29:42.693 [I] uri: http://mlyric.kuwo.cn/mobi.s?f=bodian&q={q2}"),
            "2026-12-28 09:29:43.147 [I] play/getPlayInfo [Song.getPlayInfo:1011] 220377:你怎么舍得我难过 quality=2 format=ogg bitrate=192".into(),
            "2026-12-28 09:29:43.319 [I] play_plugin/antiStealing [AntiStealing.request:51] 播放 防盗链成功 name:你怎么舍得我难过 url:http://bd-er.kuwo.cn/.../O600003dXWdk25jdR1.ogg".into(),
            "2026-12-28 09:29:43.321 [I] _playSongInPlayer 全曲播放 http://127.0.0.1:58718/vod.p2p.com/...&xduration=292000&xvsdls=1".into(),
            "2026-12-28 09:29:51.682 [I] mpv playing event=true".into(),
            "2026-12-28 09:29:52.000 [I] uri: https://bd-api.kuwo.cn/api/service/playlist/2401932/musicList".into(),
            // 切歌：预取的歌词不会再拉，getPlayInfo 才是准的
            "2026-12-28 09:34:44.160 [I] 歌曲的完整参数信息:{id: 451005008, name: 万千花蕊慈母悲哀 (cover: 黄又又), albumId: 103543021, album: 测试专辑, albumPic: https://img4.kuwo.cn/star/albumcover/800/x.webp, albumPic120: https://img4.kuwo.cn/star/albumcover/240/x.webp, artist: 毒药, artistId: 1}".into(),
            "2026-12-28 09:34:44.168 [I] play/getPlayInfo [Song.getPlayInfo:1011] 451005008:万千花蕊慈母悲哀 (cover: 黄又又) quality=2 format=mp3 bitrate=320".into(),
            "2026-12-28 09:34:44.168 [I] play_plugin/antiStealing [AntiStealing.request:40] 播放 防盗链复用 name:万千花蕊慈母悲哀 (cover: 黄又又) url:http://bd-bj.kuwo.cn/.../288147102.mp3".into(),
            "2026-12-28 09:34:44.169 [I] _playSongInPlayer 全曲播放 http://127.0.0.1:58718/vod.p2p.com/...&xduration=235000&xvsdls=1".into(),
            "2026-12-28 09:34:44.172 [I] mpv playing event=true".into(),
            "2026-12-28 09:34:44.305 [I] play/getPlayInfo [Song.getPlayInfo:1011] 222709396:独角戏 quality=2 format=mp3 bitrate=320".into(),
        ];
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let snap = parse_lines(&refs).unwrap();
        assert_eq!(snap.rid, "451005008");
        assert_eq!(snap.title, "万千花蕊慈母悲哀 (cover: 黄又又)");
        assert_eq!(snap.artist, "毒药");
        assert_eq!(snap.album, "测试专辑");
        assert_eq!(snap.art_url, "https://img4.kuwo.cn/star/albumcover/240/x.webp");
        assert_eq!(snap.duration, 235.0);
        assert!(snap.position > 0.0 && snap.position <= 235.0);
        assert!(snap.playing);
    }
}
