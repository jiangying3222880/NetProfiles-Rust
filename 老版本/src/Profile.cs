using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Windows.Forms;

namespace NetProfiles
{
    public class Profile
    {
        public string Id = "";
        public string Group = "";
        public string Name = "";
        public string Adapter = "";
        public List<string> Ips = new List<string>();
        public string Mask = "255.255.255.0";
        public string Gateway = "";
        public string Dns1 = "";
        public string Dns2 = "";
        public string Note = "";
        public string LastUsed = "";
        public bool Dhcp = false;   // true = 自动获取（DHCP），IP/掩码/网关等仅作记录

        public Profile()
        {
            string g = Guid.NewGuid().ToString("N");
            Id = g.Substring(0, 10);
        }

        public string GroupDisplay
        {
            get { return string.IsNullOrEmpty(Group) ? "未分组" : Group; }
        }

        public string IpSummary
        {
            get { return Ips.Count > 0 ? string.Join(", ", Ips.ToArray()) : "未设置 IP"; }
        }

        public Profile Clone()
        {
            Profile p = new Profile();
            p.Id = Guid.NewGuid().ToString("N").Substring(0, 10);
            p.Group = Group;
            p.Name = Name;
            p.Adapter = Adapter;
            p.Ips = new List<string>(Ips.ToArray());
            p.Mask = Mask;
            p.Gateway = Gateway;
            p.Dns1 = Dns1;
            p.Dns2 = Dns2;
            p.Note = Note;
            p.LastUsed = LastUsed;
            p.Dhcp = Dhcp;
            return p;
        }

        public Dictionary<string, object> ToDict()
        {
            Dictionary<string, object> d = new Dictionary<string, object>();
            d["id"] = Id;
            d["group"] = Group;
            d["name"] = Name;
            d["adapter"] = Adapter;
            List<object> ips = new List<object>();
            foreach (string s in Ips) ips.Add(s);
            d["ips"] = ips;
            d["mask"] = Mask;
            d["gateway"] = Gateway;
            d["dns1"] = Dns1;
            d["dns2"] = Dns2;
            d["note"] = Note;
            d["lastUsed"] = LastUsed;
            d["dhcp"] = Dhcp;
            return d;
        }

        public static Profile FromDict(Dictionary<string, object> d)
        {
            Profile p = new Profile();
            p.Id = GetStr(d, "id");
            if (p.Id.Length == 0) p.Id = Guid.NewGuid().ToString("N").Substring(0, 10);
            p.Group = GetStr(d, "group");
            p.Name = GetStr(d, "name");
            p.Adapter = GetStr(d, "adapter");
            p.Ips = new List<string>();
            object o;
            if (d.TryGetValue("ips", out o))
            {
                IEnumerable en = o as IEnumerable;
                if (en != null && !(o is string))
                {
                    foreach (object x in en)
                    {
                        if (x != null && x.ToString().Trim().Length > 0) p.Ips.Add(x.ToString().Trim());
                    }
                }
                else if (o is string)
                {
                    string[] arr = ((string)o).Split(new char[] { ';', ',' });
                    foreach (string x in arr)
                        if (x.Trim().Length > 0) p.Ips.Add(x.Trim());
                }
            }
            p.Mask = GetStr(d, "mask");
            if (p.Mask.Length == 0) p.Mask = "255.255.255.0";
            p.Gateway = GetStr(d, "gateway");
            p.Dns1 = GetStr(d, "dns1");
            p.Dns2 = GetStr(d, "dns2");
            p.Note = GetStr(d, "note");
            p.LastUsed = GetStr(d, "lastUsed");
            object ob;
            if (d.TryGetValue("dhcp", out ob) && ob is bool) p.Dhcp = (bool)ob;
            return p;
        }

        static string GetStr(Dictionary<string, object> d, string key)
        {
            object o;
            if (d.TryGetValue(key, out o) && o != null) return o.ToString();
            return "";
        }
    }

