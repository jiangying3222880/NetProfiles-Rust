//! 无线（WiFi）信息采集：当前连接的 SSID 与已保存的明文密码。
//!
//! ## 为什么走 WLAN API 而不是解析 netsh
//!
//! `netsh wlan show interfaces` / `netsh wlan show profile` 的输出是**本地化的**：
//! 中文系统输出"名称 / SSID / 关键内容"，英文系统输出"Name / SSID / Key Content"，
//! 且还有"所有用户配置文件 / 用户配置文件"这类随版本变动的段落。
//! 靠正则解析这份文本，换一台电脑、换一个语言版本、甚至系统更新一次就失效。
//!
//! WLAN API（wlanapi.dll）返回的是**结构化数据 + 固定英文标签的 XML**：
//! - `WlanEnumInterfaces` → 无线接口列表（GUID + 描述名）
//! - `WlanQueryInterface(wlan_intf_opcode_current_connection)` → 当前连接的 SSID
//! - `WlanGetProfile(WLAN_PROFILE_GET_PLAINTEXT_KEY)` → 配置文件 XML，`<keyMaterial>` 里是明文口令
//!
//! 这些接口在所有 Windows Vista+ 上都存在，且**不受系统语言影响**，
//! 因此本模块对"任意一台 Windows 电脑"都通用。
//!
//! ## 权限说明
//!
//! - 读 SSID：普通用户即可。
//! - 读明文口令：需要 `WLAN_PROFILE_GET_PLAINTEXT_KEY` 标志 + 管理员权限。
//!   本程序清单是 requireAdministrator，所以正常情况能拿到；
//!   拿不到（组策略配置文件 / 企业环境 / 非管理员）时返回 None，界面显示"（需管理员权限）"。
//!
//! ## windows-sys 0.59 没有 WLAN 绑定
//!
//! `Windows::Win32::Networking::WindowsWireless` 模块在 0.59 里**不存在**
//! （该模块是后来才加的），所以这里的类型与函数签名全部手写，
//! 字段布局严格对齐 wlanapi.h 与 wlanmsdk.h 的原始定义。

use std::ffi::c_void;
use std::os::raw::c_long;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;

// ---------- 原始类型与常量 ----------

/// GUID（wlanapi.h）。windows-sys 0.59 的 Foundation 模块没有它，这里手写。
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    fn to_braced_upper(self) -> String {
        let b = &self.data4;
        format!(
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            self.data1, self.data2, self.data3, b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
        )
    }

    /// 同上，但对外可见（调试参数用）
    pub fn to_braced_upper_for_debug(self) -> String {
        self.to_braced_upper()
    }
}

/// WLAN_INTERFACE_INFO：单个无线接口的 GUID + 描述名 + 状态。
#[repr(C)]
struct WlanInterfaceInfo {
    interface_guid: Guid,
    str_description: [u16; 256],
    /// WLAN_INTERFACE_STATE：1 = connected
    is_state: u32,
}

/// WLAN_INTERFACE_INFO_LIST：接口数组（第一个元素后面跟着 InterfaceInfo[1..]）。
#[repr(C)]
struct WlanInterfaceInfoList {
    dw_number_of_items: u32,
    dw_index: u32,
    interface_info: [WlanInterfaceInfo; 1],
}

/// WLAN_PROFILE_GET_PLAINTEXT_KEY：要求返回明文口令
const WLAN_PROFILE_GET_PLAINTEXT_KEY: u32 = 0x0000_0001;
/// WLAN_PROFILE_GET_ALL：返回全部可用字段
const WLAN_PROFILE_GET_ALL: u32 = 0x0000_0FFF;

/// 客户端版本号（Vista+ 用 2 即可）
const WLAN_CLIENT_VERSION_LONG_HI: u32 = 2;

#[link(name = "wlanapi")]
extern "system" {
    fn WlanOpenHandle(
        client_version: u32,
        reserved: *mut c_void,
        negotiated_version: *mut u32,
        client_handle: *mut isize,
    ) -> u32;
    fn WlanCloseHandle(client_handle: isize, reserved: *mut c_void) -> u32;
    fn WlanFreeMemory(mem: *mut c_void);
    fn WlanEnumInterfaces(
        client_handle: isize,
        reserved: *mut c_void,
        interface_list: *mut *mut WlanInterfaceInfoList,
        item_count: *mut u32,
    ) -> u32;
    /// ⚠️ 签名要点：`pstrProfileXml` 是 **LPWSTR\*（宽字符串二级指针）**，
    /// 由系统分配 XML 缓冲（用完 `WlanFreeMemory` 释放），**没有 size 参数**。
    /// 传成裸缓冲区指针会得到 ERROR_INVALID_PARAMETER(87)。
    fn WlanGetProfile(
        client_handle: isize,
        interface_guid: *const Guid,
        profile_name: *const u16,
        reserved: *mut c_void,
        profile_xml: *mut *mut u16,
        profile_flags: *mut u32,
        granted_access: *mut u32,
    ) -> u32;
}

// ---------- 对外结构 ----------

