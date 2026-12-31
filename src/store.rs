//! 数据层：profiles.json 读写（与 C# 版完全兼容，settings 原样透传）

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 文件格式版本号（与 C# 版 `Store.ToDict()` 写的 `version = 1` 完全一致）
///
/// **不要**把它当成 schema 版本用：它是"C# 与 Rust 共用的文件格式标记"，两版恒为 1。
/// Rust 自己的 schema 演进走 [`SCHEMA_VERSION`]（D2）。
pub const FILE_FORMAT_VERSION: i64 = 1;

/// Rust 侧 schema 版本（D2）
///
/// - `schema_version` 是 **Rust 独有**的顶层键；C# 版 `Store.ApplyDict` 忽略不认识的键
///   → 多写一个键不影响互导（这是"两边都能读同一份文件"的前提）。
/// - 读入时若 `schema_version < SCHEMA_VERSION` → 执行**加法式迁移**
///   （只补默认值、只映射老键名，**绝不删字段**），迁完置为 `SCHEMA_VERSION`。
/// - **高于**当前版本的文件**原样保留版本号、不做降级改写**（避免把未来版本改坏）。
pub const SCHEMA_VERSION: u32 = 1;

/// tmp 恢复候选的最大年龄（30 天）。超过这个时长的残留 tmp 不再自动恢复，
/// 避免把用户早已删除的旧配置从一次久远崩溃里"复活"出来。
const TMP_RECOVER_MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;

/// `groupOrder` 的**影子键**（位于 `settings` 节点内，Rust 独有命名空间 `rust.`）
///
/// D7：`groupOrder` 是 Rust 独有的顶层键，C# 版保存时会重建整个文件 → 顶层键消失。
/// 双写（顶层 + 影子键）能救回"顶层单独丢失、settings 节点还在"的场景。
/// **但救不回"C# 保存"本身**——C# 的 `TraySettings.ToDict()` 是重建字典，
/// `settings` 节点里任何 Rust 独有键都会一起丢。详见 `normalize_for_write` 的注释。
pub const SHADOW_GROUP_ORDER_KEY: &str = "rust.groupOrder";

// ---------- 宽松反序列化（D1：类型不符不该让整份文件报废） ----------
//
// 背景：C# 版遗留的 profiles.json 里**确实存在** `"ips": "192.168.1.1"`（字符串而非数组）
// 这种形态——C# 作者为此专门写了兼容分支（老版本/src/Profile.cs:99-104，按 ';' 和 ',' 拆分）。
// 旧 Rust 版只处理 null，**类型不符直接让整份反序列化失败** → 触发"损坏→改名留证"
// → 用户配置被改名 → 下一次保存等于清空。
//
// 原则：**只放宽、不收紧**。
// - 读得出来的都读出来；读不出来的退化成默认值；
// - **绝不**因为某个字段类型不对就让整份文件判为"损坏"；
// - **写出的仍然是标准 JSON**（放宽只作用于读，不污染写）。
//
// 参考实测（同版本工具链复刻本结构体）：
//   ips=null           → 旧版 OK（deser_null 兜住）
//   ips="192.168.1.1" → 旧版 Err: invalid type: string, expected a sequence
//   ips=[1,2]          → 旧版 Err: invalid type: integer, expected a string
//   ips=["a",null]     → 旧版 Err: invalid type: null, expected a string
//   dhcp="true"        → 旧版 Err: invalid type: string, expected a boolean
//   version="1"        → 旧版 Err: invalid type: string, expected i64
//   settings=[]        → 旧版 Err: invalid type: sequence, expected a map
//   profiles=[null]    → 旧版 Err: invalid type: null, expected struct Profile

/// JSON 值 → 字符串：null → None；数字/布尔 → to_string()；数组/对象 → None
fn json_as_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// JSON 值 → 字符串列表（宽松）：数组逐元素取字符串（null 元素跳过、空白元素跳过），
/// 标量按单个元素处理，null → 空列表
fn json_as_string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::Array(a) => {
            a.iter().filter_map(json_as_string).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
        }
        other => json_as_string(other).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).into_iter().collect(),
    }
}

/// JSON 值 → IP 列表（宽松 + **C# 兼容**）
///
/// 字符串形态按 `;` 与 `,` 拆分——对齐 C# `Profile.FromDict`（老版本/src/Profile.cs:99-104），
/// 历史文件里 `ips` 为字符串是真实存在的形态。
fn json_as_ip_list(v: &Value) -> Vec<String> {
    match v {
        Value::Null => Vec::new(),
        Value::Array(a) => {
            a.iter().filter_map(json_as_string).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
        }
        Value::String(s) => s.split([';', ',']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        other => json_as_string(other).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).into_iter().collect(),
    }
}

/// JSON 值 → 布尔（宽松）：null → d；true/false；"true"/"false"/"1"/"0"/"yes"/"no"/"on"/"off"；
/// 数字 → 非 0 即 true
fn json_as_bool(v: &Value, d: bool) -> bool {
    match v {
        Value::Null => d,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().map(|i| i != 0).unwrap_or(d),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => true,
            "false" | "0" | "no" | "off" => false,
            _ => d,
        },
        _ => d,
    }
}

/// JSON 值 → 整数（宽松）：null → d；数字 → 取整；字符串 → 解析；布尔 → 0/1
fn json_as_i64(v: &Value, d: i64) -> i64 {
    match v {
        Value::Null => d,
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(d),
        Value::String(s) => s.trim().parse::<i64>().unwrap_or(d),
        Value::Bool(b) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => d,
    }
}

/// JSON 值 → 整数（**仅数字**；与 C# 的 `GetNum` 语义一致：字符串不算数）
fn json_as_num_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    }
}

/// 宽松反序列化：字符串（null → 默认值；数字/布尔 → to_string()；数组/对象 → 默认值）
fn deser_string<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(json_as_string(&Value::deserialize(d)?).unwrap_or_default())
}

/// 宽松反序列化：字符串列表（null → []）
fn deser_string_list<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(json_as_string_list(&Value::deserialize(d)?))
}

/// 宽松反序列化：IP 列表（字符串按 `;` / `,` 拆分，对齐 C# 版）
fn deser_ip_list<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(json_as_ip_list(&Value::deserialize(d)?))
}

/// 宽松反序列化：布尔（null → false；字符串/数字 → 正确解析）
fn deser_bool<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(json_as_bool(&Value::deserialize(d)?, false))
}

/// 宽松反序列化：整数（null → 0；字符串 → 解析）
fn deser_i64<'de, D>(d: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(json_as_i64(&Value::deserialize(d)?, 0))
}

/// 宽松反序列化：无符号整数（null → 0；负数 → 0）
fn deser_u32<'de, D>(d: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let n = json_as_i64(&Value::deserialize(d)?, 0);
    Ok(if n < 0 { 0 } else { n.min(u32::MAX as i64) as u32 })
}

/// 宽松反序列化：settings 节点（null → {}；非对象 → {}）
fn deser_settings<'de, D>(d: D) -> Result<BTreeMap<String, Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    })
}

/// 宽松反序列化：profiles 数组（**单个元素失败只跳过该元素**，不牵连整份文件）
fn deser_profiles<'de, D>(d: D) -> Result<Vec<Profile>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(d)?;
    Ok(match &v {
        Value::Array(a) => a.iter().filter_map(Profile::from_json_value).collect(),
        _ => Vec::new(),
    })
}

// 字段名与 C# 版 profiles.json 完全一致（camelCase），serde 序列化依赖原样键名，禁用蛇形改名建议
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Profile {
    #[serde(default, deserialize_with = "deser_string")]
    pub id: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub group: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub name: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub adapter: String,
    /// IP 列表。**兼容 C# 历史文件**：`"ips": "192.168.1.1;10.0.0.1"` 也认。
    #[serde(default, deserialize_with = "deser_ip_list")]
    pub ips: Vec<String>,
    /// 与 ips 一一对应的独立掩码（回滚/撤销还原"多 IP 不同掩码"用）。
    /// 正常配置只有一个掩码框，此字段为空 → 退回统一的 `mask`；仅在快照构造时填充，向后兼容。
    #[serde(default, deserialize_with = "deser_ip_list")]
    pub masks: Vec<String>,
    #[serde(default, deserialize_with = "deser_string")]
    pub mask: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub gateway: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub dns1: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub dns2: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub note: String,
    #[serde(default, deserialize_with = "deser_string")]
    pub lastUsed: String,
    #[serde(default, deserialize_with = "deser_bool")]
    pub dhcp: bool,
}

impl Profile {
    /// 宽松解析**单个** profile（D1）
    ///
    /// 只有"根本不是对象"（null / 数字 / 数组 / 字符串…）才返回 None
    /// ——与 C# 的 `item as Dictionary<string,object>` 判据一致（不是字典就跳过）；
    /// 对象内部的字段类型不符一律按各自的宽松规则退化，**绝不牵连整份文件**。
    pub fn from_json_value(v: &Value) -> Option<Profile> {
        if !v.is_object() {
            return None;
        }
        serde_json::from_value::<Profile>(v.clone()).ok()
    }

    pub fn new_id() -> String {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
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

    /// 主 IP（列表第一项）。编辑区"IP 地址"框只放这一个。
    pub fn main_ip(&self) -> String {
        self.first_ip()
    }

    /// 主掩码：逐条掩码的第一条优先，否则退回统一 `mask`。
    pub fn main_mask(&self) -> String {
        self.masks.first().filter(|m| !m.trim().is_empty()).cloned().unwrap_or_else(|| self.mask.clone())
    }

    /// 额外 IP（第二项起）——"多 IP"列表里显示的那些。
    /// 每个额外 IP 必须有自己的掩码；缺失时用主掩码兜底，保证一一对应。
    pub fn extra_ips(&self) -> Vec<(String, String)> {
        self.ips
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, ip)| {
                let m =
                    self.masks.get(i).filter(|m| !m.trim().is_empty()).cloned().unwrap_or_else(|| self.mask.clone());
                (ip.clone(), m)
            })
            .collect()
    }

    /// 掩码列文本（CSV 导出用）。
    ///
    /// 多 IP 且各自掩码不同 → 用 `;` 串起来与 IP 一一对应；
    /// 只有一个掩码 → 就显示那一个，不带分号，避免出现孤零零的 `;`。
    pub fn mask_text(&self) -> String {
        if self.masks.len() > 1 && self.masks.len() == self.ips.len() {
            self.masks.join(";")
        } else {
            self.mask.clone()
        }
    }

    /// 由「主 IP/主掩码 + 额外 IP 列表」重建 `ips` / `masks` / `mask`。
    ///
    /// 额外 IP 里的空行直接丢掉——用户双击加了一行没填就保存，不该往 netsh 塞空 IP。
    pub fn set_ip_plan(&mut self, main_ip: &str, main_mask: &str, extras: &[(String, String)]) {
        let mut ips = Vec::new();
        let mut masks = Vec::new();
        let main_ip = main_ip.trim();
        let main_mask = main_mask.trim();
        if !main_ip.is_empty() {
            ips.push(main_ip.to_string());
            masks.push(main_mask.to_string());
        }
        for (ip, m) in extras {
            let ip = ip.trim();
            if ip.is_empty() {
                continue;
            }
            ips.push(ip.to_string());
            masks.push(if m.trim().is_empty() { main_mask.to_string() } else { m.trim().to_string() });
        }
        self.ips = ips;
        self.masks = masks;
        self.mask = main_mask.to_string();
    }
}

