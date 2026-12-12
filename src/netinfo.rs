//! 网络层：网卡枚举（IP Helper API）+ 应用/撤销配置（netsh）

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_ALL_INTERFACES, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;
use std::os::windows::process::CommandExt;

/// 排除 ncpa.cpl（网络连接文件夹）不显示的虚拟项：WFP 过滤器、QoS、隧道、虚拟交换机等
///
/// 监控模块也复用这个判定：`GetIfTable2` 会把 WFP 过滤器、QoS 计划程序这些
/// **伪接口**一并列出来（实测一台机器上 20 个接口里有 15 个是这类），
/// 不排除的话用户会看到一长串「WLAN-WFP Native MAC Layer LightWeight Filter-0000」。
pub fn is_virtual_junk(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains('*')
        || n.contains("wfp ")
        || n.contains("lightweight filter")
        || n.contains("qos packet scheduler")
        || n.contains("filter driver")
        || n.contains("microsoft wi-fi direct")
        || n.contains("kernel debug")
        || n.contains("内核调试")
        || n.contains("虚拟交换机")
        || n.contains("vethernet")
        || n.contains("伪接口")
        || n.contains("pseudo-interface")
        || n.contains("tunneling")
}

/// 只保留 ncpa.cpl 会出现的主要类型：以太网(6)、Wi-Fi(71)、propVirtual(53, Tailscale)、USB(231)
fn type_allowed(t: u32) -> bool {
    matches!(t, 6 | 71 | 53 | 231)
}

// ---------- 注册表精确枚举（ncpa.cpl 自己的数据源，PnP 实时维护、无缓存） ----------
// 规则：{4D36E972} 网卡类的 Connection 键 → 排除
//   ① Characteristics 带 NCF_HIDDEN(0x8)：WAN Miniport / Wi-Fi Direct / 内核调试等
//   ② 无 PnpInstanceID 的伪接口：Teredo / 6to4 / IP-HTTPS
// Tailscale、蓝牙、USB 手机网卡等正常显示；GAA 兜底仅在注册表失败时启用。

fn u16z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn reg_get_string(h: windows_sys::Win32::System::Registry::HKEY, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::RegQueryValueExW;
    let vname = u16z(value);
    let mut ty: u32 = 0;
    let mut size: u32 = 0;
    let rc = RegQueryValueExW(h, vname.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut size);
    if rc != 0 || (ty != 1 && ty != 2) || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize + 2];
    let mut sz = size;
    let rc = RegQueryValueExW(h, vname.as_ptr(), std::ptr::null(), std::ptr::null_mut(), buf.as_mut_ptr(), &mut sz);
    if rc != 0 {
        return None;
    }
    let u16s: Vec<u16> = buf[..sz as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let mut s = String::from_utf16_lossy(&u16s);
    while s.ends_with('\0') {
        s.pop();
    }
    Some(s)
}

unsafe fn reg_get_dword(h: windows_sys::Win32::System::Registry::HKEY, value: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::RegQueryValueExW;
    let vname = u16z(value);
    let mut ty: u32 = 0;
    let mut data: u32 = 0;
    let mut sz: u32 = 4;
    let rc = RegQueryValueExW(h, vname.as_ptr(), std::ptr::null(), &mut ty, &mut data as *mut u32 as *mut u8, &mut sz);
    if rc != 0 || ty != 4 {
        None
    } else {
        Some(data)
    }
}

/// 返回 ncpa.cpl 会显示的连接名集合；注册表失败返回空 Vec（调用方走 GAA 兜底）
pub fn registry_adapter_names() -> Vec<String> {
    registry_adapters().into_iter().map(|(n, _)| n).collect()
}

/// 连接名 → PnP 设备实例 ID（例：`USB\VID_2717&PID_FF80&MI_00\6&10a8e15f&0&0000`）。
/// 启用/禁用网卡走设备实例，必须靠这张表把界面上的名字翻译成设备。
pub fn adapter_pnp_id(name: &str) -> Option<String> {
    registry_adapters().into_iter().find(|(n, _)| n == name).map(|(_, id)| id)
}

/// 一块网卡的注册表身份。
///
/// `guid` 是 `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` 形式的接口 GUID。
/// 它是**网卡的稳定身份**：改连接名（「以太网」→「办公网」）、换 PCIe 插槽、
/// USB 网卡换口，GUID 都不变；而连接名会变。
///
/// 这正是 P1-1 要的东西：配置里存的是连接名，一旦改名就"集体失效"，
/// 用户看到「此网络连接不存在」。绑定 GUID 之后就能跨改名找到同一块网卡。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    /// 连接名（与 ncpa.cpl 一致）
    pub name: String,
    /// PnP 实例 ID（设备管理器口径，启停网卡用）
    pub pnp: String,
    /// 接口 GUID（含大括号，38 字符）
    pub guid: String,
}

/// ncpa.cpl 口径的 (连接名, PnP 实例 ID) 列表
pub fn registry_adapters() -> Vec<(String, String)> {
    registry_adapters_full().into_iter().map(|a| (a.name, a.pnp)).collect()
}

/// 按连接名取接口 GUID。
///
/// 应用配置成功后用它把「配置 → 网卡」的绑定记进 sidecar。
/// 只在应用/绑定这类低频路径调用，不进每 8 秒的刷新定时器。
pub fn adapter_guid(name: &str) -> Option<String> {
    registry_adapters_full().into_iter().find(|a| a.name == name).map(|a| a.guid)
}

/// 按接口 GUID 反查当前的连接名（网卡被改名后仍能找到）。
pub fn adapter_name_by_guid(guid: &str) -> Option<String> {
    if guid.is_empty() {
        return None;
    }
    registry_adapters_full()
        .into_iter()
        .find(|a| a.guid.eq_ignore_ascii_case(guid))
        .map(|a| a.name)
}

/// ncpa.cpl 口径的完整网卡列表（含 GUID）
pub fn registry_adapters_full() -> Vec<AdapterInfo> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    unsafe {
        let mut out: Vec<AdapterInfo> = Vec::new();
        let net_base = "SYSTEM\\CurrentControlSet\\Control\\Network\\{4D36E972-E325-11CE-BFC1-08002BE10318}";
        let cls_base = "SYSTEM\\CurrentControlSet\\Control\\Class\\{4D36E972-E325-11CE-BFC1-08002BE10318}";

        // 1) Characteristics 表：Class\{4D36E972}\<nnnn>\NetCfgInstanceId → Characteristics
        let mut chars: Vec<(String, u32)> = Vec::new();
        let mut hcls: HKEY = std::mem::zeroed();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, u16z(cls_base).as_ptr(), 0, KEY_READ, &mut hcls) == 0 {
            let mut idx = 0u32;
            loop {
                let mut kb = [0u16; 64];
                let mut kl = 64u32;
                if RegEnumKeyExW(
                    hcls,
                    idx,
                    kb.as_mut_ptr(),
                    &mut kl,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) != 0
                {
                    break;
                }
                idx += 1;
                let sub = String::from_utf16_lossy(&kb[..kl as usize]);
                let mut hk: HKEY = std::mem::zeroed();
                if RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    u16z(&format!("{}\\{}", cls_base, sub)).as_ptr(),
                    0,
                    KEY_READ,
                    &mut hk,
                ) != 0
                {
                    continue;
                }
                let guid = reg_get_string(hk, "NetCfgInstanceId");
                let c = reg_get_dword(hk, "Characteristics");
                RegCloseKey(hk);
                if let (Some(g), Some(cc)) = (guid, c) {
                    chars.push((g, cc));
                }
            }
            RegCloseKey(hcls);
        }

        // 2) Network\{guid}\Connection：Name + PnpInstanceID，按隐藏位过滤
        let mut hroot: HKEY = std::mem::zeroed();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, u16z(net_base).as_ptr(), 0, KEY_READ, &mut hroot) != 0 {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut kb = [0u16; 64];
            let mut kl = 64u32;
            if RegEnumKeyExW(
                hroot,
                idx,
                kb.as_mut_ptr(),
                &mut kl,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) != 0
            {
                break;
            }
            idx += 1;
            let guid = String::from_utf16_lossy(&kb[..kl as usize]);
            if guid.len() != 38 || !guid.starts_with('{') {
                continue;
            }
            let mut hc: HKEY = std::mem::zeroed();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                u16z(&format!("{}\\{}\\Connection", net_base, guid)).as_ptr(),
                0,
                KEY_READ,
                &mut hc,
            ) != 0
            {
                continue;
            }
            let name = reg_get_string(hc, "Name");
            let pnp = reg_get_string(hc, "PnpInstanceID");
            RegCloseKey(hc);
            let name = match name {
                Some(n) if !n.is_empty() => n,
                _ => continue,
            };
            let pnp = match pnp {
                Some(p) if !p.is_empty() => p,
                _ => continue, // 伪接口
            };
            // 幽灵设备过滤：注册表条目还在但设备已不在位（如拔掉的 USB 网卡）。
            // ncpa.cpl 只显示在位设备，这里保持同一口径，否则下拉会多出"以太网 2"之类的条目
            if !crate::devctl::dev_state(&pnp).present {
                continue;
            }
            let hidden = chars.iter().any(|(g, c)| g.eq_ignore_ascii_case(&guid) && (c & 0x8) != 0);
            if hidden {
                continue;
            }
            out.push(AdapterInfo { name, pnp, guid });
        }
        RegCloseKey(hroot);
        // 按连接名去重（保留首次出现）。原来复用 dedup_by_name，但那版只处理
        // (name, pnp) 二元组；这里要多带 GUID，去重逻辑等价。
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(out.len());
        out.retain(|a| seen.insert(a.name.clone()));
        out
    }
}

/// 按连接名去重（保留**首次出现**的那条）。
///
/// 旧实现是 `out.iter().any(|(n, _)| n == &name)` 的 O(n²) 线性扫描。
/// 这段代码在托盘刷新定时器里每 8 秒跑一次 —— 网卡数量少（<20）时影响有限，
/// 但它属于"白烧 CPU、且随时可能被复制到更热的路径上"的那类债，
/// 换成 HashSet 后是 O(n)。语义完全不变：保留第一次出现的条目。
///
/// 单独抽成纯函数是为了能写单元测试 —— `registry_adapters()` 依赖注册表，
/// CI 上没有稳定的网卡环境可断言。
pub fn dedup_by_name(items: Vec<(String, String)>) -> Vec<(String, String)> {
    use std::collections::HashSet;
    let mut seen: HashSet<String> = HashSet::with_capacity(items.len());
    let mut out: Vec<(String, String)> = Vec::with_capacity(items.len());
    for (name, pnp) in items {
        if seen.insert(name.clone()) {
            out.push((name, pnp));
        }
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct NicInfo {
    /// 连接名（与 ncpa.cpl 一致）
    pub name: String,
    pub ips: Vec<String>,
    /// 与 ips 一一对应的点分掩码（仅 IPv4）
    pub masks: Vec<String>,
    pub gateway: String,
    /// 第一个 IPv4 DNS（显示用，与 C# 版口径一致）
    pub dns: String,
    /// 全部 IPv4 DNS（快照/回滚用 —— 只留第一个会导致还原后 DNS 数量不对）
    pub dns_all: Vec<String>,
    pub mac: String,
    pub up: bool,
    pub dhcp: bool,
    /// 被用户禁用（设备管理器红叉）。注意与"未插网线"区分：禁用时按钮应变成"启用网卡"
    pub disabled: bool,
    /// 网络连接 GUID（含大括号，形如 "{42CF2D6C-435C-42E7-ACB3-FED44F5EA029}"）。
    /// 与 WLAN 接口的 GUID 是同一个 → 用来把 WiFi 信息精确挂到对应网卡上。
    pub guid: String,
}

pub fn wide_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}

/// (网卡 IfIndex, IPv4) → 前缀长度（GetUnicastIpAddressTable，字段定义可靠）
pub fn prefix_table() -> std::collections::HashMap<(u32, String), u8> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetUnicastIpAddressTable, MIB_UNICASTIPADDRESS_TABLE,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    let mut map = std::collections::HashMap::new();
    unsafe {
        let mut tbl: *mut MIB_UNICASTIPADDRESS_TABLE = null_mut();
        if GetUnicastIpAddressTable(AF_INET as u16, &mut tbl) == 0 && !tbl.is_null() {
            let n = (*tbl).NumEntries as usize;
            // Table 声明为 [ROW; 1]（ANY_SIZE），只能指针偏移访问
            let base = (*tbl).Table.as_ptr();
            for i in 0..n {
                let row = &*base.add(i);
                // SOCKADDR_INET: si_family @0, IPv4 字节 @4..8
                let raw = std::slice::from_raw_parts(&row.Address as *const _ as *const u8, 8);
                if raw[0] == 2 {
                    let ip = format!("{}.{}.{}.{}", raw[4], raw[5], raw[6], raw[7]);
                    map.insert((row.InterfaceIndex, ip), row.OnLinkPrefixLength);
                }
            }
            FreeMibTable(tbl as *const core::ffi::c_void);
        }
    }
    map
}

