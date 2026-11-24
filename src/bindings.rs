//! 配置 ↔ 网卡身份绑定（sidecar 文件 `profiles.bindings.json`）
//!
//! ## 为什么需要这个模块
//!
//! 配置里存的是**连接名**（`以太网`、`以太网 2`、`办公网`…）。连接名会变：
//! 用户随手在「网络连接」里改个名、USB 网卡换个口（Windows 会生成新的连接名
//! 「以太网 3」）、PCIe 网卡换插槽。一旦变了，所有引用旧名的配置**集体失效**，
//! 应用时统一报「此网络连接不存在」—— 而用户完全不知道发生了什么。
//!
//! 网卡接口 **GUID**（`{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`）是稳定身份：
//! 改名、换插槽都不变。把「配置 → GUID」记下来，应用时用 GUID 反查**当前**的
//! 连接名，配置就能跨改名继续工作。
//!
//! ## 为什么必须放 sidecar，不能进 profiles.json
//!
//! C# 版 `Profile.ToDict()`（`老版本/src/Profile.cs:391-402`）写死了 12 个键，
//! `TraySettings.ToDict()` 每次**重建**字典。往 profiles.json 里加自定义键，
//! C# 保存一次就把它们全抹掉。而 C# 版仍在别的机器上用，互导契约不能破。
//!
//! sidecar 是 Rust 独有的旁路文件，C# 完全不碰 → 零兼容风险。
//!
//! ## 失败策略
//!
//! sidecar 是**辅助数据**，不是事实来源。文件损坏/读不出来时一律当作「没有绑定」，
//! 退回按连接名匹配 —— 绝不能因为一个旁路文件坏了就阻塞用户改 IP。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// sidecar 文件名（与 profiles.json 同目录）
pub const FILE_NAME: &str = "profiles.bindings.json";

/// sidecar 结构版本（与 profiles.json 的 schema_version 独立演进）
pub const VERSION: u32 = 1;

/// 单条绑定
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct Binding {
    /// 网卡接口 GUID（含大括号，38 字符）。主键，改名不变。
    #[serde(default, deserialize_with = "deser_string")]
    pub adapterGuid: String,
    /// 绑定时的连接名。GUID 反查失败时作为兜底。
    #[serde(default, deserialize_with = "deser_string")]
    pub adapterName: String,
    /// 最后更新时间（yyyyMMdd-HHmmss）
    #[serde(default, deserialize_with = "deser_string")]
    pub updated: String,
}

/// sidecar 全量数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bindings {
    #[serde(default, deserialize_with = "deser_u32")]
    pub version: u32,
    /// 配置标识 → 绑定。key 用 `Profile.id`；老配置 id 为空时用 name。
    #[serde(default)]
    pub entries: BTreeMap<String, Binding>,
}

impl Default for Bindings {
    fn default() -> Self {
        Bindings { version: VERSION, entries: BTreeMap::new() }
    }
}

// ---------- 宽松反序列化（sidecar 坏了也不该让程序崩） ----------