/// 一条无线连接的展示信息
#[derive(Clone, Default)]
pub struct WifiInfo {
    /// 无线接口的**网络连接名**（如 "WLAN"、"Wi-Fi"）——与网卡列表里的名字对应。
    /// 由接口 GUID 反查注册表 Network\{GUID}\Connection\Name 得到。
    /// WLAN API 自己给的 strDescription 是**驱动描述**（如 "Realtek 8821CE Wireless LAN..."），
    /// 不是连接名，不能直接拿来和网卡列表配对。
    pub interface_name: String,
    /// 无线接口的 GUID（含大括号，形如 "{42CF2D6C-435C-42E7-ACB3-FED44F5EA029}"）
    pub interface_guid: String,
    /// 当前连接的 SSID（网络名）
    pub ssid: String,
    /// 信号强度 0~100
    pub signal: u32,
    /// 认证方式（中文）
    pub auth: String,
    /// 加密方式（中文）
    pub cipher: String,
    /// 明文口令；拿不到时为 None
    pub password: Option<String>,
    /// 口令拿不到时的原因（给界面提示用）
    pub password_note: Option<String>,
    /// 内部用：Windows 里的配置文件名（读口令时要用），与 SSID 可能不同
    pub profile_name: String,
}

/// 无线接口清单（供调试输出）
pub fn interfaces() -> Vec<(String, Guid, u32)> {
    unsafe {
        let mut out = Vec::new();
        let mut handle: isize = 0;
        let mut ver: u32 = 0;
        if WlanOpenHandle(WLAN_CLIENT_VERSION_LONG_HI, std::ptr::null_mut(), &mut ver, &mut handle) != ERROR_SUCCESS {
            return out;
        }
        let mut list: *mut WlanInterfaceInfoList = std::ptr::null_mut();
        let mut count: u32 = 0;
        let rc = WlanEnumInterfaces(handle, std::ptr::null_mut(), &mut list, &mut count);
        if rc == ERROR_SUCCESS && !list.is_null() {
            let total = (*list).dw_number_of_items as usize;
            let base = (*list).interface_info.as_ptr();
            for i in 0..total {
                let it = &*base.add(i);
                out.push((wide_to_string(&it.str_description), it.interface_guid, it.is_state));
            }
            WlanFreeMemory(list as *mut c_void);
        }
        WlanCloseHandle(handle, std::ptr::null_mut());
        out
    }
}

/// 读取当前已连接的无线网络信息（含 SSID / 信号 / 认证加密方式）。
/// `with_password` 为 true 时附带尝试读取明文口令。
///
/// 结果做**短时缓存**：托盘悬停会频繁调这个函数，而 WlanGetProfile 要读配置文件，
/// 每次都调会明显卡手。缓存 5 秒，WiFi 切换后最多 5 秒反映出来（可接受）。
pub fn current_connections(with_password: bool) -> Vec<WifiInfo> {
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if let Some((at, pwd, data)) = &cache.data {
            if now.duration_since(*at) < CACHE_TTL && *pwd == with_password {
                return data.clone();
            }
        }
    }
    let data = query_all(with_password);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.data = Some((std::time::Instant::now(), with_password, data.clone()));
    data
}

/// 缓存：时间戳 + 是否含密码 + 数据
struct WifiCache {
    data: Option<(std::time::Instant, bool, Vec<WifiInfo>)>,
}

static CACHE: std::sync::Mutex<WifiCache> = std::sync::Mutex::new(WifiCache { data: None });

/// 缓存有效期
const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(5);

fn query_all(with_password: bool) -> Vec<WifiInfo> {
    unsafe {
        let mut out: Vec<WifiInfo> = Vec::new();
        let mut handle: isize = 0;
        let mut ver: u32 = 0;
        if WlanOpenHandle(WLAN_CLIENT_VERSION_LONG_HI, std::ptr::null_mut(), &mut ver, &mut handle) != ERROR_SUCCESS {
            return out;
        }
        let mut list: *mut WlanInterfaceInfoList = std::ptr::null_mut();
        let mut count: u32 = 0;
        let rc = WlanEnumInterfaces(handle, std::ptr::null_mut(), &mut list, &mut count);
        if rc != ERROR_SUCCESS || list.is_null() {
            WlanCloseHandle(handle, std::ptr::null_mut());
            return out;
        }
        let total = (*list).dw_number_of_items as usize;
        let base = (*list).interface_info.as_ptr();
        for i in 0..total {
            let it = &*base.add(i);
            let guid_str = it.interface_guid.to_braced_upper();
            // 接口描述是驱动名，用 GUID 反查真正的网络连接名（与网卡列表同口径）
            let conn_name = {
                let n = connection_name_of(&guid_str);
                if n.is_empty() {
                    wide_to_string(&it.str_description)
                } else {
                    n
                }
            };
            if let Some(mut info) = query_connection(handle, &it.interface_guid, &conn_name) {
                if with_password {
                    let pname = info.profile_name.clone();
                    read_password(handle, &it.interface_guid, &pname, &mut info);
                }
                out.push(info);
            }        }
        WlanFreeMemory(list as *mut c_void);
        WlanCloseHandle(handle, std::ptr::null_mut());
        out
    }
}

