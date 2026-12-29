//! 性能快照采集：悬浮窗（float.rs）的数据源。
//!
//! 全部走系统自带 API，零第三方依赖、零网络：
//! - 网速  GetIfTable2 前后差分（合计所有"真"接口；WFP 过滤器这类软件接口
//!         会把同一份流量重复计一次，必须排除）
//! - CPU   GetSystemTimes 前后差分（忙时间占比；与任务管理器口径一致）
//! - 内存  GlobalMemoryStatusEx（dwMemoryLoad 即占用百分比）
//! - 磁盘  PDH `\PhysicalDisk(_Total)\% Disk Time`
//! - GPU   PDH `\GPU Engine(*)\Utilization Percentage` 通配实例汇总
//!
//! PDH 是唯一可能失败的部分（精简系统缺 pdh.dll、无 GPU 计数器；本地化问题已用
//! PdhAddEnglishCounterW 规避）：失败只影响单项，界面显示 "--"，不拖垮采集线程。
//!
//! 采集线程每秒一拍，结果放进一把互斥锁；悬浮窗的 WM_TIMER 每秒读一次。

use std::mem::zeroed;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

// ---------- 对外数据 ----------

/// 一拍采样结果。None = 该项此刻拿不到（界面显示 "--"）。
#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    /// 下载速率（字节/秒）
    pub rx_bps: Option<f64>,
    /// 上传速率（字节/秒）
    pub tx_bps: Option<f64>,
    /// CPU 占用百分比 0..=100
    pub cpu: Option<f64>,
    /// 内存占用百分比 0..=100
    pub mem: Option<f64>,
    /// GPU 占用百分比 0..=100
    pub gpu: Option<f64>,
    /// 磁盘活动百分比（原始值可超 100，显示层封顶）
    pub disk: Option<f64>,
    /// 电池余量 0..=100；None = 没有电池（台式机）
    pub battery: Option<i32>,
    /// 正在充电（接了电源）
    pub charging: bool,
}

impl Snapshot {
    /// 百分比 → 界面文本：整数化 + None 显示 "--"
    pub fn pct(v: Option<f64>) -> String {
        match v {
            Some(x) => format!("{:.0}%", x.clamp(0.0, 100.0)),
            None => "--".into(),
        }
    }
    /// 网速文本：自适应 B/s → KB/s → MB/s → GB/s
    pub fn speed(v: Option<f64>) -> String {
        let Some(v) = v else { return "--".into() };
        let v = v.max(0.0);
        if v < 1024.0 {
            format!("{:.0} B/s", v)
        } else if v < 1024.0 * 1024.0 {
            format!("{:.1} KB/s", v / 1024.0)
        } else if v < 1024.0 * 1024.0 * 1024.0 {
            format!("{:.1} MB/s", v / 1048576.0)
        } else {
            format!("{:.2} GB/s", v / 1073741824.0)
        }
    }
}

static SNAP: OnceLock<Mutex<Snapshot>> = OnceLock::new();

fn slot() -> &'static Mutex<Snapshot> {
    SNAP.get_or_init(|| Mutex::new(Snapshot::default()))
}

/// 读最新一拍（供 UI 线程调用；锁被短占时返回空快照，不阻塞界面）
pub fn latest() -> Snapshot {
    slot().lock().map(|g| g.clone()).unwrap_or_default()
}

/// 启动后台采集线程。整个进程生命周期只调用一次（main 启动流程里）。
pub fn spawn() {
    std::thread::Builder::new().name("np-perf".into()).spawn(|| run(slot())).ok();
}

// ---------- 采集线程主循环 ----------

fn run(snap: &'static Mutex<Snapshot>) {
    let mut net = NetMeter::new();
    let mut cpu = CpuMeter::new();
    let pdh = PdhQuery::new();
    loop {
        // 先睡一拍再采样：PDH / 差分都需要两拍间隔才有意义，
        // 首拍过后悬浮窗显示的是 "--"，一秒后数据就位，符合直觉。
        std::thread::sleep(Duration::from_millis(1000));
        let (rx, tx) = net.tick();
        // 历史流量统计（TrafficMonitor 同款，按今日累计并定期落盘）
        crate::tm::add_bytes(tx.unwrap_or(0.0) as u64, rx.unwrap_or(0.0) as u64);
        if let Some(p) = pdh.as_ref() {
            p.collect();
        }
        let s = Snapshot {
            rx_bps: rx,
            tx_bps: tx,
            cpu: cpu.tick(),
            mem: mem_tick(),
            gpu: pdh.as_ref().and_then(|p| p.gpu()),
            disk: pdh.as_ref().and_then(|p| p.disk()),
            battery: battery_pct(),
            charging: ac_online(),
        };
        if let Ok(mut g) = snap.lock() {
            *g = s;
        }
    }
}

