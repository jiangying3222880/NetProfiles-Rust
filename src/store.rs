//! 数据层：profiles.json 读写（与 C# 版完全兼容，settings 原样透传）

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// 字段为 null 时回退默认值（C# 版遗留 profiles.json 里可能出现 "ips": null，
/// 没有这层会让整份 JSON 反序列化失败，进而触发"损坏→静默清空"数据丢失链）
fn deser_null<'de, T, D>(d: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

// 字段名与 C# 版 profiles.json 完全一致（camelCase），serde 序列化依赖原样键名，禁用蛇形改名建议
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Profile {
    #[serde(default, deserialize_with = "deser_null")]
    pub id: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub group: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub name: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub adapter: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub ips: Vec<String>,
    #[serde(default, deserialize_with = "deser_null")]
    pub mask: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub gateway: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub dns1: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub dns2: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub note: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub lastUsed: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub dhcp: bool,
}

impl Profile {
    pub fn new_id() -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut x = nanos as u64 ^ (std::process::id() as u64) << 32;
        let mut s = String::with_capacity(32);
        const HEX: &[u8] = b"0123456789abcdef";
        for _ in 0..8 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let mut v = (x >> 33) as u32;
            for _ in 0..4 {
                s.push(HEX[(v & 0xF) as usize] as char);
                v >>= 4;
            }
        }
        s
    }

    /// 第一个 IP（查占用等场景用）
    pub fn first_ip(&self) -> String {
        self.ips.first().cloned().unwrap_or_default()
    }

    pub fn ip_text(&self) -> String {
        self.ips.join(";")
    }
}

#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct StoreData {
    #[serde(default, deserialize_with = "deser_null")]
    pub version: i64,
    #[serde(default, deserialize_with = "deser_null")]
    pub lastAdapter: String,
    #[serde(default, deserialize_with = "deser_null")]
    pub startMinimized: bool,
    /// 设置节：Rust 版原样透传（含 hiddenNics 等），保证与 C# 版互导兼容
    #[serde(default, deserialize_with = "deser_null")]
    pub settings: BTreeMap<String, serde_json::Value>,
    #[serde(default, deserialize_with = "deser_null")]
    pub profiles: Vec<Profile>,
    /// 分组显示顺序（树里拖动排序后保存）。缺省=按首次出现顺序。
    /// 存在 settings 之外是为了让 Rust 版能独立维护；C# 版读到会忽略该键。
    #[serde(default, deserialize_with = "deser_null")]
    pub groupOrder: Vec<String>,
}

pub struct Store {
    pub data_file: PathBuf,
    pub data: StoreData,
}

impl Store {
    /// exe 同目录 profiles.json 优先，不可写则回退 %APPDATA%\NetProfiles
    pub fn resolve_data_file() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let probe = dir.join("profiles.json");
                if probe.exists() || is_dir_writable(dir) {
                    return dir.join("profiles.json");
                }
            }
        }
        let dir = std::env::var("APPDATA")
            .map(|d| PathBuf::from(d).join("NetProfiles"))
            .unwrap_or_else(|_| PathBuf::from("."));
        let _ = fs::create_dir_all(&dir);
        dir.join("profiles.json")
    }

    pub fn load() -> Store {
        let file = Self::resolve_data_file();
        let mut data = StoreData::default();
        if let Ok(bytes) = fs::read(&file) {
            // C# 版可能带 UTF-8 BOM
            let bytes = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                bytes[3..].to_vec()
            } else {
                bytes
            };
            match serde_json::from_slice::<StoreData>(&bytes) {
                Ok(v) => data = v,
                Err(e) => {
                    // 非空但解析失败 = 文件损坏：改名留证并明确警告。
                    // 绝不能当空数据吞掉——否则界面照常显示空列表，
                    // 用户下一次保存就把原文件覆盖，全部配置永久丢失。
                    if !bytes.iter().all(|&b| b.is_ascii_whitespace()) {
                        let ts = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let bak = file.with_extension(format!("json.corrupt-{}", ts));
                        let renamed = fs::rename(&file, &bak).is_ok();
                        let where_ = if renamed {
                            format!("原文件已保留为\r\n{}", bak.display())
                        } else {
                            "原文件未能改名，请手动备份后再操作。".to_string()
                        };
                        unsafe {
                            use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
                            MessageBoxW(
                                std::ptr::null_mut(),
                                crate::util::w(&format!(
                                    "配置文件损坏（{}）\r\n\r\n{}\r\n\r\n本次启动将使用空配置。请先排查原因（断电/磁盘满/被杀毒软件截断），再从 .bak 备份或导入恢复。",
                                    e, where_
                                ))
                                .as_ptr(),
                                crate::util::w("配置文件损坏").as_ptr(),
                                MB_ICONERROR,
                            );
                        }
                    }
                }
            }
        }
        Store { data_file: file, data }
    }

    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.data).map_err(|e| e.to_string())?;
        // 与 C# 版保持一致：UTF-8 带 BOM
        let mut out = vec![0xEF, 0xBB, 0xBF];
        out.extend_from_slice(json.as_bytes());
        // 原子写：先写临时文件并刷盘，再 rename 覆盖。
        // 直写的话，断电/进程被杀/磁盘满都可能留下半截 JSON（下次启动触发上面的损坏链）。
        let tmp = self.data_file.with_extension("json.tmp");
        fs::write(&tmp, &out).map_err(|e| e.to_string())?;
        if let Ok(f) = fs::File::open(&tmp) {
            let _ = f.sync_all();
        }
        fs::rename(&tmp, &self.data_file).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            e.to_string()
        })
    }

    pub fn groups(&self) -> Vec<String> {
        // 首次出现的顺序（不再按字母排序，拖到哪就停在哪）
        let mut all: Vec<String> = Vec::new();
        for p in &self.data.profiles {
            if !p.group.is_empty() && !all.iter().any(|x| *x == p.group) {
                all.push(p.group.clone());
            }
        }
        // 用户拖动保存的顺序优先，新出现（未登记）的分组追加到末尾
        let mut out: Vec<String> = Vec::new();
        for g in &self.data.groupOrder {
            if all.iter().any(|x| x == g) && !out.iter().any(|x| x == g) {
                out.push(g.clone());
            }
        }
        for g in all {
            if !out.iter().any(|x| *x == g) {
                out.push(g);
            }
        }
        out
    }

    /// 保存分组显示顺序（丢弃已不存在的分组）
    pub fn set_group_order(&mut self, order: Vec<String>) {
        let live = self.groups();
        self.data.groupOrder = order.into_iter().filter(|g| live.iter().any(|x| x == g)).collect();
    }
}