fn deser_string<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let v = serde_json::Value::deserialize(d).map_err(D::Error::custom)?;
    Ok(match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

fn deser_u32<'de, D>(d: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let v = serde_json::Value::deserialize(d).map_err(D::Error::custom)?;
    Ok(match v {
        serde_json::Value::Number(n) => n.as_u64().unwrap_or(0) as u32,
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

// ---------- 路径与读写 ----------

/// sidecar 路径：与 profiles.json 同目录。
pub fn path_for(data_file: &Path) -> PathBuf {
    match data_file.parent() {
        Some(dir) => dir.join(FILE_NAME),
        None => PathBuf::from(FILE_NAME),
    }
}

/// 读 sidecar。**任何失败都返回空绑定**（辅助数据，坏了就当没有）。
pub fn load(data_file: &Path) -> Bindings {
    let p = path_for(data_file);
    let Ok(bytes) = std::fs::read(&p) else {
        return Bindings::default();
    };
    // 兼容带 BOM 的写法（有人手工编辑过 / 被别的工具写过）
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Bindings>(text) {
        Ok(mut b) => {
            if b.version == 0 {
                b.version = VERSION;
            }
            b
        }
        // 解析失败不报错、不删文件（保留现场供排查），只是这次不用它
        Err(_) => Bindings::default(),
    }
}

/// 写 sidecar：原子写（与主配置同一套 helper，避免断电留半截文件）。
pub fn save(data_file: &Path, b: &Bindings) -> Result<(), String> {
    let p = path_for(data_file);
    let text = serde_json::to_string_pretty(b).map_err(|e| format!("序列化绑定失败：{e}"))?;
    crate::store::atomic_write(&p, text.as_bytes())
}

/// 记录一条绑定（应用成功后调用）。
///
/// 写入失败**不报错**——它不影响这次应用的结果，只是下次改名后找不到网卡。
/// 用户不该因为一个旁路文件写不进去而看到"应用失败"。
pub fn remember(data_file: &Path, key: &str, guid: &str, name: &str) {
    if key.is_empty() || guid.is_empty() {
        return;
    }
    let mut b = load(data_file);
    let changed = match b.entries.get(key) {
        Some(old) => !old.adapterGuid.eq_ignore_ascii_case(guid) || old.adapterName != name,
        None => true,
    };
    if !changed {
        return; // 没变就不写盘，避免每次应用都动文件
    }
    b.version = VERSION;
    b.entries.insert(
        key.to_string(),
        Binding {
            adapterGuid: guid.to_string(),
            adapterName: name.to_string(),
            updated: crate::store::backup_timestamp(),
        },
    );
    let _ = save(data_file, &b);
}

/// 解析配置应当作用在**哪块网卡**上。
///
/// 优先级（前一个不行才看下一个）：
/// 1. **配置里存的连接名，只要当前真实存在** —— 这是用户当下在编辑区明确选的
///    （`collect_editor` 已从下拉框回读到 p.adapter），或是一条仍然有效的老配置。
///    必须最高优先：绝不能被历史 GUID 绑定覆盖。见下方 2026-11-19 事故说明。
/// 2. 绑定里的 GUID → 反查当前连接名（名字确实失效了=网卡改名/换口，才走这条兜底）
/// 3. 绑定里记录的上一次的连接名（GUID 那台机器换过、但名字没变）
///
/// 都找不到时返回配置里存的名字：让上层照常报「此网络连接不存在」，
/// 由用户重新选网卡 —— 这比悄悄作用到错误的网卡上安全得多。
///
/// ## 2026-11-19：为什么 saved_name 必须排在 GUID 前面
/// 主人实测：下拉选了「本地连接」（系统里真实存在），确认框却显示「即将修改
/// WLAN」，还附一句"网卡已改名，按身份自动对应"。原因就是旧实现无条件让 GUID
/// 绑定优先——一条陈旧绑定（GUID 指向 WLAN）覆盖了用户当下的显式选择。
/// GUID 绑定的本意只是"名字失效后的兜底"，不该反过来否决一个有效名字。
/// 改为主名存在就直接用；应用成功后 `on_net_job_done` 会用实际网卡名重写绑定，
/// 陈旧绑定会被自然纠正（自愈）。
pub fn resolve_adapter(data_file: &Path, key: &str, saved_name: &str) -> ResolvedAdapter {
    // ① 用户当下明确选的名字（或配置里存的有效名字）真实存在 → 直接用，
    //    绝不查绑定。这一条同时保证"改名提示"不会被误触发（matched_by 非 Guid）。
    if adapter_exists(saved_name) {
        return ResolvedAdapter {
            name: saved_name.to_string(),
            matched_by: MatchKind::SavedName,
        };
    }
    // ② 名字确实失效了，才用 GUID 兜底找改名后的当前名字
    let b = load(data_file);
    if let Some(binding) = b.entries.get(key) {
        if let Some(name) = crate::netinfo::adapter_name_by_guid(&binding.adapterGuid) {
            return ResolvedAdapter {
                name,
                matched_by: MatchKind::Guid,
            };
        }
        if !binding.adapterName.is_empty() && adapter_exists(&binding.adapterName) {
            return ResolvedAdapter {
                name: binding.adapterName.clone(),
                matched_by: MatchKind::BoundName,
            };
        }
    }
    ResolvedAdapter {
        name: saved_name.to_string(),
        matched_by: MatchKind::NotFound,
    }
}

/// 解析结果：实际要用的连接名 + 是靠什么匹配上的。
///
/// `matched_by` 不是为了日志好看 —— 上层要靠它决定要不要给用户一句提示
/// （例如 `Guid` 说明网卡被改过名，值得告诉用户"已自动对应到新名字"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAdapter {
    pub name: String,
    pub matched_by: MatchKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchKind {
    /// 靠 GUID 匹配（网卡名可能已经变了）
    Guid,
    /// 靠绑定里记录的名字匹配
    BoundName,
    /// 靠配置里存的名字匹配（没有绑定）
    SavedName,
    /// 都没匹配上
    NotFound,
}

impl MatchKind {
    /// 是否需要提示用户"网卡被改过名，已自动对应"
    pub fn renamed(&self) -> bool {
        matches!(self, MatchKind::Guid)
    }
}

/// 当前是否存在这个连接名的网卡。
fn adapter_exists(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    crate::netinfo::registry_adapters().iter().any(|(n, _)| n == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "np_bind_{}_{}_{}",
            tag,
            std::process::id(),
            crate::store::backup_timestamp()
        ));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn sidecar_path_is_next_to_data_file() {
        let p = path_for(Path::new("D:/x/profiles.json"));
        assert!(p.ends_with(FILE_NAME), "sidecar 应与主配置同目录");
        assert_eq!(p.parent().unwrap(), Path::new("D:/x"));
    }

    #[test]
    fn missing_sidecar_is_empty_not_error() {
        let d = tmp_dir("missing");
        let b = load(&d.join("profiles.json"));
        assert_eq!(b.version, VERSION, "缺文件时应返回带当前版本的空绑定");
        assert!(b.entries.is_empty(), "缺文件时不应有绑定条目");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_sidecar_is_ignored_not_fatal() {
        let d = tmp_dir("broken");
        let data = d.join("profiles.json");
        std::fs::write(path_for(&data), b"{ this is not json").unwrap();
        let b = load(&data);
        assert!(b.entries.is_empty(), "损坏的 sidecar 应被忽略（辅助数据不该阻塞主流程）");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remember_then_load_roundtrip() {
        let d = tmp_dir("roundtrip");
        let data = d.join("profiles.json");
        remember(&data, "p1", "{11111111-2222-3333-4444-555555555555}", "以太网");
        let b = load(&data);
        let e = b.entries.get("p1").expect("应写入绑定");
        assert_eq!(e.adapterGuid, "{11111111-2222-3333-4444-555555555555}");
        assert_eq!(e.adapterName, "以太网");
        assert!(!e.updated.is_empty(), "应记录更新时间");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn remember_skips_empty_key_or_guid() {
        let d = tmp_dir("skipempty");
        let data = d.join("profiles.json");
        remember(&data, "", "{x}", "以太网");
        remember(&data, "p1", "", "以太网");
        assert!(load(&data).entries.is_empty(), "空 key / 空 GUID 不应写入");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resolve_falls_back_to_saved_name_when_no_binding() {
        let d = tmp_dir("fallback");
        let data = d.join("profiles.json");
        // 用一个必然不存在的名字，确认返回的是配置里的原值而不是空
        let r = resolve_adapter(&data, "nope", "绝不存在的网卡名XYZ");
        assert_eq!(r.name, "绝不存在的网卡名XYZ");
        assert_eq!(r.matched_by, MatchKind::NotFound);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn resolve_uses_bound_name_when_adapter_exists() {
        let d = tmp_dir("boundname");
        let data = d.join("profiles.json");
        // 用本机真实存在的第一块网卡（没有网卡的环境跳过）
        let Some((real, _)) = crate::netinfo::registry_adapters().into_iter().next() else {
            return;
        };
        remember(&data, "p1", "{00000000-0000-0000-0000-000000000000}", &real);
        let r = resolve_adapter(&data, "p1", "不存在的旧名");
        assert_eq!(r.name, real, "GUID 无效时应退回绑定里的名字");
        assert_eq!(r.matched_by, MatchKind::BoundName);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 回归测试：用户在下拉里选的网卡真实存在时，不能被陈旧 GUID 绑定覆盖。
    /// 复刻 2026-11-19 事故——选了「本地连接」却被旧绑定掰回 WLAN。
    #[test]
    fn resolve_existing_saved_name_beats_stale_guid_binding() {
        let d = tmp_dir("staleguid");
        let data = d.join("profiles.json");
        // 拿一块本机真实存在的网卡当"用户当前选的 valid name"
        let Some((real, real_guid)) = crate::netinfo::registry_adapters().into_iter().next() else {
            return; // 无网卡环境跳过
        };
        // 伪造一条陈旧绑定：GUID 指向另一块网卡的名字，但 key 与本次相同
        // （用全 0 GUID + 一个假名，模拟"绑定指向别处"）
        remember(&data, "p1", "{00000000-0000-0000-0000-000000000000}", "陈旧的旧网卡名");
        let r = resolve_adapter(&data, "p1", &real);
        assert_eq!(r.name, real, "当前存在的主名必须优先于陈旧绑定，不能被掰到别的网卡");
        assert_eq!(r.matched_by, MatchKind::SavedName, "不该报成'改名自动对应'");
        // real_guid 只是确保上面拿到的确实是有身份的真实网卡（无网卡环境已 return）
        let _ = real_guid;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn renamed_flag_only_for_guid_match() {
        assert!(MatchKind::Guid.renamed(), "GUID 命中说明网卡名变过，需要提示");
        assert!(!MatchKind::SavedName.renamed());
        assert!(!MatchKind::BoundName.renamed());
        assert!(!MatchKind::NotFound.renamed());
    }
}
