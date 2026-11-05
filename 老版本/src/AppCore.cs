using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Text;
using System.Windows.Forms;

namespace NetProfiles
{
    /// <summary>全局共享状态：存储、托盘引用、应用配置的完整流程</summary>
    public static class AppCore
    {
        public static Store Store;
        public static NotifyIcon Tray;
        public static MainForm Main;
        public static string SnapFile;

        // ---------- 版本与作者信息 ----------
        public const string AppVersion = "1.2.0";
        public const string AuthorName = "暴强的楼主";
        public const string DeveloperName = "WorkBuddy";

        [System.Runtime.InteropServices.DllImport("kernel32.dll")]
        static extern IntPtr GetCurrentProcess();
        [System.Runtime.InteropServices.DllImport("kernel32.dll")]
        static extern bool SetProcessWorkingSetSize(IntPtr proc, IntPtr min, IntPtr max);

        /// <summary>闲置时把工作集交还给系统（任务管理器里物理内存明显下降）。
        /// 注意：这只是把不常用页面换出，真实占用没变少，重新打开窗口会略微变慢。</summary>
        public static void TrimMemory()
        {
            try
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
                GC.Collect();
                SetProcessWorkingSetSize(GetCurrentProcess(), (IntPtr)(-1), (IntPtr)(-1));
            }
            catch { }
        }

        public static void Init()
        {
            Store = new Store(Store.ResolveDataFile());
            Store.Load();
            try
            {
                SnapFile = Path.Combine(Path.GetDirectoryName(Store.DataFile), "last_snapshot.json");
            }
            catch { SnapFile = "last_snapshot.json"; }
        }

        // ---------- 图标 ----------

        static Icon _icon;   // 缓存一份，避免每次新建 Icon 对象（窗体/托盘都复用它）