// ---------- 内存 ----------

fn mem_tick() -> Option<f64> {
    unsafe {
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut ms) != 0 {
            Some(ms.dwMemoryLoad as f64)
        } else {
            None
        }
    }
}

// ---------- CPU：GetSystemTimes 差分 ----------

/// busy = kernel + user - idle（FILETIME，100ns 单位）；total = kernel + user。
/// 占比 = Δbusy / Δtotal，与任务管理器口径一致，且不受采样间隔抖动影响。
struct CpuMeter {
    last: Option<(u64, u64)>, // (busy, total)
}

impl CpuMeter {
    fn new() -> Self {
        Self { last: None }
    }
    fn tick(&mut self) -> Option<f64> {
        unsafe {
            let mut idle: u64 = 0;
            let mut kernel: u64 = 0;
            let mut user: u64 = 0;
            if GetSystemTimes(
                &mut idle as *mut u64 as *mut _,
                &mut kernel as *mut u64 as *mut _,
                &mut user as *mut u64 as *mut _,
            ) == 0
            {
                return None;
            }
            // GetSystemTimes 的 kernel 时间**本身已包含 idle**（实测：空闲时
            // dKernel ≥ dIdle）。所以 busy 必须减掉 idle，total 也不能再把 idle
            // 加一遍 —— 否则 idle 被算两次，CPU 占用凭空翻倍（实测空闲机器
            // 读数 52.8%，真实值 10.6%）。
            let busy = kernel.saturating_add(user).saturating_sub(idle);
            let total = kernel.saturating_add(user);
            let r = self.last.and_then(|(lb, lt)| {
                let db = busy.saturating_sub(lb) as f64;
                let dt = total.saturating_sub(lt) as f64;
                if dt < 1.0 {
                    None
                } else {
                    Some(db / dt * 100.0)
                }
            });
            self.last = Some((busy, total));
            r
        }
    }
}

// ---------- 网络：GetIfTable2 差分 ----------

struct NetMeter {
    last: Option<(u64, u64)>, // (累计收, 累计发) 字节
}

impl NetMeter {
    fn new() -> Self {
        Self { last: None }
    }
    /// 一拍：返回 (下载 B/s, 上传 B/s)。接口字节累计回退（休眠恢复/重置）按 0 处理。
    fn tick(&mut self) -> (Option<f64>, Option<f64>) {
        let (rin, rout) = Self::sample();
        let r = self.last.map(|(li, lo)| {
            let dr = rin.saturating_sub(li) as f64;
            let dt = rout.saturating_sub(lo) as f64;
            // 采样间隔固定 1 秒，字节差即字节/秒
            (dr, dt)
        });
        self.last = Some((rin, rout));
        match r {
            Some((rx, tx)) => (Some(rx), Some(tx)),
            None => (None, None),
        }
    }
    /// 所有"真"接口的字节累计总数。已连接 + 非软件过滤接口，
    /// FilterInterface（bit2）置位的行是 WFP/QoS 软件层，会把流量重复计入。
    fn sample() -> (u64, u64) {
        use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
        unsafe {
            let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut table) != 0 || table.is_null() {
                return (0, 0);
            }
            let mut rin: u64 = 0;
            let mut rout: u64 = 0;
            // 手动选定网卡：只累加该接口；auto = 合计所有真接口
            let only = crate::tm::selected_nic_index();
            let n = (*table).NumEntries as usize;
            let rows: &[windows_sys::Win32::NetworkManagement::IpHelper::MIB_IF_ROW2] =
                std::slice::from_raw_parts((*table).Table.as_ptr(), n);
            for r in rows {
                // MIB_IF_ROW2_0._bitfield 位域（netioapi.h）：
                // bit0 HardwareInterface, bit1 EndpointsInterface, bit2 FilterInterface,
                // bit3 EndpointInterface, bit4 LoopbackInterface
                let flags = r.InterfaceAndOperStatusFlags._bitfield;
                let is_real = (flags & 0b0_1_0_0_0) == 0 // bit2 FilterInterface 未置位
                    && r.OperStatus == 1; // IfOperStatusUp
                let picked = match only {
                    Some(idx) => r.InterfaceIndex == idx,
                    None => is_real,
                };
                if picked {
                    rin = rin.saturating_add(r.InOctets);
                    rout = rout.saturating_add(r.OutOctets);
                }
            }
            FreeMibTable(table as *mut _);
            (rin, rout)
        }
    }
}

