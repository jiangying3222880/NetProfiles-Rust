//! 数据层：profiles.json 读写（与 C# 版完全兼容，settings 原样透传）

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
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
                Ok(v) => {
                    data = v;
                    state = LoadState::Loaded;
                }
                Err(e) => {
                    // 解析失败 = 文件损坏：改名留证 + 明确警告 + 拒绝写入。
                    // 绝不能当空数据吞掉——否则界面照常显示空列表，
                    // 用户下一次保存就把原文件覆盖，全部配置永久丢失。
                    let backup = quarantine_corrupt(&file);
                    log_to_file(
                        &file,
                        &format!("配置文件解析失败：{}；留证文件：{}", e, backup.display()),
                    );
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
                RecoverOutcome::Restored { data: d, from, backup } => {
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
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION,
                };
                let icon = if matches!(&self.state, LoadState::Loaded) {
                    MB_ICONINFORMATION
                } else {
                    MB_ICONERROR
                };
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
            &format!(
                "加载配置：路径={} 状态={} 条数={}",
                self.data_file.display(),
                s,
                self.data.profiles.len()
            ),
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
        format!(
            "配置文件位置：{}\r\n注意：不在程序目录（程序目录不可写），配置文件保存在这里。",
            p
        )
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
        let out = encode_store_data(&self.data)?;
        atomic_write(&self.data_file, &out)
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
pub fn encode_store_data(data: &StoreData) -> Result<Vec<u8>, String> {
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(json.len() + 3);
    out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    out.extend_from_slice(json.as_bytes());
    Ok(out)
}

fn parent_dir(path: &Path) -> PathBuf {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn file_stem(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "profiles.json".to_string())
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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

/// 追加一行到数据目录下的 `NetProfiles-data.log`（尽力而为，失败不打扰用户）
fn log_to_file(data_file: &Path, msg: &str) {
    let p = parent_dir(data_file).join("NetProfiles-data.log");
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
    let body = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };
    serde_json::from_slice::<StoreData>(body).map_err(|e| e.to_string())
}

/// 损坏文件改名留证：`profiles.json` → `profiles.json.corrupt-<ts>`
fn quarantine_corrupt(file: &Path) -> PathBuf {
    let bak = file.with_extension(format!("json.corrupt-{}", unix_secs()));
    let _ = fs::rename(file, &bak);
    bak
}

/// 半截 tmp 改名留证：`profiles.json.tmp-<pid>` → `profiles.json.tmp-<pid>-broken-<ts>`
fn quarantine_broken_tmp(p: &Path) -> PathBuf {
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "profiles.json.tmp".to_string());
    let q = p.with_file_name(format!("{}-broken-{}", name, unix_secs()));
    let _ = fs::rename(p, &q);
    q
}

enum RecoverOutcome {
    None,
    Restored {
        data: StoreData,
        from: PathBuf,
        backup: Option<PathBuf>,
    },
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

    for p in list_tmp_candidates(&dir, &stem) {
        let bytes = match fs::read(&p) {
            Ok(b) => b,
            // 读不了（可能正被另一个实例写）→ 跳过，不动它
            Err(_) => continue,
        };
        match parse_store_data(&bytes) {
            Ok(d) if !d.profiles.is_empty() => {
                let mt = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                cands.push((p, bytes, d, mt));
            }
            Ok(_) => {
                // 解析成功但 profiles 为空 → 不是有效恢复候选（用户本来就没有配置），
                // 保持原样，不恢复也不改名
            }
            Err(_) => {
                // 半截 tmp：绝不恢复，改名留证
                let q = quarantine_broken_tmp(&p);
                log_to_file(
                    file,
                    &format!("发现无法解析的临时文件，已留证不恢复：{}", q.display()),
                );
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
                log_to_file(
                    file,
                    &format!("已从临时文件恢复配置：{}", p.display()),
                );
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
    let ok = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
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

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- 测试脚手架 ----------

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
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
        Store {
            data_file: dir.join("profiles.json"),
            data,
            state: LoadState::Loaded,
            notice: None,
        }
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
        assert!(
            backup.to_string_lossy().contains("corrupt-"),
            "留证文件名应带 corrupt- 标记：{}",
            backup.display()
        );
        assert!(!f.exists(), "损坏原文件应被改名留证");
        assert!(st.write_protected(), "Corrupt 必须进入写保护状态");
        let msg = st.startup_message().expect("Corrupt 必须弹窗");
        assert!(
            msg.0.contains(&backup.display().to_string()),
            "弹窗必须给出留证文件的真实路径，实际={}",
            msg.0
        );
        assert!(
            !msg.0.contains(".bak 备份或导入恢复"),
            "弹窗不能再指向不存在的 .bak 备份，实际={}",
            msg.0
        );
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
        assert!(
            ts.chars().all(|c| c.is_ascii_digit() || c == '-'),
            "只能含数字与分隔符，实际={}",
            ts
        );
        let y: i64 = ts[0..4].parse().expect("年份应可解析");
        assert!(y >= 2024, "年份应合理，实际={}", ts);
    }

    #[test]
    fn backup_paths_do_not_collide() {
        let dir = temp_dir("bak-name");
        let src = dir.join("profiles.json");
        let a = backup_file_path(&src);
        assert!(
            a.to_string_lossy().contains(".bak-"),
            "备份名应含 .bak-，实际={}",
            a.display()
        );
        fs::write(&a, b"x").expect("写备份失败");
        let b = backup_file_path(&src);
        assert_ne!(a, b, "同秒内两次备份不能同名：{} / {}", a.display(), b.display());
    }
}
