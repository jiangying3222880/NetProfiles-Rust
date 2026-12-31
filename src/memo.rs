//! 常用地址备忘录：NTP 服务器、单位设备、平台地址……
//!
//! 为什么单独一个文件、一个窗口，而不是塞进配置列表：
//! 配置列表是"用来切网卡的"（有 IP/掩码/网关，双击就改网卡），
//! 备忘是"用来查的"（只读信息，双击复制）。混在一起，用户新建一条备忘
//! 就可能误点到"应用配置"，把网卡改了——这是危险的耦合。
//!
//! 存储：与 profiles.json 同目录的 memo.json，原子写，损坏则隔离后重建。

use crate::theme;
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::mem::zeroed;
use std::path::PathBuf;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    EM_SETSEL, HDM_GETITEMRECT, LVCFMT_LEFT, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_PARAM, LVIF_TEXT,
    LVIR_BOUNDS, LVITEMW, LVM_DELETEALLITEMS, LVM_GETHEADER, LVM_GETITEMRECT, LVM_GETITEMW, LVM_GETNEXTITEM,
    LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEM, LVNI_SELECTED, LVS_EX_DOUBLEBUFFER,
    LVS_EX_FULLROWSELECT, LVS_EX_GRIDLINES, LVS_REPORT, LVS_SINGLESEL, NMITEMACTIVATE, NM_DBLCLK, NMTREEVIEWW,
    TVE_EXPAND, TVGN_CARET, TVGN_CHILD, TVGN_NEXT, TVGN_ROOT, TVIF_PARAM, TVIF_TEXT, TVI_LAST, TVI_ROOT,
    TVINSERTSTRUCTW, TVITEMW, TVM_DELETEITEM, TVM_ENSUREVISIBLE, TVM_EXPAND, TVM_GETITEMW, TVM_GETNEXTITEM,
    TVM_INSERTITEMW, TVM_SELECTITEM, TVN_SELCHANGEDW, TVS_FULLROWSELECT, TVS_HASBUTTONS, TVS_HASLINES, TVS_LINESATROOT,
    TVS_SHOWSELALWAYS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN, VK_TAB};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 920;
const CH: i32 = 500;

// 设备级控件
const IDC_SEARCH: i32 = 10;
const IDC_LIST: i32 = 11;
const IDC_SITE: i32 = 22;
const IDC_CAT: i32 = 12;
const IDC_NAME: i32 = 13;
const IDC_MODEL: i32 = 24;
const IDC_ADD: i32 = 16;
const IDC_SAVE: i32 = 17;
/// 基于当前表单另建一条（原条目不动）——现场同一单位很多相近设备，
/// 选中上一条改两个值就能存下一条，不用从头填。
const IDC_SAVE_AS: i32 = 23;
const IDC_DEL: i32 = 18;
const IDC_COPY: i32 = 19;
const IDC_PING: i32 = 20;
const IDC_CLOSE: i32 = 21;

// IP 条目级控件：一台设备可挂多条 IP，每条自带掩码/网关/备注。
// 编辑直接双击列表单元格完成（原地浮层编辑框），不再有下方输入框和按钮。
const IDC_IPLIST: i32 = 25;
const IDC_IP_DEL: i32 = 32;

/// ping 结果回传消息（后台线程 → UI 线程）
const WM_PING_DONE: u32 = WM_APP + 1;

/// 一条 IP 记录：一台设备可以有多条，每条自带掩码、网关和备注。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IpEntry {
    /// IP、域名、URL 都放这里
    #[serde(default)]
    pub addr: String,
    #[serde(default)]
    pub mask: String,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub note: String,
}

impl IpEntry {
    fn is_blank(&self) -> bool {
        self.addr.trim().is_empty()
            && self.mask.trim().is_empty()
            && self.gateway.trim().is_empty()
            && self.note.trim().is_empty()
    }
}

/// 一条备忘 = 一台设备（或一处服务），下面挂 N 条 IP。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Memo {
    #[serde(default)]
    pub id: String,
    /// 所属单位/客户（用于和配置名、分组做模糊匹配，例如"XX林业局"）
    #[serde(default)]
    pub site: String,
    /// 分类：NTP / DNS / 设备 / 平台 / 其它（自由文本，可输入新分类）
    #[serde(default)]
    pub category: String,
    /// 设备名称
    #[serde(default)]
    pub name: String,
    /// 设备型号
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub ips: Vec<IpEntry>,
}

impl Memo {
    /// 托盘悬停/结果弹框只需要一个代表地址：取第一条非空 IP。
    /// 没有 IP 时返回空串，调用方据此跳过该条。
    pub fn first_addr(&self) -> &str {
        self.ips.iter().find(|e| !e.addr.trim().is_empty()).map(|e| e.addr.trim()).unwrap_or("")
    }
}

/// 兼容层：能同时读旧格式（顶层 addr/note）和新格式（ips 数组）。
/// 新写入只用 Memo，不再写 addr/note，但老 memo.json 不会因为升级而丢数据。
#[derive(Default, Deserialize)]
struct LegacyMemo {
    #[serde(default)]
    id: String,
    #[serde(default)]
    site: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    addr: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    ips: Vec<IpEntry>,
}

impl From<LegacyMemo> for Memo {
    fn from(x: LegacyMemo) -> Self {
        let ips = if x.ips.is_empty() {
            if x.addr.trim().is_empty() && x.note.trim().is_empty() {
                Vec::new()
            } else {
                vec![IpEntry { addr: x.addr, note: x.note, ..Default::default() }]
            }
        } else {
            x.ips
        };
        Memo { id: x.id, site: x.site, category: x.category, name: x.name, model: x.model, ips }
    }
}

#[derive(Default, Deserialize)]
struct MemoFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    memos: Vec<LegacyMemo>,
}

static mut W: Option<HWND> = None;
static mut MEMOS: Vec<Memo> = Vec::new();
/// 当前编辑的是第几条（usize::MAX = 新建）
static mut SEL: usize = usize::MAX;
/// 当前表单正在编辑的 IP 草稿（点"保存修改"才落盘）
static mut FORM_IPS: Vec<IpEntry> = Vec::new();
/// 单元格原地编辑的浮层输入框（没有在编辑时为 None）
static mut CELL_EDIT: Option<HWND> = None;
/// 正在编辑的单元格坐标
static mut CELL_ROW: usize = usize::MAX;
static mut CELL_COL: usize = usize::MAX;
/// 提交编辑中：用来屏蔽"销毁编辑框触发的 WM_KILLFOCUS 又回调一次提交"
static mut CELL_COMMITTING: bool = false;
static mut FILTER: String = String::new();
/// 备忘缓存：托盘悬停要频繁取，不能每次都读盘。窗口保存时置空失效。
static mut CACHE: Option<Vec<Memo>> = None;

/// 树节点里"单位"分组用的虚拟下标（不是 MEMOS 的下标）
const NODE_GROUP: usize = usize::MAX - 1;
/// 空单位条目的分组名。注意这只是显示名，匹配时仍按"没有单位"处理。
const NO_SITE: &str = "（未填单位）";