/// 把 `;` / `；` 分隔的文本拆成去空白的非空列表（CSV 导入、备忘共用）
pub fn split_list(text: &str) -> Vec<String> {
    text.split([';', '；']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct StoreData {
    /// 文件格式版本（**恒为 1**，与 C# 版 `Store.ToDict()` 一致）
    ///
    /// 旧版 Rust 一直写 0、C# 写 1 —— 同一份文件格式两套版本号语义，纯属噪声。
    /// 现在统一为 1；真正的 schema 演进走 `schema_version`。
    #[serde(default, deserialize_with = "deser_i64")]
    pub version: i64,
    /// Rust 侧 schema 版本（D2）：C# 版忽略未知键 → 互导安全
    #[serde(default, deserialize_with = "deser_u32")]
    pub schema_version: u32,
    #[serde(default, deserialize_with = "deser_string")]
    pub lastAdapter: String,
    #[serde(default, deserialize_with = "deser_bool")]
    pub startMinimized: bool,
    /// 设置节：Rust 版原样透传（含 hiddenNics 等），保证与 C# 版互导兼容
    #[serde(default, deserialize_with = "deser_settings")]
    pub settings: BTreeMap<String, Value>,
    /// 配置条目。**单个元素解析失败只跳过该元素**，不牵连整份文件（D1）。
    #[serde(default, deserialize_with = "deser_profiles")]
    pub profiles: Vec<Profile>,
    /// 分组显示顺序（树里拖动排序后保存）。缺省=按首次出现顺序。
    /// 存在 settings 之外是为了让 Rust 版能独立维护；C# 版读到会忽略该键。
    /// 另有一份**影子键** `settings.rust.groupOrder`（见 [`SHADOW_GROUP_ORDER_KEY`]）。
    #[serde(default, deserialize_with = "deser_string_list")]
    pub groupOrder: Vec<String>,
}

impl Default for StoreData {
    fn default() -> Self {
        StoreData {
            version: FILE_FORMAT_VERSION,
            schema_version: SCHEMA_VERSION,
            lastAdapter: String::new(),
            // 与旧 Rust 行为保持一致（首次运行仍显示主窗，靠 profiles 非空判断）
            startMinimized: false,
            settings: BTreeMap::new(),
            profiles: Vec::new(),
            groupOrder: Vec::new(),
        }
    }
}

// ---------- 载入后处理：影子键恢复 → C# 三代迁移 → schema 迁移 → 版本归一 ----------

/// 读入后的统一后处理（**幂等**，可重复执行）
///
/// 顺序很重要：
/// 1. **影子键恢复 groupOrder**（D7）——必须在读 groupOrder 之前；
/// 2. **C# 三代 settings 迁移**（D3）——必须在任何读写 settings 之前
///    （`content_of()` / `hidden_nics()` / `ContentCfg::load()` 都读 settings）；
/// 3. **Rust schema 迁移**（D2）——加法式；
/// 4. **版本号归一**——`version = 1`（与 C# 一致）、`schema_version = 当前`。
fn post_process_loaded(data: &mut StoreData) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    if restore_group_order_from_shadow(data) {
        notes.push("分组显示顺序已从影子键（settings.rust.groupOrder）恢复".to_string());
    }
    notes.extend(migrate_cs_settings(&mut data.settings));
    notes.extend(migrate_schema(data));
    data.version = FILE_FORMAT_VERSION;
    notes
}

/// 影子键恢复（D7）
///
/// 顶层 `groupOrder` 丢失、但 `settings.rust.groupOrder` 还在 → 用影子键恢复。
/// **读取优先级：影子键优先**（影子键是 Rust 自己写的规范化副本）。
fn restore_group_order_from_shadow(data: &mut StoreData) -> bool {
    let shadow = data.settings.get(SHADOW_GROUP_ORDER_KEY).map(json_as_string_list).unwrap_or_default();
    if shadow.is_empty() {
        return false;
    }
    data.groupOrder = shadow;
    true
}

/// C# 版 `TraySettings.FromDict` 的**三代迁移**（Rust 侧逐条移植，D3）
///
/// 来源：`老版本/src/Profile.cs:253-345`
///
/// | 代 | 触发条件 | 迁移动作 |
/// |---|---|---|
/// | 1 | `contentFmt < 3` | 动作内容编号重映射：旧 0=详情/1=快速切换/2=入口 → 新 0=切换/1=详情/2=入口 |
/// | 2 | 无全局 `hiddenNics` | 从 `hover./left./right.hiddenNics` 合并迁移到全局 `hiddenNics` |
/// | 3 | 无 `hover.showIp` | 从**无前缀旧式键**（`showIp`/`hoverIpOnly`/`leftShowMain`…）迁移 |
///
/// 特性：
/// - **幂等**：三个判据都是"键是否存在"，迁一次后判据失效 → 重复执行不会二次搬动；
/// - **加法式**：只往 settings 里补键/改值，**从不删键**（老键保留，C# 版照样认）。
fn migrate_cs_settings(settings: &mut BTreeMap<String, Value>) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();

    // 当前值（默认值与 C# 的字段初始值一致：Hover=1 / Left=2 / Right=0）
    let fmt = settings.get("contentFmt").and_then(json_as_num_i64).unwrap_or(0);
    let mut hover_content = settings.get("hoverContent").map(|v| json_as_i64(v, 1)).unwrap_or(1);
    let mut left_content = settings.get("leftContent").map(|v| json_as_i64(v, 2)).unwrap_or(2);
    let mut right_content = settings.get("rightContent").map(|v| json_as_i64(v, 0)).unwrap_or(0);

    // ---- 第 2 代：全局 hiddenNics（没有才从各动作前缀合并）----
    if !settings.contains_key("hiddenNics") {
        let mut merged: Vec<String> = Vec::new();
        for k in ["hover.hiddenNics", "left.hiddenNics", "right.hiddenNics"] {
            if let Some(v) = settings.get(k) {
                for n in json_as_string_list(v) {
                    if !merged.contains(&n) {
                        merged.push(n);
                    }
                }
            }
        }
        if !merged.is_empty() {
            settings.insert("hiddenNics".into(), serde_json::json!(merged.clone()));
            notes.push(format!(
                "配置已从旧格式迁移：hiddenNics（合并自 hover./left./right. 前缀）共 {} 项",
                merged.len()
            ));
        }
    }

    // ---- 第 1 代 + 第 3 代：仅 `contentFmt < 3` 才需要 ----
    if fmt < 3 {
        // 第 1 代：动作内容编号重映射（**逐条照抄 C# 语义**）
        if fmt == 0 && settings.contains_key("hoverContent") {
            // 旧：0=详情 1=快速切换 2=快捷入口 → 中间码 1=详情 2=快速切换 3=快捷入口
            hover_content = match hover_content {
                1 => 2,
                2 => 3,
                _ => 1,
            };
        } else if fmt == 0 {
            // 最老版：hoverMode（0=详情 1=快速切换）→ 统一后 1=详情 / 0=切换
            if let Some(m) = settings.get("hoverMode").and_then(json_as_num_i64) {
                hover_content = if m == 1 { 0 } else { 1 };
            }
        }
        if fmt == 0 && settings.contains_key("leftContent") && left_content == 0 {
            // 旧：0=快捷入口 1=详情 2=快速切换
            //
            // 【与 C# 版逐字一致】C# 这里把 0 映成 2，而末尾"快速切换已删除"的重映射
            // 又会把 2 改成 0 —— 所以 C# 的**实际效果**是"旧左键=快捷入口 → 新=配置切换"。
            // 这看着像 C# 的历史瑕疵，但**本移植刻意照抄**，保证两版显示结果一致；
            // 否则同一份文件在 C# 与 Rust 里会显示不同的左键内容，迁移体验更差。
            left_content = 2;
        }

        // 上一版"配置切换"专属设置（仅右键有）→ 迁到 right 自己的设置里
        // （C# 是 FromDict 先读 right.*、再用旧键**覆盖** → 旧键优先，这里保持一致）
        for (legacy, prefixed) in [
            ("rightGrouped", "right.swGrouped"),
            ("rightMaxRows", "right.swMaxRows"),
            ("rightRowsPerGroup", "right.swRowsPerGroup"),
            ("rightShowExit", "right.swShowExit"),
        ] {
            if let Some(v) = settings.get(legacy).cloned() {
                settings.insert(prefixed.into(), v);
            }
        }

        // 第 3 代：更早版本（**无前缀键**）的一次性迁移（仅当 `hover.showIp` 不存在时）
        if !settings.contains_key("hover.showIp") {
            for (legacy, prefixed) in [
                ("showIp", "hover.showIp"),
                ("showMask", "hover.showMask"),
                ("showGw", "hover.showGw"),
                ("showDns", "hover.showDns"),
                ("showMac", "hover.showMac"),
                ("showDown", "hover.showDown"),
            ] {
                if let Some(v) = settings.get(legacy).cloned() {
                    settings.insert(prefixed.into(), v);
                }
            }
            // hoverIpOnly=true → 只显示 IP（其余字段全关）
            if settings.get("hoverIpOnly").map(|v| json_as_bool(v, false)) == Some(true) {
                for k in ["hover.showMask", "hover.showGw", "hover.showDns", "hover.showMac", "hover.showDown"] {
                    settings.insert(k.into(), Value::Bool(false));
                }
            }
            for (legacy, prefixed) in [
                ("leftShowMain", "left.menuMain"),
                ("leftShowTools", "left.menuTools"),
                ("leftShowWin", "left.menuWin"),
                ("leftShowStatus", "left.menuStatus"),
                ("leftShowExit", "left.menuExit"),
            ] {
                if let Some(v) = settings.get(legacy).cloned() {
                    settings.insert(prefixed.into(), v);
                }
            }
            notes.push("配置已从旧格式迁移：无前缀旧式键（showIp / hoverIpOnly / leftShow*）已并入新键".to_string());
        }

        // "快速切换"内容已删除：统一-4 编码里的 2(快速切换)→0(配置切换)，3(入口)→2(入口)
        hover_content = remap_content_code(hover_content);
        left_content = remap_content_code(left_content);
        right_content = remap_content_code(right_content);
        notes.push(format!(
            "配置已从 v1 格式迁移到 v3（动作内容编号已重映射：悬停={} 左键={} 右键={}）",
            hover_content, left_content, right_content
        ));
    }

    // 写回（加法式：补键/改值，绝不删键）
    settings.insert("hoverContent".into(), Value::from(hover_content));
    settings.insert("leftContent".into(), Value::from(left_content));
    settings.insert("rightContent".into(), Value::from(right_content));
    settings.insert("contentFmt".into(), Value::from(3i64));
    notes
}

/// "快速切换"已删除：2(快速切换)→0(配置切换)、3(入口)→2(入口)（C# 版原样）
fn remap_content_code(v: i64) -> i64 {
    if v == 2 {
        0
    } else if v == 3 {
        2
    } else {
        v
    }
}

/// Rust 侧 schema 迁移框架（D2）
///
/// - **加法式**：只补默认值、只映射老键名，**绝不删字段**；
/// - 高于当前版本的文件**原样保留版本号、不做降级改写**（不把未来版本改坏）。
fn migrate_schema(data: &mut StoreData) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    if data.schema_version > SCHEMA_VERSION {
        notes.push(format!(
            "配置文件 schema 版本为 {}，高于本程序支持的 {}，已按原样读取（未做降级改写）",
            data.schema_version, SCHEMA_VERSION
        ));
        return notes;
    }
    let mut v = data.schema_version;
    while v < SCHEMA_VERSION {
        match v {
            0 => {
                // v0 → v1：引入 Rust 侧的规范化约定
                //   - 顶层 groupOrder 的影子键（settings.rust.groupOrder）补进 settings
                //   - 内容编号格式标记由 migrate_cs_settings 统一为 C# 的 contentFmt=3
                if !data.groupOrder.is_empty() {
                    data.settings
                        .insert(SHADOW_GROUP_ORDER_KEY.to_string(), serde_json::json!(data.groupOrder.clone()));
                }
                notes.push("配置已从 schema v0 迁移到 v1（补齐分组顺序影子键与内容编号格式标记）".to_string());
            }
            _ => {
                notes.push(format!("配置文件 schema 版本 {} 未知，已按原样读取", v));
                data.schema_version = v;
                return notes;
            }
        }
        v += 1;
    }
    data.schema_version = SCHEMA_VERSION;
    notes
}

/// 写盘/导出前的规范化（**加法式**：只补不删）
///
/// 1. `version` 归一为 1（与 C# 版一致，不再出现"Rust 写 0 / C# 写 1"）；
/// 2. `schema_version` 归一为当前值；
/// 3. `groupOrder` **双写**：顶层（Rust 读）+ `settings.rust.groupOrder`（影子键）；
/// 4. `settings` 补上 C# 规范键（`contentFmt=3` 与三个动作内容编号），
///    保证 C# 版读到的永远是 v3 格式。
///
/// 【D7 取舍说明】影子键**救不回"C# 保存"本身**：C# 的 `TraySettings.ToDict()` 是
/// **重建字典**，`settings` 节点里任何 Rust 独有键都会跟着一起丢。
/// 双写的真实收益是——顶层 `groupOrder` 与影子键**任一存活**即可恢复分组顺序，
/// 覆盖"顶层键被单独弄丢（手改 / 第三方工具 / 未来 C# 改为保留未知键）"的场景。
fn normalize_for_write(data: &mut StoreData) {
    data.version = FILE_FORMAT_VERSION;
    // 高版本文件读入时 migrate_schema 明确保留其版本号（承诺"不降级改写"）。
    // 写盘也不能把它压回当前版本——否则任何一次保存都静默降级，未来版本特有的
    // 字段/语义会被谎报成 v1，后续迁移无从识别来源。
    if data.schema_version <= SCHEMA_VERSION {
        data.schema_version = SCHEMA_VERSION;
    }
    // groupOrder 双写（影子键放在 settings 节点内的 Rust 独有命名空间下）
    data.settings.insert(SHADOW_GROUP_ORDER_KEY.to_string(), serde_json::json!(data.groupOrder.clone()));
    // C# 规范键（幂等：迁过的文件 fmt 已是 3，这里只是把同样的值写回去）
    migrate_cs_settings(&mut data.settings);
}

