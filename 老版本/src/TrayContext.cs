using System;
using System.Collections.Generic;
using System.Drawing;
using System.Windows.Forms;

namespace NetProfiles
{
    public class TrayContext : ApplicationContext
    {
        NotifyIcon ni;
        ContextMenuStrip menu;        // 右键：保存的配置（按分组）+ 退出
        ContextMenuStrip leftMenu;    // 左键：主界面 / 快捷工具 / Windows 位置 / 退出
        Timer timer;
        MainForm form;
        TrayTipForm hover;
        Point lastHoverPos;           // 悬停起点（托盘图标附近），用于判断何时收起详情窗
        DateTime suppressHoverUntil = DateTime.MinValue; // 左/右键菜单打开期间禁止悬停窗弹出

        public void Init()
        {
            ni = new NotifyIcon();
            ni.Icon = AppCore.GetIcon();
            ni.Text = "网络配置管理器";
            ni.Visible = true;
            ni.DoubleClick += delegate { ShowMain(); };
            ni.MouseMove += NiMouseMove;
            ni.MouseUp += NiMouseUp;

            menu = new ContextMenuStrip();
            menu.Opening += delegate(object s, System.ComponentModel.CancelEventArgs e)
            {
                suppressHoverUntil = DateTime.Now.AddSeconds(4);
                TraySettings st = AppCore.Store.Settings;
                if (st.RightContent == 1)
                {
                    // 右键选了"网卡详情"：不弹菜单，改弹信息窗
                    e.Cancel = true;
                    if (hover == null || hover.IsDisposed) hover = new TrayTipForm();
                    hover.SetText(NetUtil.NicDetailText(st.Right));
                    hover.PopupAtCursor();
                    return;
                }
                menu.Items.Clear();
                if (st.RightContent == 0) AddSwitchItems(menu, st.Right);
                else AddLeftItems(menu, st.Right);
            };
            menu.Closed += delegate(object s, ToolStripDropDownClosedEventArgs e)
            {
                suppressHoverUntil = DateTime.Now.AddMilliseconds(500);
            };
            ni.ContextMenuStrip = menu;

            leftMenu = new ContextMenuStrip();
            leftMenu.Opening += delegate(object s, System.ComponentModel.CancelEventArgs e)
            {
                suppressHoverUntil = DateTime.Now.AddSeconds(4);
                TraySettings st = AppCore.Store.Settings;
                leftMenu.Items.Clear();
                if (st.LeftContent == 0) AddSwitchItems(leftMenu, st.Left);
                else AddLeftItems(leftMenu, st.Left);
                if (leftMenu.Items.Count == 0)
                {
                    ToolStripItem hint = leftMenu.Items.Add("（菜单内容已在设置中全部关闭）");
                    hint.Enabled = false;
                }
            };
            leftMenu.Closed += delegate(object s, ToolStripDropDownClosedEventArgs e)
            {
                suppressHoverUntil = DateTime.Now.AddMilliseconds(500);
            };

            AppCore.Tray = ni;
            AppCore.RefreshTrayTip();

            timer = new Timer();
            timer.Interval = 8000;
            int tickCount = 0;
            timer.Tick += delegate
            {
                AppCore.RefreshTrayTip();
                // 主界面不在前台时，每 4 个周期（约 32s）回收一次工作集，
                // 让常驻托盘时的任务管理器读数降下来
                tickCount++;
                bool mainHidden = (form == null || form.IsDisposed || !form.Visible);
                // 前两次（约 8s / 16s）先回收，之后每 4 个周期（约 32s）一次
                if (mainHidden && (tickCount <= 2 || tickCount % 4 == 0))
                    AppCore.TrimMemory();
            };
            timer.Start();

            ni.ShowBalloonTip(3000, "网络配置管理器",
                "已在后台运行。\n悬停看信息；左键快捷入口；\n右键快速切换配置；双击打开主界面。",
                ToolTipIcon.Info);
        }

        // ---------- 悬停详情窗 ----------

        void NiMouseMove(object s, MouseEventArgs e)
        {
            lastHoverPos = Cursor.Position;
            if (DateTime.Now < suppressHoverUntil) return; // 菜单打开期间不弹悬停窗
            if (hover != null && !hover.IsDisposed && hover.Visible) return;
            if (hover == null || hover.IsDisposed) hover = new TrayTipForm();

            TraySettings st = AppCore.Store.Settings;
            if (st.HoverContent == 0)
                hover.SetItems(BuildHoverSwitchItems(st.Hover));   // 可点击：点配置直接应用
            else if (st.HoverContent == 1)
                hover.SetText(NetUtil.NicDetailText(st.Hover));    // 纯文本信息
            else
                hover.SetItems(BuildHoverEntryItems(st.Hover));    // 可点击：点入口直接执行
            hover.PopupAtCursor();
        }