/// 应用配置后待自动展开的单位（小写入，窗口没开时先记下，打开时兑现）。
/// 存的是小写原文，不是配置下标：托盘悬停、配置改删都不会让它失效。
static mut PENDING_SITE: String = String::new();

/// 取全部备忘（带缓存）。悬停窗、应用结果弹框都用它，避免每次读文件。
pub fn all() -> Vec<Memo> {
    unsafe {
        if (*std::ptr::addr_of!(CACHE)).is_none() {
            let v = load();
            CACHE = Some(v);
        }
        (*std::ptr::addr_of!(CACHE)).clone().unwrap_or_default()
    }
}

/// 让缓存失效（备忘窗口保存/删除后调用）
pub fn invalidate_cache() {
    unsafe {
        CACHE = None;
    }
}

/// 单位名与配置提示串是否算同一单位（纯函数，便于单测）。
/// 双向包含：配置名「XX林业局-办公网」能匹配备忘里的「XX林业局」，
/// 反过来备忘写全称、配置写简称也能命中。两边都空白时不算命中，
/// 否则所有没填单位的备忘都会被"匹配"上。
fn site_key_matches(site: &str, hint_lower: &str) -> bool {
    let site = site.trim().to_lowercase();
    !site.is_empty()
        && !hint_lower.trim().is_empty()
        && (hint_lower.contains(&site) || site.contains(hint_lower.trim()))
}

/// 单条备忘是否属于某个单位提示串
fn site_matches(m: &Memo, hint_lower: &str) -> bool {
    site_key_matches(&m.site, hint_lower)
}

/// 左侧配置选中/应用后调用：自动展开并选中该单位对应的备忘分组。
///
/// 窗口没开时只记下单位名；下次打开窗口会自动展开对应节点。
/// 这样"先切配置、再看备忘"的现场流程不用多点一步。
pub fn reveal_site(hint: &str) {
    let key = hint.trim().to_lowercase();
    if key.is_empty() {
        return;
    }
    unsafe {
        PENDING_SITE = key;
        if !h().is_null() {
            focus_site(&(*std::ptr::addr_of!(PENDING_SITE)).clone());
        }
    }
}

/// 按"单位"匹配备忘：备忘录的 site 与给定的配置名/分组互相包含即算命中。
///
/// 为什么用双向包含而不是精确相等：
/// 配置名常写成「XX林业局-办公网」「XX林业局 调试」，用户填的 site 只会写「XX林业局」；
/// 反过来也有用户 site 写全称、配置名写简称的情况。双向包含两边都能命中，
/// 又不会像"模糊搜索"那样把无关条目扯进来。
pub fn memos_for_site(hint: &str, limit: usize) -> Vec<Memo> {
    let hint = hint.trim().to_lowercase();
    if hint.is_empty() {
        return Vec::new();
    }
    all().into_iter().filter(|m| site_matches(m, &hint)).take(limit).collect()
}

unsafe fn h() -> HWND {
    match &*std::ptr::addr_of!(W) {
        Some(x) => *x,
        None => std::ptr::null_mut(),
    }
}

fn memo_file() -> PathBuf {
    let base = crate::store::Store::resolve_data_file();
    base.parent().map(|p| p.join("memo.json")).unwrap_or_else(|| PathBuf::from("memo.json"))
}

/// 首次运行的预置条目：现场最常问的就是"这台单位的 NTP 是多少"。
/// 预置只是起点，用户可以随时删改。
fn defaults() -> Vec<Memo> {
    let mk = |cat: &str, name: &str, addr: &str, note: &str| Memo {
        id: format!("m{}", addr.replace('.', "")),
        site: String::new(),
        category: cat.to_string(),
        name: name.to_string(),
        model: String::new(),
        ips: vec![IpEntry { addr: addr.to_string(), note: note.to_string(), ..Default::default() }],
    };
    let mut v = vec![
        mk("NTP", "阿里云 NTP", "ntp.aliyun.com", "公网可用，国内延迟低"),
        mk("NTP", "腾讯云 NTP", "time.cloud.tencent.com", "公网可用"),
        mk("NTP", "国家授时中心", "ntp.ntsc.ac.cn", "中科院国家授时中心"),
        mk("NTP", "Windows 默认", "time.windows.com", "系统自带，偶尔不稳"),
        mk("DNS", "阿里 DNS", "223.5.5.5", "主用"),
        mk("DNS", "腾讯 DNS", "119.29.29.29", "公网 DNS"),
        mk("DNS", "114 DNS", "114.114.114.114", "公网 DNS"),
    ];
    // 预置一条"多 IP"示例，打开就能看懂一台设备怎么挂多个地址
    if let Some(m) = v.iter_mut().find(|m| m.name == "阿里 DNS") {
        m.ips.push(IpEntry { addr: "223.6.6.6".into(), note: "备用".into(), ..Default::default() });
    }
    v
}

fn load() -> Vec<Memo> {
    let f = memo_file();
    if !f.exists() {
        let v = defaults();
        let _ = save_to(&f, &v);
        return v;
    }
    match std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<MemoFile>(&b).ok()) {
        Some(mf) => {
            // 旧格式（顶层 addr/note）在这里统一转成一条 IpEntry；
            // 空白 IP 行直接丢掉，避免升级后界面里出现一堆空行。
            mf.memos
                .into_iter()
                .map(Memo::from)
                .filter(|m| !m.name.trim().is_empty() || !m.ips.is_empty())
                .map(|mut m| {
                    m.ips.retain(|e| !e.is_blank());
                    m
                })
                .collect()
        }
        None => {
            // 损坏：留证据再重建，绝不静默覆盖用户数据
            let bak = f.with_extension(format!("corrupt-{}", now_stamp()));
            let _ = std::fs::rename(&f, &bak);
            log_line(&format!("地址备忘文件损坏，已备份为 {}，本次从空表开始", bak.display()));
            Vec::new()
        }
    }
}

fn save_to(path: &std::path::Path, memos: &[Memo]) -> Result<(), String> {
    let body = serde_json::json!({ "schema": 2, "memos": memos });
    let text = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
    crate::store::atomic_write(path, text.as_bytes())
}

unsafe fn persist() {
    let memos = (*std::ptr::addr_of!(MEMOS)).clone();
    let f = memo_file();
    if let Err(e) = save_to(&f, &memos) {
        MessageBoxW(h(), w(&format!("保存失败：{}", e)).as_ptr(), w("地址备忘").as_ptr(), MB_ICONERROR);
    }
}

fn matches(m: &Memo, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let q = q.to_lowercase();
    if m.site.to_lowercase().contains(&q)
        || m.category.to_lowercase().contains(&q)
        || m.name.to_lowercase().contains(&q)
        || m.model.to_lowercase().contains(&q)
    {
        return true;
    }
    m.ips.iter().any(|e| {
        e.addr.to_lowercase().contains(&q)
            || e.mask.to_lowercase().contains(&q)
            || e.gateway.to_lowercase().contains(&q)
            || e.note.to_lowercase().contains(&q)
    })
}