/// 枚举网卡（过滤回环与带 * 的虚拟适配器，口径接近 ncpa.cpl）
pub fn get_nics() -> Vec<NicInfo> {
    let ptab = prefix_table();
    unsafe {
        let mut size: u32 = 15 * 1024;
        let mut buf: Vec<u8> = vec![0u8; size as usize];
        // INCLUDE_GATEWAYS：不带此 flag FirstGatewayAddress 永远为空
        let flags = (GAA_FLAG_INCLUDE_ALL_INTERFACES | GAA_FLAG_INCLUDE_GATEWAYS) as u32;
        let mut rc = GetAdaptersAddresses(
            AF_UNSPEC as u32,
            flags,
            null_mut(),
            buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
            &mut size,
        );
        if rc == ERROR_BUFFER_OVERFLOW {
            buf = vec![0u8; size as usize];
            rc = GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            );
        }
        let mut out: Vec<NicInfo> = Vec::new();
        if rc != 0 {
            return out;
        }
        // 注册表精确名单（ncpa.cpl 数据源）优先；为空才走 GAA 启发式过滤
        // 同时建一张"连接名 → GUID"表：WiFi 信息要靠 GUID 精确配对到网卡
        let reg_full = registry_adapters_full();
        let guid_of = |name: &str| -> String {
            reg_full
                .iter()
                .find(|a| a.name == name)
                .map(|a| a.guid.clone())
                .unwrap_or_default()
        };
        let reg: Vec<(String, String)> = reg_full.iter().map(|a| (a.name.clone(), a.pnp.clone())).collect();
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a: &IP_ADAPTER_ADDRESSES_LH = &*cur;
            let name = wide_to_string(a.FriendlyName);
            let desc = wide_to_string(a.Description);
            let skip = name.is_empty()
                || if reg.is_empty() {
                    !type_allowed(a.IfType) || is_virtual_junk(&name) || is_virtual_junk(&desc)
                } else {
                    !reg.iter().any(|(x, _)| x == &name)
                };
            if !skip {
                let mut n = NicInfo {
                    name: name.clone(),
                    up: a.OperStatus == 1,
                    // Dhcpv4Server 在静态网卡上指针也常非空（填 0.0.0.0），不能用指针判；
                    // 正确口径是 Flags 的 DHCP 位（windows-sys 0.59 里 Flags 在 Anonymous2 联合体）
                    dhcp: (a.Anonymous2.Flags & 0x4/* IP_ADAPTER_DHCP_ENABLED */) != 0,
                    disabled: reg
                        .iter()
                        .find(|(x, _)| x == &name)
                        .map(|(_, id)| crate::devctl::dev_state(id).disabled)
                        .unwrap_or(false),
                    // 接口 GUID：与 WLAN 接口的 GUID 同一个，用来把 WiFi 信息精确配对
                    guid: guid_of(&name),
                    ..Default::default()
                };
                // PhysicalAddressLength 异常驱动可能给出 >8 的值，钳制防越界 panic
                let mac = &a.PhysicalAddress[..a.PhysicalAddressLength.min(8) as usize];
                n.mac = mac.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join("-");
                let mut ua = a.FirstUnicastAddress;
                while !ua.is_null() {
                    let sa = (*ua).Address.lpSockaddr;
                    // 仅收 IPv4（与 C# 版口径一致）
                    let is_v4 = !sa.is_null() && {
                        let b = std::slice::from_raw_parts(sa as *const u8, 2);
                        b[0] == 2 && b[1] == 0
                    };
                    if is_v4 {
                        let ip = sockaddr_to_string(sa);
                        if !ip.is_empty() {
                            // 前缀走 GetUnicastIpAddressTable（windows-sys 的
                            // OnLinkPrefixLength 字段偏移与真实布局不符，不可信）
                            let pfx = ptab.get(&(a.Anonymous1.Anonymous.IfIndex, ip.clone())).copied().unwrap_or(0);
                            let mask = if pfx > 0 && pfx <= 32 {
                                crate::tools::bits_to_mask(pfx as u32)
                            } else {
                                String::new()
                            };
                            n.ips.push(ip);
                            n.masks.push(mask);
                        }
                    }
                    ua = (*ua).Next;
                }
                let mut ga = a.FirstGatewayAddress;
                while !ga.is_null() {
                    let gsa = (*ga).Address.lpSockaddr;
                    let is_v4 = !gsa.is_null() && {
                        let b = std::slice::from_raw_parts(gsa as *const u8, 2);
                        b[0] == 2 // 仅 IPv4，跳过 fe80:: 链路本地网关
                    };
                    if is_v4 {
                        let ip = sockaddr_to_string(gsa);
                        if !ip.is_empty() {
                            n.gateway = ip;
                            break;
                        }
                    }
                    ga = (*ga).Next;
                }
                // DNS：dns 保留第一个（显示口径与 C# 版一致），dns_all 收全部
                //（快照/回滚需要完整列表，只留第一个会让还原后的 DNS 数量不对）
                let mut dsa = a.FirstDnsServerAddress;
                while !dsa.is_null() {
                    let sa2 = (*dsa).Address.lpSockaddr;
                    let is_v4 = !sa2.is_null() && {
                        let b = std::slice::from_raw_parts(sa2 as *const u8, 2);
                        b[0] == 2
                    };
                    if is_v4 {
                        let ip = sockaddr_to_string(sa2);
                        if !ip.is_empty() {
                            if n.dns.is_empty() {
                                n.dns = ip.clone();
                            }
                            n.dns_all.push(ip);
                        }
                    }
                    dsa = (*dsa).Next;
                }
                out.push(n);
            }
            cur = a.Next;
        }
        out
    }
}

/// 直接按字节读 SOCKADDR（避免 union 字段访问差异）：family + 地址
/// 注意：SOCKADDR_IN 只有 16 字节，必须按 family 分支读取，不能固定读 28（堆越界读）
unsafe fn sockaddr_to_string(sa: *const windows_sys::Win32::Networking::WinSock::SOCKADDR) -> String {
    if sa.is_null() {
        return String::new();
    }
    let fam = {
        let f = std::slice::from_raw_parts(sa as *const u8, 2);
        f[0] as u16 | ((f[1] as u16) << 8)
    };
    match fam {
        2 /* AF_INET */ => {
            let b = std::slice::from_raw_parts(sa as *const u8, 16);
            format!("{}.{}.{}.{}", b[4], b[5], b[6], b[7])
        }
        23 /* AF_INET6 */ => {
            let b = std::slice::from_raw_parts(sa as *const u8, 28);
            let mut parts = Vec::new();
            let mut i = 8;
            while i < 24 {
                parts.push(format!("{:x}", u16::from_be_bytes([b[i], b[i + 1]])));
                i += 2;
            }
            parts.join(":")
        }
        _ => String::new(),
    }
}

/// System32 下系统工具的绝对路径。
/// 子进程一律用绝对路径启动：CreateProcess 会先搜"程序目录/当前目录"再搜 System32，
/// 绿色版放在可写目录（桌面/下载）时，攻击者放一个同名 exe 就能借管理员权限执行（CWE-426/427）。
pub fn sys_exe(name: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    format!("{}\\System32\\{}", root, name)
}

// ---------- 子进程执行（带超时） ----------

/// 子进程执行失败原因。
///
/// "超时"和"命令报错"是两种完全不同的事，调用方必须能分开处理：
///   - 超时 = 命令可能什么都没做，也可能做了一半（netsh 改网卡是分步的）
///   - 报错 = netsh 明确返回了非零退出码与错误文本
/// 旧实现用 `(bool, String)` 二元组表达，调用方分不清，只能一律报"失败"。
#[derive(Debug, Clone)]
pub enum RunError {
    /// 启动失败 / 非零退出码 / 输出异常
    Failed(String),
    /// 执行超时，进程已被强制中止
    TimedOut { elapsed_ms: u64 },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Failed(s) => write!(f, "{}", s),
            RunError::TimedOut { elapsed_ms } => {
                write!(f, "命令超时（{}ms）并已中止", elapsed_ms)
            }
        }
    }
}

/// netsh 单条命令超时上限（ms）。对齐 C# 版 NetUtil.Run() 的 `WaitForExit(15000)`。
///
/// 为什么必须有：C# 版有超时 + Kill，Rust 版退化时整个丢掉了。
/// netsh 挂起（DHCP 服务卡住、杀软扫描 netsh.exe、网卡驱动正忙）会让 UI 主线程
/// 停摆 —— 对"常驻托盘 + 开机自启 + 用户不在电脑前"的工具这是最坏的失败模式。
pub const NETSH_TIMEOUT_MS: u64 = 15_000;
/// schtasks 等后台工具的超时上限（ms）
pub const TOOL_TIMEOUT_MS: u64 = 15_000;
/// 一次"应用配置"的整体时间预算（ms）。
/// 单条 15s × 多 IP/多 DNS 会叠加，这里给整体封顶，避免整个事务无限期挂着。
pub const APPLY_BUDGET_MS: u64 = 60_000;

/// 从路径里取文件名（仅用于日志）
fn exe_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

// ---------- 子进程树清理（Windows Job Object） ----------

/// 子进程用的 Job Object 句柄。
///
/// 解决的问题（P0-7b）：用户 Ctrl+C 或用任务管理器强杀主进程时，
/// 已经拉起来的 `netsh` 子进程**会活下来**，继续改网卡配置。
/// 用户看到的现象是"我明明把程序关了，网卡却还在被改动"——
/// 对一个改网络配置的工具来说这是很糟糕的。
///
/// 解法：把子进程放进一个 Job Object，并设 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。
/// 主进程一旦死亡（无论正常退出还是被强杀），内核会关闭该 Job 的最后一个句柄，
/// 于是**整棵子进程树被系统结束**。
///
/// 已知局限：`std::process::Command` 不是用 `CREATE_SUSPENDED` 起的，
/// 子进程可能在 `AssignProcessToJobObject` 落地之前就已经派生了孙进程，
/// 存在极小的竞态窗口（理论上是毫秒级）。
/// 对 netsh 无实际影响 —— netsh 不派生孙进程。
///
/// 另一个已知限制：Job Object 是**进程级**的，一个 Job 只能关联一棵进程树，
/// 所以每次 spawn 都新建一个 Job（netsh 调用频率低，成本可接受）。
struct ChildJob {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

impl ChildJob {
    /// 新建一个"主进程一死就带走整棵树"的 Job。
    /// 失败返回 None（调用方降级为"不用 Job 也能跑"，不能因此让 netsh 跑不起来）。
    fn create() -> Option<Self> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                // 设不了 KILL_ON_JOB_CLOSE 的 Job 没有意义，直接扔掉
                CloseHandle(h);
                return None;
            }
            Some(ChildJob { handle: h })
        }
    }

    /// 把一个已经跑起来的进程挂进这个 Job。
    ///
    /// 失败（例如本进程自己就在一个不允许嵌套的 Job 里）返回 false：
    /// 这时只是失去"主进程死了自动收尸"的能力，**不影响 netsh 正常执行**。
    fn assign(&self, process: windows_sys::Win32::Foundation::HANDLE) -> bool {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        unsafe { AssignProcessToJobObject(self.handle, process) != 0 }
    }

    /// 结束 Job 里的整棵进程树（超时中止用）。
    fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            TerminateJobObject(self.handle, 1);
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        // 关句柄即触发 KILL_ON_JOB_CLOSE：
        //   - 正常路径：子进程已退出，这里只是回收句柄
        //   - 异常/超时路径：子进程还活着，关句柄顺手把它带走
        use windows_sys::Win32::Foundation::CloseHandle;
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

/// 启动子进程并带超时执行，返回 (退出码是否成功, 原始输出字节)。
///
/// 超时后强制 kill 子进程并回收管道线程。
///
/// 关键点：stdout / stderr 必须由两个独立线程读干净 —— 子进程输出超过管道缓冲
/// （Windows 默认 4KB）后会阻塞在 write()，主线程此时再 `try_wait()` 永远等不到退出，
/// 这是"加了超时反而更糟"的经典管道死锁。绝不能用 `wait_with_output()`（它同样没有超时）。
///
/// P0-7b：子进程会被挂进一个 Job Object，主进程被杀时整棵子进程树跟着结束。
fn run_capture(exe: &str, args: &[&str], timeout_ms: u64) -> Result<(bool, Vec<u8>), RunError> {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new(exe);
    cmd.args(args).creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| RunError::Failed(format!("启动 {} 失败: {}", exe_name(exe), e)))?;
    let pid = child.id();

    // P0-7b：把子进程收进 Job Object，主进程一死整棵树跟着结束。
    // Job 建不起来 / 挂不上去都只降级为"没有兜底"，不能因此让 netsh 跑不起来。
    let job = ChildJob::create();
    if let Some(j) = &job {
        if !j.assign(child.as_raw_handle()) {
            crate::util::log_line(&format!(
                "[{}] 子进程未能挂入 Job Object（{} 将失去「主进程被杀时自动收尸」的兜底）",
                crate::util::now_stamp(),
                exe_name(exe)
            ));
        }
    }

    // 两个管道各起一个读线程，避免写满管道后子进程阻塞在 write()
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let th_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = so.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let th_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = se.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                let elapsed = start.elapsed().as_millis() as u64;
                if elapsed >= timeout_ms {
                    // 有 Job 时整棵树一起结束（子进程可能派生了孙进程）；
                    // 没有 Job 才退回只杀直接子进程。
                    match &job {
                        Some(j) => j.terminate(),
                        None => {
                            let _ = child.kill();
                        }
                    }
                    let _ = child.wait();
                    // 管道线程最多再等 300ms 收尾；不无限等（孙进程持有管道时可能收不干净）
                    let deadline = Instant::now() + Duration::from_millis(300);
                    while Instant::now() < deadline && !(th_out.is_finished() && th_err.is_finished()) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    // 超时是"什么都没发生"的情况，不留痕就无从查起
                    let msg = format!(
                        "[{}] 命令超时并已中止: {} (PID {}, 等待 {}ms, 参数: {})",
                        crate::util::now_stamp(),
                        exe_name(exe),
                        pid,
                        timeout_ms,
                        args.join(" ")
                    );
                    crate::util::log_line(&msg);
                    return Err(RunError::TimedOut { elapsed_ms: elapsed });
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => {
                return Err(RunError::Failed(format!("等待 {} 退出失败: {}", exe_name(exe), e)));
            }
        }
    };
    let out = th_out.join().unwrap_or_default();
    let err = th_err.join().unwrap_or_default();
    let ok = status.map(|s| s.success()).unwrap_or(false);
    // stdout 只有空白时回退 stderr —— netsh 的错误信息多走 stderr
    let mut bytes = out;
    if bytes.iter().all(|b| b.is_ascii_whitespace()) && !err.is_empty() {
        bytes = err;
    }
    Ok((ok, bytes))
}

/// 带超时执行子进程并把输出解码成文本。
/// 成功返回 Ok(输出文本)（netsh 成功时通常为空），失败返回 Err。
fn run_text(exe: &str, args: &[&str], timeout_ms: u64) -> Result<String, RunError> {
    let (ok, bytes) = run_capture(exe, args, timeout_ms)?;
    let text = crate::util::decode_console_bytes(&bytes);
    if ok {
        Ok(text)
    } else {
        let t = text.trim();
        if t.is_empty() {
            Err(RunError::Failed("命令返回非零退出码（无输出）".into()))
        } else {
            Err(RunError::Failed(t.to_string()))
        }
    }
}

/// 执行任意控制台命令并返回解码后的文本（路由跟踪等工具复用）。
///
/// 与 netsh 走同一条路径：CREATE_NO_WINDOW 不闪黑框、超时强制中止、
/// 输出按控制台代码页（简体中文系统为 GBK）解码——直接按 UTF-8 读会乱码。
pub fn run_console(exe: &str, args: &[&str], timeout_ms: u64) -> Result<String, RunError> {
    run_text(exe, args, timeout_ms)
}

/// netsh 有一类坑人的"失败"：命令其实已经达到目标状态，netsh 却返回**非零退出码**
/// 并打印一句"已经……了"的说明。最典型的就是把接口切成 DHCP 时它本来就是 DHCP：
///   简体中文：「已在此接口上启用 DHCP。」
///   英文：    "DHCP is already enabled on this interface."
///
/// 只按退出码判成败会连锁出错：明明已生效却报"应用失败" → 触发回滚 →
/// 回滚跑的是同一条命令、又"失败" → 用户看到"应用失败 + 回滚未完全成功"的双重误报。
/// 这类提示代表目标状态已达成，按成功处理是安全的。
fn is_netsh_already_done_notice(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    // DHCP 本来就已启用（简繁中文 + 英文）
    if t.contains("已在此接口上启用 dhcp")
        || t.contains("已在此接口上启用了 dhcp")
        || t.contains("已在此介面上启用 dhcp")
        || t.contains("已在此介面上啟用 dhcp")
        || t.contains("dhcp is already enabled")
    {
        return true;
    }
    // 追加 IP/DNS 时对象已存在（目标同样已达成）
    if t.contains("对象已存在")
        || t.contains("物件已经存在")
        || t.contains("object already exists")
    {
        return true;
    }
    false
}