    /// <summary>一种显示内容自己的设置（网卡详情 / 快速切换 / 快捷入口菜单各自都要一套）</summary>
    public class ContentSettings
    {
        // 网卡详情
        public bool ShowIp = true;
        public bool ShowMask = true;
        public bool ShowGw = true;
        public bool ShowDns = true;
        public bool ShowMac = true;
        public bool ShowDown = true;      // 显示未连接的网卡
        public int MaxNics = 0;           // （已废弃，兼容旧配置文件保留字段）
        // 配置切换
        public bool SwGrouped = true;     // 按分组展示（false=平铺）
        public int SwMaxRows = 0;         // 总共最多几条（0=不限）
        public int SwRowsPerGroup = 0;    // 每组最多几条（0=不限）
        public bool SwShowExit = true;    // 显示退出
        // 快捷入口菜单
        public bool MenuMain = true;
        public bool MenuTools = true;
        public bool MenuMultiPing = true;     // 工具子项
        public bool MenuMask = true;          // 工具子项
        public bool MenuPortScan = true;      // 工具子项（端口扫描）
        public bool MenuWin = true;
        public bool MenuNcpa = true;          // 系统位置子项
        public bool MenuNetSharing = true;    // 系统位置子项
        public bool MenuPanel = true;         // 系统位置子项
        public bool MenuDevMgr = true;        // 系统位置子项
        public bool MenuStatus = false;
        public bool MenuAbout = true;
        public bool MenuExit = true;

        public void ToDict(string prefix, Dictionary<string, object> d)
        {
            d[prefix + "showIp"] = ShowIp;
            d[prefix + "showMask"] = ShowMask;
            d[prefix + "showGw"] = ShowGw;
            d[prefix + "showDns"] = ShowDns;
            d[prefix + "showMac"] = ShowMac;
            d[prefix + "showDown"] = ShowDown;
            d[prefix + "maxNics"] = MaxNics;
            d[prefix + "swGrouped"] = SwGrouped;
            d[prefix + "swMaxRows"] = SwMaxRows;
            d[prefix + "swRowsPerGroup"] = SwRowsPerGroup;
            d[prefix + "swShowExit"] = SwShowExit;
            d[prefix + "menuMain"] = MenuMain;
            d[prefix + "menuTools"] = MenuTools;
            d[prefix + "menuMultiPing"] = MenuMultiPing;
            d[prefix + "menuMask"] = MenuMask;
            d[prefix + "menuPortScan"] = MenuPortScan;
            d[prefix + "menuWin"] = MenuWin;
            d[prefix + "menuNcpa"] = MenuNcpa;
            d[prefix + "menuNetSharing"] = MenuNetSharing;
            d[prefix + "menuPanel"] = MenuPanel;
            d[prefix + "menuDevMgr"] = MenuDevMgr;
            d[prefix + "menuStatus"] = MenuStatus;
            d[prefix + "menuAbout"] = MenuAbout;
            d[prefix + "menuExit"] = MenuExit;
        }