/// 查询单个接口的当前连接详情
///
/// ## 为什么 SSID 走 netsh 而不是 WlanQueryInterface
///
/// `WlanQueryInterface(wlan_intf_opcode_current_connection)` 返回
/// `WLAN_CONNECTION_ATTRIBUTES`，但这个结构体在不同 Windows 版本上**大小不同**，
/// 按结构体尺寸读取会越界访问（实测 0xC0000005 崩溃），按字节偏移猜也不可靠。
///
/// 改用 `netsh wlan show interfaces`：输出里有**跨语言不变的锚点**——
/// `SSID` / `BSSID` / `GUID` 这三个词在中文、英文、西语等语言下都保持原样
/// （只有"名称/描述/状态"这类描述性词会被本地化）。以 `SSID` 为锚点解析，
/// 在任意一台 Windows 电脑上都成立。
///
/// 接口 GUID 仍从 WLAN API 取（`WlanEnumInterfaces` 稳定可靠），
/// 再用它反查网络连接名（注册表），从而与网卡列表精确配对。
unsafe fn query_connection(handle: isize, guid: &Guid, iface_name: &str) -> Option<WifiInfo> {
    let _ = handle;
    let guid_plain = guid.to_braced_upper();
    // netsh 输出的 GUID 是小写无大括号；WLAN API 的是大写带大括号 → 归一化再比
    let guid_norm = guid_plain.trim_start_matches('{').trim_end_matches('}').to_ascii_lowercase();
    let list = netsh_interfaces();
    let rec = list
        .iter()
        .find(|r| {
            let rg = r.guid.trim_start_matches('{').trim_end_matches('}').to_ascii_lowercase();
            rg == guid_norm
        })
        .or_else(|| list.iter().find(|r| r.name.eq_ignore_ascii_case(iface_name)))?;

    let ssid = rec.ssid.clone();
    if !rec.connected || ssid.is_empty() {
        // 未连接，或隐藏网络（不广播名称）
        return None;
    }
    Some(WifiInfo {
        interface_name: iface_name.to_string(),
        interface_guid: guid_plain,
        ssid,
        signal: rec.signal,
        auth: rec.auth.clone(),
        cipher: rec.cipher.clone(),
        password: None,
        password_note: None,
        profile_name: rec.profile.clone(),
    })
}

/// netsh wlan show interfaces 解析出的一条接口记录
struct NetshInterface {
    /// 网络连接名（如 "WLAN"）
    name: String,
    /// 接口 GUID（小写无大括号）
    guid: String,
    /// 是否已连接
    connected: bool,
    /// SSID
    ssid: String,
    /// 配置文件名（读口令时用）
    profile: String,
    /// 信号强度 0~100
    signal: u32,
    /// 认证方式
    auth: String,
    /// 加密方式
    cipher: String,
}

/// 解析 `netsh wlan show interfaces` 的输出。
///
/// ## 跨语言策略
///
/// netsh 的字段**顺序**在所有语言下都固定，只是**标签文字**被翻译：
/// 名称(0) 描述(1) GUID(2) 物理地址(3) 状态(4) SSID(5) BSSID(6) 网络类型(7)
/// 无线电类型(8) 身份验证(9) 加密(10) 连接模式(11) 信道(12) 接收速率(13)
/// 传输速率(14) 信号(15) 配置文件(16) [承载网络状态(17)]
///
/// 所以：SSID/GUID 用**英文标签**认（这两个词不翻译），其余字段用**位置序号**取。
/// 这样中文、英文、西语的机器都能正确解析。
fn netsh_interfaces() -> Vec<NetshInterface> {
    let mut out: Vec<NetshInterface> = Vec::new();
    let args = ["wlan", "show", "interfaces"];
    let text = match crate::netinfo::run_netsh(&args) {
        Ok(t) => t,
        Err(_) => return out,
    };
    // 收集所有非空行
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if !l.is_empty() {
            lines.push(l);
        }
    }
    // 找出所有 GUID 行的下标（GUID 标签恒为英文，不随语言变化）
    let guid_idx: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.split(':').next().unwrap_or("").trim().eq_ignore_ascii_case("guid"))
        .map(|(i, _)| i)
        .collect();
    for (n, &gi) in guid_idx.iter().enumerate() {
        // 本块范围：GUID 行往前推 2 行（名称、描述固定在 GUID 之前两行）
        // 到下一个 GUID 行之前为止
        let start_i = gi.saturating_sub(2);
        let end_i = guid_idx.get(n + 1).copied().unwrap_or(lines.len());
        if end_i <= start_i {
            continue;
        }
        let block = &lines[start_i..end_i];

        // 按"标签: 值"拆；SSID 与 GUID 单独取，其余按 netsh 原顺序入 vals
        let mut vals: Vec<String> = Vec::new();
        let mut ssid = String::new();
        let mut guid = String::new();
        let mut seen_guid = false;
        for l in block {
            let (label, value) = match l.split_once(':') {
                Some((a, b)) => (a.trim().to_ascii_lowercase(), b.trim().to_string()),
                None => continue,
            };
            if label == "guid" {
                seen_guid = true;
                guid = value.to_ascii_lowercase();
                continue;
            }
            if !seen_guid {
                // GUID 之前的行：名称(0)、描述(1) —— 按位置收
                vals.push(value);
                continue;
            }
            match label.as_str() {
                "ssid" => ssid = value,
                _ => vals.push(value),
            }
        }
        if guid.is_empty() {
            continue;
        }
        // vals 的实际构成（SSID 被单独取走、**不占位**）：
        // 0 名称 1 描述 2 物理地址 3 状态 4 BSSID 5 网络类型 6 无线电类型
        // 7 身份验证 8 加密 9 连接模式 10 信道 11 接收速率 12 传输速率
        // 13 信号 14 配置文件 15 [承载网络状态]
        let name = vals.first().cloned().unwrap_or_default();
        let auth = vals.get(7).cloned().unwrap_or_default();
        let cipher = vals.get(8).cloned().unwrap_or_default();
        let signal = vals.get(13).cloned().unwrap_or_default();
        let profile = vals.get(14).cloned().unwrap_or_default();
        out.push(NetshInterface {
            name,
            guid,
            // 有 SSID 就是已连接（隐藏网络例外：SSID 为空）
            connected: !ssid.is_empty(),
            ssid,
            profile,
            signal: signal.trim_end_matches('%').trim().parse().unwrap_or(0),
            auth,
            cipher,
        });
    }
    out
}