/// netsh 执行（CREATE_NO_WINDOW + 15s 超时 + 强制中止）
pub fn run_netsh(args: &[&str]) -> Result<String, RunError> {
    match run_text(&sys_exe("netsh.exe"), args, NETSH_TIMEOUT_MS) {
        Ok(t) => Ok(t),
        // "已经启用了"这类提示退出码虽非零，实际已成功，绝不能当失败
        Err(RunError::Failed(t)) if is_netsh_already_done_notice(&t) => Ok(t),
        Err(e) => Err(e),
    }
}

// ---------- 应用配置（三态 + 回滚） ----------

/// 网卡状态快照（应用前抓取，同时也是回滚目标）
#[derive(Clone, Debug, Default)]
pub struct NicState {
    pub adapter: String,
    /// 当时是否为 DHCP
    pub dhcp: bool,
    pub ips: Vec<String>,
    /// 与 ips 一一对应的点分掩码
    pub masks: Vec<String>,
    pub gateway: String,
    /// 全部 IPv4 DNS（不止第一个 —— 快照要能完整还原）
    pub dns: Vec<String>,
}

/// 应用配置的最终结果。
///
/// 三态语义（对应界面三档渲染）：
///   - `applied` 非空 + `failed` 空  → 全部成功
///   - `applied` 非空 + `failed` 非空 → **部分成功**（IP 生效了但 DNS 没生效之类）
///   - `applied` 空 + `failed` 非空 → 完全失败（已尝试回滚）
///
/// 旧实现是 `Result<String, String>`，主 IP 已经改上了也会返回 Err，
/// 界面弹红色"应用失败"，用户以为没生效又去应用另一条 → 现场状态与认知不一致。
#[derive(Clone, Debug, Default)]
pub struct ApplyOutcome {
    /// 实际生效的项，如 ["IP 192.168.1.10/24", "网关 192.168.1.1", "DNS 8.8.8.8"]
    pub applied: Vec<String>,
    /// (失败步骤, 原因)
    pub failed: Vec<(String, String)>,
    /// 是否已回滚到应用前状态
    pub rolled_back: bool,
    /// 回滚本身失败时的原因。回滚失败必须如实告诉用户，不能静默。
    pub rollback_error: Option<String>,
    /// 应用前抓到的网卡状态（同时是回滚目标）
    pub pre_state: NicState,
}

impl ApplyOutcome {
    /// 全部成功
    pub fn is_success(&self) -> bool {
        self.failed.is_empty() && !self.applied.is_empty()
    }
    /// 部分成功：有生效项也有失败项
    pub fn is_partial(&self) -> bool {
        !self.applied.is_empty() && !self.failed.is_empty()
    }
    /// 完全失败：没有任何一项生效
    pub fn is_total_failure(&self) -> bool {
        self.applied.is_empty() && !self.failed.is_empty()
    }
    /// 界面文案（三档）
    pub fn summary(&self) -> String {
        if self.is_success() {
            return format!("已应用：\n{}", self.applied.join("\n"));
        }
        if self.is_partial() {
            let mut s = String::from("部分成功 —— 网络配置只生效了一部分。\n\n已生效：\n");
            s.push_str(&self.applied.join("\n"));
            s.push_str("\n\n未生效：\n");
            s.push_str(&self.failed.iter().map(|(k, v)| format!("{}：{}", k, v)).collect::<Vec<_>>().join("\n"));
            s.push_str("\n\n（未生效项可稍后单独重试；当前网卡状态以上述已生效项为准）");
            return s;
        }
        // 完全失败
        let mut s = String::from("应用失败，未生效：\n");
        s.push_str(&self.failed.iter().map(|(k, v)| format!("{}：{}", k, v)).collect::<Vec<_>>().join("\n"));
        s.push('\n');
        if self.rolled_back {
            s.push_str("\n已回滚到应用前的配置。");
        } else if let Some(e) = &self.rollback_error {
            s.push_str(&format!("\n⚠ 回滚未完全成功：{}\n网卡可能处于中间状态，请手动核对 IP / 网关 / DNS。", e));
        } else {
            s.push_str("\n未执行回滚（应用前状态无需还原）。");
        }
        s
    }
}

