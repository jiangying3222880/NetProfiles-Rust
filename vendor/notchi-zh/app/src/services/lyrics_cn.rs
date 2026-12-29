//! 中文歌同步歌词兜底：网易云公开搜索 + 歌词接口。
//!
//! LRCLIB 对中文曲库覆盖很低，国内播放器（酷我、酷狗、网易云、QQ音乐等）
//! 通过 SMTC 报上来的歌名/歌手往往在 LRCLIB 查不到。这里只发送歌名和歌手
//! 到 `music.163.com`，取回标准同步 LRC 后包装成 `LrclibRecord` 复用现有
//! 缓存与状态机。任何一步失败都安静返回 `None`，由 LRCLIB 继续兜底。

use crate::services::http::Client;
use notchi_core::lrclib::LrclibRecord;
use std::time::Duration;

pub const SOURCE: &str = "网易云音乐";
const SEARCH_URL: &str = "https://music.163.com/api/search/get";
const LYRIC_URL: &str = "https://music.163.com/api/song/lyric";
const TIMEOUT: Duration = Duration::from_secs(6);
const LIMIT: usize = 6;

/// 标题或歌手含中日韩文字时，优先走网易云。
pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        ('\u{3040}'..='\u{30FF}').contains(&c) // 日文假名
            || ('\u{3400}'..='\u{9FFF}').contains(&c) // CJK 汉字
            || ('\u{AC00}'..='\u{D7AF}').contains(&c) // 韩文
            || ('\u{F900}'..='\u{FAFF}').contains(&c) // CJK 兼容汉字
    })
}

/// 一首中文歌的详细信息（供窗口标题适配器补封面与时长）。
pub struct CnTrack {
    pub record: LrclibRecord,
    pub art_url: Option<String>,
    pub duration_s: Option<f64>,
}

/// 查同步 LRC。返回已包装的记录，失败返回 `None`。
pub fn fetch(client: &Client, title: &str, artist: &str) -> Option<LrclibRecord> {
    fetch_detail(client, title, artist).map(|t| t.record)
}

/// 查同步 LRC，并附带封面 URL 与时长（供不报 SMTC 的播放器补显示）。
pub fn fetch_detail(client: &Client, title: &str, artist: &str) -> Option<CnTrack> {
    let (id, name, art, art_url) = find_song(client, title, artist)?;
    // 封面与时长来自歌曲详情接口（搜索接口不带 picUrl）。
    let (duration_s, detail_pic) = song_detail(client, id).unwrap_or((None, None));
    let art_url = art_url.or(detail_pic);
    // 歌词拿不到不拖累封面与时长。
    let lrc = song_lrc(client, id);
    let record = LrclibRecord {
        id,
        track_name: name,
        artist_name: art,
        album_name: None,
        duration: duration_s,
        instrumental: false,
        plain_lyrics: None,
        synced_lyrics: lrc,
    };
    Some(CnTrack { record, art_url, duration_s })
}