fn is_dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".np_write_test");
    // create_new：不跟随已存在的符号链接（防探针被链接劫持误判）
    let ok = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if ok {
        let _ = fs::remove_file(&probe);
    }
    ok
}

// ---------- settings 节的类型化访问（键名与 C# 版完全一致，互导兼容） ----------

impl Store {
    pub fn s_bool(&self, key: &str, d: bool) -> bool {
        self.data.settings.get(key).and_then(|v| v.as_bool()).unwrap_or(d)
    }
    pub fn s_set_bool(&mut self, key: &str, v: bool) {
        self.data.settings.insert(key.into(), serde_json::json!(v));
    }
    pub fn s_int(&self, key: &str, d: i64) -> i64 {
        self.data.settings.get(key).and_then(|v| v.as_i64()).unwrap_or(d)
    }
    pub fn s_set_int(&mut self, key: &str, v: i64) {
        self.data.settings.insert(key.into(), serde_json::json!(v));
    }
    pub fn s_str_list(&self, key: &str) -> Vec<String> {
        self.data
            .settings
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    }
    pub fn s_set_str_list(&mut self, key: &str, list: &[String]) {
        self.data
            .settings
            .insert(key.into(), serde_json::json!(list));
    }

    /// 动作内容编号：0=悬停 1=左键 2=右键（默认：悬停=详情 1，左键=入口 2，右键=切换 0）
    pub fn content_of(&self, action: usize) -> i64 {
        match action {
            0 => self.s_int("hoverContent", 1),
            1 => self.s_int("leftContent", 2),
            _ => self.s_int("rightContent", 0),
        }
    }
    pub fn set_content_of(&mut self, action: usize, v: i64) {
        match action {
            0 => self.s_set_int("hoverContent", v),
            1 => self.s_set_int("leftContent", v),
            _ => self.s_set_int("rightContent", v),
        }
    }
    pub fn hidden_nics(&self) -> Vec<String> {
        self.s_str_list("hiddenNics")
    }
    pub fn set_hidden_nics(&mut self, list: Vec<String>) {
        self.s_set_str_list("hiddenNics", &list);
    }
}

/// 一种显示内容自己的设置（与 C# ContentSettings 字段一一对应）
#[derive(Clone, Debug)]
pub struct ContentCfg {
    pub show_ip: bool,
    pub show_mask: bool,
    pub show_gw: bool,
    pub show_dns: bool,
    pub show_mac: bool,
    pub show_down: bool,
    pub sw_grouped: bool,
    pub sw_max: i64,
    pub sw_per: i64,
    pub sw_show_exit: bool,
    pub menu_main: bool,
    pub menu_tools: bool,
    pub menu_multiping: bool,
    pub menu_mask: bool,
    pub menu_portscan: bool,
    pub menu_cam: bool,
    pub menu_ipscan: bool,
    pub menu_win: bool,
    pub menu_ncpa: bool,
    pub menu_netsharing: bool,
    pub menu_panel: bool,
    pub menu_devmgr: bool,
    /// 「网络状态摘要」开关（JSON 键 menuStatus）。
    /// 功能已下线：网卡状态改由「网卡详情」展示，UI 与托盘都不再消费本字段，
    /// 仅作 C# 版互导的透传位（load/save 原样读写，不要把 profiles.json 的结构改掉）
    pub menu_status: bool,
    pub menu_about: bool,
    pub menu_exit: bool,
}

