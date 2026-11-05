//! UDP 探测载荷库与三态判定。
//!
//! 为什么需要这个模块：UDP 没有握手，扫描器只能"发一包看反应"。
//! 绝大多数服务收到 `\x00` 这类垃圾报文会直接丢弃，结果就是明明端口开着，
//! 扫描器却只能报"无响应"。解决办法和 nmap 一样：对已知端口发**协议专用载荷**，
//! 让服务愿意回一个包（哪怕是个错误包）。
//!
//! 判定三种状态：
//!   Open   —— 收到任意 UDP 回包
//!   Closed —— 收到 ICMP 端口不可达（Windows 以 WSAECONNRESET/10054 上报）
//!   Silent —— 什么都没收到（开放但服务不回应，或被防火墙丢弃，二者无法区分）
//!
//! 载荷按公开 RFC 构造，不拷贝第三方扫描器的数据文件。

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UdpState {
    Open,
    Closed,
    Silent,
}

impl UdpState {
    /// 中文状态名（界面直接用）
    pub fn label(self) -> &'static str {
        match self {
            UdpState::Open => "开放",
            UdpState::Closed => "关闭",
            UdpState::Silent => "无响应",
        }
    }
}

/// 该端口默认发什么载荷。
/// 未知端口退回单字节 0x00（与旧行为一致，尽量少惹麻烦）。
pub fn payload_for(port: u16) -> Vec<u8> {
    match port {
        7 => b"\r\n\r\n".to_vec(),                 // echo：任意可回车换行串
        53 => dns_version_query(),                 // DNS：CH TXT version.bind
        69 => tftp_rrq(),                          // TFTP：读一个不存在的文件，正常会回 ERROR 包
        111 => rpcbind_null(),                     // rpcbind：NULL 过程调用
        123 => ntp_client(),                       // NTP：标准客户端请求（48 字节）
        137 => netbios_nbstat(),                   // NetBIOS：节点状态查询
        161 => snmp_get_sysdescr(),                // SNMP：v1 GetRequest(sysDescr.0)
        1900 => ssdp_msearch(),                    // SSDP：M-SEARCH
        3702 => ws_discovery_probe(),              // WS-Discovery：ONVIF 摄像头/录像机
        5060 => sip_options(),                     // SIP：OPTIONS（视频会议终端）
        5353 => mdns_query(),                      // mDNS：_services._dns-sd._udp.local
        1434 => vec![0x02],                        // MSSQL 浏览器：实例枚举
        _ => vec![0x00],
    }
}

fn dns_version_query() -> Vec<u8> {
    // 头：id/flags(RD)/qdcount=1
    let mut v = vec![0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    v.push(7);
    v.extend_from_slice(b"version");
    v.push(4);
    v.extend_from_slice(b"bind");
    v.push(0);
    v.extend_from_slice(&[0x00, 0x10]); // TYPE=TXT
    v.extend_from_slice(&[0x00, 0x03]); // CLASS=CH
    v
}

fn tftp_rrq() -> Vec<u8> {
    let mut v = vec![0x00, 0x01]; // opcode RRQ
    v.extend_from_slice(b"np_probe");
    v.push(0);
    v.extend_from_slice(b"octet");
    v.push(0);
    v
}

fn rpcbind_null() -> Vec<u8> {
    let mut v = Vec::with_capacity(40);
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]); // xid
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // CALL
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x02]); // rpcvers 2
    v.extend_from_slice(&[0x00, 0x01, 0x86, 0xA0]); // prog 100000 (portmapper)
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x02]); // vers 2
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // proc 0 (NULL)
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // cred flavor AUTH_NULL
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // cred len 0
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // verf flavor
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // verf len 0
    v
}

fn ntp_client() -> Vec<u8> {
    let mut v = vec![0xE3, 0x00, 0x04, 0xFA]; // LI=3 VN=4 Mode=3(client), poll=4, precision=-6
    v.resize(48, 0); // 其余字段全 0 即可，服务端照样回包
    v
}