/// DNS 多值拆分：dns1 / dns2 里允许用 `;` 或 `；` 分隔多个 DNS 服务器。
///
/// 校验层（ui_main）与执行层（这里）必须用同一个函数：
/// 旧实现校验层按 `;` 逐段验、执行层却把整串原样传给 netsh（dns2 还只取第一段），
/// 结果"8.8.8.8;8.8.4.4"校验通过但 netsh 收到带分号的非法参数 —— 校验形同虚设。
pub fn split_dns_list(s: &str) -> Vec<String> {
    s.split([';', '；']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// 抓取网卡的当前状态（应用前快照 / 回滚目标）
pub fn capture_state(adapter: &str) -> NicState {
    let nics = get_nics();
    let n = nics.iter().find(|n| n.name == adapter);
    match n {
        Some(n) => NicState {
            adapter: adapter.to_string(),
            dhcp: n.dhcp,
            ips: n.ips.clone(),
            masks: n.masks.clone(),
            gateway: n.gateway.clone(),
            dns: if n.dns_all.is_empty() {
                if n.dns.is_empty() {
                    Vec::new()
                } else {
                    vec![n.dns.clone()]
                }
            } else {
                n.dns_all.clone()
            },
        },
        None => NicState { adapter: adapter.to_string(), ..Default::default() },
    }
}

/// 由状态快照构造一条 Profile（撤销 / 回滚都走这条路径）
pub fn state_to_profile(st: &NicState) -> crate::store::Profile {
    let mut p = crate::store::Profile::default();
    p.name = "回滚到应用前状态".into();
    p.adapter = st.adapter.clone();
    p.dhcp = st.dhcp;
    p.ips = st.ips.clone();
    // 保存完整的一一对应掩码；正常配置 masks 为空，run_steps 会退回统一 p.mask。
    p.masks = st.masks.clone();
    p.mask = st.masks.first().cloned().unwrap_or_default();
    p.gateway = st.gateway.clone();
    // 多个 DNS 用 `;` 串起来 —— split_dns_list 会再拆开，index 递增
    p.dns1 = st.dns.join(";");
    p.dns2 = String::new();
    // 快照里既没有 DHCP 标记也没有 IP：无从还原，退回 DHCP（最接近"什么都没配"的状态）
    if !p.dhcp && p.ips.is_empty() {
        p.dhcp = true;
    }
    p
}

/// netsh 执行抽象。
///
/// 生产实现跑真的 netsh；测试实现只记录命令序列并按需返回失败。
/// 没有这层抽象，P0-3 的三态语义与回滚逻辑根本无法回归测试 ——
/// 真跑 netsh 需要管理员权限，还会真的改网卡。
pub trait NetshRunner {
    fn run(&self, args: &[&str]) -> Result<String, RunError>;
}

/// 生产实现：真跑 netsh
pub struct SystemNetsh;

impl NetshRunner for SystemNetsh {
    fn run(&self, args: &[&str]) -> Result<String, RunError> {
        run_netsh(args)
    }
}

/// 应用 DNS：填了就用手工 DNS，没填才还原为 DHCP 自动获取。
///
/// DHCP 模式和静态模式**共用**这段逻辑。关键：DHCP 只该管 IP 地址，
/// "IP 自动获取 + DNS 手工指定"是合法且常见的组合（Windows 自身也支持）。
/// 旧实现在 DHCP 分支无条件 `set dns dhcp`，会把用户改的 DNS 悄悄吞掉——
/// 表现就是"我把 8.8.8.8 改成 114.114.114.114，点应用却没变"。
fn run_dns_steps(
    a: &str,
    p: &crate::store::Profile,
    runner: &dyn NetshRunner,
    applied: &mut Vec<String>,
    failed: &mut Vec<(String, String)>,
    budget_left: &dyn Fn() -> bool,
) {
    // dns1 + dns2 合并成一个有序列表：第一个用 set dns（整表替换），
    // 其余用 add dns 且 index 从 2 开始**递增**（旧实现固定 index=2，多值会撞号）
    let dns_list: Vec<String> = split_dns_list(&p.dns1).into_iter().chain(split_dns_list(&p.dns2)).collect();
    if dns_list.is_empty() {
        // C# NetUtil.cs:448-452 的 else 分支：DNS 为空 → 还原为 DHCP
        match runner.run(&["interface", "ip", "set", "dns", a, "dhcp"]) {
            Ok(_) => applied.push("DNS → 自动获取（DHCP）".into()),
            Err(e) => failed.push(("DNS 还原为 DHCP".into(), e.to_string())),
        }
        return;
    }

    // validate=no：不对 DNS 服务器做可达性验证（DNS 不可达不该导致设置失败）
    // register=primary：把主 DNS 注册到系统（仅 set dns 支持，add dns 不支持）
    let first = dns_list[0].clone();
    let dns1_ok = match runner.run(&[
        "interface", "ip", "set", "dns", a, "static", &first, "register=primary", "validate=no",
    ]) {
        Ok(_) => {
            applied.push(format!("DNS {}", first));
            true
        }
        Err(e) => {
            failed.push((format!("DNS1 {}", first), e.to_string()));
            false
        }
    };
    if !dns1_ok {
        // 只有一个 DNS 时不存在"DNS2"，别报一条不存在的失败项误导用户
        if dns_list.len() > 1 {
            failed.push(("DNS2 及后续".into(), "DNS1 未生效，已跳过（否则会写到一张空的 DNS 表上）".into()));
        }
        return;
    }
    for (i, d) in dns_list.iter().skip(1).enumerate() {
        if !budget_left() {
            failed.push((
                format!("DNS{}", i + 2),
                format!("超过整体时间预算 {}ms，已中止后续命令", APPLY_BUDGET_MS),
            ));
            break;
        }
        let idx = (i + 2).to_string();
        match runner.run(&["interface", "ip", "add", "dns", a, d, &format!("index={}", idx), "validate=no"]) {
            Ok(_) => applied.push(format!("DNS {}（第 {} 个）", d, i + 2)),
            Err(e) => failed.push((format!("DNS{} {}", i + 2, d), e.to_string())),
        }
    }
}

/// 实际执行一组 netsh 命令，返回 (生效项, 失败项, 是否执行过任何命令)
///
/// `ran_any` 用来区分"什么都没执行就失败"（不需要回滚）与
/// "执行过但全挂了"（要回滚）。
fn run_steps(
    adapter: &str,
    p: &crate::store::Profile,
    runner: &dyn NetshRunner,
) -> (Vec<String>, Vec<(String, String)>, bool) {
    use std::time::Instant;
    let mut applied: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    let mut ran_any = false;
    let a = format!("name={}", adapter);
    let start = Instant::now();
    let budget_left = || APPLY_BUDGET_MS.saturating_sub(start.elapsed().as_millis() as u64) > 0;

    if p.dhcp {
        // DHCP 模式：IP 地址切回自动获取
        ran_any = true;
        match runner.run(&["interface", "ip", "set", "address", &a, "dhcp"]) {
            Ok(_) => applied.push("IP 获取方式 → 自动获取（DHCP）".into()),
            Err(e) => {
                failed.push(("设置地址为 DHCP".into(), e.to_string()));
                return (applied, failed, ran_any);
            }
        }
        // DNS 不无条件跟着 DHCP 走：填了就用手工 DNS，没填才自动获取。
        // 这样"IP 自动获取 + DNS 用 114.114.114.114"才生效。
        run_dns_steps(&a, p, runner, &mut applied, &mut failed, &budget_left);
        return (applied, failed, ran_any);
    }

    // ---------- 静态分支 ----------
    let mask = normalize_mask(&p.mask);
    let ip = p.first_ip();
    if ip.is_empty() {
        failed.push(("配置检查".into(), "没有可用的 IP 地址".into()));
        return (applied, failed, ran_any);
    }

    // 第 0 步：先还原 DHCP，清掉可能残留的多余 IP
    // （C# NetUtil.cs:418 的第一步；Rust 版退化时漏了，从配置 A（2 个 IP）
    //   切到配置 B（1 个 IP）时旧 IP 会残留，而界面显示新配置已激活）
    ran_any = true;
    match runner.run(&["interface", "ip", "set", "address", &a, "dhcp"]) {
        Ok(_) => { /* 清理成功是实现细节，不算"生效项" */ }
        Err(e) => failed.push(("清除残留 IP".into(), e.to_string())),
    }

    // 第 1 步：主 IP + 网关
    let mut args: Vec<String> = vec![
        "interface".into(),
        "ip".into(),
        "set".into(),
        "address".into(),
        a.clone(),
        "static".into(),
        ip.clone(),
        mask.clone(),
    ];
    if !p.gateway.is_empty() {
        args.push(p.gateway.clone());
        args.push("1".into());
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    match runner.run(&arg_refs) {
        Ok(_) => {
            // mask_to_bits 返回 Option：None = 掩码非法，Some(0) = **合法的 /0**。
            // 旧写法是 `Some(b) if b > 0`，把 /0 和非法一起抹成"没有前缀"，
            // 于是 /0 的网卡看起来像"掩码没设"。这里按 Option 的语义分开处理。
            let bits = crate::tools::mask_to_bits(&mask);
            applied.push(match bits {
                Some(b) => format!("IP {}/{}", ip, b),
                None => format!("IP {}", ip),
            });
            if !p.gateway.is_empty() {
                applied.push(format!("网关 {}", p.gateway));
            }
        }
        Err(e) => {
            // 主 IP 都没设上，后面的步骤没有意义（C# 版也是主 IP 失败即返回）
            failed.push((format!("设置主 IP {}", ip), e.to_string()));
            return (applied, failed, ran_any);
        }
    }

    // 第 2 步：追加其余 IP。每个 IP 用自己独立的掩码（回滚多 IP 不同掩码场景）；
    // p.masks 为空或长度不匹配时退回统一 mask（正常配置只有一个掩码框）。
    for (i, extra) in p.ips.iter().enumerate().skip(1) {
        if crate::tools::parse_ipv4(extra).is_none() {
            continue;
        }
        if !budget_left() {
            failed.push((
                format!("追加 IP {}", extra),
                format!("超过整体时间预算 {}ms，已中止后续命令", APPLY_BUDGET_MS),
            ));
            break;
        }
        let extra_mask = p
            .masks
            .get(i)
            .filter(|m| crate::tools::mask_to_bits(m).is_some())
            .cloned()
            .unwrap_or_else(|| mask.clone());
        match runner.run(&["interface", "ip", "add", "address", &a, extra, &extra_mask]) {
            Ok(_) => applied.push(format!("IP {}", extra)),
            Err(e) => failed.push((format!("追加 IP {}", extra), e.to_string())),
        }
    }

    // 第 3 步：DNS（与 DHCP 分支共用同一套逻辑）
    run_dns_steps(&a, p, runner, &mut applied, &mut failed, &budget_left);

    (applied, failed, ran_any)
}

/// 把配置应用到网卡（手动 IP 或 DHCP）。
///
/// 返回三态结果而不是 `Result`：**部分成功不是失败**。
/// 完全失败时自动回滚到应用前的状态；回滚失败会写进 `rollback_error` 如实上报。
pub fn apply_profile(adapter: &str, p: &crate::store::Profile) -> ApplyOutcome {
    apply_profile_with(adapter, p, &SystemNetsh)
}

/// 同 `apply_profile`，但可注入执行器（测试用）
pub fn apply_profile_with(adapter: &str, p: &crate::store::Profile, runner: &dyn NetshRunner) -> ApplyOutcome {
    // 应用前先抓状态：既是回滚目标，也是"撤销上次"要落的快照
    let pre = capture_state(adapter);
    apply_profile_from(adapter, p, runner, &pre)
}

/// 同上，但用给定的"应用前状态"（测试可注入，避免依赖本机真实网卡）
pub fn apply_profile_from(
    adapter: &str,
    p: &crate::store::Profile,
    runner: &dyn NetshRunner,
    pre: &NicState,
) -> ApplyOutcome {
    let (applied, failed, ran_any) = run_steps(adapter, p, runner);
    let mut out = ApplyOutcome { applied, failed, rolled_back: false, rollback_error: None, pre_state: pre.clone() };
    // 只有"一条都没生效"且"确实动过网卡"才回滚：
    // 部分成功时回滚会把用户已经要到的 IP 也撤掉，是倒退而不是保护。
    if out.applied.is_empty() && !out.failed.is_empty() && ran_any {
        let rp = state_to_profile(pre);
        let (r_applied, r_failed, _) = run_steps(adapter, &rp, runner);
        if r_failed.is_empty() && !r_applied.is_empty() {
            out.rolled_back = true;
        } else {
            out.rolled_back = false;
            let detail = if r_failed.is_empty() {
                "回滚命令全部成功，但没有可恢复的内容".to_string()
            } else {
                r_failed.iter().map(|(k, v)| format!("{}：{}", k, v)).collect::<Vec<_>>().join("；")
            };
            out.rollback_error = Some(detail);
        }
    }
    out
}

/// "24" -> "255.255.255.0"；已点分则原样
pub fn normalize_mask(m: &str) -> String {
    let m = m.trim();
    if let Ok(bits) = m.parse::<u32>() {
        if bits <= 32 {
            let v = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            return format!("{}.{}.{}.{}", (v >> 24) & 0xFF, (v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF);
        }
    }
    m.to_string()
}

/// 网卡是否被用户"禁用"（设备管理器里的红叉），注意和"没插网线"不是一回事
pub fn adapter_disabled(adapter: &str) -> bool {
    match adapter_pnp_id(adapter) {
        Some(id) => crate::devctl::dev_state(&id).disabled,
        None => false,
    }
}

/// 网卡设备是否在位（USB 网卡拔掉、设备已移除时为 false）
pub fn adapter_present(adapter: &str) -> bool {
    match adapter_pnp_id(adapter) {
        Some(id) => crate::devctl::dev_state(&id).present,
        None => true, // 拿不到 PnP 实例时不做判断，交给启停动作自己报错
    }
}

/// 禁用/启用网卡。
///
/// 主路径走 SetupAPI 设备实例（等同设备管理器），能处理 netsh 根本不认识的
/// USB 共享网卡 / 蓝牙 PAN；只有拿不到 PnP 实例 ID 时才退回 netsh。
pub fn set_adapter_enabled(adapter: &str, enable: bool) -> Result<crate::devctl::DevChange, String> {
    if let Some(id) = adapter_pnp_id(adapter) {
        return crate::devctl::set_enabled(&id, enable);
    }
    // 兜底：netsh。这里保留字面引号（实测带引号/不带引号两种写法 netsh 都能正确解析）。
    // 注意：Rust 的 Command::args 传的是 argv 数组，不存在 C# psi.Arguments 那种
    // "自己拼一整串命令再由运行时拆词"的问题，网卡名含空格不需要额外处理，
    // 也不要把 C# 的加引号规则照搬过来（那会持续误导维护者）。
    let a = format!("name=\"{}\"", adapter);
    let verb = if enable { "enable" } else { "disable" };
    match run_netsh(&["interface", "set", "interface", &a, "admin", verb]) {
        Ok(_) => Ok(crate::devctl::DevChange::Applied),
        Err(e) => Err(e.to_string()),
    }
}

/// Ping 的三态结果。
///
/// 旧实现只有一个 `Option<u32>`，"域名解析不了"和"目标不可达"被混成同一个 None，
/// 界面上只能显示"不可达"—— 用户填了个错域名，会以为自己网络有问题。
/// 现在把"解析不了"单独拎出来，界面才能给出可操作的提示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PingOutcome {
    /// 可达，耗时毫秒
    Reachable(u32),
    /// 目标合法（IPv4 或能解析的域名）但没有回应
    Unreachable,
    /// 目标无法解析成 IPv4 地址（格式非法 / 域名解析失败），附原因
    Unresolvable(String),
}

/// 域名 → 第一个 IPv4 地址（解析失败返回 None）。
///
/// 用 `ToSocketAddrs` 走系统解析器（getaddrinfo），不自己实现 DNS：
/// 域名可能是内网域名、可能有 hosts 记录、可能要走 NRPT 规则 ——
/// 自己解析等于把这些全丢。
pub fn resolve_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    use std::net::{SocketAddr, ToSocketAddrs};
    let host = host.trim();
    if host.is_empty() {
        // 空串会被 getaddrinfo 当成本机名解析（实测能返回本机 IP），必须挡住
        return None;
    }
    // (host, port) 形式的 ToSocketAddrs：端口填 0，只用它的主机解析部分
    let addrs = (host, 0u16).to_socket_addrs().ok()?;
    // 只要第一个 IPv4：IcmpSendEcho 只吃 IPv4 地址，IPv6 走不了这条路
    for a in addrs {
        if let SocketAddr::V4(v4) = a {
            // SocketAddrV4::ip() 返回 &Ipv4Addr（指向 socket 内部），这里要拷出来
            return Some(*v4.ip());
        }
    }
    None
}

/// Ping 一个目标（IPv4 字面量或域名），返回三态结果。默认由系统选出口，
/// 与 CMD ping 口径一致。需要钉死出口时用 [`ping_host_from`]。
pub fn ping_host(host: &str, timeout_ms: u32) -> PingOutcome {
    ping_host_from(host, timeout_ms, None)
}

/// 同 [`ping_host`]，但可指定本机 IPv4 源地址（多网卡现场锁定出口）。
///
/// 统一走系统 `ping.exe`：以前主界面用 IcmpSendEcho、多 Ping 用 ping.exe，
/// 两套判定口径在 Tailscale 等多网卡机器上完全相反（一个说通一个说不通）。
/// 现在全项目只有这一条 Ping 判定链路。
pub fn ping_host_from(host: &str, timeout_ms: u32, src: Option<&str>) -> PingOutcome {
    let host = host.trim();
    if host.is_empty() {
        return PingOutcome::Unresolvable("目标为空".into());
    }
    // 防参数注入 / 防误判：目标不允许以 "-" 开头
    //（历史行为：ping.exe 会把 "-t" 解析成"持续 ping"选项）
    if host.starts_with('-') {
        return PingOutcome::Unresolvable("目标不能以 '-' 开头".into());
    }
    let ip = match crate::tools::parse_ipv4(host) {
        Some(_) => host.to_string(),
        None => match resolve_ipv4(host) {
            Some(v4) => v4.to_string(),
            None => {
                return PingOutcome::Unresolvable(format!("不是合法的 IPv4 地址，且域名解析失败：{}", host));
            }
        },
    };
    match ping_cmd_src(&ip, timeout_ms, src) {
        Some(ms) => PingOutcome::Reachable(ms),
        None => PingOutcome::Unreachable,
    }
}

/// 可复用的 ICMP 句柄。
///
/// 原来每个包都 IcmpCreateFile + IcmpCloseHandle，扫 254 个地址就是 254 次建销句柄，
/// 现场实测会明显加大丢包/延迟（尤其是并发扫描时）。工作线程建一个句柄复用到扫完。
pub struct IcmpProbe {
    h: windows_sys::Win32::Foundation::HANDLE,
}

impl IcmpProbe {
    pub fn new() -> Option<Self> {
        unsafe {
            let h = windows_sys::Win32::NetworkManagement::IpHelper::IcmpCreateFile();
            if h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                None
            } else {
                Some(IcmpProbe { h })
            }
        }
    }

    /// 成功返回 RTT(ms)。
    ///
    /// 判定口径：`Status == IP_SUCCESS(0)` **且** 回包来源地址就是目标地址。
    /// 只认状态码不认来源，会把"中间设备代替应答"的回包算成在线（假阳性）。
    pub fn ping(&self, ip: &str, timeout_ms: u32) -> Option<u32> {
        use std::ffi::c_void;
        let addr = crate::tools::parse_ipv4(ip)?;
        unsafe {
            let payload = [0u8; 8];
            let reply_size = 0x400usize;
            let mut reply = vec![0u8; reply_size];
            let rc = windows_sys::Win32::NetworkManagement::IpHelper::IcmpSendEcho(
                self.h,
                addr,
                payload.as_ptr() as *const c_void,
                payload.len() as u16,
                std::ptr::null_mut(),
                reply.as_mut_ptr() as *mut c_void,
                reply_size as u32,
                timeout_ms.max(100),
            );
            if rc == 0 {
                return None;
            }
            echo_reply_rtt(&reply, addr)
        }
    }
}

/// 解析 ICMP_ECHO_REPLY，只认"目标本人回的成功应答"。
///
/// Address@0 Status@4 RoundTripTime@8。只查 Status 不查 Address 会把
/// 中间设备代替目标应答的回包算成在线——现场表现就是"CMD ping 不通，
/// 软件却显示通"，而真正通的设备反而被并发丢包漏掉。
fn echo_reply_rtt(reply: &[u8], addr: u32) -> Option<u32> {
    if reply.len() < 12 {
        return None;
    }
    let from = u32::from_le_bytes(reply[0..4].try_into().ok()?);
    let status = u32::from_le_bytes(reply[4..8].try_into().ok()?);
    let rtt = u32::from_le_bytes(reply[8..12].try_into().ok()?);
    if status == 0 && from == addr {
        Some(rtt)
    } else {
        None
    }
}

impl Drop for IcmpProbe {
    fn drop(&mut self) {
        unsafe {
            let _ = windows_sys::Win32::NetworkManagement::IpHelper::IcmpCloseHandle(self.h);
        }
    }
}

/// 从 ping.exe 输出里取 RTT。中文「时间=26ms」/ 英文「time=26ms」。
fn parse_ping_rtt(text: &str) -> Option<u32> {
    for pat in ["时间=", "時間=", "time=", "平均 = ", "Average = "] {
        if let Some(i) = text.find(pat) {
            let rest = &text[i + pat.len()..];
            let digits: String = rest.chars().skip_while(|c| c.is_whitespace()).take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<u32>() {
                return Some(v);
            }
        }
    }
    None
}

/// 用系统 ping.exe 探测，判定口径与 CMD 完全一致。
///
/// 为什么不再直接用 IcmpSendEcho：本机装 Tailscale 等多网卡时，IpHelper 直接发包
/// 会选到与 CMD 不同的出口（实测 192.168.15.1 走 Tailscale 被判通，而 CMD 超时；
/// 223.5.5.5 反过来），现场看到的"假在线 + 真通被漏掉"就是这么来的。
/// 退出码由系统 ping 自己判定，不依赖界面语言；RTT 解析不到时记 0 不影响在线结论。
pub fn ping_cmd(ip: &str, timeout_ms: u32) -> Option<u32> {
    ping_cmd_src(ip, timeout_ms, None)
}

/// 构造 ping.exe 参数；`src` 是本机的 IPv4 源地址，传了就用 `-S` 锁定出口网卡。
/// 抽成纯函数是为了单测能验证 `-S` 的位置，不用真发 ICMP。
fn ping_args(timeout_ms: u32, src: Option<&str>, ip: &str) -> Vec<String> {
    let t = timeout_ms.max(100).to_string();
    let mut args = vec!["-n".to_string(), "1".to_string(), "-w".to_string(), t];
    if let Some(s) = src.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-S".to_string());
        args.push(s.to_string());
    }
    args.push(ip.to_string());
    args
}

/// 指定源地址（= 指定出口网卡）的系统 Ping。
///
/// 多网卡现场（以太网 + WiFi + Tailscale）系统默认路由经常和要扫的网段不一致，
/// 这时必须从目标所在网卡的地址发包。`-S` 后面必须是本机已配的 IPv4；
/// 写错地址时 ping.exe 会直接报错退出，这里按"不在线"处理，不会误判成在线。
pub fn ping_cmd_src(ip: &str, timeout_ms: u32, src: Option<&str>) -> Option<u32> {
    let args = ping_args(timeout_ms, src, ip);
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let text = run_console(&sys_exe("ping.exe"), &refs, timeout_ms as u64 + 3000).ok()?;
    Some(parse_ping_rtt(&text).unwrap_or(0))
}

/// 对外统一的单次 Ping 入口。判定走系统 ping，与 CMD 一致。
pub fn icmp_ping(ip: &str, timeout_ms: u32) -> Option<u32> {
    ping_cmd(ip, timeout_ms)
}

/// 找与目标同子网的本机 IPv4，作为探测该目标时应使用的源地址。
///
/// 用途：ping 只为把目标塞进 ARP 缓存，随后 `arp -a` 才能查到 MAC。
/// 多网卡机器上若从默认路由（常是 WLAN / Tailscale）发包，目标不会出现在
/// 目标网段那块网卡的 ARP 缓存里，于是"查 IP 占用"永远查不到——看起来像设备不在线。
/// 找不到同网段网卡时返回 None，维持原来的系统自动选路。
pub fn source_ip_for_target(target: &str) -> Option<String> {
    let t = crate::tools::parse_ipv4(target)?;
    for n in get_nics() {
        if !n.up || n.disabled {
            continue;
        }
        for (ip, mask) in n.ips.iter().zip(n.masks.iter()) {
            let a = match crate::tools::parse_ipv4(ip) {
                Some(v) => v,
                None => continue,
            };
            let bits = match crate::tools::mask_to_bits(mask) {
                Some(b) if b <= 32 => b,
                _ => continue,
            };
            let netmask = if bits == 0 { 0u32 } else { u32::MAX << (32 - bits) };
            if a & netmask == t & netmask {
                return Some(ip.clone());
            }
        }
    }
    None
}