        public static Icon GetIcon()
        {
            if (_icon != null) return _icon;
            try { _icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath); }
            catch { }
            if (_icon == null) _icon = SystemIcons.Application;
            return _icon;
        }

        // ---------- config.ini 全量备份：导入 / 导出 ----------
        //
        // 设计要点（保证功能更新后依然全量）：
        //   导出不逐字段映射，而是把 Store.ToDict()（与 profiles.json 完全同源的数据字典）
        //   整体序列化成一行 JSON 写进 [Data] 节。将来新增任何字段，序列化自动带上，
        //   无需改导出代码；导入走 ApplyDict，旧版本程序遇到新键自动忽略，新版本读旧文件用默认值。

        /// <summary>弹出保存对话框导出 config.ini 全量备份，返回结果描述；取消返回 ""</summary>
        public static string ExportIniWithDialog()
        {
            SaveFileDialog sfd = new SaveFileDialog();
            sfd.Filter = "配置备份文件 (*.ini)|*.ini|所有文件 (*.*)|*.*";
            sfd.Title = "导出全部配置（含所有配置项、分组、托盘设置）";
            sfd.FileName = "config.ini";
            if (sfd.ShowDialog() != DialogResult.OK) return "";
            try
            {
                string json = Store.ToJson();
                StringBuilder sb = new StringBuilder();
                sb.AppendLine("[NetProfiles Backup]");
                sb.AppendLine("format=1");
                sb.AppendLine("exported=" + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss"));
                sb.AppendLine("count=" + Store.Profiles.Count);
                sb.AppendLine();
                sb.AppendLine("[Data]");
                sb.AppendLine("json=" + json);
                System.IO.File.WriteAllText(sfd.FileName, sb.ToString(), new UTF8Encoding(true));
                return "已导出全部配置到 " + sfd.FileName + "（" + Store.Profiles.Count + " 条配置）";
            }
            catch (Exception ex)
            {
                MessageBox.Show("导出失败: " + ex.Message, "提示");
                return "";
            }
        }

        /// <summary>从 config.ini 导入全部配置（替换当前全部数据，导入前自动备份），返回结果描述；取消返回 ""</summary>
        public static string ImportIniWithDialog()
        {
            OpenFileDialog ofd = new OpenFileDialog();
            ofd.Filter = "配置备份文件 (*.ini)|*.ini|所有文件 (*.*)|*.*";
            ofd.Title = "导入全部配置（将替换当前配置与设置）";
            if (ofd.ShowDialog() != DialogResult.OK) return "";

            string ini;
            try { ini = System.IO.File.ReadAllText(ofd.FileName, Encoding.UTF8); }
            catch (Exception ex) { MessageBox.Show("读不了这个文件: " + ex.Message, "提示"); return ""; }

            // 找 [Data] 节里的 json= 行（取最后一个，防止文件被追加过）
            string json = null;
            string[] lines = ini.Replace("\r\n", "\n").Split('\n');
            bool inData = false;
            foreach (string raw in lines)
            {
                string line = raw.Trim();
                if (line.StartsWith("[") && line.EndsWith("]"))
                {
                    inData = (line == "[Data]");
                    continue;
                }
                if (inData && line.StartsWith("json="))
                    json = line.Substring(5).Trim();
            }
            if (json == null || json.Length == 0)
            {
                MessageBox.Show("这不是本程序的备份文件（没找到 [Data] 节的 json 数据）。", "提示");
                return "";
            }

            Dictionary<string, object> d = MiniJson.Deserialize(json) as Dictionary<string, object>;
            if (d == null || !d.ContainsKey("profiles"))
            {
                MessageBox.Show("备份文件数据不完整或已损坏，导入已取消。", "提示");
                return "";
            }

            DialogResult dr = MessageBox.Show(
                "导入将替换当前全部配置和设置。\n\n导入前会自动备份当前数据到同目录的 profiles.json.bak-* 文件。\n\n继续？",
                "确认导入", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
            if (dr != DialogResult.OK) return "";

            // 导入前备份当前数据
            try
            {
                if (System.IO.File.Exists(Store.DataFile))
                {
                    string bak = Store.DataFile + ".bak-" + DateTime.Now.ToString("yyyyMMdd-HHmmss");
                    System.IO.File.Copy(Store.DataFile, bak, true);
                }
            }
            catch { } // 备份失败不阻断导入

            Store.ApplyDict(d);
            Store.Save();

            // 通知各处界面刷新
            if (Main != null && !Main.IsDisposed) Main.OnDataImported();
            RefreshTrayTip();

            int n = Store.Profiles.Count;
            MessageBox.Show("导入完成：共 " + n + " 条配置（含分组、托盘显示设置等全部内容）。", "导入配置");
            return "config.ini 导入完成：" + n + " 条。";
        }

        // ---------- 托盘提示 ----------

        public static void RefreshTrayTip()
        {
            if (Tray == null) return;
            try { Tray.Text = NetUtil.TrayTip(); } catch { }
        }

        // ---------- 快照 ----------

        public static string TakeSnapshot(string adapter)
        {
            Dictionary<string, object> s = new Dictionary<string, object>();
            s["time"] = DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss");
            s["adapter"] = adapter;
            NicInfo n = NetUtil.FindNic(adapter);
            List<object> ips = new List<object>();
            List<object> masks = new List<object>();
            List<object> dns = new List<object>();
            if (n != null)
            {
                foreach (string x in n.Ips) ips.Add(x);
                foreach (string x in n.Masks) masks.Add(x);
                foreach (string x in n.Dns) dns.Add(x);
                s["gateway"] = n.Gateways.Count > 0 ? n.Gateways[0] : "";
                s["dhcp"] = n.Dhcp;
            }
            else { s["gateway"] = ""; s["dhcp"] = false; }
            s["ips"] = ips;
            s["masks"] = masks;
            s["dns"] = dns;
            string json = MiniJson.Serialize(s);
            try { File.WriteAllText(SnapFile, json, new UTF8Encoding(true)); } catch { }
            return json;
        }

        public static Dictionary<string, object> LoadSnapshot()
        {
            if (!File.Exists(SnapFile)) return null;
            try { return MiniJson.Deserialize(File.ReadAllText(SnapFile, Encoding.UTF8)) as Dictionary<string, object>; }
            catch { return null; }
        }

        // ---------- 应用配置 ----------

        /// <summary>完整应用流程：确认 → 快照 → netsh → 刷新。返回日志文本；用户取消返回空串。</summary>
        public static string ApplyProfile(Profile p)
        {
            if (p == null) return "";
            if (string.IsNullOrEmpty(p.Adapter))
                return "这条配置没有指定网卡，请先在编辑区选择网卡。";

            DialogResult dr = MessageBox.Show(
                "即将修改网卡【" + p.Adapter + "】\n\n" +
                "IP: " + p.IpSummary + "\n" +
                "掩码: " + p.Mask + "\n" +
                "网关: " + (string.IsNullOrEmpty(p.Gateway) ? "无" : p.Gateway) + "\n\n" +
                "网络会短暂中断几秒，确定继续？",
                "应用配置 - " + p.Name, MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
            if (dr != DialogResult.OK) return "";

            TakeSnapshot(p.Adapter);
            string log = NetUtil.Apply(p, p.Adapter);
            System.Threading.Thread.Sleep(1200);
            RefreshTrayTip();
            if (Main != null && !Main.IsDisposed)
            {
                try { Main.BeginInvoke(new Action(Main.RefreshStatus)); } catch { }
            }
            p.LastUsed = DateTime.Now.ToString("yyyy-MM-dd HH:mm");
            Store.Save();
            if (Tray != null)
            {
                string first = log;
                int nl = first.IndexOf('\n');
                if (nl > 0) first = first.Substring(0, nl);
                if (first.Length > 100) first = first.Substring(0, 100);
                try { Tray.ShowBalloonTip(2500, "应用完成 - " + p.Name, first, ToolTipIcon.Info); } catch { }
            }
            return log;
        }

        /// <summary>从快照撤销上次修改</summary>
        public static string UndoLast()
        {
            Dictionary<string, object> s = LoadSnapshot();
            if (s == null) return "没有可撤销的快照。";
            object o;
            string adapter = s.TryGetValue("adapter", out o) ? (o == null ? "" : o.ToString()) : "";
            if (adapter.Length == 0) return "快照缺少网卡信息。";
            Profile back = new Profile();
            back.Name = "撤销到 " + (s.TryGetValue("time", out o) ? (o == null ? "" : o.ToString()) : "");
            back.Adapter = adapter;
            back.Ips = new List<string>();
            if (s.TryGetValue("ips", out o))
            {
                List<object> list = o as List<object>;
                if (list != null) foreach (object x in list) if (x != null) back.Ips.Add(x.ToString());
            }
            if (back.Ips.Count == 0)
            {
                DialogResult dr = MessageBox.Show(
                    "快照显示该网卡之前是 DHCP 自动获取。\n是否恢复为 DHCP？",
                    "撤销确认", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
                if (dr != DialogResult.OK) return "";
                string outp = NetUtil.SetDhcp(adapter);
                RefreshTrayTip();
                return "已恢复 DHCP。\r\n" + outp;
            }
            if (s.TryGetValue("masks", out o))
            {
                List<object> list = o as List<object>;
                if (list != null && list.Count > 0)
                {
                    int bits = NetUtil.MaskToBits(list[0].ToString());
                    back.Mask = bits > 0 ? NetUtil.BitsToMask(bits) : "255.255.255.0";
                }
            }
            if (s.TryGetValue("gateway", out o)) back.Gateway = o == null ? "" : o.ToString();
            if (s.TryGetValue("dns", out o))
            {
                List<object> list = o as List<object>;
                if (list != null)
                {
                    if (list.Count > 0) back.Dns1 = list[0].ToString();
                    if (list.Count > 1) back.Dns2 = list[1].ToString();
                }
            }
            TakeSnapshot(adapter); // 撤销前也存快照，可再撤回来
            string log2 = NetUtil.Apply(back, adapter);
            System.Threading.Thread.Sleep(1200);
            RefreshTrayTip();
            if (Main != null && !Main.IsDisposed)
            {
                try { Main.BeginInvoke(new Action(Main.RefreshStatus)); } catch { }
            }
            return "已撤销到快照状态:\r\n" + log2;
        }
    }

    public static class Program
    {
        [STAThread]
        static void Main()
        {
            bool created;
            using (System.Threading.Mutex mx = new System.Threading.Mutex(true, "NetProfiles_SingleInstance_2026", out created))
            {
                if (!created)
                {
                    MessageBox.Show("网络配置管理器已经在运行中（右下角托盘图标）。",
                        "提示", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                Application.ThreadException += delegate(object s, System.Threading.ThreadExceptionEventArgs e)
                {
                    MessageBox.Show("出错了:\r\n" + e.Exception.Message + "\r\n\r\n" + e.Exception.StackTrace,
                        "网络配置管理器", MessageBoxButtons.OK, MessageBoxIcon.Error);
                };
                AppDomain.CurrentDomain.UnhandledException += delegate(object s, UnhandledExceptionEventArgs e)
                {
                    Exception ex = e.ExceptionObject as Exception;
                    MessageBox.Show("严重错误:\r\n" + (ex == null ? e.ExceptionObject.ToString() : ex.Message),
                        "网络配置管理器", MessageBoxButtons.OK, MessageBoxIcon.Error);
                };

                AppCore.Init();

                // 隐藏调试参数：NetProfiles.exe /screendump —— 最大化主窗体并导出布局截图后自动退出（布局自检用）
                foreach (string a in Environment.GetCommandLineArgs())
                {
                    if (string.Compare(a, "/screendump", true) != 0) continue;
                    MainForm f = new MainForm();
                    AppCore.Main = f;
                    f.Show();
                    f.WindowState = FormWindowState.Maximized;
                    Application.DoEvents();
                    try
                    {
                        using (Bitmap bmp = new Bitmap(f.ClientSize.Width, f.ClientSize.Height))
                        {
                            f.DrawToBitmap(bmp, new Rectangle(0, 0, f.ClientSize.Width, f.ClientSize.Height));
                            bmp.Save(@"D:\网络配置管理器\_shot\form.png", System.Drawing.Imaging.ImageFormat.Png);
                        }
                    }
                    catch (Exception dex)
                    {
                        try { System.IO.File.WriteAllText(@"D:\网络配置管理器\_shot\err.txt",
                            "maximized=" + f.WindowState + " size=" + f.ClientSize + "\r\n" + dex); } catch { }
                    }
                    f.Close();
                    return;
                }

                TrayContext ctx = new TrayContext();
                ctx.Init();
                Application.Run(ctx);
                GC.KeepAlive(mx);
            }
        }
    }
}