/// 读取指定配置文件的明文口令。
///
/// 主路径：`netsh wlan export profile key=clear`（走 WLAN 服务，拿到真明文，跨语言通用）。
/// 兜底：`WlanGetProfile`（管理员权限下有时直接给明文）。
unsafe fn read_password(handle: isize, guid: &Guid, profile_name: &str, info: &mut WifiInfo) {
    if profile_name.is_empty() {
        info.password_note = Some("无配置文件名".into());
        return;
    }
    // 主路径：netsh 导出 XML（明文、不受系统语言影响）
    if let Some((pwd, note)) = read_password_via_netsh(profile_name) {
        if pwd.is_some() {
            info.password = pwd;
            info.password_note = None;
            return;
        }
        // netsh 拿不到（可能配置在别的用户下）→ 继续试 WLAN API
        let _ = note;
    }
    read_password_via_api(handle, guid, profile_name, info);
}

/// 用 WLAN API 读配置文件的 keyMaterial（管理员下可能是明文，否则是 DPAPI 密文）。
///
/// ⚠️ `WlanGetProfile` 的签名是
/// `WlanGetProfile(hClient, pGuid, pProfileName, pReserved, LPWSTR *pstrProfileXml, DWORD *pdwFlags, DWORD *pdwGrantedAccess)`
/// ——**没有 size 参数**：`pstrProfileXml` 是二级指针，由系统分配 XML 缓冲，
/// 调用者用 `WlanFreeMemory` 释放。所以是**一次调用**，不是"先问大小再取"。
/// 传成裸缓冲区指针会得到 ERROR_INVALID_PARAMETER(87)。
/// 标志 `WLAN_PROFILE_GET_PLAINTEXT_KEY` 通过 `pdwFlags` **输入**，
/// 不带它返回的是 DPAPI 密文（`<protected>true</protected>`）。
unsafe fn read_password_via_api(handle: isize, guid: &Guid, profile_name: &str, info: &mut WifiInfo) {
    if profile_name.is_empty() {
        info.password_note = Some("无配置文件名".into());
        return;
    }
    // 配置文件名是宽字符，必须以 NUL 结尾（且大小写敏感）
    let mut name: Vec<u16> = profile_name.encode_utf16().collect();
    name.push(0);

    let mut xml: *mut u16 = std::ptr::null_mut();
    let mut flags: u32 = WLAN_PROFILE_GET_PLAINTEXT_KEY;
    let mut granted: u32 = 0;
    let rc = WlanGetProfile(
        handle,
        guid,
        name.as_ptr(),
        std::ptr::null_mut(),
        &mut xml,
        &mut flags,
        &mut granted,
    );
    if rc != ERROR_SUCCESS || xml.is_null() {
        info.password_note = Some(match rc {
            5 => "拒绝访问（需管理员权限）".into(), // ERROR_ACCESS_DENIED
            2 => "找不到该配置文件".into(),         // ERROR_FILE_NOT_FOUND
            1168 => "找不到该配置文件".into(),      // ERROR_NOT_FOUND
            _ => format!("读取失败（错误码 {}）", rc),
        });
        return;
    }
    // XML 是宽字符串
    let mut len = 0usize;
    while *xml.add(len) != 0 {
        len += 1;
    }
    let text = String::from_utf16_lossy(std::slice::from_raw_parts(xml, len));
    WlanFreeMemory(xml as *mut c_void);

    match extract_key_material(&text) {
        Some(k) if !k.is_empty() => {
            // WLAN API 没给明文时返回的是 DPAPI 密文（十六进制串），
            // 用 DPAPI 解开 —— 同一用户就能解，不必管理员权限
            if is_dpapi_blob(&k) {
                match dpapi_unprotect(&k) {
                    Some(p) => info.password = Some(p),
                    None => {
                        info.password_note = Some("口令已加密且无法解密（需要该配置文件的所属用户）".into());
                    }
                }
            } else {
                info.password = Some(k);
            }
        }
        _ => {
            // keyMaterial 为空或只有 <protected>true</protected>：
            // 说明没拿到明文（组策略配置文件 / 企业环境不允许）
            info.password_note = Some(if text.contains("<protected>true</protected>") {
                "该配置文件未保存明文口令（企业/组策略环境）".into()
            } else {
                "未能取到口令".into()
            });
        }
    }
}