        public void FromDict(string prefix, Dictionary<string, object> d)
        {
            object o;
            if (d.TryGetValue(prefix + "showIp", out o) && o is bool) ShowIp = (bool)o;
            if (d.TryGetValue(prefix + "showMask", out o) && o is bool) ShowMask = (bool)o;
            if (d.TryGetValue(prefix + "showGw", out o) && o is bool) ShowGw = (bool)o;
            if (d.TryGetValue(prefix + "showDns", out o) && o is bool) ShowDns = (bool)o;
            if (d.TryGetValue(prefix + "showMac", out o) && o is bool) ShowMac = (bool)o;
            if (d.TryGetValue(prefix + "showDown", out o) && o is bool) ShowDown = (bool)o;
            if (GetNum(d, prefix + "maxNics", ref o)) MaxNics = (int)o;
            if (d.TryGetValue(prefix + "swGrouped", out o) && o is bool) SwGrouped = (bool)o;
            if (GetNum(d, prefix + "swMaxRows", ref o)) SwMaxRows = (int)o;
            if (GetNum(d, prefix + "swRowsPerGroup", ref o)) SwRowsPerGroup = (int)o;
            if (d.TryGetValue(prefix + "swShowExit", out o) && o is bool) SwShowExit = (bool)o;
            if (d.TryGetValue(prefix + "menuMain", out o) && o is bool) MenuMain = (bool)o;
            if (d.TryGetValue(prefix + "menuTools", out o) && o is bool) MenuTools = (bool)o;
            if (d.TryGetValue(prefix + "menuMultiPing", out o) && o is bool) MenuMultiPing = (bool)o;
            if (d.TryGetValue(prefix + "menuMask", out o) && o is bool) MenuMask = (bool)o;
            if (d.TryGetValue(prefix + "menuPortScan", out o) && o is bool) MenuPortScan = (bool)o;
            if (d.TryGetValue(prefix + "menuWin", out o) && o is bool) MenuWin = (bool)o;
            if (d.TryGetValue(prefix + "menuNcpa", out o) && o is bool) MenuNcpa = (bool)o;
            if (d.TryGetValue(prefix + "menuNetSharing", out o) && o is bool) MenuNetSharing = (bool)o;
            if (d.TryGetValue(prefix + "menuPanel", out o) && o is bool) MenuPanel = (bool)o;
            if (d.TryGetValue(prefix + "menuDevMgr", out o) && o is bool) MenuDevMgr = (bool)o;
            if (d.TryGetValue(prefix + "menuStatus", out o) && o is bool) MenuStatus = (bool)o;
            if (d.TryGetValue(prefix + "menuAbout", out o) && o is bool) MenuAbout = (bool)o;
            if (d.TryGetValue(prefix + "menuExit", out o) && o is bool) MenuExit = (bool)o;
        }

        static bool GetNum(Dictionary<string, object> d, string key, ref object o)
        {
            if (!d.TryGetValue(key, out o) || o == null) return false;
            if (o is int || o is long || o is double) return true;
            return false;
        }
    }

    /// <summary>托盘显示偏好：悬停/左键/右键三个动作各自独立配置，每个动作选一种显示内容，
    /// 并拥有该内容自己的设置（不再互相共用）。存 profiles.json 的 settings 节点。</summary>
    public class TraySettings
    {
        // 统一内容编号（三个动作一致）：0=配置切换 1=网卡详情 2=快捷入口
        public int HoverContent = 1;
        public int LeftContent = 2;
        public int RightContent = 0;

        public ContentSettings Hover = new ContentSettings();
        public ContentSettings Left = new ContentSettings();
        public ContentSettings Right = new ContentSettings();
        // 全局隐藏网卡名单（黑名单）：主界面下拉、网卡详情、网络状态摘要共用一份
        public List<string> HiddenNics = new List<string>();

        public Dictionary<string, object> ToDict()
        {
            Dictionary<string, object> d = new Dictionary<string, object>();
            d["contentFmt"] = 3;   // 内容编号格式版本（v3：0=切换 1=详情 2=入口；"快速切换"已删除并入配置切换）
            d["hoverContent"] = HoverContent;
            d["leftContent"] = LeftContent;
            d["rightContent"] = RightContent;
            List<object> hn = new List<object>();
            foreach (string s in HiddenNics) hn.Add(s);
            d["hiddenNics"] = hn;
            Hover.ToDict("hover.", d);
            Left.ToDict("left.", d);
            Right.ToDict("right.", d);
            return d;
        }