unsafe fn insert_tree_item(tv: HWND, parent: HWND, text: &str, param: usize) -> HWND {
    let mut t = w(text);
    let mut item: TVITEMW = zeroed();
    item.mask = (TVIF_TEXT | TVIF_PARAM) as u32;
    item.pszText = t.as_mut_ptr();
    item.cchTextMax = t.len() as i32;
    item.lParam = param as isize;
    let mut ins: TVINSERTSTRUCTW = zeroed();
    ins.hParent = parent as isize;
    ins.hInsertAfter = TVI_LAST;
    ins.Anonymous.item = item;
    SendMessageW(tv, TVM_INSERTITEMW, 0, &ins as *const _ as isize) as HWND
}

/// 读树节点文字（用于按单位名做联动匹配）
unsafe fn tree_item_text(tv: HWND, node: HWND) -> String {
    let mut buf = [0u16; 512];
    let mut item: TVITEMW = zeroed();
    item.hItem = node as isize;
    item.mask = TVIF_TEXT as u32;
    item.pszText = buf.as_mut_ptr();
    item.cchTextMax = buf.len() as i32;
    SendMessageW(tv, TVM_GETITEMW, 0, &mut item as *mut _ as isize);
    from_wide(buf.as_ptr())
}

/// 按 单位 → 分类 → 条目 三级重建整棵树。
///
/// 根节点文字末尾带「（N）」计数；条目的 lParam 直接存 MEMOS 下标，
/// 所以单击/双击时不需要再维护"句柄 → 下标"的旁路映射。
unsafe fn refresh_tree() {
    let tv = GetDlgItem(h(), IDC_LIST);
    // 防御：WM_CREATE 早期若句柄还没就绪，直接跳过，避免把树画到空窗口上
    // （这正是旧版列表首次打开空白的根因）
    if tv.is_null() {
        return;
    }
    SendMessageW(tv, TVM_DELETEITEM, 0, TVI_ROOT as isize);

    let qv = (*std::ptr::addr_of!(FILTER)).clone();
    let memos = &*std::ptr::addr_of!(MEMOS);
    // 先按单位聚合，保持原始顺序；没有单位的统一进「未填单位」根节点
    let mut sites: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, m) in memos.iter().enumerate() {
        if !matches(m, &qv) {
            continue;
        }
        let site = if m.site.trim().is_empty() { NO_SITE.to_string() } else { m.site.trim().to_string() };
        if let Some(g) = sites.iter_mut().find(|g| g.0 == site) {
            g.1.push(i);
        } else {
            sites.push((site, vec![i]));
        }
    }

    let pending = (*std::ptr::addr_of!(PENDING_SITE)).clone();
    for (site, idxs) in &sites {
        let root = insert_tree_item(tv, std::ptr::null_mut(), &format!("{}（{}）", site, idxs.len()), NODE_GROUP);

        let mut cats: Vec<(String, Vec<usize>)> = Vec::new();
        for i in idxs {
            let m = &memos[*i];
            let cat = if m.category.trim().is_empty() { "其它".to_string() } else { m.category.trim().to_string() };
            if let Some(c) = cats.iter_mut().find(|c| c.0 == cat) {
                c.1.push(*i);
            } else {
                cats.push((cat, vec![*i]));
            }
        }
        for (cat, kids) in &cats {
            let cnode = insert_tree_item(tv, root, &format!("{}（{}）", cat, kids.len()), NODE_GROUP);
            for i in kids {
                let m = &memos[*i];
                let text = match (m.first_addr(), m.ips.len()) {
                    ("", _) => m.name.clone(),
                    (a, 1) => format!("{}  —  {}", m.name, a),
                    // 多 IP 时给出数量提示，避免在树上看不出这台设备还有别的地址
                    (a, n) => format!("{}  —  {}  (+{} IP)", m.name, a, n - 1),
                };
                insert_tree_item(tv, cnode, &text, *i);
            }
            // 分类层恒展开：用户看到的是分组结构，点一下就能收起
            SendMessageW(tv, TVM_EXPAND, TVE_EXPAND as usize, cnode as isize);
        }

        // 有联动单位时只展开它，其余单位保持折叠——突出"当前现场"的备忘
        if pending.is_empty() || site_key_matches(site, &pending) {
            SendMessageW(tv, TVM_EXPAND, TVE_EXPAND as usize, root as isize);
        }
    }
    if !pending.is_empty() {
        focus_site(&pending);
    }
}

/// 找到匹配单位的根节点，展开整条分支并选中、滚动到可见。
unsafe fn focus_site(hint: &str) {
    let tv = GetDlgItem(h(), IDC_LIST);
    if tv.is_null() {
        return;
    }
    let mut root = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    while !root.is_null() {
        let text = tree_item_text(tv, root);
        // 去掉根节点末尾的「（N）」计数再匹配；单位名自己带括号也不影响
        let site = text.rsplit_once('（').map(|x| x.0).unwrap_or(&text);
        if site_key_matches(site, hint) {
            SendMessageW(tv, TVM_EXPAND, TVE_EXPAND as usize, root as isize);
            let mut c = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_CHILD as usize, root as isize) as HWND;
            while !c.is_null() {
                SendMessageW(tv, TVM_EXPAND, TVE_EXPAND as usize, c as isize);
                c = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_NEXT as usize, c as isize) as HWND;
            }
            SendMessageW(tv, TVM_SELECTITEM, TVGN_CARET as usize, root as isize);
            SendMessageW(tv, TVM_ENSUREVISIBLE, 0, root as isize);
            return;
        }
        root = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_NEXT as usize, root as isize) as HWND;
    }
}

/// 新建/另存为后，在树上选中刚写入的叶子并滚动到可见。
/// 否则用户存完看不到新条目在哪，会以为没保存上。
unsafe fn select_memo_node(target: usize) {
    let tv = GetDlgItem(h(), IDC_LIST);
    if tv.is_null() {
        return;
    }
    let mut root = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0) as HWND;
    while !root.is_null() {
        let mut cat_node = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_CHILD as usize, root as isize) as HWND;
        while !cat_node.is_null() {
            let mut leaf = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_CHILD as usize, cat_node as isize) as HWND;
            while !leaf.is_null() {
                let mut item: TVITEMW = zeroed();
                item.hItem = leaf as isize;
                item.mask = TVIF_PARAM as u32;
                SendMessageW(tv, TVM_GETITEMW, 0, &mut item as *mut _ as isize);
                if item.lParam as usize == target {
                    SendMessageW(tv, TVM_SELECTITEM, TVGN_CARET as usize, leaf as isize);
                    SendMessageW(tv, TVM_ENSUREVISIBLE, 0, leaf as isize);
                    return;
                }
                leaf = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_NEXT as usize, leaf as isize) as HWND;
            }
            cat_node = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_NEXT as usize, cat_node as isize) as HWND;
        }
        root = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_NEXT as usize, root as isize) as HWND;
    }
}