/// 导出用的 JSON 文本（与写盘同一套规范化：version=1、schema_version=当前、groupOrder 双写）
pub fn store_data_json(data: &StoreData) -> Result<String, String> {
    let mut d = data.clone();
    normalize_for_write(&mut d);
    serde_json::to_string(&d).map_err(|e| e.to_string())
}

/// 配置内容校验：IP/网关/DNS 必须是合法 IPv4，静态掩码必须是合法掩码
///
/// 原先私有在 settings.rs，导入 JSON / 导入 CSV / UI 三处都要用 → 提到数据层复用。
pub fn profile_content_valid(p: &Profile) -> bool {
    for ip in &p.ips {
        if crate::tools::parse_ipv4(ip).is_none() {
            return false;
        }
    }
    if !p.dhcp && !p.mask.is_empty() && crate::tools::mask_to_bits(&p.mask).is_none() {
        return false;
    }
    if !p.gateway.is_empty() && crate::tools::parse_ipv4(&p.gateway).is_none() {
        return false;
    }
    for d in [&p.dns1, &p.dns2] {
        for part in d.split([';', '；']) {
            let part = part.trim();
            if !part.is_empty() && crate::tools::parse_ipv4(part).is_none() {
                return false;
            }
        }
    }
    true
}

/// 配置文件加载状态（P0-9）
///
/// 关键：**"读失败"和"文件不存在"必须区分**。
/// - 文件不存在 = 首次运行，正常状态，不打扰用户；
/// - 文件在但读不了 = 事故（被占用/权限不足/路径错），必须弹窗并**拒绝写入**，
///   否则用户看到的空列表 + 随手一存 = 磁盘上的真实配置被覆盖清空。
#[derive(Clone, Debug, PartialEq)]
pub enum LoadState {
    /// 正常读入
    Loaded,
    /// 配置文件不存在（首次运行）——正常状态，不弹窗
    Missing,
    /// 文件在，但读取失败——已拒绝写入，避免覆盖原始数据
    Unreadable {
        /// 失败原因（Windows 错误信息）
        reason: String,
    },
    /// 文件在，但内容解析失败——已改名留证，已拒绝写入
    Corrupt {
        /// 留证文件路径（原文件改名而来）
        backup: PathBuf,
    },
}

impl LoadState {
    /// 是否处于"禁止写盘"的保护状态
    #[allow(dead_code)]
    pub fn is_write_protected(&self) -> bool {
        matches!(self, LoadState::Unreadable { .. } | LoadState::Corrupt { .. })
    }
}

pub struct Store {
    pub data_file: PathBuf,
    pub data: StoreData,
    /// 本次启动的加载状态（决定 `save()` 是否允许写盘）
    pub state: LoadState,
    /// 启动提示（如"已从临时文件恢复"）。启动时弹一次；None = 不提示
    pub notice: Option<String>,
}

impl Store {
    /// exe 同目录 profiles.json 优先，不可写则回退 %APPDATA%\NetProfiles
    /// `NP_CONFIG_FILE` 仅供隔离测试覆盖路径，正常运行不设置。
    pub fn resolve_data_file() -> PathBuf {
        if let Some(p) = std::env::var_os("NP_CONFIG_FILE") {
            let p = PathBuf::from(p);
            if !p.as_os_str().is_empty() {
                return p;
            }
        }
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

    /// 载入配置（对外唯一入口）：读文件 → 判状态 → 必要时做校验式恢复 → 弹窗提示
    pub fn load() -> Store {
        let file = Self::resolve_data_file();
        let st = Self::load_from(file);
        st.show_startup_message();
        st
    }

    /// 只做载入逻辑、**不弹窗**（单元测试 / 无 UI 场景用）。
    ///
    /// 返回的 `state` 决定后续能否写盘（见 `save`）：
    /// - `Loaded` / `Missing`：正常，可写
    /// - `Unreadable` / `Corrupt`：事故，**拒绝写入**，防止覆盖磁盘上的原始数据
    pub fn load_from(file: PathBuf) -> Store {
        let mut data = StoreData::default();
        let mut state;
        let mut notice: Option<String> = None;

        match read_file_bytes(&file) {
            ReadOutcome::Missing => {
                // 文件不存在 = 首次运行，正常状态，不弹窗
                state = LoadState::Missing;
            }
            ReadOutcome::Unreadable(reason) => {
                // P0-9：文件在但读不了（被占用/权限不足/路径错）= 事故，不是"没有配置"。
                // 绝不能当成空配置：否则界面显示空列表 + 用户随手一存 = 真实配置被覆盖清空。
                state = LoadState::Unreadable { reason };
            }
            ReadOutcome::Bytes(bytes) => match parse_store_data(&bytes) {
                Ok(mut v) => {
                    // 读入后统一后处理：影子键恢复 → C# 三代迁移 → schema 迁移 → 版本归一
                    for n in post_process_loaded(&mut v) {
                        log_to_file(&file, &n);
                    }
                    data = v;
                    state = LoadState::Loaded;
                }
                Err(e) => {
                    // 解析失败 = 文件损坏：改名留证 + 明确警告 + 拒绝写入。
                    // 绝不能当空数据吞掉——否则界面照常显示空列表，
                    // 用户下一次保存就把原文件覆盖，全部配置永久丢失。
                    let backup = quarantine_corrupt(&file);
                    log_to_file(&file, &format!("配置文件解析失败：{}；留证文件：{}", e, backup.display()));
                    state = LoadState::Corrupt { backup };
                }
            },
        }

        // 校验式恢复（P0-3b）：只有"主文件缺失/损坏"且"tmp 能完整解析且 profiles 非空"才恢复。
        // 绝对不把未校验的 tmp 内容写回主文件——否则半截 tmp 会变成
        // "每次启动都进损坏链"的触发器，比不恢复更糟。
        if matches!(&state, LoadState::Missing | LoadState::Corrupt { .. }) {
            match recover_from_tmp(&file) {
                RecoverOutcome::None => {}
                RecoverOutcome::Restored { data: mut d, from, backup } => {
                    // 恢复出来的内容同样要走一遍后处理（旧 tmp 里可能是老格式）
                    for n in post_process_loaded(&mut d) {
                        log_to_file(&file, &n);
                    }
                    data = d;
                    state = LoadState::Loaded;
                    let mut msg = format!(
                        "上次配置未保存完整，已从临时文件恢复。\r\n\r\n恢复来源：\r\n{}\r\n\r\n恢复条数：{} 条",
                        from.display(),
                        data.profiles.len()
                    );
                    if let Some(b) = backup {
                        msg.push_str(&format!("\r\n\r\n原文件已备份为：\r\n{}", b.display()));
                    }
                    notice = Some(msg);
                }
                RecoverOutcome::Failed(msg) => {
                    notice = Some(msg);
                }
            }
        }

        let st = Store { data_file: file, data, state, notice };
        st.log_load_state();
        st
    }

    /// 启动提示文案：(正文, 标题)。None = 不弹窗（正常载入 / 首次运行）。
    pub fn startup_message(&self) -> Option<(String, String)> {
        let base = match &self.state {
            LoadState::Loaded | LoadState::Missing => None,
            LoadState::Unreadable { reason } => Some((
                format!(
                    "无法读取配置文件（{}）。\r\n\r\n文件路径：\r\n{}\r\n\r\n为避免覆盖磁盘上的原始数据，本次启动已拒绝写入任何配置。\r\n\r\n请先确认：文件是否被其他程序占用（同步盘/网盘/杀毒软件）、目录权限是否足够、路径是否正确；处理后重新启动程序再修改。",
                    reason,
                    self.data_file.display()
                ),
                "配置读取失败".to_string(),
            )),
            LoadState::Corrupt { backup } => {
                // P1-12b：必须给出**留证文件的真实绝对路径**，不能再指向不存在的 ".bak"
                let kept = if backup.exists() {
                    format!("原文件已保留为：\r\n{}\r\n\r\n", backup.display())
                } else {
                    format!(
                        "原文件未能改名留证（文件可能正被占用），请手动复制一份留底：\r\n{}\r\n\r\n",
                        backup.display()
                    )
                };
                Some((
                    format!(
                        "配置文件已损坏（内容无法解析）。\r\n\r\n{}文件路径：\r\n{}\r\n\r\n为避免覆盖原始数据，本次启动已拒绝写入任何配置。\r\n\r\n请用上面列出的留证文件，或同目录的 profiles.json.bak-* 备份恢复后重新启动程序；也可在主界面用【导入配置】恢复。",
                        kept,
                        self.data_file.display()
                    ),
                    "配置文件损坏".to_string(),
                ))
            }
        };
        match (base, &self.notice) {
            (Some((t, title)), Some(n)) => Some((format!("{}\r\n\r\n{}", t, n), title)),
            (Some(x), None) => Some(x),
            (None, Some(n)) => Some((n.clone(), "配置提示".to_string())),
            (None, None) => None,
        }
    }

    fn show_startup_message(&self) {
        if let Some((text, title)) = self.startup_message() {
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION};
                let icon = if matches!(&self.state, LoadState::Loaded) { MB_ICONINFORMATION } else { MB_ICONERROR };
                MessageBoxW(
                    std::ptr::null_mut(),
                    crate::util::w(&text).as_ptr(),
                    crate::util::w(&title).as_ptr(),
                    icon,
                );
            }
        }
    }

    /// 把本次加载结果写进日志（便于事后排查"配置去哪了"）
    fn log_load_state(&self) {
        let s = match &self.state {
            LoadState::Loaded => "Loaded".to_string(),
            LoadState::Missing => "Missing".to_string(),
            LoadState::Unreadable { reason } => format!("Unreadable({})", reason),
            LoadState::Corrupt { backup } => format!("Corrupt(留证={})", backup.display()),
        };
        log_to_file(
            &self.data_file,
            &format!("加载配置：路径={} 状态={} 条数={}", self.data_file.display(), s, self.data.profiles.len()),
        );
    }

    /// 当前是否处于"禁止写盘"的保护状态（UI 可据此禁用保存按钮）
    #[allow(dead_code)]
    pub fn write_protected(&self) -> bool {
        self.state.is_write_protected()
    }

    /// 配置文件实际位置提示（给设置/关于窗口显示用，避免"配置静默改址"用户无感）
    #[allow(dead_code)]
    pub fn location_hint(&self) -> String {
        let p = self.data_file.display().to_string();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("profiles.json") == self.data_file {
                    return format!("配置文件位置：{}（程序目录）", p);
                }
            }
        }
        format!("配置文件位置：{}\r\n注意：不在程序目录（程序目录不可写），配置文件保存在这里。", p)
    }

    /// 保存配置。写盘前有两道防线：
    /// ① 状态防线：`Unreadable` / `Corrupt` 一律拒绝写入（防止把磁盘上的真实配置覆盖成空/错内容）
    /// ② 空覆盖防线：内存 0 条但磁盘上有配置时拒绝写入（兜底挡住"读失败被当空数据"的同类路径）
    pub fn save(&self) -> Result<(), String> {
        self.save_inner(true)
    }

    /// 强制保存：跳过防线②（用户确认"就是要清空全部配置"时用）。防线①始终生效。
    pub fn save_force(&self) -> Result<(), String> {
        self.save_inner(false)
    }

    /// 显式导入配置时解除写保护。
    ///
    /// 启动若判定文件损坏/不可读，`state` 会一直处于写保护，`save()` 恒定拒绝——
    /// 但启动弹窗又明确引导用户"用【导入配置】恢复"。用户照做后导入只落在内存、
    /// 写盘被拒、重启又回到损坏状态，恢复路径实际走不通。
    /// 导入是用户明确要用可信数据替换磁盘内容的动作（JSON 导入前已备份），
    /// 因此这里把状态恢复为 Loaded，让随后的 `save()` 正常落盘。
    pub fn unlock_for_import(&mut self) {
        if self.state.is_write_protected() {
            self.state = LoadState::Loaded;
            self.notice = None;
        }
    }

    fn save_inner(&self, guard_empty: bool) -> Result<(), String> {
        if let Err(e) = self.check_writable() {
            log_to_file(&self.data_file, &format!("拒绝写入：{}", e));
            return Err(e);
        }
        if guard_empty {
            if let Err(e) = self.check_no_empty_overwrite() {
                log_to_file(&self.data_file, &format!("拒绝写入：{}", e));
                return Err(e);
            }
        }
        // 与灵动岛线程 / 网卡绑定共享写锁，写盘前合并磁盘上最新的嵌入式子键
        let _g = notchi_app::config_doc::lock();
        let out = self.encode_merged()?;
        atomic_write(&self.data_file, &out)
    }

    /// 规范化主配置后，把磁盘上最新的 `settings.rust.*`（网卡绑定、灵动岛设置）
    /// 合并进来，避免内存里的旧 settings 覆盖其他线程刚保存的内容。
    fn encode_merged(&self) -> Result<Vec<u8>, String> {
        let out = encode_store_data(&self.data)?;
        let text = String::from_utf8_lossy(&out);
        let mut doc: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("规范化配置失败：{e}"))?;
        notchi_app::config_doc::merge_embedded_into(&mut doc);
        let json = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(json.len() + 3);
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        out.extend_from_slice(json.as_bytes());
        Ok(out)
    }

    /// 防线①：状态保护
    fn check_writable(&self) -> Result<(), String> {
        match &self.state {
            LoadState::Unreadable { reason } => Err(format!(
                "读取配置失败（{}），为避免覆盖磁盘上的原始数据，本次已拒绝写入。\r\n\r\n文件路径：\r\n{}\r\n\r\n请先确认文件是否被占用、目录权限是否足够，处理后重启程序再保存。",
                reason,
                self.data_file.display()
            )),
            LoadState::Corrupt { backup } => Err(format!(
                "配置文件已损坏，为避免覆盖原始数据，本次已拒绝写入。\r\n\r\n留证文件：\r\n{}\r\n\r\n原文件路径：\r\n{}\r\n\r\n请先从留证文件或 profiles.json.bak-* 备份恢复后重启程序再保存。",
                backup.display(),
                self.data_file.display()
            )),
            _ => Ok(()),
        }
    }

    /// 防线②：内存 0 条 + 磁盘非空 → 拒绝写入（防止空配置覆盖真实配置）
    fn check_no_empty_overwrite(&self) -> Result<(), String> {
        if !self.data.profiles.is_empty() {
            return Ok(());
        }
        let bytes = match fs::read(&self.data_file) {
            Ok(b) => b,
            // 磁盘没有 / 读不了 → 无从比对，不拦（真正的保护由防线①负责）
            Err(_) => return Ok(()),
        };
        let d = match parse_store_data(&bytes) {
            Ok(d) => d,
            Err(_) => return Ok(()),
        };
        if d.profiles.is_empty() {
            return Ok(());
        }
        Err(format!(
            "内存中的配置条数为 0，但磁盘上的配置文件里仍有 {} 条配置，已拒绝写入（防止空配置覆盖真实配置）。\r\n\r\n文件路径：\r\n{}\r\n\r\n若确实要清空全部配置，请确认后使用「强制保存」。",
            d.profiles.len(),
            self.data_file.display()
        ))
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

// ---------- 原子写 / 备份名 / 时间戳（公共 helper：主配置、快照、备份三处共用） ----------

/// 原子写：临时文件（名带 PID）→ 可写句柄 write_all + sync_all（真落盘）→ rename 覆盖目标。
///
/// - **tmp 名带 PID**：多实例互不踩；下次启动也不会把别人的活跃 tmp 当成孤儿。
/// - **sync_all 必须用可写句柄**：只读句柄在 Windows 上返回 ERROR_ACCESS_DENIED，
///   刷盘是假的（rename 的原子性成立，但"防断电"那半是失效的）。
/// - 任何失败都会删掉临时文件，不留半截残留。
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = parent_dir(path);
    let stem = file_stem(path);
    let tmp = dir.join(format!("{}.tmp-{}", stem, std::process::id()));
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("写入临时文件失败（{}）：{}", tmp.display(), e))?;
        if let Err(e) = f.write_all(bytes) {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(format!("写入临时文件失败（{}）：{}", tmp.display(), e));
        }
        if let Err(e) = f.sync_all() {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(format!("刷盘失败（{}）：{}", tmp.display(), e));
        }
        // 句柄在 rename 前必须释放（Windows 上开着句柄无法 rename）
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("替换目标文件失败（{}）：{}", path.display(), e)
    })
}