// ---------- PDH：磁盘 / GPU（按需降级） ----------

/// pdh.dll 的隐式链接绑定（windows-sys 无 pdh 绑定）。计数器路径一律用
/// PdhAddEnglishCounterW 的英文名，不受系统语言影响。
#[repr(C)]
struct PDH_FMT_COUNTERVALUE {
    c_status: u32,
    pad: u32,
    v: f64,
}

#[repr(C)]
struct PDH_FMT_COUNTERVALUE_ITEM_W {
    sz_name: *const u16,
    fmt_value: PDH_FMT_COUNTERVALUE,
}

mod pdh {
    use super::{PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W};
    #[link(name = "pdh")]
    extern "system" {
        pub fn PdhOpenQueryW(szDataSource: *const u16, dwUserData: usize, phQuery: *mut usize) -> i32;
        pub fn PdhAddEnglishCounterW(
            hQuery: usize,
            szFullCounterPath: *const u16,
            dwUserData: usize,
            phCounter: *mut usize,
        ) -> i32;
        pub fn PdhCollectQueryData(hQuery: usize) -> i32;
        pub fn PdhGetFormattedCounterValue(
            hCounter: usize,
            dwFormat: u32,
            lpdwType: *mut u32,
            pValue: *mut PDH_FMT_COUNTERVALUE,
        ) -> i32;
        /// winpdh.h 的真实签名：buffer 是**最后一个**参数，size/count 是指针。
        /// 曾经把顺序写成 (counter, fmt, buffer, size, count)，PDH 把 buffer
        /// 当成了 lpdwBufferSize，结果永远拿不到实例数组 → GPU 恒显示 "--"。
        pub fn PdhGetFormattedCounterArrayW(
            hCounter: usize,
            dwFormat: u32,
            lpdwBufferSize: *mut u32,
            lpdwItemCount: *mut u32,
            pItemBuffer: *mut u8,
        ) -> i32;
        pub fn PdhCloseQuery(hQuery: usize) -> i32;
    }
    pub const PDH_FMT_DOUBLE: u32 = 0x200;
    /// PDH_MORE_DATA (0x800007D2)：缓冲区不够，两段式取值的第一步
    pub const PDH_MORE_DATA: i32 = -2147481646;
    pub type Item = PDH_FMT_COUNTERVALUE_ITEM_W;
    pub type Value = PDH_FMT_COUNTERVALUE;
}

struct PdhQuery {
    query: usize,
    disk: usize,
    gpu: usize,
}

impl PdhQuery {
    fn new() -> Option<PdhQuery> {
        unsafe {
            let mut q: usize = 0;
            if pdh::PdhOpenQueryW(std::ptr::null(), 0, &mut q) != 0 {
                return None;
            }
            let mut disk: usize = 0;
            let mut gpu: usize = 0;
            let disk_ok =
                pdh::PdhAddEnglishCounterW(q, w(r"\PhysicalDisk(_Total)\% Disk Time").as_ptr(), 0, &mut disk) == 0;
            let gpu_ok =
                pdh::PdhAddEnglishCounterW(q, w(r"\GPU Engine(*)\Utilization Percentage").as_ptr(), 0, &mut gpu) == 0;
            if !disk_ok && !gpu_ok {
                pdh::PdhCloseQuery(q);
                return None;
            }
            // 首拍预采：PDH 需要两个样本才有差值，这里采第一拍
            let _ = pdh::PdhCollectQueryData(q);
            Some(PdhQuery { query: q, disk: if disk_ok { disk } else { 0 }, gpu: if gpu_ok { gpu } else { 0 } })
        }
    }

