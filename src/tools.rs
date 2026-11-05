//! 工具层：IP/掩码数学、Ping 目标展开、TCP 端口扫描（纯 std，无第三方依赖）。
//! UDP 探测见 udpprobe.rs（需要按端口选载荷，逻辑更重，单独成模块）

use std::net::TcpStream;
use std::time::Duration;

// ---------- IP / 掩码 ----------

pub fn parse_ipv4(s: &str) -> Option<u32> {
    let p: Vec<&str> = s.trim().split('.').collect();
    if p.len() != 4 {
        return None;
    }
    let mut v: u32 = 0;
    for x in p {
        let n: u32 = x.parse().ok()?;
        if n > 255 {
            return None;
        }
        v = (v << 8) | n;
    }
    Some(v)
}

pub fn u32_to_ip(v: u32) -> String {
    format!("{}.{}.{}.{}", (v >> 24) & 255, (v >> 16) & 255, (v >> 8) & 255, v & 255)
}

/// 掩码 → 位数（"24" 或 "255.255.255.0" 均可），非法返回 0
pub fn mask_to_bits(m: &str) -> u32 {
    let m = m.trim();
    if let Ok(bits) = m.parse::<u32>() {
        if (1..=32).contains(&bits) {
            return bits;
        }
        return 0;
    }
    let Some(v) = parse_ipv4(m) else { return 0 };
    // 掩码必须是"高位连续 1、其余全 0"：v 必须恰好等于 MAX << (32-ones)
    // （旧写法用 reverse_bits 判断，对 /17~/32 全部误判为非法，已修）
    let ones = v.leading_ones();
    if ones == 0 {
        return 0;
    }
    if ones == 32 {
        return if v == u32::MAX { 32 } else { 0 };
    }
    if v != (u32::MAX << (32 - ones)) {
        return 0;
    }
    ones
}