fn netbios_nbstat() -> Vec<u8> {
    // NBNS 查询 "*"（通配名）：0x20 后跟 32 字节半角编码名
    let mut v = vec![0x80, 0xF0, 0x00, 0x10];
    v.extend_from_slice(&[0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]); // QD=1
    v.push(0x20);
    v.push(b'C');
    v.push(b'K');
    v.extend_from_slice(&[b'A'; 30]);
    v.push(0x00);
    v.extend_from_slice(&[0x00, 0x21]); // TYPE=NBSTAT
    v.extend_from_slice(&[0x00, 0x01]); // CLASS=IN
    v
}

fn snmp_get_sysdescr() -> Vec<u8> {
    // SNMPv1 GetRequest, community "public", OID 1.3.6.1.2.1.1.1.0 (sysDescr.0)
    // 整段按 BER 手工编码，长度已核对：报文长 43 字节，内容段 0x29
    vec![
        0x30, 0x29, // SEQUENCE, 41 字节
        0x02, 0x01, 0x00, // version = v1
        0x04, 0x06, b'p', b'u', b'b', b'l', b'i', b'c', // community
        0xA0, 0x1C, // GetRequest, 28 字节
        0x02, 0x04, 0x71, 0x8B, 0x7E, 0x5A, // request-id
        0x02, 0x01, 0x00, // error-status
        0x02, 0x01, 0x00, // error-index
        0x30, 0x0E, // varbind list
        0x30, 0x0C, // varbind
        0x06, 0x08, 0x2B, 0x06, 0x01, 0x02, 0x01, 0x01, 0x01, 0x00, // OID
        0x05, 0x00, // NULL
    ]
}

fn ssdp_msearch() -> Vec<u8> {
    b"M-SEARCH * HTTP/1.1\r\n\
HOST: 239.255.255.250:1900\r\n\
MAN: \"ssdp:discover\"\r\n\
MX: 1\r\n\
ST: ssdp:all\r\n\
\r\n"
        .to_vec()
}

fn ws_discovery_probe() -> Vec<u8> {
    // ONVIF 摄像头 / 录像机标准发现报文（WS-Discovery Probe）
    let uuid = "6f1e2c3a-8b4d-4e5f-9a7b-1c2d3e4f5a6b";
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<e:Envelope xmlns:e=\"http://www.w3.org/2003/05/soap-envelope\" \
xmlns:w=\"http://schemas.xmlsoap.org/ws/2004/08/addressing\" \
xmlns:d=\"http://schemas.xmlsoap.org/ws/2005/04/discovery\" \
xmlns:dn=\"http://www.onvif.org/ver10/network/wsdl\">\
<e:Header>\
<w:MessageID>uuid:{}</w:MessageID>\
<w:To e:mustUnderstand=\"true\">urn:schemas-xmlsoap-org:ws:2005:04:discovery</w:To>\
<w:Action e:mustUnderstand=\"true\">http://schemas.xmlsoap.org/ws/2005/04/discovery/Probe</w:Action>\
</e:Header>\
<e:Body><d:Probe><d:Types>dn:NetworkVideoTransmitter</d:Types></d:Probe></e:Body>\
</e:Envelope>",
        uuid
    )
    .into_bytes()
}

fn sip_options() -> Vec<u8> {
    b"OPTIONS sip:probe@239.255.255.255 SIP/2.0\r\n\
Via: SIP/2.0/UDP 0.0.0.0:5060;branch=z9hG4bK-np1\r\n\
Max-Forwards: 70\r\n\
From: <sip:probe@localhost>;tag=np1\r\n\
To: <sip:probe@localhost>\r\n\
Call-ID: np-probe@localhost\r\n\
CSeq: 1 OPTIONS\r\n\
Contact: <sip:probe@localhost>\r\n\
User-Agent: NetProfiles\r\n\
Content-Length: 0\r\n\
\r\n"
        .to_vec()
}

