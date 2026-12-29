//! 公网 IP 查询（现场调试用：确认为哪条出口线路、是不是 NAT 后面）。
//!
//! 三条铁律：
//! 1. **绝不阻塞 UI** —— 查询只在后台线程跑，结果用 PostMessage 回主线程。
//! 2. **失败就是没有** —— 查不到不弹框、不写错误日志刷屏，界面上直接不显示。
//! 3. **接口要能换** —— 国内网络环境差异大，多个接口按顺序回退，全挂就认了。
//!
//! 走 WinHTTP 而不是 curl.exe：WinHTTP 自动使用 Windows 的代理设置，
//! 用户挂了 Clash/Geph 之类也能通；也不用担心某些精简系统 PATH 里没有 curl。

use std::ffi::c_void;

use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

/// WinHTTP 的状态码查询级别（windows-sys 0.59 未导出该常量，值来自 winhttp.h）
const QUERY_STATUS_CODE_NUM: u32 = 19 | 0x2000_0000;
/// WINHTTP_FLAG_SECURE
const FLAG_SECURE: u32 = 0x0080_0000;

/// 查询结果
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PubIp {
    pub ip: String,
    /// 归属地 + 运营商（接口给不了就为空，例如纯 IP 接口）
    pub location: String,
}

impl PubIp {
    /// 顶部信息条用的短文案
    pub fn short_text(&self) -> String {
        format!("公网 {}", self.ip)
    }

    /// 日志/详情用的完整文案
    pub fn full_text(&self) -> String {
        if self.location.is_empty() {
            format!("公网 IP：{}", self.ip)
        } else {
            format!("公网 IP：{}（{}）", self.ip, self.location)
        }
    }
}

/// 判断一个字符串像不像 IP（IPv4 点分或含冒号的 IPv6）。
///
/// 只做形状校验，不做语义校验：接口回的文本里可能夹带 HTML 错误页、
/// "127.0.0.1" 之类的代理本地地址，形状不对就整条丢弃。
fn looks_like_ip(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.len() > 45 {
        return false;
    }
    if s.contains(':') {
        return s.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
}

/// 从 myip.ipip.net 的响应里取 IP 与归属地：
/// `当前 IP：1.2.3.4  来自于：中国 江西 南昌  电信`
fn parse_ipip(body: &str) -> Option<PubIp> {
    let after = body.split("IP：").nth(1).or_else(|| body.split("IP:").nth(1))?;
    let ip = after.split_whitespace().next()?.trim().to_string();
    if !looks_like_ip(&ip) {
        return None;
    }
    let location = body
        .split("来自于：")
        .nth(1)
        .or_else(|| body.split("来自于:").nth(1))
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    Some(PubIp { ip, location })
}

/// 纯 IP 响应（ip.3322.net、api.ip.sb/ip 等）：整段就是一个地址
fn parse_plain(body: &str) -> Option<PubIp> {
    let t = body.trim();
    // 有的接口会带一行 HTML 开头，只取第一个看起来像 IP 的 token
    let cand = t
        .split_whitespace()
        .find(|x| looks_like_ip(x))
        .map(|s| s.trim_matches(|c: char| !c.is_ascii_hexdigit() && c != '.' && c != ':'))?;
    if !looks_like_ip(cand) {
        return None;
    }
    Some(PubIp { ip: cand.to_string(), location: String::new() })
}

/// 一次 HTTP(S) GET。返回响应体（UTF-8 尽力解码）。
///
/// 超时全部给得很短（连接 3s、收发 4s）：这个功能只是锦上添花，
/// 为了它让用户等十秒是不划算的。
unsafe fn http_get(host: &str, path: &str, secure: bool) -> Option<String> {
    let agent = crate::util::w("NetProfiles/1.0");
    let session = WinHttpOpen(
        agent.as_ptr(),
        0, /* DEFAULT_PROXY：跟随系统代理 */
        std::ptr::null(),
        std::ptr::null(),
        0,
    );
    if session.is_null() {
        return None;
    }
    let host_w = crate::util::w(host);
    let conn = WinHttpConnect(session, host_w.as_ptr(), if secure { 443 } else { 80 }, 0);
    if conn.is_null() {
        WinHttpCloseHandle(session);
        return None;
    }
    let verb = crate::util::w("GET");
    let obj = crate::util::w(path);
    let req = WinHttpOpenRequest(
        conn,
        verb.as_ptr(),
        obj.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        std::ptr::null(),
        if secure { FLAG_SECURE } else { 0 },
    );
    if req.is_null() {
        WinHttpCloseHandle(conn);
        WinHttpCloseHandle(session);
        return None;
    }
    // 解析 2s / 连接 3s / 发送 3s / 接收 4s
    WinHttpSetTimeouts(req, 2000, 3000, 3000, 4000);

    let mut body: Vec<u8> = Vec::new();
    // 不发送 Accept-Encoding：服务器就不压缩，省得自己解 gzip
    let sent = WinHttpSendRequest(req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) != 0
        && WinHttpReceiveResponse(req, std::ptr::null_mut()) != 0;
    if sent {
        let mut status: u32 = 0;
        let mut len: u32 = std::mem::size_of::<u32>() as u32;
        let ok = WinHttpQueryHeaders(
            req,
            QUERY_STATUS_CODE_NUM,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        ) != 0;
        // 非 200 直接放弃（接口会返回 403/502 的 HTML 错误页）
        if ok && status == 200 {
            let mut buf = [0u8; 2048];
            loop {
                let mut read: u32 = 0;
                if WinHttpReadData(req, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read) == 0 {
                    break;
                }
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&buf[..read as usize]);
                // 公网 IP 响应不会超过几 KB，超了说明拿到的不是预期内容
                if body.len() > 8192 {
                    break;
                }
            }
        }
    }

    WinHttpCloseHandle(req);
    WinHttpCloseHandle(conn);
    WinHttpCloseHandle(session);

    if body.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(&body).to_string())
    }
}