/// 从配置文件 XML 中抠出 <keyMaterial> 里的明文口令
///
/// XML 结构固定（英文标签，不随系统语言变化）：
/// ```xml
/// <MSM><security><sharedKey><keyMaterial>THE_PASSWORD</keyMaterial>
/// ```
/// 注意必须取**最后一个** `<keyMaterial>`：WLAN_PROFILE_GET_ALL 返回的 XML 里
/// 可能同时有 `<encryptionType>` 等其它段落，前面的同名标签不是口令。
fn extract_key_material(xml: &str) -> Option<String> {
    let tag_open = "<keyMaterial>";
    let tag_close = "</keyMaterial>";
    let mut found: Option<String> = None;
    let mut rest = xml;
    while let Some(s) = rest.find(tag_open) {
        let after = &rest[s + tag_open.len()..];
        if let Some(e) = after.find(tag_close) {
            let val = after[..e].trim();
            if !val.is_empty() {
                // XML 里的口令会转义特殊字符（& → &amp; 等）。不解码的话，
                // 真实口令 p&ss 会显示成 p&amp;ss，复制去连 WiFi 认证失败。
                found = Some(xml_unescape(val));
            }
            rest = &after[e + tag_close.len()..];
        } else {
            break;
        }
    }
    found
}

/// 解码 XML 实体：命名实体 + 十进制/十六进制数值实体。
/// 只处理 WiFi 口令里实际可能出现的几个，未知实体原样保留。
fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(semi) = after.find(';') else {
            // 没有分号：不是合法实体，把 & 原样带上继续
            out.push('&');
            rest = after;
            continue;
        };
        let ent = &after[..semi];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                // 数值实体 &#123; / &#x1F600;
                if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(c) => out.push(c),
            None => {
                // 未知实体：原样保留 `&ent;`，不吞字符
                out.push('&');
                out.push_str(ent);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// 宽字符数组 → String
fn wide_to_string(arr: &[u16]) -> String {
    let mut v: Vec<u16> = Vec::new();
    for &c in arr {
        if c == 0 {
            break;
        }
        v.push(c);
    }
    String::from_utf16_lossy(&v)
}

/// 由接口 GUID 反查**网络连接名**（用户在 ncpa.cpl 里看到的名字，如 "WLAN"）。
///
/// WLAN API 的 `strDescription` 给的是驱动描述（"Realtek 8821CE Wireless LAN..."），
/// 不是连接名；而我们的网卡列表用的是连接名，两边对不上。
/// 注册表 `HKLM\SYSTEM\CurrentControlSet\Control\Network\{GUID}\Connection\Name`
/// 存的正是连接名，且这个 GUID 与 WLAN 接口 GUID 是同一个 → 精确匹配，无歧义。
fn connection_name_of(guid: &str) -> String {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };
    unsafe {
        // ⚠️ 路径必须在 {4D36E972-E325-11CE-BFC1-08002BE10318} 这一层下面：
        // `Network\{GUID}\Connection` 根本不存在（网卡实例挂在这个网卡类子路径下）。
        // 与 netinfo::registry_adapters_full 用的路径保持一致。
        let sub = format!(
            "SYSTEM\\CurrentControlSet\\Control\\Network\\{{4D36E972-E325-11CE-BFC1-08002BE10318}}\\{}\\Connection",
            guid
        );
        let mut sub_w: Vec<u16> = sub.encode_utf16().collect();
        sub_w.push(0);
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            eprintln!("[wifi] 打开注册表键失败: {}", sub);
            return String::new();
        }
        let mut name_w: Vec<u16> = vec![0u16; 256];
        let mut cb: u32 = (name_w.len() * 2) as u32;
        let mut typ: u32 = 0;
        // 值名必须以 NUL 结尾，否则 RegQueryValueExW 返回 ERROR_FILE_NOT_FOUND
        let mut val_w: Vec<u16> = "Name".encode_utf16().collect();
        val_w.push(0);
        let rc = RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null_mut(),
            &mut typ,
            name_w.as_mut_ptr() as *mut u8,
            &mut cb,
        );
        RegCloseKey(hkey);
        if rc != 0 || typ != REG_SZ {
            eprintln!("[wifi] 读 Name 失败 rc={} typ={}", rc, typ);
            return String::new();
        }
        let n = (cb as usize / 2).saturating_sub(1).min(name_w.len().saturating_sub(1));
        let s = String::from_utf16_lossy(&name_w[..n]);
        s.trim_end_matches('\0').to_string()
    }
}