        void NiMouseUp(object s, MouseEventArgs e)
        {
            // 左键或右键：先关悬停窗，再按设置弹出对应内容；菜单期间禁止悬停窗再弹
            if (hover != null && !hover.IsDisposed && hover.Visible) hover.Close();
            suppressHoverUntil = DateTime.Now.AddSeconds(4);
            if (e.Button != MouseButtons.Left) return;

            TraySettings st = AppCore.Store.Settings;
            if (st.LeftContent == 1)
            {
                // 左键选了"网卡详情"：弹信息窗（用左键自己的设置）
                if (hover == null || hover.IsDisposed) hover = new TrayTipForm();
                hover.SetText(NetUtil.NicDetailText(st.Left));
                hover.PopupAtCursor();
                return;
            }
            ShowTrayMenu(leftMenu);
        }

        /// <summary>
        /// 用 NotifyIcon 内部的 ShowContextMenu 弹菜单：
        /// 它会正确处理前台窗口和鼠标捕获，避免菜单一闪而过 / 移动鼠标就消失。
        /// </summary>
        void ShowTrayMenu(ContextMenuStrip m)
        {
            ContextMenuStrip saved = ni.ContextMenuStrip;
            ni.ContextMenuStrip = m;
            try
            {
                System.Reflection.MethodInfo mi = typeof(NotifyIcon).GetMethod("ShowContextMenu",
                    System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
                if (mi != null) mi.Invoke(ni, null);
                else m.Show(Cursor.Position);
            }
            catch
            {
                try { m.Show(Cursor.Position); } catch { }
            }
            ni.ContextMenuStrip = saved;
        }

        // ---------- 菜单构建（右键/左键共用，内容由各自的 ContentSettings 决定） ----------

        /// <summary>配置切换菜单（左键/右键选"配置切换"时用）：分组或平铺列出全部配置</summary>
        void AddSwitchItems(ContextMenuStrip m, ContentSettings cs)
        {
            List<Profile> list = AppCore.Store.Profiles;
            if (list.Count == 0)
            {
                ToolStripItem none = m.Items.Add("（还没有配置，双击图标新建）");
                none.Enabled = false;
            }
            else
            {
                int total = list.Count;
                int shown = 0;
                int maxTotal = cs.SwMaxRows;

                if (cs.SwGrouped)
                {
                    List<string> order = new List<string>();
                    Dictionary<string, List<Profile>> byGroup = new Dictionary<string, List<Profile>>();
                    foreach (Profile p in list)
                    {
                        if (!byGroup.ContainsKey(p.GroupDisplay))
                        {
                            byGroup[p.GroupDisplay] = new List<Profile>();
                            order.Add(p.GroupDisplay);
                        }
                        byGroup[p.GroupDisplay].Add(p);
                    }
                    foreach (string g in order)
                    {
                        if (maxTotal > 0 && shown >= maxTotal) break;
                        ToolStripMenuItem gm = new ToolStripMenuItem(g);
                        List<Profile> ps = byGroup[g];
                        int cap = cs.SwRowsPerGroup;
                        int take = cap > 0 ? Math.Min(cap, ps.Count) : ps.Count;
                        if (maxTotal > 0) take = Math.Min(take, maxTotal - shown);
                        for (int i = 0; i < take; i++)
                        {
                            gm.DropDownItems.Add(MakeSwitchItem(ps[i]));
                            shown++;
                        }
                        if (take < ps.Count)
                        {
                            ToolStripItem more = gm.DropDownItems.Add("… 其余 " + (ps.Count - take) + " 条在主界面查看");
                            more.Enabled = false;
                        }
                        m.Items.Add(gm);
                    }
                }
                else
                {
                    int take = maxTotal > 0 ? Math.Min(maxTotal, total) : total;
                    for (int i = 0; i < take; i++)
                    {
                        m.Items.Add(MakeSwitchItem(list[i]));
                        shown++;
                    }
                }

                if (shown < total)
                {
                    ToolStripItem more = m.Items.Add("… 其余 " + (total - shown) + " 条在主界面查看");
                    more.Enabled = false;
                }
            }

            m.Items.Add(new ToolStripSeparator());
            if (cs.MenuAbout)
            {
                ToolStripItem ab = m.Items.Add("关于 NetProfiles v" + AppCore.AppVersion);
                ab.Click += delegate { OpenAbout(); };
            }
            if (cs.SwShowExit)
            {
                ToolStripItem it = m.Items.Add("退出");
                it.Click += delegate { ExitApp(); };
            }
        }

        /// <summary>快捷入口菜单内容（菜单项由传入的 ContentSettings 决定，子项逐个勾选生效）</summary>
        void AddLeftItems(ContextMenuStrip m, ContentSettings cs)
        {
            if (cs.MenuStatus)
            {
                bool any = false;
                List<string> hidden = AppCore.Store.Settings.HiddenNics;
                List<string> connNames = NetUtil.AllAdapterNames();   // 只显示"网络连接"里存在的网卡
                foreach (NicInfo n in NetUtil.GetNics())
                {
                    if (!n.IsUp) continue;
                    if (hidden != null && hidden.Contains(n.Name)) continue;
                    if (!connNames.Contains(n.Name)) continue;
                    string line = n.Name + ":  " + n.Summary();
                    if (n.Gateways.Count > 0) line += "   网关 " + n.Gateways[0];
                    ToolStripItem info = m.Items.Add(line);
                    info.Enabled = false;
                    any = true;
                }
                if (!any)
                {
                    ToolStripItem info = m.Items.Add("（当前无已连接的网络）");
                    info.Enabled = false;
                }
                m.Items.Add(new ToolStripSeparator());
            }

            if (cs.MenuMain)
            {
                ToolStripItem open = m.Items.Add("打开主界面");
                open.Font = new Font(m.Font, FontStyle.Bold);
                open.Click += delegate { ShowMain(); };
            }
            if (cs.MenuTools)
            {
                ToolStripMenuItem tools = new ToolStripMenuItem("快捷工具");
                if (cs.MenuMultiPing) tools.DropDownItems.Add("多 Ping（网段扫描）", null, (EventHandler)delegate { OpenMultiPing(); });
                if (cs.MenuMask) tools.DropDownItems.Add("子网掩码计算器", null, (EventHandler)delegate { OpenMask(); });
                if (cs.MenuPortScan) tools.DropDownItems.Add("TCP / UDP 端口扫描", null, (EventHandler)delegate { OpenPortScan(); });
                if (tools.DropDownItems.Count > 0) m.Items.Add(tools);
            }
            if (cs.MenuWin)
            {
                ToolStripMenuItem win = new ToolStripMenuItem("Windows 位置");
                if (cs.MenuNcpa) win.DropDownItems.Add("网络连接 (ncpa.cpl)", null, (EventHandler)delegate { NetUtil.OpenNcpa(); });
                if (cs.MenuNetSharing) win.DropDownItems.Add("网络和共享中心", null, (EventHandler)delegate { NetUtil.OpenNetSharing(); });
                if (cs.MenuPanel) win.DropDownItems.Add("控制面板", null, (EventHandler)delegate { NetUtil.OpenControlPanel(); });
                if (cs.MenuDevMgr) win.DropDownItems.Add("设备管理器", null, (EventHandler)delegate { NetUtil.OpenDeviceManager(); });
                if (win.DropDownItems.Count > 0) m.Items.Add(win);
            }
            if (cs.MenuAbout)
            {
                if (m.Items.Count > 0) m.Items.Add(new ToolStripSeparator());
                ToolStripItem ab = m.Items.Add("关于 NetProfiles v" + AppCore.AppVersion);
                ab.Click += delegate { OpenAbout(); };
            }
            if (cs.MenuExit)
            {
                if (m.Items.Count > 0) m.Items.Add(new ToolStripSeparator());
                ToolStripItem it = m.Items.Add("退出");
                it.Click += delegate { ExitApp(); };
            }
        }

        // ---------- 悬停可点击列表（TrayTipForm 的条目模式） ----------

        /// <summary>悬停"配置切换"：分组/平铺列出全部配置，点条目直接应用</summary>
        List<TrayTipItem> BuildHoverSwitchItems(ContentSettings cs)
        {
            List<TrayTipItem> list = new List<TrayTipItem>();
            List<Profile> profiles = AppCore.Store.Profiles;
            if (profiles.Count == 0)
            {
                TrayTipItem none = new TrayTipItem();
                none.Text = "（还没有保存的配置）"; none.Disabled = true;
                list.Add(none);
                return list;
            }

            int shown = 0;
            int maxTotal = cs.SwMaxRows;

            if (cs.SwGrouped)
            {
                List<string> order = new List<string>();
                Dictionary<string, List<Profile>> byGroup = new Dictionary<string, List<Profile>>();
                foreach (Profile p in profiles)
                {
                    if (!byGroup.ContainsKey(p.GroupDisplay))
                    {
                        byGroup[p.GroupDisplay] = new List<Profile>();
                        order.Add(p.GroupDisplay);
                    }
                    byGroup[p.GroupDisplay].Add(p);
                }
                foreach (string g in order)
                {
                    if (maxTotal > 0 && shown >= maxTotal) break;
                    TrayTipItem h = new TrayTipItem();
                    h.Text = "【" + g + "】"; h.Header = true;
                    list.Add(h);
                    List<Profile> ps = byGroup[g];
                    int cap = cs.SwRowsPerGroup;
                    int take = cap > 0 ? Math.Min(cap, ps.Count) : ps.Count;
                    if (maxTotal > 0) take = Math.Min(take, maxTotal - shown);
                    for (int i = 0; i < take; i++)
                    {
                        list.Add(MakeTipSwitchItem(ps[i], 1));
                        shown++;
                    }
                    if (take < ps.Count)
                    {
                        TrayTipItem more = new TrayTipItem();
                        more.Text = "… 其余 " + (ps.Count - take) + " 条在主界面查看"; more.Disabled = true; more.Indent = 1;
                        list.Add(more);
                    }
                }
            }
            else
            {
                int take = maxTotal > 0 ? Math.Min(maxTotal, profiles.Count) : profiles.Count;
                for (int i = 0; i < take; i++)
                {
                    list.Add(MakeTipSwitchItem(profiles[i], 0));
                    shown++;
                }
            }

            if (shown < profiles.Count)
            {
                TrayTipItem more = new TrayTipItem();
                more.Text = "… 其余 " + (profiles.Count - shown) + " 条在主界面查看"; more.Disabled = true;
                list.Add(more);
            }
            return list;
        }

        /// <summary>悬停"快捷入口"：各入口按勾选列出，点条目直接执行</summary>
        List<TrayTipItem> BuildHoverEntryItems(ContentSettings cs)
        {
            List<TrayTipItem> list = new List<TrayTipItem>();

            if (cs.MenuStatus)
            {
                bool any = false;
                List<string> hidden = AppCore.Store.Settings.HiddenNics;
                List<string> connNames = NetUtil.AllAdapterNames();   // 只显示"网络连接"里存在的网卡
                foreach (NicInfo n in NetUtil.GetNics())
                {
                    if (!n.IsUp) continue;
                    if (hidden != null && hidden.Contains(n.Name)) continue;
                    if (!connNames.Contains(n.Name)) continue;
                    TrayTipItem t = new TrayTipItem();
                    t.Text = n.Name + ":  " + n.Summary(); t.Disabled = true;
                    list.Add(t);
                    any = true;
                }
                if (!any)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "（当前无已连接的网络）"; t.Disabled = true;
                    list.Add(t);
                }
            }

            if (cs.MenuMain)
            {
                TrayTipItem t = new TrayTipItem();
                t.Text = "打开主界面"; t.Bold = true;
                t.OnClick = delegate { ShowMain(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                list.Add(t);
            }
            if (cs.MenuTools)
            {
                TrayTipItem h = new TrayTipItem();
                h.Text = "快捷工具"; h.Header = true;
                list.Add(h);
                if (cs.MenuMultiPing)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "多 Ping（网段扫描）"; t.Indent = 1;
                    t.OnClick = delegate { OpenMultiPing(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
                if (cs.MenuMask)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "子网掩码计算器"; t.Indent = 1;
                    t.OnClick = delegate { OpenMask(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
                if (cs.MenuPortScan)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "TCP / UDP 端口扫描"; t.Indent = 1;
                    t.OnClick = delegate { OpenPortScan(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
            }
            if (cs.MenuWin)
            {
                TrayTipItem h = new TrayTipItem();
                h.Text = "Windows 位置"; h.Header = true;
                list.Add(h);
                if (cs.MenuNcpa)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "网络连接 (ncpa.cpl)"; t.Indent = 1;
                    t.OnClick = delegate { NetUtil.OpenNcpa(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
                if (cs.MenuNetSharing)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "网络和共享中心"; t.Indent = 1;
                    t.OnClick = delegate { NetUtil.OpenNetSharing(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
                if (cs.MenuPanel)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "控制面板"; t.Indent = 1;
                    t.OnClick = delegate { NetUtil.OpenControlPanel(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
                if (cs.MenuDevMgr)
                {
                    TrayTipItem t = new TrayTipItem();
                    t.Text = "设备管理器"; t.Indent = 1;
                    t.OnClick = delegate { NetUtil.OpenDeviceManager(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                    list.Add(t);
                }
            }
            if (cs.MenuAbout)
            {
                TrayTipItem t = new TrayTipItem();
                t.Text = "关于（v" + AppCore.AppVersion + "）";
                t.OnClick = delegate { OpenAbout(); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
                list.Add(t);
            }
            if (cs.MenuExit)
            {
                TrayTipItem t = new TrayTipItem();
                t.Text = "退出";
                t.OnClick = delegate { ExitApp(); };
                list.Add(t);
            }

            if (list.Count == 0)
            {
                TrayTipItem t = new TrayTipItem();
                t.Text = "（快捷入口已在设置中全部关闭）"; t.Disabled = true;
                list.Add(t);
            }
            return list;
        }

        /// <summary>悬停列表里的配置条目（带 ● 当前生效标记，点击直接应用）</summary>
        TrayTipItem MakeTipSwitchItem(Profile p, int indent)
        {
            TrayTipItem t = new TrayTipItem();
            t.Text = (NetUtil.IsProfileActive(p) ? "● " : "    ") + p.Name + "    " + p.IpSummary;
            t.Indent = indent;
            t.OnClick = delegate { ApplyFromTray(p); suppressHoverUntil = DateTime.Now.AddMilliseconds(800); };
            return t;
        }

        /// <summary>生成一条配置切换菜单项（带 ● 当前生效标记）</summary>
        ToolStripItem MakeSwitchItem(Profile p)
        {
            string text = p.Name + "    " + p.IpSummary;
            if (NetUtil.IsProfileActive(p)) text = "● " + text;
            ToolStripMenuItem pm = new ToolStripMenuItem(text);
            pm.Click += delegate { ApplyFromTray(p); };
            return pm;
        }

        void ApplyFromTray(Profile p)
        {
            string log = AppCore.ApplyProfile(p);
            if (log.Length > 0 && form != null && !form.IsDisposed)
                form.Log("托盘快速切换【" + p.Name + "】:\r\n" + log);
        }

        void OpenMultiPing()
        {
            using (MultiPingForm f = new MultiPingForm("")) { f.ShowDialog(); }
            AppCore.TrimMemory();   // 工具窗关掉后归还工作集
        }

        void OpenMask()
        {
            using (MaskForm f = new MaskForm()) { f.ShowDialog(); }
            AppCore.TrimMemory();
        }

        void OpenPortScan()
        {
            using (PortScanForm f = new PortScanForm("")) { f.ShowDialog(); }
            AppCore.TrimMemory();
        }

        void OpenAbout()
        {
            using (AboutForm f = new AboutForm()) { f.ShowDialog(); }
        }

        public void ShowMain()
        {
            if (form == null || form.IsDisposed)
            {
                form = new MainForm();
                AppCore.Main = form;
            }
            form.ShowUp();
        }

        void ExitApp()
        {
            try
            {
                timer.Stop();
                if (hover != null && !hover.IsDisposed) hover.Close();
                ni.Visible = false;
                ni.Dispose();
            }
            catch { }
            AppCore.Tray = null;
            Application.Exit();
        }
    }

    /// <summary>悬停信息窗里的一条可点击条目（OnClick 为空 = 不可点击）</summary>
    class TrayTipItem
    {
        public string Text = "";
        public bool Header;      // 分组标题（灰色小字）
        public bool Disabled;    // 灰色信息行
        public bool Bold;
        public int Indent;       // 缩进层级
        public EventHandler OnClick;
    }

    /// <summary>
    /// 托盘悬停详情窗：无边框、不抢焦点（WS_EX_NOACTIVATE）、置顶。
    /// 收起规则：光标离开"悬停起点（图标）±32px"且不在窗体内 → 关闭。
    /// 只用 Cursor.Position 之间做比较（同一坐标系），不拿窗体坐标和光标比，避免 DPI 缩放下坐标不一致导致反复弹/收闪烁。
    /// </summary>
    class TrayTipForm : Form
    {
        Label lbl;
        Timer watch;
        Point anchor;
        List<TrayTipItem> items;   // 非空 = 条目模式（可点击列表）

        public TrayTipForm()
        {
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
            TopMost = true;
            BackColor = Color.FromArgb(250, 250, 250);
            Padding = new Padding(1);

            lbl = new Label();
            lbl.BackColor = Color.FromArgb(250, 250, 250);
            lbl.ForeColor = Color.FromArgb(45, 45, 45);
            lbl.Font = new Font("微软雅黑", 9f);
            lbl.Padding = new Padding(12, 9, 14, 10);
            lbl.AutoSize = true;
            Controls.Add(lbl);

            watch = new Timer();
            watch.Interval = 300;
            watch.Tick += WatchTick;
            watch.Start();
        }

        void WatchTick(object s, EventArgs e)
        {
            Point c = Cursor.Position;
            bool inForm = Bounds.Contains(c);
            bool nearIcon = Math.Abs(c.X - anchor.X) <= 32 && Math.Abs(c.Y - anchor.Y) <= 32;
            if (!inForm && !nearIcon) Close();
        }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ExStyle |= 0x08000000; // WS_EX_NOACTIVATE 不抢焦点
                cp.ExStyle |= 0x00000080; // WS_EX_TOOLWINDOW 不进 Alt+Tab
                return cp;
            }
        }

        public void SetText(string s)
        {
            items = null;
            lbl.Text = s;
            lbl.Visible = true;
        }

        /// <summary>条目模式：渲染可点击列表（OnClick 为空的条目只显示不可点）</summary>
        public void SetItems(List<TrayTipItem> list)
        {
            items = list;
        }

        void BuildItemLabels()
        {
            // 清掉上次的动态标签
            for (int i = Controls.Count - 1; i >= 0; i--)
            {
                if (!ReferenceEquals(Controls[i], lbl))
                {
                    Controls[i].Dispose();
                }
            }
            lbl.Visible = false;

            int y = 10;
            int maxW = 140;
            foreach (TrayTipItem it in items)
            {
                Label l = new Label();
                l.Text = it.Text;
                l.AutoSize = true;
                l.BackColor = Color.FromArgb(250, 250, 250);
                bool clickable = it.OnClick != null;
                if (it.Header) l.ForeColor = Color.FromArgb(130, 130, 130);
                else if (it.Disabled) l.ForeColor = Color.Gray;
                else l.ForeColor = Color.FromArgb(30, 30, 30);
                l.Font = new Font("微软雅黑", 9f, it.Bold ? FontStyle.Bold : FontStyle.Regular);
                l.Padding = new Padding(10 + it.Indent * 16, 3, 10, 3);
                if (clickable)
                {
                    l.Cursor = Cursors.Hand;
                    EventHandler onClick = it.OnClick;
                    l.Click += delegate { onClick(l, EventArgs.Empty); Close(); };
                }
                Controls.Add(l);
                l.Location = new Point(6, y);
                Size ps = l.GetPreferredSize(Size.Empty);
                y += ps.Height + l.Padding.Top + l.Padding.Bottom + 2;
                int w = ps.Width + l.Padding.Left + l.Padding.Right + 10;
                if (w > maxW) maxW = w;
            }
            ClientSize = new Size(maxW, y + 4);
        }

        /// <summary>按内容自适应大小，放在光标附近（托盘在右下角时往左上弹）</summary>
        public void PopupAtCursor()
        {
            anchor = Cursor.Position;
            if (items != null) BuildItemLabels();
            else
            {
                lbl.Visible = true;
                Size sz = lbl.GetPreferredSize(Size.Empty);
                ClientSize = new Size(sz.Width + 2, sz.Height + 2);
            }

            Point c = Cursor.Position;
            Rectangle wa = Screen.GetWorkingArea(c);
            int x = c.X - Width - 12;
            int y = c.Y - Height - 12;
            if (x < wa.Left) x = c.X + 12;
            if (y < wa.Top) y = c.Y + 12;
            if (x + Width > wa.Right) x = wa.Right - Width;
            if (y + Height > wa.Bottom) y = wa.Bottom - Height;
            Location = new Point(x, y);

            Show();
        }

        protected override void OnMouseClick(MouseEventArgs e)
        {
            base.OnMouseClick(e);
            Close();
        }

        protected override bool ShowWithoutActivation
        {
            get { return true; }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) { try { watch.Stop(); } catch { } }
            base.Dispose(disposing);
        }
    }
}