/// 当前树里选中的备忘下标；选中分组节点或没选中时返回 None
unsafe fn selected_memo_index() -> Option<usize> {
    let tv = GetDlgItem(h(), IDC_LIST);
    if tv.is_null() {
        return None;
    }
    let node = SendMessageW(tv, TVM_GETNEXTITEM, TVGN_CARET as usize, 0) as HWND;
    if node.is_null() {
        return None;
    }
    let mut item: TVITEMW = zeroed();
    item.hItem = node as isize;
    item.mask = TVIF_PARAM as u32;
    SendMessageW(tv, TVM_GETITEMW, 0, &mut item as *mut _ as isize);
    let idx = item.lParam as usize;
    if idx == NODE_GROUP || idx >= (*std::ptr::addr_of!(MEMOS)).len() {
        None
    } else {
        Some(idx)
    }
}

unsafe fn set_edit(id: i32, s: &str) {
    SetWindowTextW(GetDlgItem(h(), id), w(s).as_ptr());
}

unsafe fn get_edit(id: i32) -> String {
    let c = GetDlgItem(h(), id);
    let n = GetWindowTextLengthW(c);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn fill_form(i: usize) {
    let memos = &*std::ptr::addr_of!(MEMOS);
    match memos.get(i) {
        Some(m) => {
            set_edit(IDC_SITE, &m.site);
            set_edit(IDC_CAT, &m.category);
            set_edit(IDC_NAME, &m.name);
            set_edit(IDC_MODEL, &m.model);
            FORM_IPS = m.ips.clone();
            SEL = i;
            refresh_ip_list();
        }
        None => clear_form(),
    }
}

unsafe fn clear_form() {
    blank_form();
    SetFocus(GetDlgItem(h(), IDC_NAME));
}

/// 清空表单但不抢焦点：树上浏览分组时用，否则键盘上下键会被拽到输入框里
unsafe fn blank_form() {
    SEL = usize::MAX;
    set_edit(IDC_SITE, "");
    set_edit(IDC_CAT, "");
    set_edit(IDC_NAME, "");
    set_edit(IDC_MODEL, "");
    FORM_IPS.clear();
    refresh_ip_list();
}

unsafe fn ip_selected_index() -> Option<usize> {
    let lv = GetDlgItem(h(), IDC_IPLIST);
    if lv.is_null() {
        return None;
    }
    let row = SendMessageW(lv, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) as i32;
    if row < 0 {
        return None;
    }
    let mut it: LVITEMW = zeroed();
    it.mask = LVIF_PARAM as u32;
    it.iItem = row;
    if SendMessageW(lv, LVM_GETITEMW, 0, &mut it as *mut _ as isize) == 0 {
        return None;
    }
    let i = it.lParam as usize;
    if i < (*std::ptr::addr_of!(FORM_IPS)).len() {
        Some(i)
    } else {
        None
    }
}

/// IP 列表第 col 列对应的字段（0=IP 1=掩码 2=网关 3=备注）
fn ip_field(e: &IpEntry, col: usize) -> &str {
    match col {
        0 => &e.addr,
        1 => &e.mask,
        2 => &e.gateway,
        _ => &e.note,
    }
}

fn set_ip_field(e: &mut IpEntry, col: usize, v: String) {
    match col {
        0 => e.addr = v,
        1 => e.mask = v,
        2 => e.gateway = v,
        _ => e.note = v,
    }
}

/// 用 FORM_IPS 重建 IP 列表（IP / 掩码 / 网关 / 备注 四列）
unsafe fn refresh_ip_list() {
    // 重建会打乱控件，先把正在编辑的单元格收尾，否则会丢掉刚敲的内容
    commit_cell_edit();
    let lv = GetDlgItem(h(), IDC_IPLIST);
    if lv.is_null() {
        return;
    }
    SendMessageW(lv, LVM_DELETEALLITEMS, 0, 0);
    let ips = &*std::ptr::addr_of!(FORM_IPS);
    for (i, e) in ips.iter().enumerate() {
        let mut it: LVITEMW = zeroed();
        it.mask = (LVIF_TEXT | LVIF_PARAM) as u32;
        it.iItem = i as i32;
        it.lParam = i as isize;
        let mut t0 = w(&e.addr);
        it.pszText = t0.as_mut_ptr();
        let row = SendMessageW(lv, LVM_INSERTITEMW, 0, &it as *const _ as isize);
        for (c, text) in [&e.mask, &e.gateway, &e.note].iter().enumerate() {
            let mut t = w(text);
            let mut sub: LVITEMW = zeroed();
            sub.mask = LVIF_TEXT as u32;
            sub.iItem = row as i32;
            sub.iSubItem = (c + 1) as i32;
            sub.pszText = t.as_mut_ptr();
            SendMessageW(lv, LVM_SETITEM, 0, &sub as *const _ as isize);
        }
    }
}

/// 单元格矩形（相对列表客户区）。ListView 的 LVM_GETITEMRECT 只给整行，
/// 子项的左右边界要靠表头控件的 HDM_GETITEMRECT 拿。
unsafe fn cell_rect(lv: HWND, row: i32, col: i32) -> Option<(i32, i32, i32, i32)> {
    let mut rc: RECT = zeroed();
    rc.left = LVIR_BOUNDS as i32;
    if SendMessageW(lv, LVM_GETITEMRECT, row as usize, &mut rc as *mut _ as isize) == 0 {
        return None;
    }
    let hdr = SendMessageW(lv, LVM_GETHEADER, 0, 0) as HWND;
    if hdr.is_null() {
        return None;
    }
    let mut hr: RECT = zeroed();
    if SendMessageW(hdr, HDM_GETITEMRECT, col as usize, &mut hr as *mut _ as isize) == 0 {
        return None;
    }
    Some((hr.left, rc.top, hr.right, rc.bottom))
}

/// 在 (row, col) 上盖一个编辑框，直接改这一格。
/// 提交：回车 / Tab / 点别处；取消：Esc。
unsafe fn begin_cell_edit(row: usize, col: usize) {
    let lv = GetDlgItem(h(), IDC_IPLIST);
    if lv.is_null() {
        return;
    }
    commit_cell_edit();
    let Some(e) = (&*std::ptr::addr_of!(FORM_IPS)).get(row) else {
        return;
    };
    let text = ip_field(e, col).to_string();
    let Some((l, t, r, b)) = cell_rect(lv, row as i32, col as i32) else {
        return;
    };
    let hinst = GetModuleHandleW(null());
    let ed = CreateWindowExW(
        0,
        w("EDIT").as_ptr(),
        w(&text).as_ptr(),
        WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
        l,
        t,
        (r - l).max(20),
        (b - t).max(16),
        lv,
        std::ptr::null_mut(),
        hinst,
        null() as *const c_void,
    );
    if ed.is_null() {
        return;
    }
    apply_font(ed, crate::ui_main::ui_font());
    let old = SetWindowLongPtrW(ed, GWLP_WNDPROC, cell_edit_proc as *const () as isize);
    SetWindowLongPtrW(ed, GWLP_USERDATA, old);
    CELL_EDIT = Some(ed);
    CELL_ROW = row;
    CELL_COL = col;
    SendMessageW(ed, EM_SETSEL, 0, -1isize);
    SetFocus(ed);
}

/// 提交当前单元格编辑：写回草稿并收起编辑框。
unsafe fn commit_cell_edit() {
    let Some(ed) = *std::ptr::addr_of!(CELL_EDIT) else {
        return;
    };
    let row = CELL_ROW;
    let col = CELL_COL;
    // 先摘掉再销毁：DestroyWindow 会触发 WM_KILLFOCUS，
    // 不加这道闸会顺着回调再提交一次（重入）。
    CELL_COMMITTING = true;
    CELL_EDIT = None;
    CELL_ROW = usize::MAX;
    CELL_COL = usize::MAX;
    let text = get_text_of(ed).trim().to_string();
    if row < (*std::ptr::addr_of!(FORM_IPS)).len() {
        let e = &mut (&mut *std::ptr::addr_of_mut!(FORM_IPS))[row];
        set_ip_field(e, col, text);
    }
    DestroyWindow(ed);
    CELL_COMMITTING = false;
}

/// 取消当前单元格编辑（Esc）：内容丢弃，编辑框收起。
unsafe fn cancel_cell_edit() {
    let Some(ed) = *std::ptr::addr_of!(CELL_EDIT) else {
        return;
    };
    CELL_COMMITTING = true;
    CELL_EDIT = None;
    CELL_ROW = usize::MAX;
    CELL_COL = usize::MAX;
    DestroyWindow(ed);
    CELL_COMMITTING = false;
}

unsafe fn get_text_of(c: HWND) -> String {
    let n = GetWindowTextLengthW(c);
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = GetWindowTextW(c, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

/// 单元格编辑框的按键处理：回车提交、Esc 取消、Tab 提交并跳到下一列。
unsafe extern "system" fn cell_edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN if wp as u16 == VK_RETURN => {
            let (row, col) = (CELL_ROW, CELL_COL);
            commit_cell_edit();
            // 回车后跳到下一行同一列，连续录入不用再找位置
            let next = row + 1;
            if next < (*std::ptr::addr_of!(FORM_IPS)).len() {
                refresh_ip_list();
                begin_cell_edit(next, col);
            } else {
                refresh_ip_list();
            }
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_ESCAPE => {
            cancel_cell_edit();
            refresh_ip_list();
            return 0;
        }
        WM_KEYDOWN if wp as u16 == VK_TAB => {
            let (row, col) = (CELL_ROW, CELL_COL);
            commit_cell_edit();
            refresh_ip_list();
            // Tab 走下一列，末列回到下一行首列
            let (nr, nc) = if col < 3 { (row, col + 1) } else { (row + 1, 0) };
            if nr < (*std::ptr::addr_of!(FORM_IPS)).len() {
                begin_cell_edit(nr, nc);
            }
            return 0;
        }
        WM_KILLFOCUS if !*std::ptr::addr_of!(CELL_COMMITTING) => {
            // 点别处 = 提交，和 Excel 一致
            commit_cell_edit();
            refresh_ip_list();
            return 0;
        }
        _ => {}
    }
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    CallWindowProcW(std::mem::transmute(old), hwnd, msg, wp, lp)
}

/// 在列表末尾追加一条空 IP，并直接进入第一格编辑（双击空白处的效果）
unsafe fn append_blank_ip() {
    {
        let ips = &mut *std::ptr::addr_of_mut!(FORM_IPS);
        ips.push(IpEntry::default());
    }
    refresh_ip_list();
    let row = (*std::ptr::addr_of!(FORM_IPS)).len() - 1;
    begin_cell_edit(row, 0);
}

unsafe fn do_ip_del() {
    commit_cell_edit();
    let Some(i) = ip_selected_index() else {
        MessageBoxW(h(), w("先在 IP 列表里选中一行。").as_ptr(), w("地址备忘").as_ptr(), MB_ICONINFORMATION);
        return;
    };
    let ips = &mut *std::ptr::addr_of_mut!(FORM_IPS);
    if i < ips.len() {
        ips.remove(i);
    }
    refresh_ip_list();
}

unsafe fn do_add() {
    clear_form();
}

/// 读设备级字段 + IP 草稿；名称必填，且至少要有一条 IP 地址。
unsafe fn form_fields() -> Option<(String, String, String, String, Vec<IpEntry>)> {
    // 正在编辑的单元格先落草稿，否则"边改边点保存"会丢最后一格
    commit_cell_edit();
    let site = get_edit(IDC_SITE).trim().to_string();
    let cat = get_edit(IDC_CAT).trim().to_string();
    let name = get_edit(IDC_NAME).trim().to_string();
    let model = get_edit(IDC_MODEL).trim().to_string();
    let ips: Vec<IpEntry> = (*std::ptr::addr_of!(FORM_IPS)).clone().into_iter().filter(|e| !e.is_blank()).collect();
    if name.is_empty() || !ips.iter().any(|e| !e.addr.is_empty()) {
        MessageBoxW(
            h(),
            w("设备名称和至少一个 IP 地址不能为空。").as_ptr(),
            w("地址备忘").as_ptr(),
            MB_ICONINFORMATION,
        );
        return None;
    }
    Some((site, cat, name, model, ips))
}

fn make_memo(site: String, cat: String, name: String, model: String, ips: Vec<IpEntry>) -> Memo {
    Memo { id: format!("m{}", now_stamp()), site, category: cat, name, model, ips }
}

/// 保存后的公共收尾：落盘、失效缓存、重建树、选中刚写的那条
unsafe fn save_common(idx: usize, action: &str) {
    persist();
    invalidate_cache();
    refresh_tree();
    select_memo_node(idx);
    log_line(&format!("地址备忘：{}", action));
}

/// 纯判定：表里的设备名和原条目名不一致 → 当成新设备，绝不能覆盖原条目。
/// SEL 无效（点过"新增"）时也一律新增。
fn should_create_new(original_name: Option<&str>, form_name: &str) -> bool {
    match original_name {
        None => true,
        Some(s) => s.trim() != form_name.trim(),
    }
}

unsafe fn do_save() {
    let Some((site, cat, name, model, ips)) = form_fields() else {
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    let original = if SEL < memos.len() { Some(memos[SEL].name.clone()) } else { None };
    let create = should_create_new(original.as_deref(), &name);
    let idx = if create {
        memos.push(make_memo(site, cat, name.clone(), model, ips));
        memos.len() - 1
    } else {
        let m = &mut memos[SEL];
        m.site = site;
        m.category = cat;
        m.model = model;
        m.ips = ips;
        SEL
    };
    SEL = idx;
    let action = if create {
        format!("设备名改为「{}」，已自动新增条目（原条目保留）", name)
    } else {
        "已保存".to_string()
    };
    save_common(idx, &action);
}

/// 另存为：不管当前选中哪条，都把表单内容写成**新条目**，原条目一个字不动。
/// 现场同一单位几十台相近设备时，选中上一条改两个值再点这个，比从头填快得多。
unsafe fn do_save_as() {
    let Some((site, cat, name, model, ips)) = form_fields() else {
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    memos.push(make_memo(site, cat, name.clone(), model, ips));
    let idx = memos.len() - 1;
    SEL = idx;
    save_common(idx, &format!("已另存为新条目「{}」", name));
}

unsafe fn do_del() {
    let idx = selected_memo_index().or(if SEL != usize::MAX { Some(SEL) } else { None });
    let Some(i) = idx else {
        MessageBoxW(h(), w("先选中一条再删除。").as_ptr(), w("地址备忘").as_ptr(), MB_ICONINFORMATION);
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    if i >= memos.len() {
        return;
    }
    let name = memos[i].name.clone();
    let r = MessageBoxW(
        h(),
        w(&format!("确定删除「{}」？", name)).as_ptr(),
        w("删除备忘").as_ptr(),
        MB_ICONQUESTION | MB_YESNO,
    );
    if r != IDYES {
        return;
    }
    memos.remove(i);
    clear_form();
    persist();
    refresh_tree();
    log_line(&format!("地址备忘：已删除「{}」", name));
}

/// 复制/Ping 取哪个地址：IP 列表选中行 > 草稿第一条 > 树里选中设备的第一条
unsafe fn chosen_addr() -> String {
    commit_cell_edit();
    if let Some(i) = ip_selected_index() {
        if let Some(e) = (&*std::ptr::addr_of!(FORM_IPS)).get(i) {
            if !e.addr.is_empty() {
                return e.addr.clone();
            }
        }
    }
    if let Some(a) = (*std::ptr::addr_of!(FORM_IPS)).iter().find(|e| !e.addr.is_empty()).map(|e| e.addr.clone()) {
        return a;
    }
    selected_memo_index()
        .and_then(|i| (&*std::ptr::addr_of!(MEMOS)).get(i).map(|m| m.first_addr().to_string()))
        .unwrap_or_default()
}

unsafe fn do_copy() {
    let addr = chosen_addr();
    if addr.is_empty() {
        return;
    }
    set_clipboard(h(), &addr);
    log_line(&format!("地址备忘：已复制 {}", addr));
}

unsafe fn do_ping() {
    let addr = chosen_addr();
    if addr.is_empty() {
        return;
    }
    let hwnd = h() as usize;
    std::thread::spawn(move || {
        // 备忘里多是某单位的设备地址：从同网段网卡发包，别让 Tailscale/默认路由抢出口
        let src = crate::netinfo::source_ip_for_target(&addr);
        let out = crate::netinfo::ping_host_from(&addr, 1200, src.as_deref());
        let text = match out {
            crate::netinfo::PingOutcome::Reachable(ms) => format!("{} 可达，延迟 {} ms", addr, ms),
            crate::netinfo::PingOutcome::Unresolvable(e) => format!("{} 无法解析：{}", addr, e),
            crate::netinfo::PingOutcome::Unreachable => {
                format!("{} 无回应（1.2 秒超时）。设备禁 Ping 时也会这样，不代表服务不可用。", addr)
            }
        };
        PostMessageW(hwnd as HWND, WM_PING_DONE, 0, Box::into_raw(Box::new(text)) as LPARAM);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            // 必须先登记窗口句柄：build / refresh_tree 取控件都走 h()。
            // 旧版漏了这一步，WM_CREATE 期间 h() 返回空句柄 → 树画在空窗口上 →
            // 第一次打开"一条都没加载"（数据其实读到了，只是没渲染出来）。
            W = Some(hwnd);
            MEMOS = load();
            build(hwnd);
            refresh_tree();
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let code = (wp >> 16) & 0xFFFF;
            match id as i32 {
                IDC_SEARCH if code == EN_CHANGE_CODE as usize => {
                    FILTER = get_edit(IDC_SEARCH);
                    refresh_tree();
                }
                IDC_ADD => do_add(),
                IDC_SAVE => do_save(),
                IDC_SAVE_AS => do_save_as(),
                IDC_DEL => do_del(),
                IDC_COPY => do_copy(),
                IDC_PING => do_ping(),
                IDC_IP_DEL => do_ip_del(),
                IDC_CLOSE => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let nm = lp as *const windows_sys::Win32::UI::Controls::NMHDR;
            if nm.is_null() {
                return 0;
            }
            let id = (*nm).idFrom as i32;
            let code = (*nm).code;
            if id == IDC_IPLIST {
                if code == NM_DBLCLK {
                    // 双击单元格 → 原地编辑；双击列表空白处 → 追加一行并直接开编
                    let nmia = lp as *const NMITEMACTIVATE;
                    if nmia.is_null() {
                        return 0;
                    }
                    let row = (*nmia).iItem;
                    let col = (*nmia).iSubItem;
                    if row < 0 {
                        append_blank_ip();
                    } else {
                        let c = if col < 0 { 0 } else { (col as usize).min(3) };
                        begin_cell_edit(row as usize, c);
                    }
                }
            } else if id == IDC_LIST {
                if code == TVN_SELCHANGEDW {
                    let ntv = lp as *const NMTREEVIEWW;
                    let idx = if ntv.is_null() { usize::MAX } else { (*ntv).itemNew.lParam as usize };
                    if idx != NODE_GROUP && idx < (*std::ptr::addr_of!(MEMOS)).len() {
                        fill_form(idx);
                    } else {
                        // 点的是单位/分类节点：只清表单，不把焦点抢到输入框，
                        // 否则树上按上下键浏览会被打断
                        blank_form();
                    }
                } else if code == NM_DBLCLK {
                    do_copy();
                }
            }
            0
        }
        WM_PING_DONE => {
            let text = *Box::from_raw(lp as *mut String);
            MessageBoxW(hwnd, w(&text).as_ptr(), w("Ping 结果").as_ptr(), MB_ICONINFORMATION);
            0
        }
        WM_CTLCOLORSTATIC => {
            theme::style_static(wp as _, theme::CLR_TEXT);
            theme::bg_brush() as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            // 编辑框是 ListView 的子窗口，会随父窗口一起销毁；
            // 这里必须把静态句柄清掉，否则下次打开窗口会拿悬空句柄去提交。
            cancel_cell_edit();
            CELL_EDIT = None;
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 建控件（坐标是固定版式，窗口不可拉伸）
unsafe fn build(hwnd: HWND) {
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 10, 8, 430, 24, IDC_SEARCH);
    set_cue_in(hwnd, IDC_SEARCH, "搜索单位、分类、名称、型号、IP、备注");
    ctl_in(hwnd, "STATIC", "单位 → 分类 → 设备；单击设备载入，双击复制第一个 IP", 0, 0, 450, 12, 460, 18, -1);

    // 树状折叠：和主界面的配置树用同一套控件/样式，视觉与操作手感一致
    let tv = ctl_in(
        hwnd,
        "SysTreeView32",
        "",
        (TVS_HASLINES | TVS_LINESATROOT | TVS_HASBUTTONS | TVS_SHOWSELALWAYS | TVS_FULLROWSELECT | WS_TABSTOP) as u32,
        WS_EX_CLIENTEDGE,
        10,
        36,
        CW - 20,
        200,
        IDC_LIST,
    );
    apply_font(tv, crate::ui_main::ui_font());

    // 设备级字段
    ctl_in(hwnd, "STATIC", "单位", 0, 0, 10, 243, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 46, 240, 170, 24, IDC_SITE);
    set_cue_in(hwnd, IDC_SITE, "XX林业局（可留空）");
    ctl_in(hwnd, "STATIC", "分类", 0, 0, 224, 243, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 260, 240, 120, 24, IDC_CAT);
    set_cue_in(hwnd, IDC_CAT, "视频会议 / NTP…");
    ctl_in(hwnd, "STATIC", "名称", 0, 0, 388, 243, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 424, 240, 180, 24, IDC_NAME);
    set_cue_in(hwnd, IDC_NAME, "核心交换机");
    ctl_in(hwnd, "STATIC", "型号", 0, 0, 612, 243, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 648, 240, 262, 24, IDC_MODEL);
    set_cue_in(hwnd, IDC_MODEL, "RXM 1800 / S7706…");

    ctl_in(
        hwnd,
        "STATIC",
        "IP 列表：双击单元格直接修改，双击下方空白处新增一行；选中后点「删除 IP」移除",
        0,
        0,
        10,
        272,
        640,
        18,
        -1,
    );
    let lv = ctl_in(
        hwnd,
        "SysListView32",
        "",
        (LVS_REPORT | LVS_SINGLESEL | WS_TABSTOP) as u32,
        WS_EX_CLIENTEDGE,
        10,
        292,
        CW - 20,
        150,
        IDC_IPLIST,
    );
    for (i, (name, cx)) in [("IP / 域名", 180), ("掩码", 140), ("网关", 180), ("备注", 390)].iter().enumerate()
    {
        let mut col: LVCOLUMNW = zeroed();
        col.mask = (LVCF_TEXT | LVCF_WIDTH | LVCF_FMT) as u32;
        col.fmt = LVCFMT_LEFT;
        col.cx = crate::dpi::s(*cx);
        let mut t = w(name);
        col.pszText = t.as_mut_ptr();
        SendMessageW(lv, LVM_INSERTCOLUMNW, i as usize, &col as *const _ as isize);
    }
    SendMessageW(
        lv,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        0,
        (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES | LVS_EX_DOUBLEBUFFER) as isize,
    );

    btn_in(hwnd, 10, 456, 80, "新增设备", IDC_ADD);
    btn_in(hwnd, 94, 456, 88, "保存修改", IDC_SAVE);
    btn_in(hwnd, 186, 456, 104, "另存为新条目", IDC_SAVE_AS);
    btn_in(hwnd, 294, 456, 80, "删除设备", IDC_DEL);
    btn_in(hwnd, 378, 456, 80, "删除 IP", IDC_IP_DEL);
    btn_in(hwnd, 462, 456, 72, "复制 IP", IDC_COPY);
    btn_in(hwnd, 538, 456, 60, "Ping", IDC_PING);
    btn_in(hwnd, CW - 90, 456, 80, "关闭", IDC_CLOSE);
}

const EN_CHANGE_CODE: u32 = 0x0300;

unsafe fn ctl_in(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex: u32,
    x: i32,
    y: i32,
    wd: i32,
    ht: i32,
    id: i32,
) -> HWND {
    let hinst = GetModuleHandleW(null());
    let hctl = CreateWindowExW(
        ex,
        w(class).as_ptr(),
        w(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        crate::dpi::s(x),
        crate::dpi::s(y),
        crate::dpi::s(wd),
        crate::dpi::s(ht),
        parent,
        id as usize as *mut c_void,
        hinst,
        null() as *const c_void,
    );
    crate::dpi::register(hctl, x, y, wd, ht);
    // 无条件设字体：之前按 id != -1 过滤，导致所有纯文字标签（字段名、提示语）
    // 落到系统默认的宋体上，和按钮/输入框的微软雅黑混在一起，一眼就能看出不一致。
    apply_font(hctl, crate::ui_main::ui_font());
    hctl
}

unsafe fn btn_in(parent: HWND, x: i32, y: i32, wd: i32, text: &str, id: i32) {
    ctl_in(parent, "BUTTON", text, BS_PUSHBUTTON as u32 | WS_TABSTOP, 0, x, y, wd, 26, id);
}

unsafe fn set_cue_in(parent: HWND, id: i32, text: &str) {
    let c = GetDlgItem(parent, id);
    let t = w(text);
    SendMessageW(c, 0x1501 /* EM_SETCUEBANNER */, 1, t.as_ptr() as isize);
}

pub fn show(parent: HWND) {
    unsafe {
        if !h().is_null() {
            SetForegroundWindow(h());
            return;
        }
        let hinst = GetModuleHandleW(null());
        let class = w("NPMemoWnd");
        let mut wc: WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = theme::bg_brush();
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);

        let style = (WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU) as u32;
        let mut rc = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: crate::dpi::s(CW),
            bottom: crate::dpi::s(CH),
        };
        AdjustWindowRect(&mut rc, style, 0);
        let wd = rc.right - rc.left;
        let ht = rc.bottom - rc.top;
        let mut pr = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(parent, &mut pr);
        let x = pr.left + ((pr.right - pr.left) - wd) / 2;
        let y = pr.top + ((pr.bottom - pr.top) - ht) / 2;

        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            w("地址备忘").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x.max(0),
            y.max(0),
            wd,
            ht,
            parent,
            std::ptr::null_mut(),
            hinst,
            null() as *const c_void,
        );
        W = Some(hwnd);
        // 再刷一次：WM_CREATE 里控件刚创建就插入节点，个别情况下主题/字体初始化
        // 会把首批内容吞掉（表现就是"第一次打开是空的，搜一下又出来了"）。
        // 到这里窗口句柄和树控件都完全就绪，这次一定画得出来；幂等，代价几毫秒。
        refresh_tree();
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_all_fields() {
        let m = Memo {
            id: "1".into(),
            site: String::new(),
            category: "NTP".into(),
            name: "阿里云".into(),
            model: "S7706".into(),
            ips: vec![IpEntry {
                addr: "ntp.aliyun.com".into(),
                mask: "255.255.255.0".into(),
                note: "国内".into(),
                ..Default::default()
            }],
        };
        assert!(matches(&m, ""));
        assert!(matches(&m, "ntp"));
        assert!(matches(&m, "阿里"));
        assert!(matches(&m, "aliyun"));
        assert!(matches(&m, "S7706"));
        assert!(matches(&m, "255.255.255.0"));
        assert!(!matches(&m, "腾讯"));
    }

    #[test]
    fn save_uses_new_entry_when_name_changed() {
        // 名称改了必须新增，不能覆盖原条目——用户现场最在意的一条
        assert!(should_create_new(Some("RXM 1800"), "RXM 1800-2"));
        assert!(should_create_new(Some("RXM 1800"), " rxm 1800-2 "));
        // 名称没变就是覆盖修改
        assert!(!should_create_new(Some("RXM 1800"), "RXM 1800"));
        assert!(!should_create_new(Some(" RXM 1800 "), "RXM 1800"));
        // 点过"新增设备"或没选中，一律新增
        assert!(should_create_new(None, "RXM 1800"));
    }

    #[test]
    fn legacy_memo_migrates_to_ip_entry() {
        // 旧文件：顶层 addr/note；升级后必须变成一条 IpEntry，数据不能丢
        let old = r#"{"id":"m1","site":"吉安市政府","category":"视频会议","name":"RXM 1800","addr":"172.16.1.251","note":"MCU"}"#;
        let legacy: LegacyMemo = serde_json::from_str(old).unwrap();
        let m = Memo::from(legacy);
        assert_eq!(m.site, "吉安市政府");
        assert_eq!(m.ips.len(), 1);
        assert_eq!(m.ips[0].addr, "172.16.1.251");
        assert_eq!(m.ips[0].note, "MCU");
        assert!(m.ips[0].mask.is_empty() && m.ips[0].gateway.is_empty());
        assert_eq!(m.first_addr(), "172.16.1.251");
    }

    #[test]
    fn old_memo_file_loads_without_losing_rows() {
        // 用户盘上现存的 memo.json（schema 1，顶层 addr/note）必须整文件可读
        let old = r#"{
          "schema": 1,
          "memos": [
            {"id":"m1","site":"吉安市政府","category":"视频会议","name":"RXM 1800","addr":"172.16.1.251","note":"MCU"},
            {"id":"m2","site":"","category":"NTP","name":"阿里云 NTP","addr":"ntp.aliyun.com","note":""}
          ]
        }"#;
        let file: MemoFile = serde_json::from_str(old).unwrap();
        let rows: Vec<Memo> = file.memos.into_iter().map(Memo::from).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].ips.len(), 1);
        assert_eq!(rows[0].ips[0].addr, "172.16.1.251");
        assert_eq!(rows[0].ips[0].note, "MCU");
        assert_eq!(rows[1].first_addr(), "ntp.aliyun.com");
    }

    #[test]
    fn ip_cell_field_mapping_covers_four_columns() {
        // 原地编辑靠 (行, 列) 定位字段，四列必须一一对上，错了会写串列
        let mut e = IpEntry {
            addr: "1.1.1.1".into(),
            mask: "255.255.255.0".into(),
            gateway: "1.1.1.254".into(),
            note: "管理".into(),
        };
        assert_eq!(ip_field(&e, 0), "1.1.1.1");
        assert_eq!(ip_field(&e, 1), "255.255.255.0");
        assert_eq!(ip_field(&e, 2), "1.1.1.254");
        assert_eq!(ip_field(&e, 3), "管理");
        // 越界列按备注处理（双击通知偶尔给超界列，不能 panic）
        assert_eq!(ip_field(&e, 9), "管理");

        set_ip_field(&mut e, 0, "2.2.2.2".into());
        set_ip_field(&mut e, 3, "业务".into());
        assert_eq!(e.addr, "2.2.2.2");
        assert_eq!(e.note, "业务");
        // 改一列不能影响其它列
        assert_eq!(e.mask, "255.255.255.0");
        assert_eq!(e.gateway, "1.1.1.254");
    }

    #[test]
    fn multi_ip_roundtrip_keeps_each_note() {
        let m = Memo {
            id: "m2".into(),
            name: "核心交换机".into(),
            ips: vec![
                IpEntry {
                    addr: "192.168.1.1".into(),
                    mask: "255.255.255.0".into(),
                    gateway: "192.168.1.254".into(),
                    note: "管理".into(),
                },
                IpEntry { addr: "10.0.0.1".into(), note: "业务".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let text = serde_json::to_string(&m).unwrap();
        let back: Memo = serde_json::from_str(&text).unwrap();
        assert_eq!(back.ips.len(), 2);
        assert_eq!(back.ips[0].gateway, "192.168.1.254");
        assert_eq!(back.ips[1].note, "业务");
        assert_eq!(back.first_addr(), "192.168.1.1");
    }

    #[test]
    fn site_matching_is_bidirectional() {
        let m = Memo {
            id: "1".into(),
            site: "XX林业局".into(),
            category: "NTP".into(),
            name: "NTP".into(),
            ips: vec![IpEntry { addr: "10.1.1.1".into(), ..Default::default() }],
            ..Default::default()
        };
        // 配置名带后缀 → 命中
        assert!(site_matches(&m, "xx林业局-办公网"));
        // 配置名是简称、备忘写全称 → 也命中
        let short = Memo { site: "XX林业局视频会议系统".into(), ..m.clone() };
        assert!(site_matches(&short, "xx林业局"));
        // 无关单位不命中
        assert!(!site_matches(&m, "yy水利局-调试"));
        // 没填单位的不参与匹配（否则会把所有备忘都带出来）
        let nosite = Memo { site: String::new(), ..m.clone() };
        assert!(!site_matches(&nosite, "xx林业局"));
    }

    #[test]
    fn site_group_match_handles_display_name_and_empty_hint() {
        // 树根节点文字带「（N）」计数，focus_site 会先去掉再匹配
        assert!(site_key_matches("XX林业局", "xx林业局-办公网"));
        assert!(site_key_matches("XX林业局视频会议", "xx林业局"));
        // 空提示不展开任何单位，避免打开备忘录时把所有分组都选中一遍
        assert!(!site_key_matches("XX林业局", ""));
        assert!(!site_key_matches("  ", "xx林业局"));
        // 「未填单位」只是显示名，不能拿它去和真实配置联动
        assert!(!site_key_matches(NO_SITE, "xx林业局"));
    }

    #[test]
    fn defaults_are_unique_and_non_empty() {
        let v = defaults();
        assert!(v.len() >= 4);
        for m in &v {
            assert!(!m.name.is_empty() && !m.first_addr().is_empty() && !m.category.is_empty());
        }
        let mut ids: Vec<&str> = v.iter().map(|m| m.id.as_str()).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(n, ids.len(), "预置条目 id 不能重复");
    }

    #[test]
    fn memo_file_roundtrip_shape() {
        // 序列化结构必须与 load 的解析口径一致（schema 不参与业务）
        let v = defaults();
        let body = serde_json::json!({ "schema": 2, "memos": v });
        let text = serde_json::to_string(&body).unwrap();
        let back: MemoFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.schema, 2);
        assert_eq!(back.memos.len(), v.len());
        assert_eq!(back.memos[0].ips[0].addr, v[0].ips[0].addr);
    }
}