/// 备份文件时间戳：**秒级** `yyyyMMdd-HHmmss`
///
/// 与 C# 版 `老版本/src/AppCore.cs` 的 `DateTime.Now.ToString("yyyyMMdd-HHmmss")` 完全一致，
/// 两版备份可以放在一起按时间排序轮转。
///
/// 注意：**不要**用 `ui_main::now_full()`（那是 `yyyy-MM-dd HH:mm`，分钟精度，
/// 同分钟两次导入会互相覆盖；且它用于 `Profile.lastUsed` 显示，必须与 C# 保持一致，不能改）。
pub fn backup_timestamp() -> String {
    let (y, mo, d, h, mi, s) = civil_from_epoch(unix_secs());
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y, mo, d, h, mi, s)
}

/// 备份文件路径：`{stem}.bak-{yyyyMMdd-HHmmss}`（同秒冲突自动追加 -1 / -2 …）
///
/// 用法：`let bak = store::backup_file_path(&store().data_file);`
pub fn backup_file_path(src: &Path) -> PathBuf {
    let dir = parent_dir(src);
    let base = format!("{}.bak-{}", file_stem(src), backup_timestamp());
    let mut p = dir.join(&base);
    let mut n = 1u32;
    while p.exists() {
        p = dir.join(format!("{}-{}", base, n));
        n += 1;
    }
    p
}

/// 序列化为**带 UTF-8 BOM** 的字节（C# 版依赖 BOM 读取，勿改）
///
/// 写盘前先走 [`normalize_for_write`]：version=1、schema_version=当前、groupOrder 双写、
/// settings 补齐 C# 规范键。**写出的仍然是标准 JSON**（D1 的放宽只作用于读）。
pub fn encode_store_data(data: &StoreData) -> Result<Vec<u8>, String> {
    let mut d = data.clone();
    normalize_for_write(&mut d);
    let json = serde_json::to_string_pretty(&d).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(json.len() + 3);
    out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    out.extend_from_slice(json.as_bytes());
    Ok(out)
}

fn parent_dir(path: &Path) -> PathBuf {
    path.parent().filter(|d| !d.as_os_str().is_empty()).map(|d| d.to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}

fn file_stem(path: &Path) -> String {
    path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "profiles.json".to_string())
}

fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// UTC 秒 → 东八区 (年, 月, 日, 时, 分, 秒)（Howard Hinnant civil_from_days）
fn civil_from_epoch(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let t = secs + 8 * 3600;
    let days = (t / 86400) as i64;
    let rem = (t % 86400) as u32;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn log_stamp() -> String {
    let (y, mo, d, h, mi, s) = civil_from_epoch(unix_secs());
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, mo, d, h, mi, s)
}

/// 追加 `NetProfiles-data.log`（尽力而为，失败不打扰用户）。
/// 正式运行时统一写 exe 同目录的 `logs\`；单测用临时目录时仍写配置旁。
fn log_to_file(data_file: &Path, msg: &str) {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()));
    let p = match exe_dir {
        Some(d) if parent_dir(data_file) == d => crate::util::log_file("NetProfiles-data.log"),
        _ => parent_dir(data_file).join("NetProfiles-data.log"),
    };
    // 超过 512KB 就重开一份，避免日志无限增长
    if let Ok(md) = fs::metadata(&p) {
        if md.len() > 512 * 1024 {
            let _ = fs::remove_file(&p);
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "[{}] {}", log_stamp(), msg);
    }
}

// ---------- 载入内部实现 ----------

enum ReadOutcome {
    Missing,
    Unreadable(String),
    Bytes(Vec<u8>),
}

fn read_file_bytes(path: &Path) -> ReadOutcome {
    match fs::read(path) {
        Ok(b) => ReadOutcome::Bytes(b),
        // 文件不存在 = 首次运行，正常状态
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ReadOutcome::Missing,
        // 其余一律"读失败"：被占用 / 权限不足 / 路径错 / 目标是目录……
        Err(e) => ReadOutcome::Unreadable(format!("{}", e)),
    }
}

/// 解析 profiles.json（C# 版可能带 UTF-8 BOM）
fn parse_store_data(bytes: &[u8]) -> Result<StoreData, String> {
    let body = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { &bytes[3..] } else { bytes };
    serde_json::from_slice::<StoreData>(body).map_err(|e| e.to_string())
}

/// 损坏文件改名留证：`profiles.json` → `profiles.json.corrupt-<ts>`
///
/// 同一秒内可能需要留证多次（连续两次损坏/恢复），Windows 下 `rename` 不会覆盖
/// 已存在的目标。逐个尝试带序号的后缀，确保原损坏文件一定被挪走，而不是静默留在原地
/// 继续被当成"当前配置"。
fn quarantine_corrupt(file: &Path) -> PathBuf {
    let ts = unix_secs();
    let mut bak = file.with_extension(format!("json.corrupt-{}", ts));
    for n in 1..1000u32 {
        if !bak.exists() {
            break;
        }
        bak = file.with_extension(format!("json.corrupt-{}-{}", ts, n));
    }
    let _ = fs::rename(file, &bak);
    bak
}

/// 半截 tmp 改名留证：`profiles.json.tmp-<pid>` → `profiles.json.tmp-<pid>-broken-<ts>`
fn quarantine_broken_tmp(p: &Path) -> PathBuf {
    let name =
        p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "profiles.json.tmp".to_string());
    let q = p.with_file_name(format!("{}-broken-{}", name, unix_secs()));
    let _ = fs::rename(p, &q);
    q
}

enum RecoverOutcome {
    None,
    Restored { data: StoreData, from: PathBuf, backup: Option<PathBuf> },
    Failed(String),
}

/// 校验式恢复（P0-3b）
///
/// 规则（**顺序不能反**）：
/// 1. tmp 必须能**完整解析**且 `profiles` 非空 → 才是恢复候选；
/// 2. 不能解析 → **绝不恢复**，改名留证为 `*.tmp-<pid>-broken-<ts>`；
/// 3. 恢复前先备份当前主文件；恢复后明确提示用户。
fn recover_from_tmp(file: &Path) -> RecoverOutcome {
    let dir = parent_dir(file);
    let stem = file_stem(file);
    let mut cands: Vec<(PathBuf, Vec<u8>, StoreData, u64)> = Vec::new();
    let now = unix_secs();

    for p in list_tmp_candidates(&dir, &stem) {
        let mt = fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // 太旧的 tmp 不恢复：用户可能早就把那些配置删了并正常保存过多次，
        // 否则一次久远崩溃残留的 tmp 会在主文件日后损坏时"复活"旧配置。
        // 拿不到 mtime（mt=0）时保守跳过，避免误复活。
        if mt == 0 || now.saturating_sub(mt) > TMP_RECOVER_MAX_AGE_SECS {
            continue;
        }
        let bytes = match fs::read(&p) {
            Ok(b) => b,
            // 读不了（可能正被另一个实例写）→ 跳过，不动它
            Err(_) => continue,
        };
        match parse_store_data(&bytes) {
            Ok(d) if !d.profiles.is_empty() => {
                cands.push((p, bytes, d, mt));
            }
            Ok(_) => {
                // 解析成功但 profiles 为空 → 不是有效恢复候选（用户本来就没有配置），
                // 保持原样，不恢复也不改名
            }
            Err(_) => {
                // 半截 tmp：绝不恢复，改名留证
                let q = quarantine_broken_tmp(&p);
                log_to_file(file, &format!("发现无法解析的临时文件，已留证不恢复：{}", q.display()));
            }
        }
    }

    if cands.is_empty() {
        return RecoverOutcome::None;
    }
    // 最新的优先
    cands.sort_by(|a, b| b.3.cmp(&a.3));

    for (p, bytes, d, _) in cands {
        // 恢复前先备份当前主文件
        let backup = if file.exists() {
            let bp = backup_file_path(file);
            match fs::copy(file, &bp) {
                Ok(_) => Some(bp),
                Err(e) => {
                    log_to_file(file, &format!("恢复前备份失败：{}", e));
                    None
                }
            }
        } else {
            None
        };
        match atomic_write(file, &bytes) {
            Ok(()) => {
                log_to_file(file, &format!("已从临时文件恢复配置：{}", p.display()));
                // 恢复成功后删掉源 tmp：否则它一直留在磁盘上，日后主文件再损坏时
                // 又会被当候选恢复一次，形成"反复复活同一批旧配置"。
                if let Err(e) = fs::remove_file(&p) {
                    log_to_file(file, &format!("恢复后删除临时文件失败（不影响本次恢复）：{}", e));
                }
                return RecoverOutcome::Restored { data: d, from: p, backup };
            }
            Err(e) => {
                log_to_file(file, &format!("从临时文件恢复失败：{}", e));
                return RecoverOutcome::Failed(format!(
                    "从临时文件恢复失败：{}\r\n\r\n临时文件仍保留在：\r\n{}\r\n\r\n为避免覆盖原始数据，本次已拒绝写入。",
                    e,
                    p.display()
                ));
            }
        }
    }
    RecoverOutcome::None
}