/// 列出某无线接口下**所有已保存的配置文件**及其明文口令。
///
/// 与 `current_connections` 的区别：这里不看当前连的是哪个，
/// 把本机所有存过的 WiFi 配置都列出来。用于验证"读明文口令"这条链路本身通不通
/// （不要求当前连着 WiFi）。
///
/// ⚠️ `WlanGetProfileList` 在部分系统上返回 ERROR_INVALID_PARAMETER（87），
/// 这条路径只用于**调试验证**；正式功能走 `current_connections`，
/// 它用 `WlanQueryInterface` 取当前连接的 profile 名，不依赖 ProfileList。
pub fn saved_profiles(interface_guid: &str) -> Vec<(String, Option<String>, Option<String>)> {
    unsafe {
        let mut out: Vec<(String, Option<String>, Option<String>)> = Vec::new();
        let mut handle: isize = 0;
        let mut ver: u32 = 0;
        if WlanOpenHandle(WLAN_CLIENT_VERSION_LONG_HI, std::ptr::null_mut(), &mut ver, &mut handle) != ERROR_SUCCESS {
            return out;
        }
        let guid = parse_guid(interface_guid);

        // 走 WlanGetProfileList 拿配置名列表
        let mut names = profile_names(handle, interface_guid);
        if names.is_empty() {
            // 拿不到列表时兜底：从注册表 Network\{类}\{GUID}\Connection 拿连接名，
            // 再用当前连接的 profile 名兜底（至少能验证一条）
            let conn = connection_name_of(interface_guid);
            if !conn.is_empty() {
                names.push(conn);
            }
        }
        for name in names {
            let mut info = WifiInfo::default();
            read_password(handle, &guid, &name, &mut info);
            out.push((name, info.password.clone(), info.password_note.clone()));
        }
        WlanCloseHandle(handle, std::ptr::null_mut());
        out
    }
}