        public void FromDict(Dictionary<string, object> d)
        {
            object o = null;
            int fmt = 0;
            if (GetNum(d, "contentFmt", ref o)) fmt = (int)o;
            if (GetNum(d, "hoverContent", ref o)) HoverContent = (int)o;
            if (GetNum(d, "leftContent", ref o)) LeftContent = (int)o;
            if (GetNum(d, "rightContent", ref o)) RightContent = (int)o;
            Hover.FromDict("hover.", d);
            Left.FromDict("left.", d);
            Right.FromDict("right.", d);

            // 全局隐藏网卡名单；旧版存在各动作前缀下，合并迁移过来
            if (d.TryGetValue("hiddenNics", out o))
            {
                IEnumerable en = o as IEnumerable;
                if (en != null && !(o is string))
                {
                    HiddenNics = new List<string>();
                    foreach (object x in en)
                        if (x != null && x.ToString().Trim().Length > 0) HiddenNics.Add(x.ToString().Trim());
                }
            }
            else
            {
                HiddenNics = new List<string>();
                string[] legacyKeys = new string[] { "hover.hiddenNics", "left.hiddenNics", "right.hiddenNics" };
                foreach (string k in legacyKeys)
                {
                    if (!d.TryGetValue(k, out o)) continue;
                    IEnumerable en = o as IEnumerable;
                    if (en == null || o is string) continue;
                    foreach (object x in en)
                    {
                        string n = x == null ? "" : x.ToString().Trim();
                        if (n.Length > 0 && !HiddenNics.Contains(n)) HiddenNics.Add(n);
                    }
                }
            }

            if (fmt < 3)
            {
                // ---- 更早编号迁移（各动作编号含义不同 → 统一编号，仅最老格式 fmt==0 需要）----
                if (fmt == 0 && d.ContainsKey("hoverContent"))
                {
                    // 旧：0=详情 1=快速切换 2=快捷入口
                    int v = HoverContent;
                    HoverContent = (v == 1) ? 2 : (v == 2 ? 3 : 1);
                }
                else if (fmt == 0 && GetNum(d, "hoverMode", ref o))
                {
                    HoverContent = 1;   // 最老版：0=详情 1=快速切换 → 统一后 1=详情 / 0=切换
                    if ((int)o == 1) HoverContent = 0;
                }
                if (fmt == 0 && d.ContainsKey("leftContent"))
                {
                    // 旧：0=快捷入口 1=详情 2=快速切换
                    if (LeftContent == 0) LeftContent = 2;
                }
                // 旧右键编号与本版一致（0=切换 1=详情 2=切换列表 3=入口），无需迁移
                // 上一版"配置切换"专属设置（仅右键有）→ 迁到 Right 自己的设置里
                if (d.TryGetValue("rightGrouped", out o) && o is bool) Right.SwGrouped = (bool)o;
                if (GetNum(d, "rightMaxRows", ref o)) Right.SwMaxRows = (int)o;
                if (GetNum(d, "rightRowsPerGroup", ref o)) Right.SwRowsPerGroup = (int)o;
                if (d.TryGetValue("rightShowExit", out o) && o is bool) Right.SwShowExit = (bool)o;

                // ---- 更早版本（无前缀键）的一次性迁移 ----
                if (!d.ContainsKey("hover.showIp"))
                {
                    if (d.TryGetValue("showIp", out o) && o is bool) Hover.ShowIp = (bool)o;
                    if (d.TryGetValue("showMask", out o) && o is bool) Hover.ShowMask = (bool)o;
                    if (d.TryGetValue("showGw", out o) && o is bool) Hover.ShowGw = (bool)o;
                    if (d.TryGetValue("showDns", out o) && o is bool) Hover.ShowDns = (bool)o;
                    if (d.TryGetValue("showMac", out o) && o is bool) Hover.ShowMac = (bool)o;
                    if (d.TryGetValue("showDown", out o) && o is bool) Hover.ShowDown = (bool)o;
                    if (GetNum(d, "hoverMaxNics", ref o)) Hover.MaxNics = (int)o;
                    if (d.TryGetValue("hoverIpOnly", out o) && o is bool && (bool)o)
                    {
                        Hover.ShowMask = false; Hover.ShowGw = false; Hover.ShowDns = false; Hover.ShowMac = false; Hover.ShowDown = false;
                    }
                    if (d.TryGetValue("leftShowMain", out o) && o is bool) Left.MenuMain = (bool)o;
                    if (d.TryGetValue("leftShowTools", out o) && o is bool) Left.MenuTools = (bool)o;
                    if (d.TryGetValue("leftShowWin", out o) && o is bool) Left.MenuWin = (bool)o;
                    if (d.TryGetValue("leftShowStatus", out o) && o is bool) Left.MenuStatus = (bool)o;
                    if (d.TryGetValue("leftShowExit", out o) && o is bool) Left.MenuExit = (bool)o;
                }

                // ---- "快速切换"内容已删除：统一-4 编码里的 2(快速切换)→0(配置切换)，3(入口)→2(入口) ----
                HoverContent = (HoverContent == 2) ? 0 : (HoverContent == 3 ? 2 : HoverContent);
                LeftContent = (LeftContent == 2) ? 0 : (LeftContent == 3 ? 2 : LeftContent);
                RightContent = (RightContent == 2) ? 0 : (RightContent == 3 ? 2 : RightContent);
            }
        }