pub fn bits_to_mask(bits: u32) -> String {
    if bits == 0 {
        return "0.0.0.0".into();
    }
    u32_to_ip(u32::MAX << (32 - bits.min(32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_to_bits_all_prefixes() {
        // 修复过 /17~/32 全返回 0 的 bug，这里全部 32 个前缀逐一回归
        for bits in 1..=32u32 {
            let m = bits_to_mask(bits);
            assert_eq!(mask_to_bits(&m), bits, "点分掩码 {} 应等于 /{}", m, bits);
        }
    }

    #[test]
    fn mask_to_bits_numeric_and_invalid() {
        assert_eq!(mask_to_bits("24"), 24);
        assert_eq!(mask_to_bits("32"), 32);
        assert_eq!(mask_to_bits("0"), 0);
        assert_eq!(mask_to_bits("33"), 0);
        assert_eq!(mask_to_bits("abc"), 0);
        // 非连续掩码必须拒绝
        assert_eq!(mask_to_bits("255.0.255.0"), 0);
        assert_eq!(mask_to_bits("255.255.0.255"), 0);
        assert_eq!(mask_to_bits(""), 0);
    }

    #[test]
    fn parse_ipv4_and_expand() {
        assert_eq!(parse_ipv4("192.168.1.1"), Some(0xC0A80101));
        assert_eq!(parse_ipv4("256.1.1.1"), None);
        assert_eq!(parse_ipv4("1.2.3"), None);
        let list = expand_targets("192.168.1.250-254", 100).unwrap();
        assert_eq!(list.len(), 5);
        assert_eq!(list[0], "192.168.1.250");
        let list = expand_targets("192.168.1.0/30", 100).unwrap();
        assert_eq!(list, vec!["192.168.1.1", "192.168.1.2"]);
        assert!(expand_targets("192.168.*.1", 10).is_err(), "通配展开超过上限要报错");
    }

    #[test]
    fn tcp_probe_rejects_garbage() {
        // 修复过"解析失败回退 127.0.0.1"的 bug：垃圾目标必须直接失败
        assert!(!tcp_probe("不是IP", 80, 100));
    }
}

/// 展开扫描目标：CIDR（192.168.1.0/24）、范围（a.b.c.1-254）、通配（192.168.1.*）、单 IP
pub fn expand_targets(input: &str, max: usize) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for raw in input.split([',', ';', ' ', '\t', '\r', '\n', '，', '；', '、']) {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(slash) = t.find('/') {
            let base = parse_ipv4(&t[..slash]).ok_or(format!("无法识别: {}", t))?;
            let bits: u32 = t[slash + 1..].parse().map_err(|_| format!("无法识别: {}", t))?;
            if bits > 32 {
                return Err(format!("无法识别: {}", t));
            }
            let mask = if bits == 0 { 0u32 } else { u32::MAX << (32 - bits) };
            let net = base & mask;
            let bc = net | !mask;
            let (start, end) = if bits <= 30 { (net + 1, bc - 1) } else { (net, bc) };
            if end < start || (end - start) as usize + 1 > max {
                return Err(format!("范围太大: {}（最多 {} 个地址）", t, max));
            }
            let mut v = start;
            loop {
                out.push(u32_to_ip(v));
                if v == end {
                    break;
                }
                v += 1;
            }
        } else if t.contains('*') {
            let dot = t.rfind('.').ok_or(format!("无法识别: {}", t))?;
            let pre = format!("{}.", &t[..dot + 1]);
            for i in 1..=254 {
                let s = format!("{}{}", pre, i);
                if parse_ipv4(&s).is_some() {
                    out.push(s);
                }
            }
        } else if let Some(dash) = t.find('-') {
            let a = parse_ipv4(&t[..dash].trim()).ok_or(format!("无法识别: {}", t))?;
            let right = t[dash + 1..].trim();
            let b = if right.contains('.') {
                parse_ipv4(right).ok_or(format!("无法识别: {}", t))?
            } else {
                let last: u32 = right.parse().map_err(|_| format!("无法识别: {}", t))?;
                if last > 255 {
                    return Err(format!("无法识别: {}", t));
                }
                (a & 0xFFFFFF00) | last
            };
            if b < a {
                return Err(format!("起止颠倒: {}", t));
            }
            if (b - a) as usize + 1 > max {
                return Err(format!("范围太大: {}（最多 {} 个地址）", t, max));
            }
            let mut v = a;
            loop {
                out.push(u32_to_ip(v));
                if v == b {
                    break;
                }
                v += 1;
            }
        } else {
            parse_ipv4(t).ok_or(format!("无法识别: {}", t))?;
            out.push(t.to_string());
        }
    }
    if out.is_empty() {
        return Err("没有解析出任何地址".into());
    }
    Ok(out)
}

// ---------- 端口解析与扫描 ----------

/// "80,443,1000-2000" → 端口列表（去重升序）
pub fn parse_ports(input: &str) -> Result<Vec<u16>, String> {
    let mut out: Vec<u16> = Vec::new();
    for raw in input.split([',', ';', ' ', '，', '；']) {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(dash) = t.find('-') {
            let a: u16 = t[..dash].trim().parse().map_err(|_| format!("端口不合法: {}", t))?;
            let b: u16 = t[dash + 1..].trim().parse().map_err(|_| format!("端口不合法: {}", t))?;
            if a == 0 || b < a {
                return Err(format!("端口不合法: {}", t));
            }
            for p in a..=b {
                out.push(p);
            }
        } else {
            let p: u16 = t.parse().map_err(|_| format!("端口不合法: {}", t))?;
            if p == 0 {
                return Err(format!("端口不合法: {}", t));
            }
            out.push(p);
        }
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err("没有解析出任何端口".into());
    }
    Ok(out)
}

/// TCP connect 扫描：true = 端口开放
pub fn tcp_probe(ip: &str, port: u16, timeout_ms: u32) -> bool {
    // 解析失败直接放弃，绝不能回退扫 127.0.0.1（会误报"开放"）
    let target: std::net::SocketAddr = match format!("{}:{}", ip, port).parse() {
        Ok(t) => t,
        Err(_) => return false,
    };
    TcpStream::connect_timeout(&target, Duration::from_millis(timeout_ms as u64)).is_ok()
}