/// 列出候选 tmp 文件：`{stem}.tmp-<pid>`（pid 必须是纯数字，排除已留证的 `-broken-` 文件，
/// 也排除本进程自己的 tmp——那是正在进行中的写入，不能碰）
fn list_tmp_candidates(dir: &Path, stem: &str) -> Vec<PathBuf> {
    let prefix = format!("{}.tmp-", stem);
    let me = std::process::id().to_string();
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let name = match p.file_name() {
                Some(n) => n.to_string_lossy().to_string(),
                None => continue,
            };
            let rest = match name.strip_prefix(&prefix) {
                Some(r) => r,
                None => continue,
            };
            if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if rest == me {
                continue; // 本进程正在写的 tmp
            }
            if p.is_file() {
                out.push(p);
            }
        }
    }
    out
}

/// 目录可写性探测
///
/// P1-2：原先用 `create_new` + 固定文件名 `.np_write_test`，
/// **残留探针会让第二次探测必然失败** → 目录被误判为不可写 → 配置静默改存到 %APPDATA%，
/// 用户看到"配置全空"而真实配置被孤立在原目录。
/// 现在探针名带 PID，且用 `create(true).truncate(true)`（同名残留也能覆盖成功）。
fn is_dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".np_write_test-{}", std::process::id()));
    // 防探针被符号链接劫持：同名条目若是链接，先删掉再用普通方式创建
    if let Ok(md) = fs::symlink_metadata(&probe) {
        if md.file_type().is_symlink() {
            let _ = fs::remove_file(&probe);
        }
    }
    let ok = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&probe).is_ok();
    if ok {
        let _ = fs::remove_file(&probe);
    }
    ok
}

// ---------- settings 节的类型化访问（键名与 C# 版完全一致，互导兼容） ----------

impl Store {
    /// 读布尔设置项（**宽松**：字符串 "true"/"1"、数字 1/0 也认；类型不对 → 用默认值）
    pub fn s_bool(&self, key: &str, d: bool) -> bool {
        self.data.settings.get(key).map(|v| json_as_bool(v, d)).unwrap_or(d)
    }
    pub fn s_set_bool(&mut self, key: &str, v: bool) {
        self.data.settings.insert(key.into(), serde_json::json!(v));
    }
    /// 读整数设置项（**宽松**：字符串 "1" 也认；类型不对 → 用默认值）
    pub fn s_int(&self, key: &str, d: i64) -> i64 {
        self.data.settings.get(key).map(|v| json_as_i64(v, d)).unwrap_or(d)
    }
    pub fn s_set_int(&mut self, key: &str, v: i64) {
        self.data.settings.insert(key.into(), serde_json::json!(v));
    }
    /// 读单个字符串设置项（宽松：数字/布尔也转字符串；缺失 → 默认值）
    pub fn s_str(&self, key: &str, d: &str) -> String {
        self.data.settings.get(key).map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Null => d.to_string(),
            other => other.to_string(),
        }).unwrap_or_else(|| d.to_string())
    }
    pub fn s_set_str(&mut self, key: &str, v: &str) {
        self.data.settings.insert(key.into(), serde_json::json!(v));
    }
    /// 读字符串列表设置项（**宽松**：数组元素里的数字/布尔也转成字符串；null 元素跳过）
    pub fn s_str_list(&self, key: &str) -> Vec<String> {
        self.data.settings.get(key).map(json_as_string_list).unwrap_or_default()
    }
    pub fn s_set_str_list(&mut self, key: &str, list: &[String]) {
        self.data.settings.insert(key.into(), serde_json::json!(list));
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
    /// 显示当前连接的 WiFi 名称（SSID）
    pub show_wifi_name: bool,
    /// 显示当前连接的 WiFi 密码（需管理员权限，拿不到时显示提示）
    pub show_wifi_password: bool,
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
            show_ip: true,
            show_mask: true,
            show_gw: true,
            show_dns: true,
            show_mac: true,
            show_down: true,
            show_wifi_name: false,
            show_wifi_password: false,
            sw_grouped: true,
            sw_max: 0,
            sw_per: 0,
            sw_show_exit: true,
            menu_main: true,
            menu_tools: true,
            menu_multiping: true,
            menu_mask: true,
            menu_portscan: true,
            menu_cam: true,
            menu_ipscan: true,
            menu_win: true,
            menu_ncpa: true,
            menu_netsharing: true,
            menu_panel: true,
            menu_devmgr: true,
            menu_status: false,
            menu_about: true,
            menu_exit: true,
        }
    }
}

/// 一个布尔设置项（键名 / 默认值 / 取值 / 赋值）
///
/// 旧版是 `(&str, bool)` + load/save 里各一个大 `match *k`，末尾 `_ => {}` / `_ => continue`
/// —— **主动吞掉漏改**：新增设置项忘了加 match 分支就静默失效、无任何提示（D3）。
/// 现在读写访问器由宏从**字段名**一次性生成：
/// - 键名写错 / 字段不存在 → **编译期报错**；
/// - 新增字段忘了登记 → 由 `bool_keys_cover_all_content_cfg_fields` 测试卡住。
#[derive(Clone, Copy)]
pub struct BoolKey {
    /// JSON 键名（不含前缀，实际键是 `{prefix}.{key}`）
    pub key: &'static str,
    /// 缺省值
    pub default: bool,
    /// 取值
    pub get: fn(&ContentCfg) -> bool,
    /// 赋值
    pub set: fn(&mut ContentCfg, bool),
}

/// 生成布尔设置项表：`key => 字段名 : 默认值`
///
/// 字段名直接写进访问器闭包里 → 字段一旦改名/删除，这里立刻编译不过。
macro_rules! bool_keys {
    ($($key:literal => $field:ident : $def:literal),* $(,)?) => {
        /// 全部布尔设置项（与 C# 版 `ContentSettings` 的布尔字段一一对应）
        pub static BOOL_KEYS: &[BoolKey] = &[
            $(BoolKey {
                key: $key,
                default: $def,
                get: |c: &ContentCfg| c.$field,
                set: |c: &mut ContentCfg, v: bool| c.$field = v,
            }),*
        ];
    };
}

bool_keys! {
    "showIp" => show_ip: true,
    "showMask" => show_mask: true,
    "showGw" => show_gw: true,
    "showDns" => show_dns: true,
    "showMac" => show_mac: true,
    "showDown" => show_down: true,
    "showWifiName" => show_wifi_name: false,
    "showWifiPassword" => show_wifi_password: false,
    "swGrouped" => sw_grouped: true,
    "swShowExit" => sw_show_exit: true,
    "menuMain" => menu_main: true,
    "menuTools" => menu_tools: true,
    "menuMultiPing" => menu_multiping: true,
    "menuMask" => menu_mask: true,
    "menuPortScan" => menu_portscan: true,
    "menuCam" => menu_cam: true,
    "menuIpScan" => menu_ipscan: true,
    "menuWin" => menu_win: true,
    "menuNcpa" => menu_ncpa: true,
    "menuNetSharing" => menu_netsharing: true,
    "menuPanel" => menu_panel: true,
    "menuDevMgr" => menu_devmgr: true,
    "menuStatus" => menu_status: false,
    "menuAbout" => menu_about: true,
    "menuExit" => menu_exit: true,
}

impl ContentCfg {
    pub fn load(st: &Store, prefix: &str) -> ContentCfg {
        let mut c = ContentCfg::default();
        for bk in BOOL_KEYS.iter() {
            let v = st.s_bool(&format!("{}.{}", prefix, bk.key), bk.default);
            (bk.set)(&mut c, v);
        }
        c.sw_max = st.s_int(&format!("{}.swMaxRows", prefix), 0);
        c.sw_per = st.s_int(&format!("{}.swRowsPerGroup", prefix), 0);
        c
    }

    pub fn save(&self, st: &mut Store, prefix: &str) {
        for bk in BOOL_KEYS.iter() {
            let v = (bk.get)(self);
            st.s_set_bool(&format!("{}.{}", prefix, bk.key), v);
        }
        st.s_set_int(&format!("{}.swMaxRows", prefix), self.sw_max);
        st.s_set_int(&format!("{}.swRowsPerGroup", prefix), self.sw_per);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- 测试脚手架 ----------

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let d = std::env::temp_dir().join(format!("np-store-{}-{}-{}", tag, std::process::id(), nanos));
        fs::create_dir_all(&d).expect("创建临时目录失败");
        d
    }

    fn sample_data(n: usize) -> StoreData {
        let mut d = StoreData::default();
        d.version = 1;
        d.lastAdapter = "以太网".into();
        for i in 0..n {
            let mut p = Profile::default();
            p.id = format!("id{}", i);
            p.group = "测试组".into();
            p.name = format!("配置{}", i);
            p.adapter = "以太网".into();
            p.ips = vec![format!("192.168.1.{}", 10 + i)];
            p.mask = "255.255.255.0".into();
            p.gateway = "192.168.1.1".into();
            d.profiles.push(p);
        }
        d
    }

    fn store_of(dir: &Path, data: StoreData) -> Store {
        Store { data_file: dir.join("profiles.json"), data, state: LoadState::Loaded, notice: None }
    }

    // ---------- 原子写 / 编码 ----------

    #[test]
    fn atomic_write_writes_exact_bytes() {
        let dir = temp_dir("atomic");
        let f = dir.join("profiles.json");
        let bytes = vec![0xEF, 0xBB, 0xBF, b'{', b'}', b'\n'];
        atomic_write(&f, &bytes).expect("原子写应成功");
        assert_eq!(fs::read(&f).unwrap(), bytes, "原子写后内容必须逐字节一致");
    }