/// 单块网卡的一行摘要："192.168.1.5/24"
pub fn nic_summary(n: &NicInfo) -> String {
    if n.ips.is_empty() {
        return "无 IP".into();
    }
    let mut s = n.ips[0].clone();
    if let Some(m) = n.masks.first() {
        // Some(0) 是合法的 /0，不能当成"没有前缀"抹掉（None 才是拿不到/非法）
        if let Some(bits) = crate::tools::mask_to_bits(m) {
            s = format!("{}/{}", s, bits);
        }
    }
    s
}

/// 调试输出：网卡枚举明细（/list 用）
pub fn debug_list() -> String {
    let ptab = prefix_table();
    let mut sb = String::new();
    sb.push_str(&format!("[prefix_table] {} 项\n", ptab.len()));
    let mut ks: Vec<_> = ptab.iter().collect();
    ks.sort();
    for (k, v) in ks {
        sb.push_str(&format!("  ifidx={} {} /{}\n", k.0, k.1, v));
    }
    for n in get_nics() {
        let dev = adapter_pnp_id(&n.name)
            .map(|id| {
                let s = crate::devctl::dev_state(&id);
                format!("present={} disabled={} id={}", s.present, s.disabled, id)
            })
            .unwrap_or_else(|| "无 PnP 实例（走 netsh 兜底）".to_string());
        sb.push_str(&format!(
            "  NIC {} up={} ips={:?} masks={:?} gw={} dns={}\n      dev: {}\n",
            n.name, n.up, n.ips, n.masks, n.gateway, n.dns, dev
        ));
    }
    sb
}

/// 网卡详情文本（与 C# NetUtil.NicDetailText 同规则，\r\n 分行）
///
/// 追加 WiFi 信息：勾了「WiFi 名称 / WiFi 密码」时，把当前连接的 SSID（和明文口令）
/// 挂在对应的无线网卡下面。无线接口名与网卡名一致（都是"网络连接"名，如 WLAN），
/// 所以按名字配对；配不上就不显示（不硬塞给别的网卡）。
pub fn nic_detail_text(cs: &crate::store::ContentCfg, hidden: &[String]) -> String {
    let mut sb = String::new();
    // 只有开了对应开关才去查无线信息：不需要时一次 API 都不调
    let want_wifi = cs.show_wifi_name || cs.show_wifi_password;
    let wifi = if want_wifi {
        crate::wifi::current_connections(cs.show_wifi_password)
    } else {
        Vec::new()
    };
    for n in get_nics() {
        if hidden.iter().any(|h| h == &n.name) {
            continue;
        }
        if !cs.show_down && !n.up {
            continue;
        }
        if !sb.is_empty() {
            sb.push_str("\r\n");
        }
        if !n.up {
            sb.push_str(&format!("{}   【未连接】", n.name));
            continue;
        }
        sb.push_str(&format!("{}   【已连接{}】", n.name, if n.dhcp { " · DHCP" } else { " · 静态" }));
        for (i, ip) in n.ips.iter().enumerate() {
            let m = n.masks.get(i).map(|s| s.as_str()).unwrap_or("");
            if cs.show_ip {
                sb.push_str(&format!("\r\n    IP:   {}", ip));
                if cs.show_mask && !m.is_empty() {
                    sb.push_str(&format!(" / {}", m));
                }
            } else if cs.show_mask && !m.is_empty() {
                sb.push_str(&format!("\r\n    掩码: {}", m));
            }
        }
        if cs.show_gw && !n.gateway.is_empty() {
            sb.push_str(&format!("\r\n    网关: {}", n.gateway));
        }
        if cs.show_dns && !n.dns.is_empty() {
            sb.push_str(&format!("\r\n    DNS:  {}", n.dns));
        }
        if cs.show_mac && !n.mac.is_empty() {
            sb.push_str(&format!("\r\n    MAC:  {}", n.mac));
        }
        // WiFi 信息挂在名字对得上的那块无线网卡下
        if want_wifi {
            let g = if n.guid.is_empty() { None } else { Some(n.guid.as_str()) };
            if let Some(w) = match_wifi(&wifi, &n.name, g) {
                if cs.show_wifi_name {
                    sb.push_str(&format!("\r\n    WiFi: {}", w.ssid));
                }
                if cs.show_wifi_password {
                    match &w.password {
                        Some(p) => sb.push_str(&format!("\r\n    密码: {}", p)),
                        None => {
                            let why = w.password_note.clone().unwrap_or_else(|| "未保存明文口令".into());
                            sb.push_str(&format!("\r\n    密码: （{}）", why));
                        }
                    }
                }
            }
        }
    }
    if sb.is_empty() {
        sb.push_str("没有需要显示的网卡信息");
    }
    sb
}

/// 无线接口名与网卡名是否指同一块设备。
///
/// 两边都是"网络连接"名（用户在 ncpa.cpl 里看到的名字），通常字面相同；
/// 但 Windows 有时在网卡名后面带后缀（"WLAN 2"、"无线网络连接 3"），
/// 或者网卡名带序号而接口名不带，所以做一次宽松匹配。
fn same_iface(iface: &str, nic: &str) -> bool {
    let i = iface.trim();
    let n = nic.trim();
    if i.is_empty() || n.is_empty() {
        return false;
    }
    if i.eq_ignore_ascii_case(n) {
        return true;
    }
    // 去掉尾部序号后比较："WLAN 2" vs "WLAN"
    let strip = |s: &str| -> String {
        let s = s.trim();
        match s.rfind(' ') {
            Some(p) if p + 1 < s.len() && s[p + 1..].chars().all(|c| c.is_ascii_digit()) => s[..p].to_string(),
            _ => s.to_string(),
        }
    };
    strip(i).eq_ignore_ascii_case(&strip(n))
}

/// 用 GUID 精确配对无线接口与网卡。
///
/// GUID 是唯一可靠依据：网卡列表按注册表 `Network\{GUID}\Connection\Name` 的连接名排，
/// WLAN 接口的 GUID 与之**完全同一个**，因此一一对应，不受重名/改名影响。
fn match_wifi<'a>(wifi: &'a [crate::wifi::WifiInfo], nic: &str, nic_guid: Option<&str>) -> Option<&'a crate::wifi::WifiInfo> {
    if let Some(g) = nic_guid {
        if let Some(w) = wifi.iter().find(|w| w.interface_guid.eq_ignore_ascii_case(g)) {
            return Some(w);
        }
    }
    // 退而求其次：按连接名匹配
    wifi.iter().find(|w| same_iface(&w.interface_name, nic))
}

/// 判定某条配置是否"当前激活"（已经应用到网卡上）。
///
/// 口径 = 实测比对：把 get_nics() 采到的在位网卡真实参数（IP / 掩码 / 网关）
/// 与配置里存的值逐项比，全部命中才算激活。
///
/// 为什么不用"上次应用了哪条"的记录：用户随后在 ncpa.cpl / 系统设置里手改 IP、
/// DHCP 续约换了地址、拔插网卡之后，记录下来的"激活项"会长期骗人；
/// 实测比对永远反映网卡此刻的真实状态，也不需要往 profiles.json 里加新字段。
pub fn is_profile_active(p: &crate::store::Profile, nics: &[NicInfo]) -> bool {
    // 配置里记了网卡就优先只认这块：同一个 IP 出现在多块网卡上时（多网口设备很常见）
    // 靠网卡名区分，避免两条配置同时亮"激活"
    if !p.adapter.is_empty() && nics.iter().any(|n| n.name == p.adapter && nic_matches_profile(p, n)) {
        return true;
    }
    // 网卡在系统里改了名 / 换了网口：参数全等仍然算激活。
    // 否则刚应用完、只把网卡名改了一下标记就消失，比不标更误导。
    // 这条兜底路径要求链路是通的：不然 DHCP 配置会同时命中蓝牙/APIPA 那些未连接的网卡
    nics.iter().any(|n| n.up && nic_matches_profile(p, n))
}

/// 单块网卡与配置的参数比对。
/// 注意这里不看链路状态（up）：网线拔掉时 IP 仍然配置在网卡上，
/// "配置已应用"这件事没变（实测：以太网断线时静态 IP 与网关照样在，只是 OperStatus=down），
/// 拿链路状态参与判断会让用户一拔网线标记就消失
fn nic_matches_profile(p: &crate::store::Profile, n: &NicInfo) -> bool {
    if p.dhcp {
        // DHCP 配置：网卡确实是自动获取就算激活，静态参数不参与比对
        return n.dhcp;
    }
    if p.ips.is_empty() {
        return false;
    }
    // 多 IP 配置：每个 IP 都必须落在同一块网卡上。
    // 掩码必须按"该 IP 对应的那一项"比：一块网卡常同时挂着静态 IP（/24）
    // 和 APIPA 169.254.x.x（/16），而 GAA 枚举顺序不保证，拿 masks[0] 去比
    // 会时对时错（实测：以太网 ips=[169.254.92.61, 192.168.1.13] 时激活标记丢失）
    let want = normalize_mask(&p.mask);
    for ip in &p.ips {
        let Some(pos) = n.ips.iter().position(|x| x == ip) else {
            return false;
        };
        // 归一化后再比；任一侧没取到就不比，免得前缀表读取失败把激活误判成没激活
        let got = n.masks.get(pos).cloned().unwrap_or_default();
        if !want.is_empty() && !got.is_empty() && want != got {
            return false;
        }
    }
    // 网关：配置没填网关就不参与比对（DHCP 网关、无网关网段都属正常）
    p.gateway.is_empty() || n.gateway == p.gateway
}

// ---------- 开机自启（计划任务） ----------

pub const AUTOSTART_TASK: &str = "NetProfiles_AutoStart";

/// 系统工具执行（带超时）。
/// schtasks 挂住会卡死后台自检线程，这里和 netsh 共用同一套超时机制。
fn run_exe(name: &str, args: &[&str]) -> Result<String, RunError> {
    run_text(&sys_exe(name), args, TOOL_TIMEOUT_MS)
}

/// schtasks /XML 的输出是 UTF-16LE（带 BOM），按 UTF-8/GBK 解码会得到乱码，
/// 这里单独取原始字节并按 BOM 判断编码。
fn run_exe_bytes(name: &str, args: &[&str]) -> Result<(bool, Vec<u8>), RunError> {
    run_capture(&sys_exe(name), args, TOOL_TIMEOUT_MS)
}

/// 控制台输出解码（BOM 判定 + 无 BOM 的 UTF-16 启发式）
fn decode_console(b: &[u8]) -> String {
    crate::util::decode_console_bytes(b)
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&close)? + s;
    Some(xml[s..e].trim().trim_matches('"').trim().to_string())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub struct AutoStartInfo {
    /// 任务实际启动的 exe 路径
    pub command: String,
    /// 是否为新版任务定义（无电池限制、无 72 小时时限、带失败重启）
    pub modern: bool,
}

/// 查询自启任务。返回 None = 未开启（或查询失败）。
pub fn auto_start_info() -> Option<AutoStartInfo> {
    let (ok, raw) = run_exe_bytes("schtasks.exe", &["/Query", "/TN", AUTOSTART_TASK, "/XML"]).ok()?;
    if !ok {
        return None;
    }
    let xml = decode_console(&raw);
    let command = extract_tag(&xml, "Command")?;
    let modern = xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>")
        && xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>")
        && xml.contains("<RestartOnFailure>");
    Some(AutoStartInfo { command, modern })
}

pub fn is_auto_start() -> bool {
    auto_start_info().is_some()
}

fn auto_start_xml(exe: &str) -> String {
    let dir = std::path::Path::new(exe).parent().map(|p| p.display().to_string()).unwrap_or_default();
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>网络配置管理器：登录时自动启动（最小化到托盘）</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
      <Delay>PT5S</Delay>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#,
        user = xml_escape(&user),
        exe = xml_escape(exe),
        dir = xml_escape(&dir)
    )
}

fn write_utf16(path: &std::path::Path, s: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::File::create(path)?;
    f.write_all(&[0xFF, 0xFE])?;
    let mut buf = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    f.write_all(&buf)
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
}

pub fn set_auto_start(on: bool) -> String {
    if on {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        let xml = auto_start_xml(&exe);
        let tmp = std::env::temp_dir().join("np_autostart_task.xml");
        if write_utf16(&tmp, &xml).is_err() {
            return "写入任务定义失败（临时目录不可写）".into();
        }
        let tmp_s = tmp.display().to_string();
        let first = run_exe("schtasks.exe", &["/Create", "/F", "/TN", AUTOSTART_TASK, "/XML", &tmp_s]);
        let _ = std::fs::remove_file(&tmp);
        let o = match first {
            Ok(_) => return "开机自启已开启".into(),
            Err(e) => e.to_string(),
        };
        // 回退：极少数环境（旧系统/组策略）拒绝 XML 定义时才走命令行创建。
        // 代价是会出现默认的 72 小时执行时限与电池限制。
        let tr = format!("\"{}\"", exe);
        match run_exe(
            "schtasks.exe",
            &["/Create", "/F", "/RL", "HIGHEST", "/SC", "ONLOGON", "/TN", AUTOSTART_TASK, "/TR", &tr],
        ) {
            Ok(o2) => format!("开机自启已开启（兼容模式：{}）", first_line(&o2)),
            Err(e2) => {
                format!("创建计划任务失败: {}（XML 方式失败原因：{}）", first_line(&e2.to_string()), first_line(&o))
            }
        }
    } else {
        match run_exe("schtasks.exe", &["/Delete", "/F", "/TN", AUTOSTART_TASK]) {
            Ok(_) => "开机自启已关闭".into(),
            Err(e) => {
                let s = e.to_string();
                if s.contains("不存在") || s.contains("does not exist") {
                    "开机自启已关闭".into()
                } else {
                    format!("关闭失败: {}", first_line(&s))
                }
            }
        }
    }
}

/// 启动时自检：exe 被移动/改名，或任务还是旧版定义（有 72 小时时限、电池限制），
/// 就按当前路径重建任务。绿色软件换目录后自启失效是最常见的"静默失败"。
pub fn repair_auto_start_if_needed() {
    if let Some(info) = auto_start_info() {
        let cur = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
        if !cur.is_empty() && (!info.command.eq_ignore_ascii_case(&cur) || !info.modern) {
            let _ = set_auto_start(true);
        }
    }
}

