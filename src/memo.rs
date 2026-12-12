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
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::UpdateWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    NM_DBLCLK, NMTREEVIEWW, TVE_EXPAND, TVGN_CARET, TVGN_CHILD, TVGN_NEXT, TVGN_ROOT, TVIF_PARAM,
    TVIF_TEXT, TVI_LAST, TVI_ROOT, TVINSERTSTRUCTW, TVITEMW, TVM_DELETEITEM,
    TVM_ENSUREVISIBLE, TVM_EXPAND, TVM_GETITEMW, TVM_GETNEXTITEM,
    TVM_INSERTITEMW, TVM_SELECTITEM, TVN_SELCHANGEDW, TVS_FULLROWSELECT, TVS_HASBUTTONS,
    TVS_HASLINES, TVS_LINESATROOT, TVS_SHOWSELALWAYS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CW: i32 = 780;
const CH: i32 = 448;

const IDC_SEARCH: i32 = 10;
const IDC_LIST: i32 = 11;
const IDC_SITE: i32 = 22;
const IDC_CAT: i32 = 12;
const IDC_NAME: i32 = 13;
const IDC_ADDR: i32 = 14;
const IDC_NOTE: i32 = 15;
const IDC_ADD: i32 = 16;
const IDC_SAVE: i32 = 17;
/// 基于当前表单另建一条（原条目不动）——现场同一单位很多相近设备，
/// 选中上一条改两个值就能存下一条，不用从头填。
const IDC_SAVE_AS: i32 = 23;
const IDC_DEL: i32 = 18;
const IDC_COPY: i32 = 19;
const IDC_PING: i32 = 20;
const IDC_CLOSE: i32 = 21;

/// ping 结果回传消息（后台线程 → UI 线程）
const WM_PING_DONE: u32 = WM_APP + 1;

/// 一条备忘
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
    #[serde(default)]
    pub name: String,
    /// 地址：IP、域名、URL 都放这里
    #[serde(default)]
    pub addr: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Default, Serialize, Deserialize)]
struct MemoFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    memos: Vec<Memo>,
}

static mut W: Option<HWND> = None;
static mut MEMOS: Vec<Memo> = Vec::new();
/// 当前编辑的是第几条（usize::MAX = 新建）
static mut SEL: usize = usize::MAX;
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
    !site.is_empty() && !hint_lower.trim().is_empty()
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
        addr: addr.to_string(),
        note: note.to_string(),
    };
    vec![
        mk("NTP", "阿里云 NTP", "ntp.aliyun.com", "公网可用，国内延迟低"),
        mk("NTP", "腾讯云 NTP", "time.cloud.tencent.com", "公网可用"),
        mk("NTP", "国家授时中心", "ntp.ntsc.ac.cn", "中科院国家授时中心"),
        mk("NTP", "Windows 默认", "time.windows.com", "系统自带，偶尔不稳"),
        mk("DNS", "阿里 DNS", "223.5.5.5", "备用 223.6.6.6"),
        mk("DNS", "腾讯 DNS", "119.29.29.29", "备用 182.254.116.116"),
        mk("DNS", "114 DNS", "114.114.114.114", "备用 114.114.115.115"),
    ]
}