/// 只按歌名/歌手找曲目 id、规范名、歌手与封面 URL。
fn find_song(client: &Client, title: &str, artist: &str) -> Option<(i64, String, String, Option<String>)> {
    let wanted_title = norm(title);
    if wanted_title.is_empty() {
        return None;
    }
    let wanted_artist = norm(artist);
    let term = if artist.trim().is_empty() {
        title.trim().to_string()
    } else {
        format!("{} {}", title.trim(), artist.trim())
    };
    let search_url = format!("{SEARCH_URL}?s={}&type=1&limit={LIMIT}", percent_encode(&term));
    let resp = client.get(&search_url, TIMEOUT).ok()?;
    if resp.status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let songs = v.get("result")?.get("songs")?.as_array()?;

    // 先找歌名和歌手都吻合的，再放宽到歌名吻合。
    let mut best: Option<(i64, String, String, Option<String>, u8)> = None;
    for song in songs {
        let Some(id) = song.get("id").and_then(|x| x.as_i64()) else { continue };
        let name = song.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let art = song
            .get("artists")
            .and_then(|x| x.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.get("name"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        let pic = song
            .get("album")
            .and_then(|x| x.get("picUrl").or_else(|| x.get("blurPicUrl")))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.replace("http://", "https://"));
        let n = norm(name);
        let a = norm(art);
        let title_score = if n == wanted_title {
            3
        } else if n.contains(&wanted_title) || wanted_title.contains(&n) {
            2
        } else {
            continue;
        };
        let artist_score = if wanted_artist.is_empty() {
            1
        } else if a == wanted_artist || a.contains(&wanted_artist) || wanted_artist.contains(&a) {
            2
        } else {
            0
        };
        // 歌手明确写了却不匹配时，只在歌名精确命中的情况下勉强接受。
        if artist_score == 0 && title_score < 3 {
            continue;
        }
        let score = title_score * 10 + artist_score;
        if best.as_ref().is_none_or(|(_, _, _, _, s)| score > *s) {
            best = Some((id, name.to_string(), art.to_string(), pic, score));
        }
    }
    let (id, name, art, pic, _) = best?;
    Some((id, name, art, pic))
}

/// 歌曲详情接口：时长（秒）与专辑封面 URL。
fn song_detail(client: &Client, id: i64) -> Option<(Option<f64>, Option<String>)> {
    let url = format!("https://music.163.com/api/song/detail?ids=[{id}]");
    let resp = client.get(&url, TIMEOUT).ok()?;
    if resp.status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let song = v.get("songs")?.as_array()?.first()?;
    let ms = song.get("duration").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let pic = song
        .get("album")
        .and_then(|x| x.get("picUrl").or_else(|| x.get("blurPicUrl")))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.replace("http://", "https://"));
    Some(((ms > 0.0).then_some(ms / 1000.0), pic))
}

fn song_lrc(client: &Client, id: i64) -> Option<String> {
    let lyric_url = format!("{LYRIC_URL}?id={id}&lv=1&kv=1&tv=-1");
    let resp = client.get(&lyric_url, TIMEOUT).ok()?;
    if resp.status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&resp.body).ok()?;
    let lrc = v.get("lrc")?.get("lyric")?.as_str()?.trim();
    if lrc.is_empty() {
        return None;
    }
    let parsed = notchi_core::lrc::parse_lrc(lrc);
    (parsed.synced && parsed.text_lines() >= 2).then_some(())?;
    Some(lrc.to_string())
}

/// 归一歌名/歌手：去掉空白、括号后缀与大小写差异。
fn norm(s: &str) -> String {
    let mut out = String::new();
    let mut depth: u8 = 0;
    for c in s.chars() {
        match c {
            '(' | '（' | '[' | '【' => depth = depth.saturating_add(1),
            ')' | '）' | ']' | '】' => depth = depth.saturating_sub(1),
            _ if depth == 0 && !c.is_whitespace() => out.extend(c.to_lowercase()),
            _ => {}
        }
    }
    out
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_cjk() {
        assert!(has_cjk("九万字"));
        assert!(has_cjk("アイドル"));
        assert!(!has_cjk("Bohemian Rhapsody"));
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(norm("九万字 (念白版)"), norm("九万字"));
        assert_eq!(norm("Hello  World"), "helloworld");
        assert_eq!(norm("【翻唱】起风了"), "起风了");
    }

    #[test]
    #[ignore = "requires internet"]
    fn online_netease_lookup() {
        let _com = crate::services::http::MtaGuard::new();
        let client = crate::services::http::Client::new("Notchi/0.2.0 (Windows)").unwrap();
        let rec = fetch(&client, "九万字", "黄诗扶").expect("NetEase lookup failed");
        assert!(rec.has_synced());
        println!("got {} - {} ({} chars)", rec.track_name, rec.artist_name, rec.synced_lyrics.unwrap().len());
    }
}