// ---------- 改 IP 主链路测试（netsh 注入，零进程 / 零权限 / 零真实网卡） ----------
//
// 为什么需要这一套：改 IP 是本工具唯一直接操作操作系统网络栈的路径，
// 一次要发 2~5 条 netsh 命令。P0-2（超时）/ P0-3（三态 + 自动回滚）/ C# 行为对齐
// 这些刚落地又最要命的逻辑，在本模块落地前**一条测试都没有**——回归全靠手点。
//
// 注入方式：`NetshRunner` trait（见上文）+ `apply_profile_from(runner, pre)`。
//  - `apply_profile_with` 会先调 `capture_state()` 抓本机真实网卡状态 → 测试不可用；
//  - `apply_profile_from` 允许同时注入"应用前状态"（回滚目标）→ 完全脱离本机环境。
//
// 断言方式：FakeNetsh 把每次 `run` 的**参数数组**原样录下来，
// 逐元素比对（netsh 是数组参数，拼接成字符串比对会漏掉"少一个参数"这类错）。
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    // ---------- 无线接口名匹配 ----------

    #[test]
    fn same_iface_matches_exact_name() {
        assert!(same_iface("WLAN", "WLAN"));
        assert!(same_iface("Wi-Fi", "Wi-Fi"));
    }

    #[test]
    fn same_iface_ignores_case_and_space() {
        assert!(same_iface(" wlan ", "WLAN"));
    }

    #[test]
    fn same_iface_tolerates_trailing_number() {
        // Windows 有时网卡名带序号而接口名不带
        assert!(same_iface("WLAN", "WLAN 2"));
        assert!(same_iface("无线网络连接", "无线网络连接 3"));
    }

    #[test]
    fn same_iface_rejects_different_names() {
        assert!(!same_iface("WLAN", "以太网"));
        assert!(!same_iface("", "WLAN"));
        assert!(!same_iface("WLAN", ""));
    }

    // ---------- 测试替身 ----------

    /// 记录调用 + 按预设脚本回放响应。
    ///
    /// `NetshRunner::run` 收 `&self`，所以内部状态用 `RefCell`（单线程测试，无并发问题）。
    struct FakeNetsh {
        /// 每次调用的参数数组，按调用顺序
        calls: RefCell<Vec<Vec<String>>>,
        /// 按调用顺序回放的响应；用完后统一回 `default_reply`
        script: RefCell<Vec<Result<String, RunError>>>,
        /// 脚本用尽后的兜底响应
        default_reply: Result<String, RunError>,
    }

    impl FakeNetsh {
        /// 全部成功
        fn all_ok() -> Self {
            FakeNetsh {
                calls: RefCell::new(Vec::new()),
                script: RefCell::new(Vec::new()),
                default_reply: Ok(String::new()),
            }
        }

        /// 按调用顺序回放；脚本用尽后回 `default_reply`（默认成功）
        fn with_script(script: Vec<Result<String, RunError>>) -> Self {
            FakeNetsh {
                calls: RefCell::new(Vec::new()),
                script: RefCell::new(script),
                default_reply: Ok(String::new()),
            }
        }

        /// 脚本用尽后统一失败（用于"回滚也失败"场景）
        fn then_always_err(msg: &str) -> Self {
            FakeNetsh {
                calls: RefCell::new(Vec::new()),
                script: RefCell::new(Vec::new()),
                default_reply: Err(RunError::Failed(msg.to_string())),
            }
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.borrow().clone()
        }

        fn call_count(&self) -> usize {
            self.calls.borrow().len()
        }
    }

    impl NetshRunner for FakeNetsh {
        fn run(&self, args: &[&str]) -> Result<String, RunError> {
            self.calls.borrow_mut().push(args.iter().map(|s| s.to_string()).collect());
            let mut script = self.script.borrow_mut();
            if script.is_empty() {
                return self.default_reply.clone();
            }
            script.remove(0)
        }
    }

    fn ok() -> Result<String, RunError> {
        Ok(String::new())
    }

    fn err(msg: &str) -> Result<String, RunError> {
        Err(RunError::Failed(msg.to_string()))
    }

    fn timeout(ms: u64) -> Result<String, RunError> {
        Err(RunError::TimedOut { elapsed_ms: ms })
    }

    // ---------- 夹具 ----------

    const ADAPTER: &str = "以太网";

    /// 一条典型的静态配置：1 个 IP + 网关 + 1 个 DNS
    fn static_profile() -> crate::store::Profile {
        let mut p = crate::store::Profile::default();
        p.adapter = ADAPTER.into();
        p.ips = vec!["192.168.1.10".into()];
        p.mask = "255.255.255.0".into();
        p.gateway = "192.168.1.1".into();
        p.dns1 = "8.8.8.8".into();
        p
    }

    /// 应用前状态：DHCP（最常见的回滚目标）
    fn pre_dhcp() -> NicState {
        NicState {
            adapter: ADAPTER.into(),
            dhcp: true,
            ips: vec![],
            masks: vec![],
            gateway: String::new(),
            dns: vec![],
        }
    }

    /// 应用前状态：静态 IP（回滚要走完整静态流程）
    fn pre_static() -> NicState {
        NicState {
            adapter: ADAPTER.into(),
            dhcp: false,
            ips: vec!["10.0.0.5".into()],
            masks: vec!["255.255.255.0".into()],
            gateway: "10.0.0.1".into(),
            dns: vec!["9.9.9.9".into()],
        }
    }

    /// 找到 failed 里原因匹配的那一条
    fn failed_reason(out: &ApplyOutcome, key: &str) -> Option<String> {
        out.failed.iter().find(|(k, _)| k.contains(key)).map(|(_, v)| v.clone())
    }

    fn applied_contains(out: &ApplyOutcome, needle: &str) -> bool {
        out.applied.iter().any(|a| a.contains(needle))
    }

    // ---------- 用例 1：全部成功 ----------

    #[test]
    fn apply_static_all_success() {
        let p = static_profile();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        // 三态：全部成功
        assert!(out.failed.is_empty(), "不该有失败项，实际：{:?}", out.failed);
        assert!(out.is_success());
        assert!(!out.is_partial());
        assert!(!out.is_total_failure());
        assert!(!out.rolled_back, "成功时不该回滚");
        assert!(out.rollback_error.is_none());

        // 生效项：IP / 网关 / DNS 都在
        assert!(applied_contains(&out, "IP 192.168.1.10/24"), "生效项：{:?}", out.applied);
        assert!(applied_contains(&out, "网关 192.168.1.1"), "生效项：{:?}", out.applied);
        assert!(applied_contains(&out, "DNS 8.8.8.8"), "生效项：{:?}", out.applied);

        // 命令序列：先清残留 → 设静态 IP+网关 → 设 DNS
        let calls = fake.calls();
        assert_eq!(calls.len(), 3, "命令序列：{:?}", calls);
        assert_eq!(calls[0], vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"]);
        assert_eq!(
            calls[1],
            vec![
                "interface",
                "ip",
                "set",
                "address",
                "name=以太网",
                "static",
                "192.168.1.10",
                "255.255.255.0",
                "192.168.1.1",
                "1"
            ]
        );
        assert_eq!(
            calls[2],
            vec![
                "interface",
                "ip",
                "set",
                "dns",
                "name=以太网",
                "static",
                "8.8.8.8",
                "register=primary",
                "validate=no"
            ]
        );
    }

    // ---------- 用例 2：DNS2 失败 → 部分成功 ----------

    #[test]
    fn apply_dns2_fails_is_partial_success() {
        // 命令序列：0 清残留 / 1 设静态 / 2 set dns / 3 add dns → 让第 4 条失败
        let mut p = static_profile();
        p.dns1 = "8.8.8.8".into();
        p.dns2 = "8.8.4.4".into();
        let fake = FakeNetsh::with_script(vec![ok(), ok(), ok(), err("DNS 服务器不可达")]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        // 主 IP 与 DNS1 生效，DNS2 没生效
        assert!(applied_contains(&out, "IP 192.168.1.10/24"), "生效项：{:?}", out.applied);
        assert!(applied_contains(&out, "DNS 8.8.8.8"), "生效项：{:?}", out.applied);
        assert!(!applied_contains(&out, "8.8.4.4"), "DNS2 不该出现在生效项里：{:?}", out.applied);

        // 失败项带上原因
        let reason = failed_reason(&out, "DNS2").expect("应有 DNS2 失败项");
        assert!(reason.contains("DNS 服务器不可达"), "失败原因：{}", reason);

        // 三态：部分成功
        assert!(out.is_partial(), "应为部分成功：applied={:?} failed={:?}", out.applied, out.failed);
        assert!(!out.is_success());
        assert!(!out.is_total_failure());

        // 【与任务书的差异，务必留意】
        // 任务书写的是 "rolled_back == true（自动回滚了）"。
        // 实测当前实现是 **false** —— 详见 run_steps 里的注释：
        //   "只有『一条都没生效』且『确实动过网卡』才回滚：
        //    部分成功时回滚会把用户已经要到的 IP 也撤掉，是倒退而不是保护。"
        // 换句话说：DNS2 失败但 IP 已生效 → **不回滚**（这是有意的设计决策）。
        // 本测试锁定当前实现行为；若产品口径要改成"任何失败都回滚"，
        // 需同步改 run_steps 的回滚条件，本用例也要跟着改。
        assert!(!out.rolled_back, "部分成功按当前设计不回滚；若口径变了请同步改本用例");
        assert!(out.rollback_error.is_none());

        // 没有额外的回滚命令被发出（回滚也是走同一套 netsh 命令，这里断言"一条都没多发"）
        assert_eq!(fake.call_count(), 4, "不应有回滚命令：{:?}", fake.calls());
    }

    // ---------- 用例 3：主 IP 设置失败 → 完全失败 + 自动回滚 ----------

    #[test]
    fn apply_main_ip_fails_rolls_back() {
        // 0 清残留（成功）/ 1 设静态 IP（失败）/ 2~3 回滚（成功）
        let p = static_profile();
        let fake = FakeNetsh::with_script(vec![ok(), err("拒绝访问"), ok(), ok()]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        // 没有任何一项生效
        assert!(out.applied.is_empty(), "不应有生效项：{:?}", out.applied);
        assert!(out.is_total_failure());
        assert!(!out.is_success());
        assert!(!out.is_partial());

        // 失败项指向主 IP
        let reason = failed_reason(&out, "设置主 IP").expect("应有主 IP 失败项");
        assert!(reason.contains("拒绝访问"), "失败原因：{}", reason);

        // 自动回滚成功
        assert!(out.rolled_back, "主 IP 失败后应自动回滚");
        assert!(out.rollback_error.is_none());

        // **回滚用的也是同一套 netsh 命令**：目标状态是 DHCP → 两条 dhcp 命令
        let calls = fake.calls();
        assert_eq!(calls.len(), 4, "命令序列：{:?}", calls);
        assert_eq!(calls[2], vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"], "回滚的第 1 条命令");
        assert_eq!(calls[3], vec!["interface", "ip", "set", "dns", "name=以太网", "dhcp"], "回滚的第 2 条命令");
    }

    #[test]
    fn apply_main_ip_fails_rollback_to_static_state_uses_full_sequence() {
        // 应用前是静态 IP → 回滚要走完整静态流程（清残留 → 设静态 → 设 DNS）
        let p = static_profile();
        let fake = FakeNetsh::with_script(vec![
            ok(),            // 0 清残留
            err("拒绝访问"), // 1 设静态 IP 失败
            ok(),            // 2 回滚：清残留
            ok(),            // 3 回滚：设静态 10.0.0.5
            ok(),            // 4 回滚：设 DNS 9.9.9.9
        ]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_static());

        assert!(out.applied.is_empty());
        assert!(out.rolled_back, "回滚到静态状态应成功");

        let calls = fake.calls();
        assert_eq!(calls.len(), 5, "命令序列：{:?}", calls);
        assert_eq!(
            calls[3],
            vec![
                "interface",
                "ip",
                "set",
                "address",
                "name=以太网",
                "static",
                "10.0.0.5",
                "255.255.255.0",
                "10.0.0.1",
                "1"
            ],
            "回滚必须还原到应用前的 IP/掩码/网关"
        );
        assert_eq!(
            calls[4],
            vec![
                "interface",
                "ip",
                "set",
                "dns",
                "name=以太网",
                "static",
                "9.9.9.9",
                "register=primary",
                "validate=no"
            ],
            "回滚必须还原到应用前的 DNS"
        );
        // 回滚目标必须来自 pre_state，而不是当前 profile
        assert_eq!(out.pre_state.ips, vec!["10.0.0.5".to_string()]);
    }

    // ---------- 用例 4：多 IP 部分失败 ----------

    #[test]
    fn apply_extra_ip_fails_keeps_main_ip() {
        let mut p = static_profile();
        p.ips = vec!["192.168.1.10".into(), "192.168.1.11".into()];
        // 0 清残留 / 1 设主 IP / 2 追加 IP（失败）/ 3 设 DNS
        let fake = FakeNetsh::with_script(vec![ok(), ok(), err("地址已存在"), ok()]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        // 主 IP 生效、追加 IP 没生效
        assert!(applied_contains(&out, "IP 192.168.1.10/24"), "生效项：{:?}", out.applied);
        assert!(!applied_contains(&out, "192.168.1.11"), "追加 IP 不该生效：{:?}", out.applied);
        let reason = failed_reason(&out, "追加 IP 192.168.1.11").expect("应有追加 IP 失败项");
        assert!(reason.contains("地址已存在"), "失败原因：{}", reason);

        // 部分成功 → 不回滚（当前设计）
        assert!(out.is_partial());
        assert!(!out.rolled_back);

        // 追加 IP 的命令形状：add address（不是 set）
        let calls = fake.calls();
        assert_eq!(calls[2], vec!["interface", "ip", "add", "address", "name=以太网", "192.168.1.11", "255.255.255.0"]);
    }

    // ---------- 用例 4b：多 IP 各自独立掩码 ----------

    #[test]
    fn apply_multi_ip_uses_per_ip_masks() {
        // 一块网卡同时挂两个网段（管理网 /24 + 业务网 /16），每个 IP 必须带自己的掩码，
        // 否则第二个 IP 会套用第一个的掩码，网段算错。
        let mut p = static_profile();
        p.ips = vec!["192.168.1.10".into(), "10.0.0.5".into()];
        p.mask = "255.255.255.0".into();
        p.masks = vec!["255.255.255.0".into(), "255.255.0.0".into()];
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        let calls = fake.calls();
        // 追加 IP 的命令必须带它自己的掩码，而不是主 IP 的
        assert_eq!(
            calls[2],
            vec!["interface", "ip", "add", "address", "name=以太网", "10.0.0.5", "255.255.0.0"],
            "追加 IP 必须使用自己那一条掩码：{:?}",
            calls[2]
        );
    }

    #[test]
    fn apply_multi_ip_falls_back_to_shared_mask() {
        // masks 为空（界面只填了一个掩码）→ 所有 IP 共用主掩码
        let mut p = static_profile();
        p.ips = vec!["192.168.1.10".into(), "192.168.1.11".into()];
        p.mask = "255.255.255.0".into();
        p.masks = Vec::new();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        let calls = fake.calls();
        assert_eq!(
            calls[2],
            vec!["interface", "ip", "add", "address", "name=以太网", "192.168.1.11", "255.255.255.0"],
            "未填逐条掩码时应退回统一掩码：{:?}",
            calls[2]
        );
    }

    // ---------- 用例 5：DNS 多值拆分 ----------

    #[test]
    fn apply_dns_multi_value_splits_into_set_and_add() {
        let mut p = static_profile();
        p.dns1 = "8.8.8.8;8.8.4.4".into();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        assert!(applied_contains(&out, "DNS 8.8.8.8"));
        assert!(applied_contains(&out, "8.8.4.4"));

        let calls = fake.calls();
        assert_eq!(calls.len(), 4, "命令序列：{:?}", calls);
        // 第 1 条 DNS：set（整表替换）
        assert_eq!(
            calls[2],
            vec![
                "interface",
                "ip",
                "set",
                "dns",
                "name=以太网",
                "static",
                "8.8.8.8",
                "register=primary",
                "validate=no"
            ]
        );
        // 第 2 条 DNS：add + index=2
        assert_eq!(calls[3], vec!["interface", "ip", "add", "dns", "name=以太网", "8.8.4.4", "index=2", "validate=no"]);
    }

    #[test]
    fn apply_dns_index_increments_across_three_values() {
        // 回归点：旧实现把 add dns 的 index 写死成 2，三个 DNS 会撞号
        let mut p = static_profile();
        p.dns1 = "8.8.8.8;8.8.4.4".into();
        p.dns2 = "1.1.1.1".into();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        let calls = fake.calls();
        assert_eq!(calls.len(), 5, "命令序列：{:?}", calls);
        assert!(calls[3].contains(&"index=2".to_string()), "第 2 个 DNS 的 index：{:?}", calls[3]);
        assert!(calls[4].contains(&"index=3".to_string()), "第 3 个 DNS 的 index：{:?}", calls[4]);
        // 三条 DNS 的顺序不能乱
        assert!(calls[2].contains(&"8.8.8.8".to_string()));
        assert!(calls[3].contains(&"8.8.4.4".to_string()));
        assert!(calls[4].contains(&"1.1.1.1".to_string()));
    }

    // ---------- 用例 6：C# 对齐 —— 先清残留 ----------

    #[test]
    fn apply_static_clears_residual_ip_first() {
        // C# NetUtil.cs:418 的行为 oracle：静态分支第一步先还原 DHCP 清残留。
        // 漏了这一步，从 2 个 IP 的配置切到 1 个 IP 的配置时旧 IP 会残留，
        // 界面却显示新配置已激活。
        let p = static_profile();
        let fake = FakeNetsh::all_ok();
        apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        let calls = fake.calls();
        assert_eq!(
            calls[0],
            vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"],
            "第一步必须是还原 DHCP（清残留），实际：{:?}",
            calls[0]
        );
        // 第 2 步才是设静态
        assert!(calls[1].contains(&"static".to_string()), "第二步才是 set static，实际：{:?}", calls[1]);
        // 顺序不能反：set static 之前不能出现别的 set address
        let first_static = calls.iter().position(|c| c.contains(&"static".to_string())).expect("应有 set static");
        assert!(first_static >= 1, "set static 之前必须先清残留");
    }

    // ---------- 用例 7：C# 对齐 —— DNS 空则还原 DHCP ----------

    #[test]
    fn apply_dns_empty_falls_back_to_dhcp() {
        let mut p = static_profile();
        p.dns1 = String::new();
        p.dns2 = String::new();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        assert!(applied_contains(&out, "DNS"), "生效项：{:?}", out.applied);

        let calls = fake.calls();
        let dns_cmds: Vec<&Vec<String>> = calls.iter().filter(|c| c.iter().any(|x| x == "dns")).collect();
        assert_eq!(dns_cmds.len(), 1, "应有且只有一条 DNS 命令：{:?}", calls);
        assert_eq!(
            dns_cmds[0],
            &vec!["interface", "ip", "set", "dns", "name=以太网", "dhcp"],
            "DNS 为空必须还原为 DHCP"
        );
        // 不能出现 set dns ... static
        assert!(
            !calls.iter().any(|c| c.contains(&"static".to_string()) && c.iter().any(|x| x == "dns")),
            "DNS 为空时不该下发 static DNS：{:?}",
            calls
        );
    }

    // ---------- 用例 8：C# 对齐 —— validate=no ----------

    #[test]
    fn apply_dns_commands_carry_validate_no() {
        let mut p = static_profile();
        p.dns1 = "8.8.8.8;8.8.4.4".into();
        let fake = FakeNetsh::all_ok();
        apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        let calls = fake.calls();
        let dns_cmds: Vec<&Vec<String>> = calls.iter().filter(|c| c.iter().any(|x| x == "dns")).collect();
        assert_eq!(dns_cmds.len(), 2, "DNS 命令数：{:?}", calls);
        for c in &dns_cmds {
            assert!(
                c.contains(&"validate=no".to_string()),
                "DNS 命令必须带 validate=no（DNS 不可达不该导致设置失败）：{:?}",
                c
            );
        }
    }

    // ---------- 用例 9：网关为空不出现跳数 ----------

    #[test]
    fn apply_without_gateway_omits_hop_count() {
        let mut p = static_profile();
        p.gateway = String::new();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        assert!(!applied_contains(&out, "网关"), "没配网关就不该有网关生效项：{:?}", out.applied);

        let calls = fake.calls();
        assert_eq!(
            calls[1],
            vec!["interface", "ip", "set", "address", "name=以太网", "static", "192.168.1.10", "255.255.255.0"],
            "网关为空时命令末尾不能有跳数 \"1\"：{:?}",
            calls[1]
        );
        assert!(!calls[1].contains(&"1".to_string()), "命令里不应出现跳数 1：{:?}", calls[1]);
    }

    // ---------- 用例 10：超时与普通失败可区分 ----------

    #[test]
    fn apply_timeout_is_distinguishable_from_failure() {
        // 主 IP 那条超时
        let p = static_profile();
        let fake = FakeNetsh::with_script(vec![ok(), timeout(15_000), ok(), ok()]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        let reason = failed_reason(&out, "设置主 IP").expect("应有主 IP 失败项");
        assert!(reason.contains("超时"), "超时的提示文案必须能区分出来，实际：{}", reason);
        assert!(reason.contains("15000"), "超时文案应带上耗时，实际：{}", reason);

        // 普通失败的文案里不能出现"超时"
        let fake2 = FakeNetsh::with_script(vec![ok(), err("拒绝访问"), ok(), ok()]);
        let out2 = apply_profile_from(ADAPTER, &p, &fake2, &pre_dhcp());
        let reason2 = failed_reason(&out2, "设置主 IP").expect("应有主 IP 失败项");
        assert_eq!(reason2, "拒绝访问");
        assert!(!reason2.contains("超时"), "普通失败不该被渲染成超时：{}", reason2);

        // 两种失败的界面文案不同
        assert_ne!(out.summary(), out2.summary());
        assert!(out.summary().contains("超时"));
    }

    // ---------- 补充：DHCP 模式 ----------

    #[test]
    fn apply_dhcp_profile_uses_dhcp_commands() {
        let mut p = crate::store::Profile::default();
        p.adapter = ADAPTER.into();
        p.dhcp = true;
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        assert!(applied_contains(&out, "自动获取"), "生效项：{:?}", out.applied);

        let calls = fake.calls();
        assert_eq!(calls.len(), 2, "命令序列：{:?}", calls);
        assert_eq!(calls[0], vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"]);
        assert_eq!(calls[1], vec!["interface", "ip", "set", "dns", "name=以太网", "dhcp"]);
    }

    #[test]
    fn apply_dhcp_with_manual_dns_keeps_dns_static() {
        // 用户场景：IP 自动获取，DNS 从 8.8.8.8 改成 114.114.114.114 —— 必须生效
        let mut p = crate::store::Profile::default();
        p.adapter = ADAPTER.into();
        p.dhcp = true;
        p.dns1 = "114.114.114.114".into();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        assert!(applied_contains(&out, "DNS 114.114.114.114"), "生效项：{:?}", out.applied);

        let calls = fake.calls();
        assert_eq!(calls.len(), 2, "命令序列：{:?}", calls);
        assert_eq!(calls[0], vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"]);
        assert_eq!(
            calls[1],
            vec![
                "interface", "ip", "set", "dns", "name=以太网", "static",
                "114.114.114.114", "register=primary", "validate=no"
            ],
            "DHCP 模式下手工 DNS 不能被 set dns dhcp 吞掉"
        );
    }

    #[test]
    fn apply_dhcp_with_two_manual_dns_adds_second_with_index() {
        let mut p = crate::store::Profile::default();
        p.adapter = ADAPTER.into();
        p.dhcp = true;
        p.dns1 = "114.114.114.114".into();
        p.dns2 = "8.8.8.8".into();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.failed.is_empty(), "失败项：{:?}", out.failed);
        let calls = fake.calls();
        assert_eq!(calls.len(), 3, "命令序列：{:?}", calls);
        assert_eq!(
            calls[2],
            vec!["interface", "ip", "add", "dns", "name=以太网", "8.8.8.8", "index=2", "validate=no"]
        );
    }

    #[test]
    fn apply_dhcp_address_switch_fails_rolls_back() {
        let mut p = crate::store::Profile::default();
        p.adapter = ADAPTER.into();
        p.dhcp = true;
        // 0 设地址 DHCP 失败 / 1~3 回滚（回滚目标是"应用前的静态配置"→ 3 条命令）
        let fake = FakeNetsh::with_script(vec![err("媒体已连接"), ok(), ok(), ok()]);
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_static());

        assert!(out.applied.is_empty(), "生效项：{:?}", out.applied);
        assert!(out.is_total_failure());
        assert!(out.rolled_back, "DHCP 切换失败应回滚");
        assert!(out.rollback_error.is_none());

        let calls = fake.calls();
        assert_eq!(calls.len(), 4, "命令序列：{:?}", calls);
        assert_eq!(calls[0], vec!["interface", "ip", "set", "address", "name=以太网", "dhcp"]);
        // 回滚必须还原到应用前的静态配置，而不是"随便回个 DHCP"
        assert_eq!(
            calls[2],
            vec![
                "interface",
                "ip",
                "set",
                "address",
                "name=以太网",
                "static",
                "10.0.0.5",
                "255.255.255.0",
                "10.0.0.1",
                "1"
            ],
            "回滚目标必须来自 pre_state：{:?}",
            calls[2]
        );
        assert_eq!(
            calls[3],
            vec![
                "interface",
                "ip",
                "set",
                "dns",
                "name=以太网",
                "static",
                "9.9.9.9",
                "register=primary",
                "validate=no"
            ],
            "回滚必须还原到应用前的 DNS：{:?}",
            calls[3]
        );
    }

    // ---------- 补充：回滚本身失败要如实上报 ----------

    #[test]
    fn apply_rollback_failure_is_reported_not_swallowed() {
        let p = static_profile();
        // 主 IP 失败，回滚命令也全部失败
        let fake = FakeNetsh::then_always_err("回滚也失败");
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.applied.is_empty());
        assert!(!out.rolled_back, "回滚没成功就不能说回滚了");
        let e = out.rollback_error.clone().expect("回滚失败必须如实上报，不能静默");
        assert!(e.contains("回滚也失败"), "回滚错误原因：{}", e);
        // 界面文案必须警告用户网卡可能处于中间状态
        let s = out.summary();
        assert!(s.contains("回滚未完全成功"), "界面文案：{}", s);
        assert!(s.contains("请手动核对"), "界面文案：{}", s);
    }

    // ---------- 补充：没有 IP 时不发任何命令 ----------

    #[test]
    fn apply_without_ip_fails_before_touching_adapter() {
        let mut p = static_profile();
        p.ips = vec![];
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());

        assert!(out.applied.is_empty());
        assert_eq!(out.failed.len(), 1);
        assert!(out.failed[0].0.contains("配置检查"));
        assert!(out.failed[0].1.contains("没有可用的 IP"));
        // 一条命令都没发 → 无从回滚 → 也不该谎称回滚过
        assert_eq!(fake.call_count(), 0, "不该发出任何 netsh 命令");
        assert!(!out.rolled_back);
        assert!(out.rollback_error.is_none());
    }

    // ---------- 补充：三态界面文案 ----------

    #[test]
    fn apply_outcome_summary_has_three_tiers() {
        let mut out = ApplyOutcome {
            applied: vec!["IP 192.168.1.10/24".into()],
            failed: vec![("DNS2 8.8.4.4".into(), "不可达".into())],
            rolled_back: false,
            rollback_error: None,
            pre_state: pre_dhcp(),
        };
        let s = out.summary();
        assert!(s.contains("部分成功"), "文案：{}", s);
        assert!(s.contains("已生效"));
        assert!(s.contains("未生效"));

        out.applied.clear();
        out.rolled_back = true;
        let s = out.summary();
        assert!(s.contains("应用失败"), "文案：{}", s);
        assert!(s.contains("已回滚"), "文案：{}", s);

        out.rolled_back = false;
        out.rollback_error = Some("断开了".into());
        let s = out.summary();
        assert!(s.contains("回滚未完全成功"), "文案：{}", s);
    }

    // ---------- 补充：纯函数 ----------

    #[test]
    fn split_dns_list_handles_ascii_and_fullwidth_separators() {
        assert_eq!(split_dns_list("8.8.8.8"), vec!["8.8.8.8"]);
        assert_eq!(split_dns_list("8.8.8.8;8.8.4.4"), vec!["8.8.8.8", "8.8.4.4"]);
        assert_eq!(split_dns_list("8.8.8.8；8.8.4.4"), vec!["8.8.8.8", "8.8.4.4"]);
        assert_eq!(split_dns_list(" 8.8.8.8 ; 8.8.4.4 ; 1.1.1.1 "), vec!["8.8.8.8", "8.8.4.4", "1.1.1.1"]);
        // 空段必须丢掉，否则 netsh 会收到空参数
        assert_eq!(split_dns_list("8.8.8.8;;8.8.4.4"), vec!["8.8.8.8", "8.8.4.4"]);
        assert!(split_dns_list("").is_empty());
        assert!(split_dns_list("  ;  ").is_empty());
    }

    #[test]
    fn normalize_mask_accepts_both_forms() {
        assert_eq!(normalize_mask("24"), "255.255.255.0");
        assert_eq!(normalize_mask("255.255.255.0"), "255.255.255.0");
        assert_eq!(normalize_mask("0"), "0.0.0.0");
        assert_eq!(normalize_mask("32"), "255.255.255.255");
        // 非法输入原样返回，交给上层报错
        assert_eq!(normalize_mask("abc"), "abc");
    }

    #[test]
    fn state_to_profile_maps_snapshot_back_to_profile() {
        let st = pre_static();
        let p = state_to_profile(&st);
        assert_eq!(p.adapter, "以太网");
        assert!(!p.dhcp);
        assert_eq!(p.ips, vec!["10.0.0.5".to_string()]);
        assert_eq!(p.mask, "255.255.255.0");
        assert_eq!(p.gateway, "10.0.0.1");
        assert_eq!(p.dns1, "9.9.9.9");
    }

    #[test]
    fn state_to_profile_keeps_per_ip_masks() {
        // 多 IP 不同掩码：回滚必须保留每个 IP 各自的掩码，不能统一成第一个
        let st = NicState {
            adapter: ADAPTER.into(),
            dhcp: false,
            ips: vec!["192.168.1.10".into(), "10.0.0.5".into()],
            masks: vec!["255.255.255.0".into(), "255.0.0.0".into()],
            gateway: "192.168.1.1".into(),
            dns: vec!["8.8.8.8".into()],
        };
        let p = state_to_profile(&st);
        assert_eq!(p.masks, vec!["255.255.255.0".to_string(), "255.0.0.0".to_string()]);
        assert_eq!(p.mask, "255.255.255.0");

        // 追加第二个 IP 时必须用它自己的 /8，而不是被统一成 /24
        let fake = FakeNetsh::all_ok();
        apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());
        let calls = fake.calls();
        let add = calls.iter().find(|c| c.get(2).map(|s| s.as_str()) == Some("add")).expect("应有 add address");
        assert_eq!(add[6], "255.0.0.0", "第二个 IP 必须用 /8 独立掩码");
    }

    #[test]
    fn state_to_profile_falls_back_to_dhcp_when_snapshot_is_empty() {
        // 快照里既没有 DHCP 标记也没有 IP → 无从还原 → 退回 DHCP（最接近"什么都没配"）
        let st = NicState { adapter: ADAPTER.into(), ..Default::default() };
        let p = state_to_profile(&st);
        assert!(p.dhcp, "空快照必须退回 DHCP");
        assert!(p.ips.is_empty());
    }

    #[test]
    fn run_error_display_distinguishes_timeout() {
        let t = RunError::TimedOut { elapsed_ms: 15000 };
        let f = RunError::Failed("拒绝访问".into());
        assert!(t.to_string().contains("超时"));
        assert!(t.to_string().contains("15000"));
        assert!(!f.to_string().contains("超时"));
        assert_eq!(f.to_string(), "拒绝访问");
    }

    #[test]
    fn netsh_already_done_notices_are_recognized_but_real_errors_are_not() {
        // 用户实际遇到的场景：接口本来就是 DHCP，netsh 打印成功提示却返回非零码
        assert!(is_netsh_already_done_notice("已在此接口上启用 DHCP。"));
        assert!(is_netsh_already_done_notice("  已在此接口上启用 DHCP。  "));
        assert!(is_netsh_already_done_notice("已在此接口上启用了 DHCP。"));
        // 英文 / 繁体系统
        assert!(is_netsh_already_done_notice("DHCP is already enabled on this interface."));
        assert!(is_netsh_already_done_notice("dhcp IS already enabled on this interface"));
        assert!(is_netsh_already_done_notice("已在此介面上啟用 DHCP。"));
        // 追加重复地址：目标同样已达成
        assert!(is_netsh_already_done_notice("对象已存在。"));
        assert!(is_netsh_already_done_notice("The object already exists."));
        // 真正的错误绝不能被白名单吞掉
        assert!(!is_netsh_already_done_notice("拒绝访问"));
        assert!(!is_netsh_already_done_notice("找不到指定的接口"));
        assert!(!is_netsh_already_done_notice("命令返回非零退出码（无输出）"));
        assert!(!is_netsh_already_done_notice(""));
    }

    #[test]
    fn netsh_runner_trait_is_object_safe_and_injectable() {
        // 编译期证明：可以用 &dyn NetshRunner 注入（这是整套测试成立的前提）
        let fake = FakeNetsh::all_ok();
        let r: &dyn NetshRunner = &fake;
        assert!(r.run(&["interface", "ip", "show", "config"]).is_ok());
        assert_eq!(fake.call_count(), 1);
        assert_eq!(fake.calls()[0], vec!["interface", "ip", "show", "config"], "参数必须原样保留，不能被拼接或截断");
    }

    // ---------- P1-10a：网卡去重（O(n²) → HashSet） ----------

    #[test]
    fn dedup_by_name_keeps_first_occurrence() {
        // 注册表里同一个连接名可能出现多条（换驱动/重装网卡会留下重复条目）。
        // 旧实现是 O(n²) 线性扫描，语义是"保留第一次出现的那条"。
        let items = vec![
            ("以太网".to_string(), "USB\\VID_1&PID_1".to_string()),
            ("以太网 2".to_string(), "USB\\VID_2&PID_2".to_string()),
            ("以太网".to_string(), "USB\\VID_3&PID_3".to_string()),
            ("以太网 2".to_string(), "USB\\VID_4&PID_4".to_string()),
        ];
        let out = dedup_by_name(items);
        assert_eq!(out.len(), 2, "重名网卡必须被去掉：{:?}", out);
        assert_eq!(out[0].0, "以太网");
        assert_eq!(out[1].0, "以太网 2");
        // 关键：保留的是**第一次**出现的那条（PnP ID 不是后出现的那条）
        assert_eq!(out[0].1, "USB\\VID_1&PID_1", "必须保留首次出现的条目");
        assert_eq!(out[1].1, "USB\\VID_2&PID_2", "必须保留首次出现的条目");
    }

    #[test]
    fn dedup_by_name_preserves_order() {
        // 去重不能改变顺序（界面下拉顺序 = 注册表枚举顺序）
        let items = vec![
            ("B".to_string(), "1".to_string()),
            ("A".to_string(), "2".to_string()),
            ("B".to_string(), "3".to_string()),
            ("C".to_string(), "4".to_string()),
        ];
        let names: Vec<String> = dedup_by_name(items).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, vec!["B".to_string(), "A".to_string(), "C".to_string()], "去重后顺序必须不变");
    }

    #[test]
    fn dedup_by_name_handles_empty_and_no_dupes() {
        assert!(dedup_by_name(Vec::new()).is_empty(), "空输入应返回空");
        let one = vec![("以太网".to_string(), "x".to_string())];
        assert_eq!(dedup_by_name(one).len(), 1, "无重名时原样返回");
    }

    // ---------- P1-11：ping 双实现统一（域名解析路径） ----------

    #[test]
    fn resolve_ipv4_rejects_empty_host() {
        // 空串会被 getaddrinfo 当成"本机名"解析出本机 IP（实测如此），
        // 必须在这里挡住，否则空网关会被 ping 成"可达"。
        assert!(resolve_ipv4("").is_none(), "空目标不能被解析成本机地址");
        assert!(resolve_ipv4("   ").is_none(), "纯空白不能被解析成本机地址");
    }

    #[test]
    fn resolve_ipv4_resolves_literal_loopback() {
        let v4 = resolve_ipv4("127.0.0.1").expect("回环地址必须能解析");
        assert_eq!(v4.to_string(), "127.0.0.1");
    }

    #[test]
    fn resolve_ipv4_fails_fast_on_garbage_host() {
        // 这些串在 getaddrinfo 层就被拒（实测 0~2ms 返回，不走 DNS 查询），
        // 所以这个用例离线可跑、不会拖慢 CI。
        for bad in ["999.999.999.999", "a..b", "bad host"] {
            assert!(resolve_ipv4(bad).is_none(), "{} 不该被解析成 IPv4", bad);
        }
    }

    #[test]
    fn ping_host_reports_unresolvable_instead_of_unreachable() {
        // 关键：域名解析不了 ≠ 目标不可达。旧实现只有一个 Option，
        // 两者混在一起，用户填错域名时会被告知"网关不可达"，
        // 于是去查网络、查防火墙 —— 而真实原因只是域名写错了。
        match ping_host("999.999.999.999", 200) {
            PingOutcome::Unresolvable(why) => assert!(!why.is_empty(), "必须给出失败原因"),
            other => panic!("解析失败必须报 Unresolvable，实际：{:?}", other),
        }
    }

    #[test]
    fn ping_host_rejects_option_like_target() {
        // 防参数注入：目标以 '-' 开头（ping 的 -t 等选项）必须被挡住
        match ping_host("-t", 200) {
            PingOutcome::Unresolvable(why) => assert!(why.contains('-'), "错误信息应说明原因：{}", why),
            other => panic!("以 '-' 开头的目标必须被拒，实际：{:?}", other),
        }
    }

    #[test]
    fn ping_host_reports_empty_target() {
        match ping_host("   ", 200) {
            PingOutcome::Unresolvable(_) => {}
            other => panic!("空目标必须报 Unresolvable，实际：{:?}", other),
        }
    }

    #[test]
    fn ping_outcome_distinguishes_three_states() {
        // 三态语义：可达 / 不可达 / 解析不了，界面要能分别给出不同文案
        assert_ne!(PingOutcome::Reachable(12), PingOutcome::Unreachable, "可达与不可达必须可区分");
        assert_ne!(
            PingOutcome::Unreachable,
            PingOutcome::Unresolvable("x".into()),
            "不可达与解析不了必须可区分"
        );
    }

    // ---------- P1-12d：/0 掩码在执行层不被误判 ----------

    #[test]
    fn mask_to_bits_zero_prefix_is_legal() {
        // 回归点：/0 是合法掩码（Some(0)），None 才是非法
        assert_eq!(crate::tools::mask_to_bits("0.0.0.0"), Some(0), "/0 是合法掩码");
        assert_eq!(crate::tools::mask_to_bits("0"), Some(0), "/0 是合法掩码");
        assert_eq!(crate::tools::mask_to_bits("255.255.255.0"), Some(24));
        assert_eq!(crate::tools::mask_to_bits("255.0.255.0"), None, "非连续掩码非法");
    }

    #[test]
    fn apply_with_zero_mask_reports_prefix_zero() {
        // 旧写法 `Some(b) if b > 0` 把 /0 渲染成"IP x.x.x.x"（看着像没掩码）。
        // 现在按 Option 语义分开处理：Some(0) 也要显示 /0。
        let mut p = static_profile();
        p.mask = "0".into();
        let fake = FakeNetsh::all_ok();
        let out = apply_profile_from(ADAPTER, &p, &fake, &pre_dhcp());
        assert!(out.failed.is_empty(), "不该有失败项：{:?}", out.failed);
        assert!(
            applied_contains(&out, "IP 192.168.1.10/0"),
            "/0 必须原样显示前缀 0，实际生效项：{:?}",
            out.applied
        );
    }

    #[test]
    fn nic_summary_keeps_zero_prefix() {
        let mut n = NicInfo::default();
        n.name = "以太网".into();
        n.ips = vec!["192.168.1.5".into()];
        n.masks = vec!["0.0.0.0".into()];
        assert_eq!(nic_summary(&n), "192.168.1.5/0", "/0 必须保留，不能显示成没有前缀");
    }

    fn reply_bytes(from: [u8; 4], status: u32, rtt: u32) -> Vec<u8> {
        let mut v = vec![0u8; 12];
        v[0..4].copy_from_slice(&from);
        v[4..8].copy_from_slice(&status.to_le_bytes());
        v[8..12].copy_from_slice(&rtt.to_le_bytes());
        v
    }

    /// 真机对比：同一组地址，软件里用的 IcmpProbe 和 CMD 的 ping.exe 结论是否一致。
    /// 默认跳过；现场出现"软件说通、CMD 说不通"时用 `--ignored --nocapture` 跑。
    /// 打印 IcmpSendEcho 回包原始数据，定位"软件与 CMD 结论相反"。
    #[test]
    #[ignore]
    fn ping_cmd_agrees_with_ping_exe() {
        for ip in ["127.0.0.1", "192.168.15.1", "223.5.5.5", "192.168.199.254", "10.255.255.1"] {
            let ours = super::ping_cmd(ip, 1000).is_some();
            let cmd = std::process::Command::new("ping")
                .args(["-n", "1", "-w", "1000", ip])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            eprintln!("{:<18} 软件={}  CMD={}", ip, ours, cmd);
            assert_eq!(ours, cmd, "{} 的判定与 CMD 不一致", ip);
        }
    }

    #[test]
    fn ping_rtt_parsing_handles_zh_and_en() {
        assert_eq!(super::parse_ping_rtt("来自 1.2.3.4 的回复: 字节=32 时间=26ms TTL=63"), Some(26));
        assert_eq!(super::parse_ping_rtt("Reply from 1.2.3.4: bytes=32 time=31ms TTL=47"), Some(31));
        assert_eq!(super::parse_ping_rtt("请求超时。"), None);
    }

    #[test]
    fn echo_reply_accepts_only_success_from_the_target() {
        let target = u32::from_be_bytes([192, 168, 1, 100]);
        let target_le = target.to_le_bytes();

        // 目标本人成功应答 → 在线
        assert_eq!(super::echo_reply_rtt(&reply_bytes(target_le, 0, 12), target), Some(12));

        // 关键回归：中间设备代答（Status=0 但 Address 不是目标）→ 必须判不在线。
        // 旧版只查 Status，现场就出现"CMD ping 不通、软件显示通"的假阳性。
        let gateway = u32::from_be_bytes([192, 168, 1, 1]);
        assert_eq!(super::echo_reply_rtt(&reply_bytes(gateway.to_le_bytes(), 0, 3), target), None);

        // 超时/不可达等错误码，即使来源对也不算通
        assert_eq!(super::echo_reply_rtt(&reply_bytes(target_le, 11010, 0), target), None);

        // 缓冲区不足不能越界读
        assert_eq!(super::echo_reply_rtt(&[0u8; 8], target), None);
    }

    #[test]
    fn ping_args_uses_source_address_only_when_selected() {
        let auto = super::ping_args(1200, None, "192.168.1.1");
        assert_eq!(auto, vec!["-n", "1", "-w", "1200", "192.168.1.1"]);

        let bound = super::ping_args(1200, Some("192.168.15.88"), "192.168.15.1");
        assert_eq!(bound, vec!["-n", "1", "-w", "1200", "-S", "192.168.15.88", "192.168.15.1"]);

        // 空白源地址不能生成 "-S  "，否则 ping.exe 直接参数错误
        let blank = super::ping_args(500, Some("  "), "8.8.8.8");
        assert!(!blank.iter().any(|x| x == "-S"));
    }
}