fn mdns_query() -> Vec<u8> {
    let mut v = vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    for part in ["_services", "_dns-sd", "_udp", "local"] {
        v.push(part.len() as u8);
        v.extend_from_slice(part.as_bytes());
    }
    v.push(0);
    v.extend_from_slice(&[0x00, 0x0C]); // TYPE=PTR
    v.extend_from_slice(&[0x00, 0x01]); // CLASS=IN
    v
}

/// Windows 上 ICMP 端口不可达会以 WSAECONNRESET(10054) 报给下一次 recvfrom。
/// 注意：它只告诉我们"收到某条 ICMP 差错"，不区分 type/code，
/// 所以主机/网络不可达也会落进 Closed —— 扫描前用 ping 判主机在线可规避。
fn is_icmp_reset(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::ConnectionReset {
        return true;
    }
    if e.raw_os_error() == Some(10054) {
        return true;
    }
    let m = e.to_string();
    m.contains("10054") || m.contains("重置") || m.contains("forcibly")
}

/// 单次探测。每次都用新 socket：ICMP 差错无法归因到具体目标端口，
/// 只有"一个端口一个 socket"才能知道这个 Closed 是谁的（这是 Windows 的硬限制）。
pub fn probe(ip: &str, port: u16, timeout_ms: u32) -> UdpState {
    let sock = match UdpSocket::bind(("0.0.0.0", 0)) {
        Ok(s) => s,
        Err(_) => return UdpState::Silent,
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(timeout_ms as u64)));
    let target: SocketAddr = match format!("{}:{}", ip, port).parse() {
        Ok(t) => t,
        Err(_) => return UdpState::Silent,
    };
    if sock.send_to(&payload_for(port), target).is_err() {
        return UdpState::Silent;
    }
    let mut buf = [0u8; 2048];
    match sock.recv_from(&mut buf) {
        Ok(_) => UdpState::Open,
        Err(ref e) if is_icmp_reset(e) => UdpState::Closed,
        Err(_) => UdpState::Silent,
    }
}

/// 带一次重试的探测：抗单包丢失，也顺便抵消目标端的 ICMP 限速抖动。
pub fn probe_retry(ip: &str, port: u16, timeout_ms: u32) -> UdpState {
    let first = probe(ip, port, timeout_ms);
    if first != UdpState::Silent {
        return first;
    }
    std::thread::sleep(Duration::from_millis(120));
    probe(ip, port, timeout_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_are_well_formed() {
        assert_eq!(payload_for(7), b"\r\n\r\n");
        assert_eq!(payload_for(1434), vec![0x02]);
        assert_eq!(payload_for(123).len(), 48);
        assert_eq!(payload_for(111).len(), 40);
        assert_eq!(payload_for(161).len(), 43);
        assert_eq!(payload_for(161)[0], 0x30);
        assert_eq!(*payload_for(161).last().unwrap(), 0x00);
        // 未知端口必须退回单字节，不能是空包
        assert_eq!(payload_for(9999), vec![0x00]);
    }

    #[test]
    fn udp_ports_have_protocol_payload() {
        for p in [53u16, 69, 111, 123, 137, 161, 1900, 3702, 5060, 5353] {
            let pl = payload_for(p);
            assert!(pl.len() > 8, "端口 {} 的载荷太短，可能写错了", p);
        }
    }

    #[test]
    fn dns_header_is_sane() {
        let p = payload_for(53);
        assert_eq!(&p[0..2], &[0x12, 0x34]); // id
        assert_eq!(&p[4..6], &[0x00, 0x01]); // QDCOUNT=1
        assert_eq!(&p[p.len() - 4..], &[0x00, 0x10, 0x00, 0x03]); // TXT / CH
    }

    #[test]
    fn snmp_lengths_match() {
        let p = payload_for(161);
        assert_eq!(p[1] as usize, p.len() - 2, "SNMP 外层长度字段与报文长度不符");
        // 内层 PDU 长度
        let pdu_at = 2 + 3 + 2 + 6; // version + community 头
        assert_eq!(p[pdu_at + 1] as usize, p.len() - pdu_at - 2);
    }
}