    #[test]
    fn save_keeps_utf8_bom_and_content_complete() {
        let dir = temp_dir("bom");
        let st = store_of(&dir, sample_data(3));
        st.save().expect("保存应成功");
        let raw = fs::read(&dir.join("profiles.json")).expect("读回文件失败");
        assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]), "必须带 UTF-8 BOM，否则 C# 版读不了");
        let back: StoreData = serde_json::from_slice(&raw[3..]).expect("回读 JSON 失败");
        assert_eq!(back.profiles.len(), 3, "配置条数必须完整");
        assert_eq!(back.profiles[0].name, "配置0", "首条内容必须正确");
        assert_eq!(back.lastAdapter, "以太网", "设置项必须保留");
    }

    #[test]
    fn save_leaves_no_tmp_residue() {
        let dir = temp_dir("tmp-residue");
        let st = store_of(&dir, sample_data(1));
        st.save().expect("保存应成功");
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("profiles.json.tmp"))
            .collect();
        assert!(leftovers.is_empty(), "原子写成功后不应残留 tmp 文件，实际={:?}", leftovers);
    }

    // ---------- 加载状态 ----------

    #[test]
    fn load_missing_is_quiet_and_correct() {
        let dir = temp_dir("missing");
        let st = Store::load_from(dir.join("profiles.json"));
        assert_eq!(st.state, LoadState::Missing, "文件不存在应判定为 Missing");
        assert!(st.startup_message().is_none(), "首次运行不应弹窗");
        assert!(!st.write_protected(), "首次运行不应禁止写入");
    }

    #[test]
    fn load_unreadable_blocks_save() {
        let dir = temp_dir("unreadable");
        let f = dir.join("profiles.json");
        // 用"目录占位"制造"文件存在但读不出内容"（Windows 上读目录返回 ERROR_ACCESS_DENIED）
        fs::create_dir_all(&f).expect("建目录占位失败");
        let st = Store::load_from(f);
        assert!(
            matches!(st.state, LoadState::Unreadable { .. }),
            "存在但读不了应判定为 Unreadable，实际={:?}",
            st.state
        );
        assert!(st.write_protected(), "Unreadable 必须进入写保护状态");
        let msg = st.startup_message().expect("Unreadable 必须弹窗提示");
        assert!(msg.0.contains("拒绝写入"), "提示必须说明已拒绝写入，实际={}", msg.0);
        let err = st.save().expect_err("Unreadable 状态必须拒绝写入");
        assert!(err.contains("拒绝写入"), "错误文案应说明拒绝写入，实际={}", err);
    }

    #[test]
    fn load_corrupt_keeps_evidence_and_blocks_save() {
        let dir = temp_dir("corrupt");
        let f = dir.join("profiles.json");
        fs::write(&f, b"{ this is not json ").expect("写坏文件失败");
        let st = Store::load_from(f.clone());
        let backup = match &st.state {
            LoadState::Corrupt { backup } => backup.clone(),
            s => panic!("应判定为 Corrupt，实际={:?}", s),
        };
        assert!(backup.exists(), "留证文件必须真实存在：{}", backup.display());
        assert!(backup.to_string_lossy().contains("corrupt-"), "留证文件名应带 corrupt- 标记：{}", backup.display());
        assert!(!f.exists(), "损坏原文件应被改名留证");
        assert!(st.write_protected(), "Corrupt 必须进入写保护状态");
        let msg = st.startup_message().expect("Corrupt 必须弹窗");
        assert!(msg.0.contains(&backup.display().to_string()), "弹窗必须给出留证文件的真实路径，实际={}", msg.0);
        assert!(!msg.0.contains(".bak 备份或导入恢复"), "弹窗不能再指向不存在的 .bak 备份，实际={}", msg.0);
        let err = st.save().expect_err("Corrupt 状态必须拒绝写入");
        assert!(err.contains("拒绝写入"), "错误文案应说明拒绝写入，实际={}", err);
    }

    // ---------- 校验式恢复（P0-3b，最关键） ----------

    #[test]
    fn broken_tmp_is_never_restored() {
        let dir = temp_dir("broken-tmp");
        let f = dir.join("profiles.json");
        // 半截 JSON：强杀/断电留下的典型形态
        fs::write(dir.join("profiles.json.tmp-999999"), b"{\"profiles\": [{\"id\":\"abc\", \"na")
            .expect("写半截 tmp 失败");
        let st = Store::load_from(f.clone());
        assert_eq!(st.state, LoadState::Missing, "半截 tmp 不得被当成恢复来源");
        assert!(st.data.profiles.is_empty(), "不得恢复出半截配置");
        assert!(!f.exists(), "不得把未校验的 tmp 内容写回主文件");
        let quarantined: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains("-broken-"))
            .collect();
        assert_eq!(quarantined.len(), 1, "半截 tmp 必须被改名留证，实际目录={:?}", quarantined);
    }

    #[test]
    fn broken_tmp_does_not_break_valid_main_file() {
        let dir = temp_dir("broken-tmp2");
        let f = dir.join("profiles.json");
        let st0 = store_of(&dir, sample_data(2));
        st0.save().expect("写主文件失败");
        fs::write(dir.join("profiles.json.tmp-999998"), b"{\"profiles\":[{\"na").expect("写半截 tmp 失败");
        let st = Store::load_from(f.clone());
        assert_eq!(st.state, LoadState::Loaded, "主文件正常时应正常载入");
        assert_eq!(st.data.profiles.len(), 2, "主文件内容必须完好");
        assert!(f.exists(), "主文件不得被半截 tmp 影响");
    }

    #[test]
    fn valid_tmp_is_recovered_and_prompted() {
        let dir = temp_dir("recover");
        let f = dir.join("profiles.json");
        let mut d = sample_data(2);
        d.profiles[0].name = "恢复的配置".into();
        let bytes = encode_store_data(&d).expect("编码失败");
        fs::write(dir.join("profiles.json.tmp-999997"), &bytes).expect("写 tmp 失败");
        let st = Store::load_from(f.clone());
        assert_eq!(st.state, LoadState::Loaded, "有效 tmp 恢复后应回到正常状态");
        assert_eq!(st.data.profiles.len(), 2, "恢复条数必须正确");
        assert_eq!(st.data.profiles[0].name, "恢复的配置", "恢复内容必须正确");
        assert!(f.exists(), "恢复后主文件必须存在");
        let msg = st.startup_message().expect("恢复必须提示用户");
        assert!(msg.0.contains("恢复"), "提示文案必须说明已从临时文件恢复，实际={}", msg.0);
    }

    #[test]
    fn empty_profiles_tmp_is_not_restored() {
        let dir = temp_dir("empty-tmp");
        let f = dir.join("profiles.json");
        let bytes = encode_store_data(&StoreData::default()).expect("编码失败");
        fs::write(dir.join("profiles.json.tmp-999996"), &bytes).expect("写 tmp 失败");
        let st = Store::load_from(f.clone());
        assert_eq!(st.state, LoadState::Missing, "空配置 tmp 不是有效恢复候选");
        assert!(!f.exists(), "不得用空配置覆盖主文件");
    }

    // ---------- 写盘防线 ----------

    #[test]
    fn save_refuses_to_overwrite_with_empty_memory() {
        let dir = temp_dir("empty-guard");
        let st0 = store_of(&dir, sample_data(1));
        st0.save().expect("首次保存失败");
        let st = store_of(&dir, StoreData::default());
        let err = st.save().expect_err("内存 0 条 + 磁盘有配置 → 必须拒绝写入");
        assert!(err.contains("0"), "错误文案应说明条数为 0，实际={}", err);
        let back = Store::load_from(dir.join("profiles.json"));
        assert_eq!(back.data.profiles.len(), 1, "磁盘上的原配置不得被空配置覆盖");
    }

    #[test]
    fn save_force_bypasses_empty_guard() {
        let dir = temp_dir("empty-force");
        let st0 = store_of(&dir, sample_data(1));
        st0.save().expect("首次保存失败");
        let st = store_of(&dir, StoreData::default());
        st.save_force().expect("强制保存应成功");
        let back = Store::load_from(dir.join("profiles.json"));
        assert!(back.data.profiles.is_empty(), "强制保存后应确实清空");
    }

    // ---------- 探针（P1-2） ----------

    #[test]
    fn dir_writable_survives_probe_residue() {
        let dir = temp_dir("probe");
        let residue = dir.join(format!(".np_write_test-{}", std::process::id()));
        fs::write(&residue, b"residue").expect("写残留探针失败");
        assert!(is_dir_writable(&dir), "残留探针不得让目录被误判为不可写");
        // 旧版固定名残留也不应影响
        fs::write(dir.join(".np_write_test"), b"old residue").expect("写旧残留失败");
        assert!(is_dir_writable(&dir), "旧版固定名残留也不得让目录被误判为不可写");
    }

    // ---------- 备份名（P1-5） ----------

    #[test]
    fn backup_timestamp_is_second_precision() {
        let ts = backup_timestamp();
        assert_eq!(ts.len(), 15, "备份时间戳应为 yyyyMMdd-HHmmss 格式，实际={}", ts);
        assert_eq!(ts.as_bytes()[8], b'-', "第 9 位应是分隔符 '-'，实际={}", ts);
        assert!(ts.chars().all(|c| c.is_ascii_digit() || c == '-'), "只能含数字与分隔符，实际={}", ts);
        let y: i64 = ts[0..4].parse().expect("年份应可解析");
        assert!(y >= 2024, "年份应合理，实际={}", ts);
    }

    #[test]
    fn backup_paths_do_not_collide() {
        let dir = temp_dir("bak-name");
        let src = dir.join("profiles.json");
        let a = backup_file_path(&src);
        assert!(a.to_string_lossy().contains(".bak-"), "备份名应含 .bak-，实际={}", a.display());
        fs::write(&a, b"x").expect("写备份失败");
        let b = backup_file_path(&src);
        assert_ne!(a, b, "同秒内两次备份不能同名：{} / {}", a.display(), b.display());
    }

    // ---------- 宽松反序列化（D1：类型不符不该让整份文件报废） ----------

    /// 解析一段 JSON（不带 BOM）成 StoreData
    fn parse_json(json: &str) -> Result<StoreData, String> {
        parse_store_data(json.as_bytes())
    }

    /// 把一段 JSON 写成 profiles.json 并载入（走完整 load_from 路径，含迁移）
    fn load_json(tag: &str, json: &str) -> Store {
        let dir = temp_dir(tag);
        let f = dir.join("profiles.json");
        fs::write(&f, json).expect("写测试文件失败");
        Store::load_from(f)
    }

    #[test]
    fn lenient_null_fields_fall_back_to_defaults() {
        let d = parse_json(
            r#"{"version":null,"lastAdapter":null,"startMinimized":null,"settings":null,"profiles":null,"groupOrder":null}"#,
        )
        .expect("全 null 字段必须仍能解析");
        assert_eq!(d.version, 0, "null 整数应回退 0");
        assert!(d.lastAdapter.is_empty(), "null 字符串应回退空串");
        assert!(!d.startMinimized, "null 布尔应回退 false");
        assert!(d.settings.is_empty(), "null settings 应回退空表");
        assert!(d.profiles.is_empty(), "null profiles 应回退空数组");
        assert!(d.groupOrder.is_empty(), "null groupOrder 应回退空数组");
    }

    #[test]
    fn lenient_ips_null_becomes_empty() {
        let d = parse_json(r#"{"profiles":[{"id":"a","ips":null}]}"#).expect("ips=null 必须能解析");
        assert_eq!(d.profiles.len(), 1, "null 不得让整份文件报废");
        assert!(d.profiles[0].ips.is_empty(), "ips=null 应回退空数组");
    }

    #[test]
    fn lenient_ips_string_is_split_like_csharp() {
        // C# 版 Profile.FromDict 专门为这种历史文件写了兼容分支（老版本/src/Profile.cs:99-104）
        let d =
            parse_json(r#"{"profiles":[{"id":"a","ips":"192.168.1.1;10.0.0.1"}]}"#).expect("ips 为字符串必须能解析");
        assert_eq!(
            d.profiles[0].ips,
            vec!["192.168.1.1".to_string(), "10.0.0.1".to_string()],
            "字符串形态的 ips 必须按 ';' 拆分"
        );
    }

    #[test]
    fn lenient_ips_string_comma_separated() {
        let d = parse_json(r#"{"profiles":[{"id":"a","ips":"192.168.1.1,10.0.0.1"}]}"#).expect("逗号分隔必须能解析");
        assert_eq!(
            d.profiles[0].ips,
            vec!["192.168.1.1".to_string(), "10.0.0.1".to_string()],
            "字符串形态的 ips 必须按 ',' 拆分"
        );
    }

    #[test]
    fn lenient_ips_array_keeps_original_order() {
        let d = parse_json(r#"{"profiles":[{"id":"a","ips":["b","a"]}]}"#).expect("数组必须能解析");
        assert_eq!(d.profiles[0].ips, vec!["b".to_string(), "a".to_string()], "数组形态必须原样保留顺序");
    }

    #[test]
    fn lenient_ips_array_filters_null_and_converts_numbers() {
        let d = parse_json(r#"{"profiles":[{"id":"a","ips":["x",null,"y",1,2]}]}"#).expect("混合元素必须能解析");
        assert_eq!(
            d.profiles[0].ips,
            vec!["x".to_string(), "y".to_string(), "1".to_string(), "2".to_string()],
            "null 元素应被过滤，数字元素应转成字符串"
        );
    }

    #[test]
    fn lenient_ips_wrong_type_becomes_empty() {
        let d = parse_json(r#"{"profiles":[{"id":"a","ips":{"x":1}}]}"#).expect("对象型 ips 必须能解析");
        assert!(d.profiles[0].ips.is_empty(), "无法解释的类型应退化为空数组，而不是让整份文件报废");
    }

    #[test]
    fn lenient_bool_accepts_string_and_number() {
        let d = parse_json(
            r#"{"profiles":[
                {"id":"a","dhcp":"true"},{"id":"b","dhcp":"1"},{"id":"c","dhcp":1},
                {"id":"d","dhcp":"false"},{"id":"e","dhcp":"0"},{"id":"f","dhcp":0}]}"#,
        )
        .expect("字符串/数字布尔必须能解析");
        assert!(d.profiles[0].dhcp, "\"true\" 应解析为 true");
        assert!(d.profiles[1].dhcp, "\"1\" 应解析为 true");
        assert!(d.profiles[2].dhcp, "1 应解析为 true");
        assert!(!d.profiles[3].dhcp, "\"false\" 应解析为 false");
        assert!(!d.profiles[4].dhcp, "\"0\" 应解析为 false");
        assert!(!d.profiles[5].dhcp, "0 应解析为 false");
    }

    #[test]
    fn lenient_i64_accepts_string() {
        let d = parse_json(r#"{"version":"1","lastAdapter":123}"#).expect("字符串整数必须能解析");
        assert_eq!(d.version, 1, "\"1\" 应解析为 1");
        assert_eq!(d.lastAdapter, "123", "数字型字符串字段应转成字符串");
    }

    #[test]
    fn lenient_settings_non_object_becomes_empty() {
        let d = parse_json(r#"{"settings":[]}"#).expect("非对象 settings 必须能解析");
        assert!(d.settings.is_empty(), "无法解释的 settings 应退化为空表");
    }

    #[test]
    fn lenient_profiles_skips_bad_element_keeps_good() {
        let d = parse_json(
            r#"{"profiles":[{"id":"ok1","name":"好的"},null,[1,2],"x",{"id":123},{"id":"ok2","name":"也好"}]}"#,
        )
        .expect("含坏元素的 profiles 必须能解析");
        // null / 数组 / 字符串 → 不是对象 → 跳过；{"id":123} 是对象 → 宽松保留（id 转成 "123"）
        assert_eq!(d.profiles.len(), 3, "非对象的坏元素应被跳过，好元素必须保留，实际={}", d.profiles.len());
        assert_eq!(d.profiles[0].id, "ok1");
        assert_eq!(d.profiles[1].id, "123", "数字型 id 应被宽松转成字符串");
        assert_eq!(d.profiles[2].id, "ok2");
    }

    #[test]
    fn type_mismatch_file_does_not_enter_corrupt_chain() {
        // 这是 D1 的核心价值：类型不符的文件绝不能进"损坏→改名留证→下次保存清空"链
        let st = load_json(
            "lenient-not-corrupt",
            r#"{"version":1,"lastAdapter":"以太网","settings":{"contentFmt":3},
                "profiles":[{"id":"a","name":"历史配置","ips":"192.168.1.1;10.0.0.1","dhcp":"false"}]}"#,
        );
        assert_eq!(st.state, LoadState::Loaded, "类型不符的文件必须正常载入，实际={:?}", st.state);
        assert!(!st.write_protected(), "正常载入不得进入写保护状态");
        assert_eq!(st.data.profiles.len(), 1, "配置条数必须保留");
        assert_eq!(st.data.profiles[0].ips.len(), 2, "字符串形态的 ips 必须被拆分保留");
        assert!(!st.data.profiles[0].dhcp, "\"false\" 必须解析为 false");
    }

    #[test]
    fn truly_broken_json_still_enters_corrupt_chain() {
        // 放宽只针对"类型不符"，真正的语法错误仍然必须走损坏流程（保护原文件）
        let st = load_json("lenient-still-corrupt", "{ this is not json ");
        assert!(matches!(st.state, LoadState::Corrupt { .. }), "语法错误仍须判定为损坏，实际={:?}", st.state);
    }

    // ---------- schema 版本机制（D2） ----------

    #[test]
    fn written_version_is_one_and_carries_schema_version() {
        let dir = temp_dir("schema-write");
        let st = store_of(&dir, sample_data(1));
        st.save().expect("保存应成功");
        let raw = fs::read(dir.join("profiles.json")).expect("读回文件失败");
        let v: serde_json::Value = serde_json::from_slice(&raw[3..]).expect("回读 JSON 失败");
        assert_eq!(v["version"], 1, "version 必须写成 1（与 C# 版 Store.ToDict() 一致），不能是 0");
        assert_eq!(v["schema_version"], SCHEMA_VERSION, "必须写出 schema_version");
    }

    #[test]
    fn old_schema_version_is_migrated_and_normalized() {
        let st = load_json("schema-migrate", r#"{"version":0,"schema_version":0,"profiles":[]}"#);
        assert_eq!(st.state, LoadState::Loaded);
        assert_eq!(st.data.schema_version, SCHEMA_VERSION, "迁移后 schema_version 必须置为当前值");
        assert_eq!(st.data.version, FILE_FORMAT_VERSION, "迁移后 version 必须归一为 1");
    }

    #[test]
    fn future_schema_version_is_not_downgraded() {
        let st = load_json("schema-future", r#"{"version":1,"schema_version":99,"profiles":[]}"#);
        assert_eq!(st.state, LoadState::Loaded, "高版本文件必须照常载入");
        assert_eq!(st.data.schema_version, 99, "高于当前支持的版本号必须原样保留，不能谎报成当前版本");
    }

    #[test]
    fn schema_migration_is_additive_only() {
        // 老文件里 C# 独有/未知键必须原样保留（加法式迁移：只补不删）
        let st = load_json(
            "schema-additive",
            r#"{"version":1,"schema_version":0,"profiles":[],"settings":{"contentFmt":3,"someUnknownKey":"keep me"}}"#,
        );
        assert_eq!(
            st.data.settings.get("someUnknownKey").and_then(|v| v.as_str()),
            Some("keep me"),
            "未知键必须原样保留，迁移只能加不能删"
        );
    }

    // ---------- C# 三代 settings 迁移（D3） ----------

    #[test]
    fn cs_migration_remaps_content_numbers() {
        // 旧编码（contentFmt=0）：悬停 0=详情 1=快速切换 2=快捷入口
        // 新编码（contentFmt=3）：0=配置切换 1=网卡详情 2=快捷入口
        let st = load_json(
            "cs-migrate-num",
            r#"{"version":1,"settings":{"contentFmt":0,"hoverContent":1,"leftContent":2,"rightContent":0},"profiles":[]}"#,
        );
        assert_eq!(st.content_of(0), 0, "旧 1=快速切换 应迁到新 0=配置切换，实际={}", st.content_of(0));
        assert_eq!(st.content_of(1), 0, "旧 2=快速切换 应迁到新 0=配置切换，实际={}", st.content_of(1));
        assert_eq!(st.content_of(2), 0, "右键旧编号与本版一致，应保持 0，实际={}", st.content_of(2));
    }

    #[test]
    fn cs_migration_keeps_detail_and_entry_mapping() {
        // 旧 0=详情 → 新 1=详情；旧 2=快捷入口 → 新 2=快捷入口
        let st =
            load_json("cs-migrate-num2", r#"{"version":1,"settings":{"contentFmt":0,"hoverContent":0},"profiles":[]}"#);
        assert_eq!(st.content_of(0), 1, "旧 0=详情 应迁到新 1=网卡详情，实际={}", st.content_of(0));

        let st2 =
            load_json("cs-migrate-num3", r#"{"version":1,"settings":{"contentFmt":0,"hoverContent":2},"profiles":[]}"#);
        assert_eq!(st2.content_of(0), 2, "旧 2=快捷入口 应迁到新 2=快捷入口，实际={}", st2.content_of(0));
    }

    #[test]
    fn cs_migration_merges_prefixed_hidden_nics() {
        // 第 2 代：没有全局 hiddenNics → 从 hover./left./right. 前缀合并
        let st = load_json(
            "cs-migrate-hidden",
            r#"{"version":1,"settings":{"contentFmt":3,"hover.hiddenNics":["虚拟网卡 1"],"left.hiddenNics":["虚拟网卡 2"],"right.hiddenNics":[]},"profiles":[]}"#,
        );
        assert_eq!(
            st.hidden_nics(),
            vec!["虚拟网卡 1".to_string(), "虚拟网卡 2".to_string()],
            "各动作前缀下的隐藏网卡必须合并到全局名单，实际={:?}",
            st.hidden_nics()
        );
    }

    #[test]
    fn cs_migration_moves_unprefixed_legacy_keys() {
        // 第 3 代：没有 hover.showIp → 从无前缀旧式键迁移
        let st = load_json(
            "cs-migrate-legacy",
            r#"{"version":1,"settings":{"contentFmt":0,"hoverContent":1,
                "showIp":true,"showMask":false,"showGw":true,
                "hoverIpOnly":true,
                "leftShowMain":false,"leftShowExit":true},"profiles":[]}"#,
        );
        let hover = ContentCfg::load(&st, "hover");
        assert!(hover.show_ip, "无前缀 showIp 应迁到 hover.showIp");
        assert!(!hover.show_mask, "无前缀 showMask=false 应迁到 hover.showMask");
        assert!(!hover.show_gw, "hoverIpOnly=true 应把其余显示项全关");
        let left = ContentCfg::load(&st, "left");
        assert!(!left.menu_main, "无前缀 leftShowMain 应迁到 left.menuMain");
        assert!(left.menu_exit, "无前缀 leftShowExit 应迁到 left.menuExit");
    }

    #[test]
    fn cs_migration_sets_content_fmt_to_three() {
        let st = load_json("cs-migrate-fmt", r#"{"version":1,"settings":{"contentFmt":0},"profiles":[]}"#);
        assert_eq!(
            st.data.settings.get("contentFmt").and_then(|v| v.as_i64()),
            Some(3),
            "迁移后 contentFmt 必须置为 3（与 C# 版一致），否则 C# 侧还会再迁一次"
        );
    }

    #[test]
    fn cs_migration_is_idempotent() {
        // 迁过一次之后再迁，值不得再变（否则每次启动都会漂移）
        let st =
            load_json("cs-migrate-idem", r#"{"version":1,"settings":{"contentFmt":0,"hoverContent":1},"profiles":[]}"#);
        let once = st.content_of(0);
        let mut d = st.data.clone();
        migrate_cs_settings(&mut d.settings);
        let st2 = store_of(&temp_dir("cs-migrate-idem2"), d);
        assert_eq!(st2.content_of(0), once, "重复迁移不得改变已迁移的编号");
        assert_eq!(st2.data.settings.get("contentFmt").and_then(|v| v.as_i64()), Some(3));
    }

    #[test]
    fn cs_migration_notes_are_logged() {
        let mut d = StoreData::default();
        d.settings.insert("contentFmt".into(), serde_json::json!(0));
        d.settings.insert("hoverContent".into(), serde_json::json!(1));
        let notes = migrate_cs_settings(&mut d.settings);
        assert!(notes.iter().any(|n| n.contains("v1 格式迁移到 v3")), "迁移必须留下可读的日志说明，实际={:?}", notes);
    }

    #[test]
    fn csharp_written_file_is_readable() {
        // 一份"C# 版写出来的"文件（含 hiddenNics / menuStatus 等 C# 保留键）
        let st = load_json(
            "cs-written",
            r#"{"version":1,"lastAdapter":"以太网","startMinimized":true,
                "settings":{"contentFmt":3,"hoverContent":1,"leftContent":2,"rightContent":0,
                    "hiddenNics":["蓝牙 网络连接"],"hover.showIp":true,"hover.showMask":true,
                    "left.menuMain":true,"right.menuStatus":false},
                "profiles":[{"id":"abc123","group":"办公","name":"公司","adapter":"以太网",
                    "ips":["192.168.1.10"],"mask":"255.255.255.0","gateway":"192.168.1.1",
                    "dns1":"","dns2":"","note":"","lastUsed":"2026-01-01 10:00","dhcp":false}]}"#,
        );
        assert_eq!(st.state, LoadState::Loaded);
        assert_eq!(st.data.profiles.len(), 1, "配置条数必须正确");
        assert_eq!(st.data.profiles[0].name, "公司");
        assert_eq!(st.hidden_nics(), vec!["蓝牙 网络连接".to_string()], "C# 写的 hiddenNics 必须读得到");
        assert_eq!(st.data.lastAdapter, "以太网");
        assert!(st.data.startMinimized, "C# 写的 startMinimized=true 必须读得到");
    }

    #[test]
    fn written_json_keeps_csharp_readable_shape() {
        // 互导契约回归护栏：C# 版 Store.ApplyDict / TraySettings.FromDict / Profile.FromDict
        // 按固定键名取数据，键一丢就静默读成默认值（这是"已实测跑通的双向互导"的底线）。
        let dir = temp_dir("cs-shape");
        let mut d = sample_data(1);
        d.groupOrder = vec!["测试组".into()];
        let st = store_of(&dir, d);
        st.save().expect("保存应成功");
        let raw = fs::read(dir.join("profiles.json")).expect("读回文件失败");
        let v: serde_json::Value = serde_json::from_slice(&raw[3..]).expect("回读 JSON 失败");
        let obj = v.as_object().expect("根必须是对象");
        for k in ["version", "lastAdapter", "startMinimized", "settings", "profiles"] {
            assert!(obj.contains_key(k), "C# 认的顶层键 {} 不能丢，实际={:?}", k, obj.keys().collect::<Vec<_>>());
        }
        let s = v["settings"].as_object().expect("settings 必须是对象");
        for k in ["contentFmt", "hoverContent", "leftContent", "rightContent"] {
            assert!(s.contains_key(k), "C# 认的 settings 键 {} 不能丢，实际={:?}", k, s.keys().collect::<Vec<_>>());
        }
        assert_eq!(s["contentFmt"], 3, "contentFmt 必须是 3（C# 期望的格式标记）");
        let p = v["profiles"][0].as_object().expect("profile 必须是对象");
        for k in
            ["id", "group", "name", "adapter", "ips", "mask", "gateway", "dns1", "dns2", "note", "lastUsed", "dhcp"]
        {
            assert!(p.contains_key(k), "C# 认的 profile 键 {} 不能丢", k);
        }
        assert!(p["ips"].is_array(), "ips 必须是数组（C# 按 IEnumerable 读）");
        assert!(p["dhcp"].is_boolean(), "dhcp 必须是布尔（C# 只认 bool）");
    }

    // ---------- groupOrder 影子键（D7） ----------

    #[test]
    fn group_order_is_written_to_both_top_level_and_shadow() {
        let dir = temp_dir("group-shadow");
        let mut d = sample_data(2);
        d.groupOrder = vec!["测试组B".into(), "测试组A".into()];
        let st = store_of(&dir, d);
        st.save().expect("保存应成功");
        let raw = fs::read(dir.join("profiles.json")).expect("读回文件失败");
        let v: serde_json::Value = serde_json::from_slice(&raw[3..]).expect("回读 JSON 失败");
        assert_eq!(v["groupOrder"][0], "测试组B", "顶层 groupOrder 必须保留");
        assert_eq!(
            v["settings"][SHADOW_GROUP_ORDER_KEY][0], "测试组B",
            "影子键 settings.rust.groupOrder 必须同时写入，实际={}",
            v["settings"]
        );
    }

    #[test]
    fn shadow_key_restores_group_order_when_top_level_lost() {
        let st = load_json(
            "group-shadow-restore",
            r#"{"version":1,"settings":{"contentFmt":3,"rust.groupOrder":["B","A"]},
                "profiles":[{"id":"1","group":"A"},{"id":"2","group":"B"}]}"#,
        );
        assert_eq!(
            st.data.groupOrder,
            vec!["B".to_string(), "A".to_string()],
            "顶层 groupOrder 丢失时必须能用影子键恢复，实际={:?}",
            st.data.groupOrder
        );
        // 恢复后 groups() 的顺序也应跟着影子键走
        assert_eq!(st.groups(), vec!["B".to_string(), "A".to_string()], "分组顺序必须按恢复出来的影子键排列");
    }

    #[test]
    fn top_level_group_order_is_used_when_no_shadow() {
        let st = load_json(
            "group-no-shadow",
            r#"{"version":1,"groupOrder":["B","A"],"settings":{"contentFmt":3},
                "profiles":[{"id":"1","group":"A"},{"id":"2","group":"B"}]}"#,
        );
        assert_eq!(st.data.groupOrder, vec!["B".to_string(), "A".to_string()], "没有影子键时必须用顶层值");
    }

    // ---------- BOOL_KEYS 完整性（D3） ----------

    #[test]
    fn bool_keys_count_matches_content_cfg_bool_fields() {
        // ContentCfg 共 27 个字段，其中 sw_max / sw_per 是整数 → 布尔字段 25 个
        assert_eq!(
            BOOL_KEYS.len(),
            25,
            "BOOL_KEYS 必须覆盖 ContentCfg 的全部 25 个布尔字段；新增布尔字段忘了登记 → 该设置项静默失效"
        );
    }

    #[test]
    fn bool_keys_roundtrip_every_field() {
        let dir = temp_dir("bool-keys");
        let mut st = store_of(&dir, StoreData::default());
        // 全 false
        let mut c = ContentCfg::default();
        for bk in BOOL_KEYS.iter() {
            (bk.set)(&mut c, false);
        }
        c.save(&mut st, "hover");
        let back = ContentCfg::load(&st, "hover");
        for bk in BOOL_KEYS.iter() {
            assert!(!(bk.get)(&back), "布尔项 {} 存读往返后必须仍是 false", bk.key);
        }
        // 全 true（menuStatus 的默认值是 false，必须能被显式写成 true）
        let mut c2 = ContentCfg::default();
        for bk in BOOL_KEYS.iter() {
            (bk.set)(&mut c2, true);
        }
        c2.save(&mut st, "right");
        let back2 = ContentCfg::load(&st, "right");
        for bk in BOOL_KEYS.iter() {
            assert!((bk.get)(&back2), "布尔项 {} 存读往返后必须仍是 true", bk.key);
        }
    }

    // ---------- 配置内容校验（P1-4） ----------

    #[test]
    fn profile_content_valid_rejects_bad_values() {
        let mut p = Profile::default();
        p.ips = vec!["999.999.999.999".into()];
        assert!(!profile_content_valid(&p), "非法 IP 必须被判为不合法");
        p.ips = vec!["192.168.1.10".into()];
        p.mask = "255.255.255.0".into();
        assert!(profile_content_valid(&p), "正常静态配置必须通过校验");
        p.mask = "255.0.255.0".into();
        assert!(!profile_content_valid(&p), "非法掩码（高位不连续）必须被判为不合法");
        p.mask = "255.255.255.0".into();
        p.gateway = "abc".into();
        assert!(!profile_content_valid(&p), "非法网关必须被判为不合法");
        p.gateway = "192.168.1.1".into();
        p.dns1 = "1.1.1.1;坏地址".into();
        assert!(!profile_content_valid(&p), "非法 DNS 必须被判为不合法");
        p.dns1 = "223.5.5.5;119.29.29.29".into();
        assert!(profile_content_valid(&p), "多 DNS 用分号分隔应通过校验");
    }

    #[test]
    fn profile_content_valid_allows_dhcp_without_mask() {
        let mut p = Profile::default();
        p.dhcp = true;
        p.mask = "".into();
        assert!(profile_content_valid(&p), "DHCP 配置不校验掩码");
    }

    // ---------- 一块网卡多 IP + 独立掩码 ----------

    #[test]
    fn split_list_handles_both_semicolons_and_blanks() {
        assert_eq!(split_list("192.168.1.10;10.0.0.5"), vec!["192.168.1.10", "10.0.0.5"]);
        // 中文分号（中文输入法下最容易打出来的那个）必须同样识别
        assert_eq!(split_list("192.168.1.10；10.0.0.5"), vec!["192.168.1.10", "10.0.0.5"]);
        // 空白项、前后空格都要清掉，不能留下空 IP 去喂 netsh
        assert_eq!(split_list(" 192.168.1.10 ; ; 10.0.0.5 ;"), vec!["192.168.1.10", "10.0.0.5"]);
        assert!(split_list("").is_empty());
        assert!(split_list(" ; ； ").is_empty(), "只有分隔符等于没填");
    }

    #[test]
    fn mask_text_shows_per_ip_masks_only_when_paired() {
        let mut p = Profile::default();
        p.ips = vec!["192.168.1.10".into(), "10.0.0.5".into()];
        p.mask = "255.255.255.0".into();
        // 没有逐条掩码 → 只显示统一掩码，界面不该出现孤零零的分号
        assert_eq!(p.mask_text(), "255.255.255.0");

        p.masks = vec!["255.255.255.0".into(), "255.0.0.0".into()];
        assert_eq!(p.mask_text(), "255.255.255.0;255.0.0.0");

        // masks 数量与 IP 对不上（旧数据 / 手工改坏）→ 退回统一掩码，不显示错配的串
        p.masks = vec!["255.255.255.0".into()];
        assert_eq!(p.mask_text(), "255.255.255.0");
    }

    #[test]
    fn mask_text_single_ip_never_shows_separator() {
        let mut p = Profile::default();
        p.ips = vec!["192.168.1.10".into()];
        p.mask = "255.255.255.0".into();
        p.masks = vec!["255.255.255.0".into()];
        assert_eq!(p.mask_text(), "255.255.255.0", "单 IP 不该显示成带分号的样子");
    }

    // ---------- 主 IP + 多 IP 列表（界面新方案） ----------

    #[test]
    fn set_ip_plan_keeps_main_first_and_pairs_masks() {
        let mut p = Profile::default();
        p.set_ip_plan(
            "192.168.1.10",
            "255.255.255.0",
            &[("10.20.30.5".into(), "255.255.0.0".into()), ("172.16.0.9".into(), "255.255.255.128".into())],
        );
        assert_eq!(p.ips, vec!["192.168.1.10", "10.20.30.5", "172.16.0.9"]);
        assert_eq!(p.masks, vec!["255.255.255.0", "255.255.0.0", "255.255.255.128"]);
        assert_eq!(p.mask, "255.255.255.0", "统一 mask 存主掩码，供旧数据/执行层兜底");
        assert_eq!(p.main_ip(), "192.168.1.10");
        assert_eq!(p.main_mask(), "255.255.255.0");
    }

    #[test]
    fn set_ip_plan_drops_blank_extra_rows() {
        // 双击加了一行没填就保存：空行必须丢掉，不能往 netsh 塞空 IP
        let mut p = Profile::default();
        p.set_ip_plan(
            "192.168.1.10",
            "255.255.255.0",
            &[("   ".into(), "255.255.0.0".into()), ("10.0.0.5".into(), "".into())],
        );
        assert_eq!(p.ips, vec!["192.168.1.10", "10.0.0.5"]);
        // 额外 IP 没填掩码 → 退回主掩码，保证 masks 与 ips 一一对应
        assert_eq!(p.masks, vec!["255.255.255.0", "255.255.255.0"]);
    }

    #[test]
    fn set_ip_plan_without_main_ip_keeps_only_extras() {
        let mut p = Profile::default();
        p.set_ip_plan("", "255.255.255.0", &[("10.0.0.5".into(), "255.255.0.0".into())]);
        assert_eq!(p.ips, vec!["10.0.0.5"]);
        assert_eq!(p.masks, vec!["255.255.0.0"]);
    }

    #[test]
    fn extra_ips_round_trips_with_set_ip_plan() {
        // 载入（extra_ips）→ 保存（set_ip_plan）不能改数据，界面来回切不能丢 IP
        let mut p = Profile::default();
        p.set_ip_plan("192.168.1.10", "255.255.255.0", &[("10.20.30.5".into(), "255.255.0.0".into())]);
        let extras = p.extra_ips();
        assert_eq!(extras, vec![("10.20.30.5".to_string(), "255.255.0.0".to_string())]);

        let mut q = Profile::default();
        q.set_ip_plan(&p.main_ip(), &p.main_mask(), &extras);
        assert_eq!(q.ips, p.ips);
        assert_eq!(q.masks, p.masks);
    }

    #[test]
    fn extra_ips_falls_back_to_unified_mask_for_legacy_data() {
        // 旧数据只有统一 mask、没有 masks：额外 IP 也要有掩码可显示
        let mut p = Profile::default();
        p.ips = vec!["192.168.1.10".into(), "10.0.0.5".into()];
        p.mask = "255.255.255.0".into();
        p.masks = Vec::new();
        assert_eq!(p.extra_ips(), vec![("10.0.0.5".to_string(), "255.255.255.0".to_string())]);
        assert_eq!(p.main_mask(), "255.255.255.0");
    }

    #[test]
    fn extra_ips_is_empty_for_single_ip() {
        let mut p = Profile::default();
        p.set_ip_plan("192.168.1.10", "255.255.255.0", &[]);
        assert!(p.extra_ips().is_empty(), "单 IP 不该在多 IP 列表里出现一行");
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 回归测试：主程序保存 profiles.json 时不能抹掉灵动岛线程或网卡绑定
    /// 刚写入的 `settings.rust.*` 嵌入式数据。
    #[test]
    fn save_preserves_embedded_island_and_bindings() {
        use notchi_app::config_doc as cd;
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "np_store_embed_{}_{}",
            std::process::id(),
            backup_timestamp()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("profiles.json");
        std::env::set_var("NP_CONFIG_FILE", &file);
        let mut st = Store::load_from(file.clone());
        st.s_set_bool("float.enabled", true);
        st.save().expect("首次保存应成功");
        cd::write_embedded(cd::KEY_ISLAND, &serde_json::json!({"settings_version":6,"minimal":true}))
            .expect("嵌入式灵动岛设置应写入成功");
        cd::write_embedded(
            cd::KEY_BINDINGS,
            &serde_json::json!({"version":1,"entries":{"p1":{"adapterGuid":"{x}"}}}),
        )
        .expect("嵌入式绑定应写入成功");
        st.s_set_bool("float.enabled", false);
        st.save().expect("二次保存应成功");
        assert_eq!(cd::read_embedded(cd::KEY_ISLAND).unwrap()["minimal"], true);
        assert_eq!(
            cd::read_embedded(cd::KEY_BINDINGS).unwrap()["entries"]["p1"]["adapterGuid"],
            "{x}"
        );
        std::env::remove_var("NP_CONFIG_FILE");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