fn load() -> Vec<Memo> {
    let f = memo_file();
    if !f.exists() {
        let v = defaults();
        let _ = save_to(&f, &v);
        return v;
    }
    match std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<MemoFile>(&b).ok()) {
        Some(mut mf) => {
            mf.memos.retain(|m| !m.name.trim().is_empty() || !m.addr.trim().is_empty());
            mf.memos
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
    let body = serde_json::json!({ "schema": 1, "memos": memos });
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
    m.site.to_lowercase().contains(&q)
        || m.category.to_lowercase().contains(&q)
        || m.name.to_lowercase().contains(&q)
        || m.addr.to_lowercase().contains(&q)
        || m.note.to_lowercase().contains(&q)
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
                let text = if m.addr.trim().is_empty() {
                    m.name.clone()
                } else {
                    format!("{}  —  {}", m.name, m.addr)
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
            set_edit(IDC_ADDR, &m.addr);
            set_edit(IDC_NOTE, &m.note);
            SEL = i;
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
    set_edit(IDC_ADDR, "");
    set_edit(IDC_NOTE, "");
}

unsafe fn do_add() {
    clear_form();
}

/// 读表单五个字段；名称和地址必填，否则提示并返回 None
unsafe fn form_fields() -> Option<(String, String, String, String, String)> {
    let site = get_edit(IDC_SITE).trim().to_string();
    let cat = get_edit(IDC_CAT).trim().to_string();
    let name = get_edit(IDC_NAME).trim().to_string();
    let addr = get_edit(IDC_ADDR).trim().to_string();
    let note = get_edit(IDC_NOTE).trim().to_string();
    if name.is_empty() || addr.is_empty() {
        MessageBoxW(h(), w("名称和地址不能为空。").as_ptr(), w("地址备忘").as_ptr(), MB_ICONINFORMATION);
        return None;
    }
    Some((site, cat, name, addr, note))
}

/// 保存后的公共收尾：落盘、失效缓存、重建树、选中刚写的那条
unsafe fn save_common(idx: usize, action: &str) {
    persist();
    invalidate_cache();
    refresh_tree();
    select_memo_node(idx);
    log_line(&format!("地址备忘：{}", action));
}

unsafe fn do_save() {
    let Some((site, cat, name, addr, note)) = form_fields() else {
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    let idx = if SEL == usize::MAX || SEL >= memos.len() {
        memos.push(Memo { id: format!("m{}", now_stamp()), site, category: cat, name, addr, note });
        memos.len() - 1
    } else {
        let m = &mut memos[SEL];
        m.site = site;
        m.category = cat;
        m.name = name;
        m.addr = addr;
        m.note = note;
        SEL
    };
    SEL = idx;
    save_common(idx, "已保存");
}

/// 另存为：不管当前选中哪条，都把表单内容写成**新条目**，原条目一个字不动。
/// 现场同一单位几十台相近设备时，选中上一条改两个值再点这个，比从头填快得多。
unsafe fn do_save_as() {
    let Some((site, cat, name, addr, note)) = form_fields() else {
        return;
    };
    let memos = &mut *std::ptr::addr_of_mut!(MEMOS);
    memos.push(Memo { id: format!("m{}", now_stamp()), site, category: cat, name, addr, note });
    let idx = memos.len() - 1;
    let label = memos[idx].name.clone();
    SEL = idx;
    save_common(idx, &format!("已另存为新条目「{}」", label));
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

unsafe fn do_copy() {
    let addr = get_edit(IDC_ADDR).trim().to_string();
    let addr = if addr.is_empty() {
        selected_memo_index()
            .and_then(|i| (&*std::ptr::addr_of!(MEMOS)).get(i).map(|m| m.addr.clone()))
            .unwrap_or_default()
    } else {
        addr
    };
    if addr.is_empty() {
        return;
    }
    set_clipboard(h(), &addr);
    log_line(&format!("地址备忘：已复制 {}", addr));
}

unsafe fn do_ping() {
    let addr = get_edit(IDC_ADDR).trim().to_string();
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
                IDC_CLOSE => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_NOTIFY => {
            let nm = lp as *const windows_sys::Win32::UI::Controls::NMHDR;
            if !nm.is_null() && (*nm).idFrom == IDC_LIST as usize {
                let code = (*nm).code;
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
            W = None;
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// 建控件（坐标是固定版式，窗口不可拉伸）
unsafe fn build(hwnd: HWND) {
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 10, 10, 300, 24, IDC_SEARCH);
    set_cue_in(hwnd, IDC_SEARCH, "搜索分类、名称、地址、备注");
    ctl_in(hwnd, "STATIC", "单位 → 分类 → 条目，点 +/- 折叠；双击条目复制地址", 0, 0, 320, 14, 440, 18, -1);

    // 树状折叠：和主界面的配置树用同一套控件/样式，视觉与操作手感一致
    let tv = ctl_in(
        hwnd,
        "SysTreeView32",
        "",
        (TVS_HASLINES | TVS_LINESATROOT | TVS_HASBUTTONS | TVS_SHOWSELALWAYS
            | TVS_FULLROWSELECT | WS_TABSTOP) as u32,
        WS_EX_CLIENTEDGE,
        10,
        40,
        CW - 20,
        240,
        IDC_LIST,
    );
    apply_font(tv, crate::ui_main::ui_font());

    ctl_in(hwnd, "STATIC", "单位", 0, 0, 10, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 46, 292, 140, 24, IDC_SITE);
    set_cue_in(hwnd, IDC_SITE, "XX林业局（可留空）");
    ctl_in(hwnd, "STATIC", "分类", 0, 0, 196, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 232, 292, 110, 24, IDC_CAT);
    set_cue_in(hwnd, IDC_CAT, "NTP / 设备…");
    ctl_in(hwnd, "STATIC", "名称", 0, 0, 352, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 388, 292, 150, 24, IDC_NAME);
    set_cue_in(hwnd, IDC_NAME, "核心交换机");
    ctl_in(hwnd, "STATIC", "地址", 0, 0, 548, 296, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 584, 292, CW - 594, 24, IDC_ADDR);
    set_cue_in(hwnd, IDC_ADDR, "IP / 域名 / URL");

    ctl_in(hwnd, "STATIC", "备注", 0, 0, 10, 330, 32, 18, -1);
    ctl_in(hwnd, "EDIT", "", ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, 46, 326, CW - 56, 24, IDC_NOTE);

    btn_in(hwnd, 10, 362, 70, "新增", IDC_ADD);
    btn_in(hwnd, 84, 362, 88, "保存修改", IDC_SAVE);
    btn_in(hwnd, 176, 362, 96, "另存为新条目", IDC_SAVE_AS);
    btn_in(hwnd, 276, 362, 64, "删除", IDC_DEL);
    btn_in(hwnd, 344, 362, 88, "复制地址", IDC_COPY);
    btn_in(hwnd, 436, 362, 64, "Ping", IDC_PING);
    btn_in(hwnd, CW - 90, 362, 80, "关闭", IDC_CLOSE);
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
        x,
        y,
        wd,
        ht,
        parent,
        id as usize as *mut c_void,
        hinst,
        null() as *const c_void,
    );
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
        let mut rc = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: CW, bottom: CH };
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
            addr: "ntp.aliyun.com".into(),
            note: "国内".into(),
        };
        assert!(matches(&m, ""));
        assert!(matches(&m, "ntp"));
        assert!(matches(&m, "阿里"));
        assert!(matches(&m, "aliyun"));
        assert!(!matches(&m, "腾讯"));
    }

    #[test]
    fn site_matching_is_bidirectional() {
        let m = Memo {
            id: "1".into(),
            site: "XX林业局".into(),
            category: "NTP".into(),
            name: "NTP".into(),
            addr: "10.1.1.1".into(),
            note: String::new(),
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
            assert!(!m.name.is_empty() && !m.addr.is_empty() && !m.category.is_empty());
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
        let body = serde_json::json!({ "schema": 1, "memos": v });
        let text = serde_json::to_string(&body).unwrap();
        let back: MemoFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.schema, 1);
        assert_eq!(back.memos.len(), v.len());
        assert_eq!(back.memos[0].addr, v[0].addr);
    }
}