        static bool GetNum(Dictionary<string, object> d, string key, ref object o)
        {
            if (!d.TryGetValue(key, out o) || o == null) return false;
            if (o is int || o is long || o is double) return true;
            return false;
        }
    }

    public class Store
    {
        public List<Profile> Profiles = new List<Profile>();
        public string LastAdapter = "";
        public bool StartMinimized = true;
        public TraySettings Settings = new TraySettings();
        public readonly string DataFile;

        public Store(string file) { DataFile = file; }

        public static string ResolveDataFile()
        {
            string exeDir;
            try { exeDir = Path.GetDirectoryName(Application.ExecutablePath); }
            catch { exeDir = Application.StartupPath; }
            if (IsWritable(exeDir))
                return Path.Combine(exeDir, "profiles.json");
            string dir = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "NetProfiles");
            if (!Directory.Exists(dir)) Directory.CreateDirectory(dir);
            return Path.Combine(dir, "profiles.json");
        }

        static bool IsWritable(string dir)
        {
            try
            {
                string t = Path.Combine(dir, ".wtest");
                File.WriteAllText(t, "1");
                File.Delete(t);
                return true;
            }
            catch { return false; }
        }

        /// <summary>全部数据的完整字典（唯一出口：Save/导出共用，将来新增字段只改这里）</summary>
        public Dictionary<string, object> ToDict()
        {
            Dictionary<string, object> root = new Dictionary<string, object>();
            root["version"] = 1;
            root["lastAdapter"] = LastAdapter;
            root["startMinimized"] = StartMinimized;
            root["settings"] = Settings.ToDict();
            List<object> arr = new List<object>();
            foreach (Profile p in Profiles) arr.Add(p.ToDict());
            root["profiles"] = arr;
            return root;
        }

        /// <summary>从完整字典恢复（唯一入口：Load/导入共用；不认识的键自动忽略，缺的键用默认值）</summary>
        public void ApplyDict(Dictionary<string, object> d)
        {
            if (d == null) return;
            Profiles = new List<Profile>();
            object o;
            if (d.TryGetValue("lastAdapter", out o) && o != null) LastAdapter = o.ToString();
            if (d.TryGetValue("startMinimized", out o) && o is bool) StartMinimized = (bool)o;
            if (d.TryGetValue("settings", out o))
            {
                Dictionary<string, object> sd = o as Dictionary<string, object>;
                if (sd != null) Settings.FromDict(sd);
            }
            if (d.TryGetValue("profiles", out o))
            {
                List<object> list = o as List<object>;
                if (list != null)
                {
                    foreach (object item in list)
                    {
                        Dictionary<string, object> pd = item as Dictionary<string, object>;
                        if (pd == null) continue;
                        Profile p = Profile.FromDict(pd);
                        if (p.Name.Length > 0) Profiles.Add(p);
                    }
                }
            }
        }

        /// <summary>数据全量的 JSON 文本（导出 config.ini 用）</summary>
        public string ToJson()
        {
            return MiniJson.Serialize(ToDict());
        }

        public void Load()
        {
            if (!System.IO.File.Exists(DataFile)) { Profiles = new List<Profile>(); return; }
            string json;
            try { json = System.IO.File.ReadAllText(DataFile, Encoding.UTF8); }
            catch { return; }
            Dictionary<string, object> d = MiniJson.Deserialize(json) as Dictionary<string, object>;
            if (d == null) { Profiles = new List<Profile>(); return; }
            ApplyDict(d);
        }

        public void Save()
        {
            string json = ToJson();
            string tmp = DataFile + ".tmp";
            System.IO.File.WriteAllText(tmp, json, new UTF8Encoding(true));
            if (System.IO.File.Exists(DataFile)) System.IO.File.Delete(DataFile);
            System.IO.File.Move(tmp, DataFile);
        }

        public Profile FindById(string id)
        {
            foreach (Profile p in Profiles)
                if (p.Id == id) return p;
            return null;
        }
    }
}