impl Default for ContentCfg {
    fn default() -> Self {
        ContentCfg {
            show_ip: true, show_mask: true, show_gw: true, show_dns: true,
            show_mac: true, show_down: true,
            sw_grouped: true, sw_max: 0, sw_per: 0, sw_show_exit: true,
            menu_main: true, menu_tools: true, menu_multiping: true, menu_mask: true,
            menu_portscan: true, menu_cam: true, menu_ipscan: true, menu_win: true, menu_ncpa: true, menu_netsharing: true,
            menu_panel: true, menu_devmgr: true, menu_status: false, menu_about: true,
            menu_exit: true,
        }
    }
}

const BOOL_KEYS: [(&str, bool); 23] = [
    ("showIp", true), ("showMask", true), ("showGw", true), ("showDns", true),
    ("showMac", true), ("showDown", true),
    ("swGrouped", true), ("swShowExit", true),
    ("menuMain", true), ("menuTools", true), ("menuMultiPing", true), ("menuMask", true),
    ("menuPortScan", true), ("menuCam", true), ("menuIpScan", true), ("menuWin", true), ("menuNcpa", true),
    ("menuNetSharing", true),
    ("menuPanel", true), ("menuDevMgr", true), ("menuStatus", false), ("menuAbout", true),
    ("menuExit", true),
];

impl ContentCfg {
    pub fn load(st: &Store, prefix: &str) -> ContentCfg {
        let mut c = ContentCfg::default();
        for (k, d) in BOOL_KEYS.iter() {
            let v = st.s_bool(&format!("{}.{}", prefix, k), *d);
            match *k {
                "showIp" => c.show_ip = v,
                "showMask" => c.show_mask = v,
                "showGw" => c.show_gw = v,
                "showDns" => c.show_dns = v,
                "showMac" => c.show_mac = v,
                "showDown" => c.show_down = v,
                "swGrouped" => c.sw_grouped = v,
                "swShowExit" => c.sw_show_exit = v,
                "menuMain" => c.menu_main = v,
                "menuTools" => c.menu_tools = v,
                "menuMultiPing" => c.menu_multiping = v,
                "menuMask" => c.menu_mask = v,
                "menuPortScan" => c.menu_portscan = v,
                "menuCam" => c.menu_cam = v,
                "menuIpScan" => c.menu_ipscan = v,
                "menuWin" => c.menu_win = v,
                "menuNcpa" => c.menu_ncpa = v,
                "menuNetSharing" => c.menu_netsharing = v,
                "menuPanel" => c.menu_panel = v,
                "menuDevMgr" => c.menu_devmgr = v,
                "menuStatus" => c.menu_status = v,
                "menuAbout" => c.menu_about = v,
                "menuExit" => c.menu_exit = v,
                _ => {}
            }
        }
        c.sw_max = st.s_int(&format!("{}.swMaxRows", prefix), 0);
        c.sw_per = st.s_int(&format!("{}.swRowsPerGroup", prefix), 0);
        c
    }

    pub fn save(&self, st: &mut Store, prefix: &str) {
        for (k, _) in BOOL_KEYS.iter() {
            let v = match *k {
                "showIp" => self.show_ip,
                "showMask" => self.show_mask,
                "showGw" => self.show_gw,
                "showDns" => self.show_dns,
                "showMac" => self.show_mac,
                "showDown" => self.show_down,
                "swGrouped" => self.sw_grouped,
                "swShowExit" => self.sw_show_exit,
                "menuMain" => self.menu_main,
                "menuTools" => self.menu_tools,
                "menuMultiPing" => self.menu_multiping,
                "menuMask" => self.menu_mask,
                "menuPortScan" => self.menu_portscan,
                "menuCam" => self.menu_cam,
                "menuIpScan" => self.menu_ipscan,
                "menuWin" => self.menu_win,
                "menuNcpa" => self.menu_ncpa,
                "menuNetSharing" => self.menu_netsharing,
                "menuPanel" => self.menu_panel,
                "menuDevMgr" => self.menu_devmgr,
                "menuStatus" => self.menu_status,
                "menuAbout" => self.menu_about,
                "menuExit" => self.menu_exit,
                _ => continue,
            };
            st.s_set_bool(&format!("{}.{}", prefix, k), v);
        }
        st.s_set_int(&format!("{}.swMaxRows", prefix), self.sw_max);
        st.s_set_int(&format!("{}.swRowsPerGroup", prefix), self.sw_per);
    }
}
