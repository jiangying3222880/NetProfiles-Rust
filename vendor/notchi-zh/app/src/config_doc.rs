//! 统一配置文档：宿主 NetProfiles 与内置灵动岛共用一份 `profiles.json`。
//!
//! - 主配置：顶层键（`version` / `profiles` / `settings` / ...）
//! - 网卡绑定：`settings.rust.bindings`
//! - 灵动岛 70+ 项设置：`settings.rust.island`
//!
//! 运行数据（`data.json` / `clipboard.json` / `memo.json` / 流量历史）与日志
//! 各自独立，避免"清配置"顺手把用户数据删掉。
//!
//! 所有对 `profiles.json` 的读-改-写都持同一把进程内锁，串行化主窗口、
//! 设置页与灵动岛线程的写入，杜绝整份配置互相覆盖。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::{json, Value};

pub const NS_KEY: &str = "rust";
pub const KEY_BINDINGS: &str = "bindings";
pub const KEY_ISLAND: &str = "island";

/// 跨宿主与灵动岛线程共享的配置写锁。
pub static CONFIG_LOCK: Mutex<()> = Mutex::new(());

pub fn lock() -> MutexGuard<'static, ()> {
    CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 宿主主配置文件路径：与 `Store::resolve_data_file()` 同一规则（exe 同目录优先）。
/// `NP_CONFIG_FILE` 仅供隔离测试/冒烟验证覆盖路径，正常运行不设置。
pub fn host_config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NP_CONFIG_FILE") {
        let p = PathBuf::from(p);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let probe = dir.join("profiles.json");
            if probe.exists() || dir_writable(dir) {
                return probe;
            }
        }
    }
    let dir = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("NetProfiles");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("profiles.json")
}

fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(".np-write-probe");
    match std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// 读主配置文档；不存在或不可解析时返回空对象（不改动磁盘现场）。
pub fn read_doc() -> Value {
    let p = host_config_path();
    match std::fs::read_to_string(&p) {
        Ok(s) => serde_json::from_str(s.trim_start_matches('\u{feff}')).unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    }
}

/// 读 `settings.rust.<key>`；键不存在返回 None。
pub fn read_embedded(key: &str) -> Option<Value> {
    let _g = lock();
    read_doc().get("settings")?.get(NS_KEY)?.get(key).cloned()
}

/// 原子写回整个主配置文档（带 UTF-8 BOM，与宿主 `encode_store_data` 一致）。
/// 调用方需自行持有 [`CONFIG_LOCK`]。
pub fn write_doc(doc: &Value) -> Result<(), String> {
    let p = host_config_path();
    let text = serde_json::to_string_pretty(doc).map_err(|e| format!("序列化配置失败：{e}"))?;
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(text.as_bytes());
    atomic_write(&p, &bytes)
}

/// 在锁内把 `settings.rust.<key>` 设为 `value`：
/// 读磁盘最新 → 只替换这一处 → 原子写回。
pub fn write_embedded(key: &str, value: &Value) -> Result<(), String> {
    let _g = lock();
    let mut doc = read_doc();
    let obj = doc.as_object_mut().ok_or_else(|| "主配置不是 JSON 对象".to_string())?;
    let settings = obj.entry("settings").or_insert_with(|| json!({}));
    let settings = settings.as_object_mut().ok_or_else(|| "settings 节点不是 JSON 对象".to_string())?;
    let ns = settings.entry(NS_KEY).or_insert_with(|| json!({}));
    let ns = ns.as_object_mut().ok_or_else(|| "settings.rust 节点不是 JSON 对象".to_string())?;
    ns.insert(key.to_string(), value.clone());
    write_doc(&doc)
}

/// 把磁盘上最新的嵌入式键合并进待写出的文档：防止内存里的旧值覆盖
/// 灵动岛线程刚保存的设置或刚记住的网卡绑定。调用方应持有 [`CONFIG_LOCK`]。
pub fn merge_embedded_into(doc: &mut Value) {
    let disk = read_doc();
    let Some(src) = disk
        .get("settings")
        .and_then(|v| v.get(NS_KEY))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let Some(dst_settings) = doc.get_mut("settings").and_then(|v| v.as_object_mut()) else {
        return;
    };
    let dst_ns = dst_settings.entry(NS_KEY).or_insert_with(|| json!({}));
    let Some(dst_ns) = dst_ns.as_object_mut() else {
        return;
    };
    for (k, v) in src {
        dst_ns.insert(k.clone(), v.clone());
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "profiles.json".to_string());
    let tmp = dir.join(format!("{}.tmp-{}", stem, std::process::id()));
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
        f.write_all(bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
        f.sync_all().map_err(|e| format!("刷盘失败：{e}"))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("替换配置文件失败：{e}")
    })
}
