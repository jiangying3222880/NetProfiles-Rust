//! 配置级 CSV 导入导出。
//! 列格式与 C# 版《IP配置模板.csv》完全一致（9 列，IP 多值分号分隔）：
//!   分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注
//! 编码：导出 UTF-8 带 BOM（Excel 直接打开不乱码）；导入 UTF-8 失败自动回退 GB18030/GBK。

use crate::store::Profile;

pub const CSV_HEADER: &str = "分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注";

/// 字段含逗号/引号/换行时加引号转义
fn esc(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn profiles_to_csv(ps: &[Profile]) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push_str("\r\n");
    for p in ps {
        let ip = p.ip_text();
        // 多 IP 且各自掩码不同时，掩码列也用分号串起来（与 IP 一一对应）
        let mask = p.mask_text();
        let cols = [
            p.group.as_str(),
            p.name.as_str(),
            p.adapter.as_str(),
            if p.dhcp { "" } else { ip.as_str() },
            if p.dhcp { "" } else { mask.as_str() },
            if p.dhcp { "" } else { p.gateway.as_str() },
            p.dns1.as_str(),
            p.dns2.as_str(),
            p.note.as_str(),
        ];
        out.push_str(&cols.iter().map(|c| esc(c)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

/// 极简 CSV 解析：支持双引号转义（""、内嵌逗号与换行）
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if in_quotes {
            match c {
                '"' => {
                    if it.peek() == Some(&'"') {
                        field.push('"');
                        it.next();
                    } else {
                        in_quotes = false;
                    }
                }
                _ => field.push(c),
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.into_iter().filter(|r| r.iter().any(|f| !f.trim().is_empty())).collect()
}

/// CSV 行 → Profile；列数不足返回 None。IP 列为空 = DHCP 配置。
pub fn row_to_profile(r: &[String]) -> Option<Profile> {
    if r.len() < 9 {
        return None;
    }
    let g = |i: usize| r[i].trim().to_string();
    let mut p = Profile::default();
    p.id = Profile::new_id();
    p.group = g(0);
    p.name = g(1);
    p.adapter = g(2);
    let ips = crate::store::split_list(&r[3]);
    // 掩码列为空时补默认值（与 C# 版 Profile.Mask 的初值 "255.255.255.0" 一致）：
    // 否则静态配置会带着空掩码进 netsh，应用时才炸。
    // 掩码列支持分号多值（多 IP 各自掩码）；数量对不上就只取第一个当统一掩码，不阻断导入。
    let masks = crate::store::split_list(&g(4));
    p.ips = ips;
    if !masks.is_empty() && masks.len() == p.ips.len() {
        // 数量对得上 → 逐条对应
        p.mask = masks[0].clone();
        p.masks = masks;
    } else {
        // 没填或数量对不上 → 所有 IP 共用第一个掩码，masks 留空让执行层退回统一掩码。
        // 绝不按 index 错配（会把 B 网段的掩码套到 A 网段的 IP 上）。
        p.mask = masks.first().cloned().unwrap_or_else(|| "255.255.255.0".to_string());
        p.masks = Vec::new();
    }
    p.gateway = g(5);
    p.dns1 = g(6);
    p.dns2 = g(7);
    p.note = g(8);
    p.dhcp = p.ips.is_empty();
    Some(p)
}

/// CSV 文件字节解码：UTF-8（含 BOM）优先，失败回退 GB18030，再回退 GBK
pub fn decode_csv_bytes(b: &[u8]) -> String {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    let b = if b.starts_with(&[0xEF, 0xBB, 0xBF]) { &b[3..] } else { b };
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    unsafe {
        for cp in [54936 /* GB18030 */, 936 /* GBK */] {
            let n = MultiByteToWideChar(cp, 0, b.as_ptr(), b.len() as i32, std::ptr::null_mut(), 0);
            if n > 0 {
                let mut w = vec![0u16; n as usize];
                MultiByteToWideChar(cp, 0, b.as_ptr(), b.len() as i32, w.as_mut_ptr(), n);
                return String::from_utf16_lossy(&w);
            }
        }
    }
    String::from_utf8_lossy(b).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_roundtrip() {
        let mut p = Profile::default();
        p.group = "监控".into();
        p.name = "站点A,机房".into(); // 含逗号要加引号
        p.adapter = "以太网".into();
        p.ips = vec!["192.168.1.10".into(), "10.1.1.10".into()];
        p.mask = "255.255.255.0".into();
        p.gateway = "192.168.1.1".into();
        p.dns1 = "114.114.114.114".into();
        p.note = "含\"引号\"备注".into();
        let csv = profiles_to_csv(&[p.clone()]);
        let rows = parse_csv(&csv);
        assert_eq!(rows.len(), 2, "表头 + 1 行数据");
        let back = row_to_profile(&rows[1]).unwrap();
        assert_eq!(back.name, "站点A,机房");
        assert_eq!(back.ips, vec!["192.168.1.10".to_string(), "10.1.1.10".to_string()]);
        assert_eq!(back.note, "含\"引号\"备注");
        assert!(!back.dhcp);
    }

    #[test]
    fn empty_ip_means_dhcp() {
        let rows = parse_csv("分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注\r\n,自动获取,,,,,,,,\r\n");
        let p = row_to_profile(&rows[1]).unwrap();
        assert!(p.dhcp);
        assert!(p.ips.is_empty());
    }

    #[test]
    fn header_row_skipped_shape() {
        let rows = parse_csv(&format!("{}\r\na,b,c,d,e,f,g,h,i\r\n", CSV_HEADER));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], "分组");
    }

    /// 往返：DHCP 配置 + 多 IP + 中文分组名（含逗号）
    #[test]
    fn csv_roundtrip_with_dhcp_multi_ip_and_chinese_group() {
        let mut p = Profile::default();
        p.group = "生产网络,东区".into(); // 中文 + 逗号（要加引号转义）
        p.name = "机房A".into();
        p.adapter = "以太网 2".into();
        p.ips = vec!["192.168.1.10".into(), "10.1.1.10".into()];
        p.mask = "255.255.255.0".into();
        p.gateway = "192.168.1.1".into();
        p.dns1 = "223.5.5.5".into();
        p.note = "备注,带逗号".into();
        p.dhcp = false;

        let mut d = Profile::default();
        d.group = "自动获取".into();
        d.name = "DHCP 配置".into();
        d.adapter = "WLAN".into();
        d.dhcp = true;

        let csv = profiles_to_csv(&[p.clone(), d.clone()]);
        let rows = parse_csv(&csv);
        assert_eq!(rows.len(), 3, "表头 + 2 行数据，实际={}", rows.len());

        let back = row_to_profile(&rows[1]).expect("第 1 行应能解析");
        assert_eq!(back.group, "生产网络,东区", "含逗号的中文分组名必须原样还原");
        assert_eq!(back.name, "机房A");
        assert_eq!(back.adapter, "以太网 2");
        assert_eq!(back.ips, vec!["192.168.1.10".to_string(), "10.1.1.10".to_string()], "多 IP 必须完整还原");
        assert_eq!(back.mask, "255.255.255.0");
        assert_eq!(back.gateway, "192.168.1.1");
        assert_eq!(back.dns1, "223.5.5.5");
        assert_eq!(back.note, "备注,带逗号");
        assert!(!back.dhcp, "静态配置导入后不能变成 DHCP");

        let back_dhcp = row_to_profile(&rows[2]).expect("第 2 行应能解析");
        assert!(back_dhcp.dhcp, "IP 列为空必须还原成 DHCP 配置");
        assert!(back_dhcp.ips.is_empty(), "DHCP 配置不应带 IP");
        assert_eq!(back_dhcp.group, "自动获取");
    }

    /// 掩码列为空时补默认值（与 C# 版一致），避免静态配置带空掩码进 netsh
    #[test]
    fn csv_empty_mask_falls_back_to_default() {
        let rows = parse_csv("分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注\r\n组,名,以太网,192.168.1.10,,,,,\r\n");
        let p = row_to_profile(&rows[1]).expect("应能解析");
        assert_eq!(p.mask, "255.255.255.0", "掩码列留空必须补默认值");
        assert!(!p.dhcp);
    }

    /// 多 IP + 逐条掩码：导出再导入必须原样还原（每个 IP 保住自己的掩码）
    #[test]
    fn csv_roundtrip_keeps_per_ip_masks() {
        let mut p = Profile::default();
        p.name = "双网段".into();
        p.adapter = "以太网".into();
        p.ips = vec!["192.168.1.10".into(), "10.0.0.5".into()];
        p.mask = "255.255.255.0".into();
        p.masks = vec!["255.255.255.0".into(), "255.255.0.0".into()];

        let csv = profiles_to_csv(&[p]);
        let rows = parse_csv(&csv);
        let back = row_to_profile(&rows[1]).expect("应能解析");
        assert_eq!(back.ips, vec!["192.168.1.10".to_string(), "10.0.0.5".to_string()]);
        assert_eq!(back.masks, vec!["255.255.255.0".to_string(), "255.255.0.0".to_string()], "逐条掩码必须完整还原");
    }

    /// 导入时掩码数量对不上：不能整行丢掉，退回第一个掩码给所有 IP 共用
    #[test]
    fn csv_mask_count_mismatch_falls_back_instead_of_dropping_row() {
        let rows = parse_csv("分组,名称,网卡,IP,掩码,网关,DNS1,DNS2,备注\r\n组,名,以太网,192.168.1.10;10.0.0.5,255.255.255.0;255.255.0.0;255.0.0.0,,,,\r\n");
        let p = row_to_profile(&rows[1]).expect("数量对不上也必须能导入");
        assert_eq!(p.ips.len(), 2, "IP 不能因掩码错配而丢失");
        assert_eq!(p.mask, "255.255.255.0");
        assert!(p.masks.is_empty(), "错配时应退回统一掩码，而不是留下错位的 masks");
    }
}