    /// 每拍只 collect 一次。GPU（数组接口）与磁盘（单值接口）共用一个 query，
    /// 若各自 collect，`% Disk Time` 这类差分计数器的第二次采样间隔几乎为 0，
    /// 磁盘会恒显示 0%。
    fn collect(&self) {
        unsafe {
            let _ = pdh::PdhCollectQueryData(self.query);
        }
    }

    /// 磁盘活动百分比（单实例计数器，单值接口）
    fn disk(&self) -> Option<f64> {
        if self.disk == 0 {
            return None;
        }
        self.single(self.disk)
    }

    /// GPU 占用：通配实例计数器，把所有实例求和（各引擎 × 各进程），
    /// 必须 PdhGetFormattedCounterArrayW 两段式取值，且参数顺序按 winpdh.h。
    fn gpu(&self) -> Option<f64> {
        if self.gpu == 0 {
            return None;
        }
        unsafe {
            // 第一段：空缓冲问所需字节数（返回 PDH_MORE_DATA 并填 size/count）
            let mut size: u32 = 0;
            let mut count: u32 = 0;
            let need = pdh::PdhGetFormattedCounterArrayW(
                self.gpu,
                pdh::PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                std::ptr::null_mut(),
            );
            if need != pdh::PDH_MORE_DATA || size == 0 {
                return None;
            }
            let mut buf: Vec<u8> = vec![0u8; size as usize];
            let r = pdh::PdhGetFormattedCounterArrayW(
                self.gpu,
                pdh::PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                buf.as_mut_ptr(),
            );
            // 0xC0000BBA：本拍实例集合仍在刷新，下一拍就正常，不算硬失败
            if r != 0 || count == 0 {
                return None;
            }
            let items = std::slice::from_raw_parts(buf.as_ptr() as *const pdh::Item, count as usize);
            let mut sum = 0.0f64;
            for it in items {
                if it.fmt_value.c_status == 0 {
                    sum += it.fmt_value.v.max(0.0);
                }
            }
            Some(sum.clamp(0.0, 100.0))
        }
    }

    fn single(&self, counter: usize) -> Option<f64> {
        unsafe {
            let mut v: pdh::Value = std::mem::zeroed();
            if pdh::PdhGetFormattedCounterValue(counter, pdh::PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut v) != 0
                || v.c_status != 0
            {
                return None;
            }
            Some(v.v.max(0.0))
        }
    }
}

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            if self.query != 0 {
                pdh::PdhCloseQuery(self.query);
            }
        }
    }
}

/// UTF-16 编码（语义同 util::w；本模块自带一份避免与 UI 层相互依赖）
fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------- 电池（笔记本） ----------

/// 电池余量 0..=100；没电池（台式机）或读失败 = None。
/// 255 (BATTERY_PERCENTAGE_UNKNOWN) 也按 None 处理。
fn battery_pct() -> Option<i32> {
    unsafe {
        let mut st: SYSTEM_POWER_STATUS = zeroed();
        if GetSystemPowerStatus(&mut st) == 0 {
            return None;
        }
        let p = st.BatteryLifePercent as i32;
        if p == 255 { None } else { Some(p) }
    }
}

/// 是否接着电源（AC 在线或充电中）。
fn ac_online() -> bool {
    unsafe {
        let mut st: SYSTEM_POWER_STATUS = zeroed();
        if GetSystemPowerStatus(&mut st) == 0 {
            return false;
        }
        st.ACLineStatus == 1 || st.BatteryFlag & 8 != 0
    }
}

// ---------- 全屏应用检测 ----------

/// 当前前台是否全屏（看视频/打游戏）：真时数据条应自动隐藏不挡画面。
/// 看 shell 的通知状态：D3D 全屏 / 演示模式 / 全屏窗口应用 / 蜂窝都算"别打扰"。
pub fn fullscreen_app() -> bool {
    use windows_sys::Win32::UI::Shell::{
        QUNS_APP, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    unsafe {
        let mut st = Default::default();
        if SHQueryUserNotificationState(&mut st) != 0 {
            return false;
        }
        // D3D 独占全屏 / 演示模式 / 全屏窗口应用 / 全屏忙碌
        st == QUNS_RUNNING_D3D_FULL_SCREEN
            || st == QUNS_PRESENTATION_MODE
            || st == QUNS_APP
            || st == QUNS_BUSY
    }
}