/// 一个查询接口：主机、路径、是否 HTTPS、响应解析函数
struct Endpoint {
    host: &'static str,
    path: &'static str,
    secure: bool,
    parse: fn(&str) -> Option<PubIp>,
}

/// 接口表：顺序即优先级。第一个带归属地（现场排障有用），后两个是纯 IP 兜底。
const ENDPOINTS: &[Endpoint] = &[
    Endpoint { host: "myip.ipip.net", path: "/", secure: true, parse: parse_ipip },
    Endpoint { host: "ip.3322.net", path: "/", secure: false, parse: parse_plain },
    Endpoint { host: "api.ip.sb", path: "/ip", secure: true, parse: parse_plain },
];

/// 依次尝试各接口，第一个成功即返回。全部失败返回 None。**阻塞**，勿在 UI 线程调用。
pub fn query() -> Option<PubIp> {
    for ep in ENDPOINTS {
        if let Some(body) = unsafe { http_get(ep.host, ep.path, ep.secure) } {
            if let Some(v) = (ep.parse)(&body) {
                // 代理软件常把出口暴露成 127.0.0.1，这种结果没有意义
                if v.ip != "127.0.0.1" && v.ip != "0.0.0.0" {
                    return Some(v);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipip_response_is_parsed_with_location() {
        let body = "当前 IP：106.7.249.13  来自于：中国 江西 南昌  电信\n";
        let v = parse_ipip(body).expect("应能解析");
        assert_eq!(v.ip, "106.7.249.13");
        assert_eq!(v.location, "中国 江西 南昌 电信");
    }

    #[test]
    fn ipip_response_without_location_still_works() {
        let v = parse_ipip("当前 IP：8.8.8.8").expect("应能解析");
        assert_eq!(v.ip, "8.8.8.8");
        assert!(v.location.is_empty());
    }

    #[test]
    fn html_error_page_is_rejected() {
        assert!(parse_ipip("<html>403 Forbidden</html>").is_none());
        assert!(parse_plain("<html>502 Bad Gateway</html>").is_none());
    }

    #[test]
    fn plain_response_is_trimmed() {
        let v = parse_plain("  106.7.249.13  \n").expect("应能解析");
        assert_eq!(v.ip, "106.7.249.13");
        assert!(v.location.is_empty());
    }

    #[test]
    fn localhost_proxy_address_is_not_a_public_ip() {
        // parse 层不拦（形状合法），由 query() 统一丢弃；这里守住判定函数的口径
        assert!(looks_like_ip("127.0.0.1"));
        assert!(!looks_like_ip("127.0.0.1.1"));
        assert!(!looks_like_ip("abc.def.1.1"));
        assert!(!looks_like_ip(""));
    }

    #[test]
    fn ipv6_shape_is_accepted() {
        assert!(looks_like_ip("2408:8207:1234::1"));
        assert!(!looks_like_ip("2408:8207:1234::g1"));
    }

    /// 真联网测试：默认跳过（离线/无网环境不该失败），
    /// 手工执行 `cargo test live_query -- --ignored --nocapture` 验证接口链路。
    #[test]
    #[ignore]
    fn live_query_works() {
        let v = query().expect("至少一个接口应返回可用结果");
        eprintln!("实查结果: {} / 归属地: {}", v.ip, v.location);
        assert!(looks_like_ip(&v.ip));
    }
}