/// 取某接口下已保存的配置文件名列表。
///
/// 走 `netsh wlan export profile`（不带 key=clear）导出的 XML 文件名，
/// 文件名就是 `WLAN-<配置名>.xml` → 反解出配置名。
/// 不用 `WlanGetProfileList`：那个 API 的返回结构是变长数组，
/// 手写结构体容易错位（实测会崩），而且部分系统返回 ERROR_INVALID_PARAMETER。
unsafe fn profile_names(handle: isize, interface_guid: &str) -> Vec<String> {
    let _ = (handle, interface_guid);
    let tmp = std::env::temp_dir().join(format!(
        "np_wlan_list_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&tmp);
    let folder = tmp.to_string_lossy().to_string();
    let refs = ["wlan", "export", "profile", &format!("folder={}", folder)];
    let _ = crate::netinfo::run_netsh(&refs);
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&tmp) {
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().to_string();
            if let Some(stripped) = fname.strip_prefix("WLAN-") {
                if let Some(base) = stripped.strip_suffix(".xml") {
                    names.push(base.to_string());
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    names
}

/// "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}" → Guid 结构
fn parse_guid(s: &str) -> Guid {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() < 32 {
        return Guid::default();
    }
    let b = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
    Guid {
        data1: u32::from_str_radix(&hex[0..8], 16).unwrap_or(0),
        data2: u16::from_str_radix(&hex[8..12], 16).unwrap_or(0),
        data3: u16::from_str_radix(&hex[12..16], 16).unwrap_or(0),
        data4: [
            b(16), b(18), b(20), b(22), b(24), b(26), b(28), b(30),
        ],
    }
}

/// 读某个配置文件名的明文口令（指定接口 GUID）。
/// 供 /wifipwd= 调试参数使用：直接验证"读明文口令"这条链路。
pub fn password_of_profile(interface_guid: &str, profile_name: &str) -> (Option<String>, Option<String>) {
    unsafe {
        let mut handle: isize = 0;
        let mut ver: u32 = 0;
        if WlanOpenHandle(WLAN_CLIENT_VERSION_LONG_HI, std::ptr::null_mut(), &mut ver, &mut handle) != ERROR_SUCCESS {
            return (None, Some("WlanOpenHandle 失败".into()));
        }
        let guid = parse_guid(interface_guid);
        let mut info = WifiInfo::default();
        read_password(handle, &guid, profile_name, &mut info);
        WlanCloseHandle(handle, std::ptr::null_mut());
        (info.password.clone(), info.password_note.clone())
    }
}

// ---------- DPAPI 解密（拿明文口令的兜底路径） ----------

/// DATA_BLOB（crypt32 定义，windows-sys 0.59 未绑定）
#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

/// CRYPTPROTECT_UI_FORBIDDEN：解密失败时不弹 UI
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

#[link(name = "crypt32")]
extern "system" {
    fn CryptUnprotectData(
        p_data_in: *const DataBlob,
        sz_data_descr: *const u16,
        p_optional_entropy: *const DataBlob,
        p_reserved: *const c_void,
        p_prompt_struct: *const c_void,
        dw_flags: u32,
        p_data_out: *mut DataBlob,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

/// 尝试用 DPAPI 解密 keyMaterial。
///
/// WLAN API 在调用线程没有 `wlan_secure_get_plaintext_key` 权限时，
/// **不报错**，而是把 keyMaterial 换成 DPAPI 密文（形如 `01000000D08C9DDF...`）。
/// 这串密文用 DPAPI（`CryptUnprotectData`）能解回明文 —— 它是用**当前用户**的
/// 凭据加密的，所以同一个用户登录的进程就能解开，**不需要管理员权限**。
///
/// 这条兜底很重要：只靠 WLAN_PROFILE_GET_PLAINTEXT_KEY 的话，
/// 非管理员运行的实例永远拿不到明文。
fn dpapi_unprotect(hex_str: &str) -> Option<String> {
    // hex → bytes
    let clean: String = hex_str.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() < 16 || clean.len() % 2 != 0 {
        return None;
    }
    let mut data = Vec::with_capacity(clean.len() / 2);
    let b = |i: usize| u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16).ok();
    for i in 0..clean.len() / 2 {
        data.push(b(i)?);
    }
    // DPAPI blob 的标准头：01 00 00 00 D0 8C 9D DF ...
    if data[0] != 0x01 || data[1] != 0x00 || data[2] != 0x00 || data[3] != 0x00 {
        return None;
    }
    unsafe {
        let in_blob = DataBlob {
            cb_data: data.len() as u32,
            pb_data: data.as_mut_ptr(),
        };
        let mut out_blob: DataBlob = std::mem::zeroed();
        let ok = CryptUnprotectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 || out_blob.pb_data.is_null() {
            return None;
        }
        let plain = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
        // 明文口令是 UTF-16LE
        let s = if plain.len() >= 2 && plain.len() % 2 == 0 {
            let units: Vec<u16> = plain
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            String::from_utf16_lossy(&units[..end])
        } else {
            String::from_utf8_lossy(plain).to_string()
        };
        LocalFree(out_blob.pb_data as *mut c_void);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// 判断是不是 DPAPI 密文（十六进制串，01000000D08C9DDF... 开头）
fn is_dpapi_blob(s: &str) -> bool {
    let t = s.trim();
    t.len() > 100 && t.starts_with("01000000D08C9DDF") && t.chars().all(|c| c.is_ascii_hexdigit())
}

/// 用 `netsh wlan export profile key=clear` 读配置文件的明文口令。
///
/// ## 为什么走 netsh 而不是纯 WLAN API
///
/// `WlanGetProfile` 即使带上 `WLAN_PROFILE_GET_PLAINTEXT_KEY`，
/// 在调用线程没有 `wlan_secure_get_plaintext_key` 权限时也**不报错**，
/// 只是把 `<keyMaterial>` 换成 DPAPI 密文（`01000000D08C9DDF...`）——
/// 而那串密文用 `CryptUnprotectData` 也解不开（WLAN 用的是服务级加密上下文，
/// 不是当前用户的 DPAPI 主密钥）。
///
/// `netsh wlan export profile key=clear` 是走 **WLAN 服务（SYSTEM 权限）**去导出的，
/// 导出的 XML 里 `<protected>false</protected>` + `<keyMaterial>` 就是**明文**。
/// 而且导出的是 **XML**：标签名固定英文（`name` / `keyMaterial` / `protected`），
/// **不受系统语言影响** —— 这正是"任意一台 Windows 电脑都能用"的关键。
/// （对比：`netsh wlan show profile key=clear` 的输出是本地化文本，不能用。）
///
/// 代价是要落一个临时文件；用完立刻删。
fn read_password_via_netsh(profile_name: &str) -> Option<(Option<String>, Option<String>)> {
    // 导出目录：系统临时目录下的唯一子目录
    let tmp = std::env::temp_dir().join(format!(
        "np_wlan_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    let _ = std::fs::create_dir_all(&tmp);
    let folder = tmp.to_string_lossy().to_string();

    let args = [
        "wlan".to_string(),
        "export".to_string(),
        "profile".to_string(),
        format!("name={}", profile_name),
        format!("folder={}", folder),
        "key=clear".to_string(),
    ];
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let rc = crate::netinfo::run_netsh(&refs);

    // 无论成功与否都要清理临时目录
    let mut result: (Option<String>, Option<String>) = (None, None);
    if let Ok(_out) = rc {
        // 导出文件名是 "WLAN-<profile名>.xml"
        if let Ok(entries) = std::fs::read_dir(&tmp) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().map(|x| x.eq_ignore_ascii_case("xml")).unwrap_or(false) {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        if let Some(k) = extract_key_material(&text) {
                            if !k.is_empty() {
                                result.0 = Some(k);
                            } else if text.contains("<protected>true</protected>") {
                                result.1 = Some("该配置文件未保存明文口令（企业/组策略环境）".into());
                            }
                        } else {
                            result.1 = Some("未能取到口令".into());
                        }
                    }
                    break;
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if result.0.is_none() && result.1.is_none() {
        result.1 = Some("读取失败（netsh 无输出或无配置文件）".into());
    }
    Some(result)
}

/// 供调试输出用的转储文本
pub fn debug_dump() -> String {
    let mut s = String::new();
    s.push_str("== 无线接口 ==\r\n");
    for (name, guid, state) in interfaces() {
        s.push_str(&format!(
            "  desc={}  guid={}  state={}  连接名={}\r\n",
            name,
            guid.to_braced_upper(),
            state,
            connection_name_of(&guid.to_braced_upper())
        ));
    }
    s.push_str("\r\n== 当前连接(含口令) ==\r\n");
    for w in current_connections(true) {
        s.push_str(&format!(
            "  iface={} ssid={} signal={}% auth={} cipher={}\r\n    密码: {}{}\r\n",
            w.interface_name,
            w.ssid,
            w.signal,
            w.auth,
            w.cipher,
            w.password.clone().unwrap_or_else(|| "（无）".into()),
            w.password_note
                .as_ref()
                .map(|n| format!("  [{}]", n))
                .unwrap_or_default()
        ));
    }
    s.push_str("\r\n== 已保存的配置文件(含口令) ==\r\n");
    for (name, guid, state) in interfaces() {
        let g = guid.to_braced_upper();
        for (pname, pwd, note) in saved_profiles(&g) {
            s.push_str(&format!(
                "  [接口{} state={}] 配置={}  密码={}{}\r\n",
                name,
                state,
                pname,
                pwd.clone().unwrap_or_else(|| "（无）".into()),
                note.map(|n| format!("  [{}]", n)).unwrap_or_default()
            ));
        }
    }
    s
}

// 让未使用告警闭嘴（c_long 在部分平台用到）
#[allow(dead_code)]
type Unused = c_long;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_key_material_takes_last_one() {
        let xml = "<a><keyMaterial>first</keyMaterial><b/><keyMaterial>REAL</keyMaterial></a>";
        assert_eq!(extract_key_material(xml).as_deref(), Some("REAL"));
    }

    #[test]
    fn extract_key_material_skips_empty() {
        let xml = "<keyMaterial></keyMaterial><keyMaterial>  pw  </keyMaterial>";
        assert_eq!(extract_key_material(xml).as_deref(), Some("pw"));
    }

    #[test]
    fn extract_key_material_none_when_absent() {
        assert_eq!(extract_key_material("<a><b>c</b></a>"), None);
    }

    #[test]
    fn extract_key_material_handles_unclosed() {
        assert_eq!(extract_key_material("<keyMaterial>abc"), None);
    }

    #[test]
    fn extract_key_material_decodes_xml_entities() {
        // WiFi 口令含特殊字符时 XML 会转义，必须解码回真实口令，
        // 否则用户复制到"连接 WiFi"对话框会认证失败
        let xml = "<keyMaterial>p&amp;ss&lt;&gt;&quot;&apos;</keyMaterial>";
        assert_eq!(extract_key_material(xml).as_deref(), Some("p&ss<>\"'"));
    }

    #[test]
    fn extract_key_material_decodes_numeric_entities() {
        let xml = "<keyMaterial>&#65;&#x42;</keyMaterial>";
        assert_eq!(extract_key_material(xml).as_deref(), Some("AB"));
    }

    #[test]
    fn xml_unescape_keeps_unknown_entities() {
        // 未知实体不能吞字符，原样保留
        assert_eq!(super::xml_unescape("a&unknown;b"), "a&unknown;b");
        assert_eq!(super::xml_unescape("x&y"), "x&y");
    }

    #[test]
    fn guid_formats_braced_upper() {
        let g = Guid {
            data1: 0x42cf2d6c,
            data2: 0x435c,
            data3: 0x42e7,
            data4: [0xac, 0xb3, 0xfe, 0xd4, 0x4f, 0x5e, 0xa0, 0x29],
        };
        assert_eq!(
            g.to_braced_upper(),
            "{42CF2D6C-435C-42E7-ACB3-FED44F5EA029}"
        );
    }

    #[test]
    fn wide_to_string_stops_at_nul() {
        let mut a = [0u16; 8];
        a[0] = 'W' as u16;
        a[1] = 'L' as u16;
        a[2] = 'A' as u16;
        a[3] = 'N' as u16;
        a[4] = 0;
        a[5] = 'X' as u16;
        assert_eq!(wide_to_string(&a), "WLAN");
    }

    #[test]
    fn dpapi_blob_detection() {
        // WLAN 返回的 DPAPI 密文形态
        let blob = format!("01000000D08C9DDF0115D1118C7A00C04FC297EB{}", "0".repeat(200));
        assert!(is_dpapi_blob(&blob));
        // 普通明文口令不能误判
        assert!(!is_dpapi_blob("210210210210"));
        assert!(!is_dpapi_blob("mywifi123"));
        assert!(!is_dpapi_blob(""));
    }
}
