using System;
using System.Collections.Generic;
using System.Drawing;
using System.Windows.Forms;

namespace NetProfiles
{
    /// <summary>
    /// 托盘显示设置。三个动作（悬停/左键/右键）使用完全相同的页面模板：
    /// 每页一个"显示内容"下拉（4 种内容，三个动作一致），
    /// 下面加载该内容自己的设置面板（同一套构建器，互不影响）。
    /// 内容编号：0=配置切换 1=网卡详情 2=快速切换 3=快捷入口
    /// </summary>
    public class SettingsForm : Form
    {
        ComboBox cboPage;
        GroupBox g1, g2, g3;
        PageControls pgHover, pgLeft, pgRight;
        CheckBox chkAutoStart;
        bool nicSyncing = false;   // 防止三页网卡列表同步时递归触发 ItemCheck

        static readonly string[] CONTENT_ITEMS = new string[] {
            "配置切换（列出全部配置供应用）",
            "网卡详情",
            "快捷入口" };

        /// <summary>一个动作页面的全部控件引用</summary>
        class PageControls
        {
            public ComboBox cbo;
            public Panel pSwitch, pDetail, pMenu;
            // 网卡详情
            public CheckBox ip, mask, gw, dns, mac, down;
            public CheckedListBox nicList;
            // 配置切换
            public CheckBox swGrouped, swShowExit;
            public NumericUpDown swMax, swPer;
            // 快捷入口（12 项）
            public CheckBox mMain, mTools, mPing, mMask, mPortScan, mWin, mNcpa, mShare, mPanel, mDev, mStatus, mExit;
        }

        public SettingsForm()
        {
            Text = "设置";
            Font = new Font("微软雅黑", 9f);
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(470, 556);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            MinimizeBox = false;
            Icon = AppCore.GetIcon();

            TraySettings st = AppCore.Store.Settings;

            // ===== 常规 =====
            GroupBox g0 = new GroupBox();
            g0.Text = "常规";
            g0.Location = new Point(16, 12);
            g0.Size = new Size(438, 64);
            Controls.Add(g0);

            chkAutoStart = new CheckBox();
            chkAutoStart.Text = "开机自动启动（最小化到托盘）";
            chkAutoStart.Location = new Point(18, 24);
            chkAutoStart.Size = new Size(220, 22);
            chkAutoStart.Checked = NetUtil.IsAutoStart();
            g0.Controls.Add(chkAutoStart);

            Button btnImport = new Button();
            btnImport.Text = "导入配置…";
            btnImport.Location = new Point(236, 20);
            btnImport.Size = new Size(96, 28);
            btnImport.Click += delegate
            {
                string r = AppCore.ImportIniWithDialog();
                if (r.Length > 0) Close(); // 数据已整体替换，关闭设置窗避免显示旧值
            };
            g0.Controls.Add(btnImport);

            Button btnExport = new Button();
            btnExport.Text = "导出配置…";
            btnExport.Location = new Point(338, 20);
            btnExport.Size = new Size(96, 28);
            btnExport.Click += delegate
            {
                string r = AppCore.ExportIniWithDialog();
                if (r.Length > 0) MessageBox.Show(r, "导出配置");
            };
            g0.Controls.Add(btnExport);

            // ===== 设置对象 =====
            Label lPage = new Label();
            lPage.Text = "设置对象:";
            lPage.Location = new Point(16, 92);
            lPage.Size = new Size(62, 20);
            Controls.Add(lPage);

            cboPage = new ComboBox();
            cboPage.DropDownStyle = ComboBoxStyle.DropDownList;
            cboPage.Location = new Point(84, 88);
            cboPage.Size = new Size(220, 25);
            cboPage.Items.Add("悬停（鼠标停在托盘图标上）");
            cboPage.Items.Add("左键（单击托盘图标）");
            cboPage.Items.Add("右键（单击托盘图标）");
            cboPage.SelectedIndex = 0;
            cboPage.SelectedIndexChanged += delegate { PageChanged(); };
            Controls.Add(cboPage);

            // ===== 三个动作页（同一模板） =====
            g1 = MakePageGroup("悬停（鼠标停在托盘图标上）");
            pgHover = BuildPage(g1, st.Hover, st.HoverContent);

            g2 = MakePageGroup("左键（单击托盘图标）");
            g2.Visible = false;
            pgLeft = BuildPage(g2, st.Left, st.LeftContent);

            g3 = MakePageGroup("右键（单击托盘图标）");
            g3.Visible = false;
            pgRight = BuildPage(g3, st.Right, st.RightContent);

            // ===== 按钮 =====
            Button btnSave = new Button();
            btnSave.Text = "保存";
            btnSave.Size = new Size(110, 34);
            btnSave.Location = new Point(16, 508);
            btnSave.Click += delegate { DoSave(); };
            Controls.Add(btnSave);

            Button btnCancel = new Button();
            btnCancel.Text = "取消";
            btnCancel.Size = new Size(80, 34);
            btnCancel.Location = new Point(136, 508);
            btnCancel.Click += delegate { Close(); };
            Controls.Add(btnCancel);

            AcceptButton = btnSave;
            CancelButton = btnCancel;
        }

        GroupBox MakePageGroup(string title)
        {
            GroupBox g = new GroupBox();
            g.Text = title;
            g.Location = new Point(16, 120);
            g.Size = new Size(438, 376);
            Controls.Add(g);
            return g;
        }

        static Point PANEL_LOC = new Point(12, 58);
        static Size PANEL_SIZE = new Size(414, 306);

        /// <summary>按统一模板构建一个动作页：下拉 + 4 个内容面板</summary>
        PageControls BuildPage(GroupBox g, ContentSettings cs, int contentIdx)
        {
            PageControls pc = new PageControls();

            Label l = new Label();
            l.Text = "显示内容:";
            l.Location = new Point(18, 28);
            l.Size = new Size(62, 20);
            g.Controls.Add(l);

            pc.cbo = new ComboBox();
            pc.cbo.DropDownStyle = ComboBoxStyle.DropDownList;
            pc.cbo.Location = new Point(84, 24);
            pc.cbo.Size = new Size(250, 25);
            foreach (string s in CONTENT_ITEMS) pc.cbo.Items.Add(s);
            pc.cbo.SelectedIndexChanged += delegate { ShowPanel(pc); };
            g.Controls.Add(pc.cbo);

            pc.pSwitch = MakeSwitchPanel(g, pc, cs);
            pc.pDetail = MakeDetailPanel(g, pc, cs);
            pc.pMenu = MakeMenuPanel(g, pc, cs);
            pc.pSwitch.Visible = pc.pDetail.Visible = pc.pMenu.Visible = false;

            pc.cbo.SelectedIndex = ClampIdx(contentIdx, 2);
            return pc;
        }

        void ShowPanel(PageControls pc)
        {
            if (pc.pSwitch == null) return;
            int idx = pc.cbo.SelectedIndex;
            pc.pSwitch.Visible = idx == 0;
            pc.pDetail.Visible = idx == 1;
            pc.pMenu.Visible = idx == 2;
        }

        // ---------- 共享面板模板（三个动作完全一致） ----------

        /// <summary>配置切换面板</summary>
        Panel MakeSwitchPanel(GroupBox g, PageControls pc, ContentSettings cs)
        {
            Panel p = NewPanel(g);
            pc.pSwitch = p;

            pc.swGrouped = MakeCheck(p, "按分组展示（取消勾选则全部平铺列出）", 16, 6, cs.SwGrouped, 340);

            Label lMax = new Label();
            lMax.Text = "最大展示条数（0=不限）";
            lMax.Location = new Point(16, 40);
            lMax.Size = new Size(160, 20);
            p.Controls.Add(lMax);
            pc.swMax = MakeNum(p, 200, 36, cs.SwMaxRows);

            Label lPer = new Label();
            lPer.Text = "每组最多条数（0=不限）";
            lPer.Location = new Point(16, 72);
            lPer.Size = new Size(160, 20);
            p.Controls.Add(lPer);
            pc.swPer = MakeNum(p, 200, 68, cs.SwRowsPerGroup);
            lPer.Enabled = pc.swPer.Enabled = pc.swGrouped.Checked;
            pc.swGrouped.CheckedChanged += delegate { lPer.Enabled = pc.swPer.Enabled = pc.swGrouped.Checked; };

            pc.swShowExit = MakeCheck(p, "显示「退出」", 16, 104, cs.SwShowExit, 200);

            Label tip = new Label();
            tip.Text = "当前生效的配置前面有 ● 标记；超出条数上限时提示到主界面查看。\n悬停模式下点击列表里的配置可直接应用。";
            tip.Location = new Point(16, 136);
            tip.Size = new Size(386, 40);
            tip.ForeColor = Color.Gray;
            p.Controls.Add(tip);
            return p;
        }

        /// <summary>网卡详情面板（逐项勾选 + 网卡勾选列表；网卡名单是全局设置，三页实时同步）</summary>
        Panel MakeDetailPanel(GroupBox g, PageControls pc, ContentSettings cs)
        {
            Panel p = NewPanel(g);
            pc.pDetail = p;

            pc.ip = MakeCheck(p, "IP 地址", 16, 6, cs.ShowIp, 150);
            pc.mask = MakeCheck(p, "子网掩码", 16, 32, cs.ShowMask, 150);
            pc.gw = MakeCheck(p, "网关", 16, 58, cs.ShowGw, 150);
            pc.dns = MakeCheck(p, "DNS", 16, 84, cs.ShowDns, 150);
            pc.mac = MakeCheck(p, "MAC 地址", 16, 110, cs.ShowMac, 150);
            pc.down = MakeCheck(p, "显示未连接的网卡", 16, 136, cs.ShowDown, 190);

            Label lNics = new Label();
            lNics.Text = "要显示的网卡（取消勾选则不显示）:";
            lNics.Location = new Point(216, 6);
            lNics.Size = new Size(190, 20);
            p.Controls.Add(lNics);

            pc.nicList = new CheckedListBox();
            pc.nicList.CheckOnClick = true;
            pc.nicList.Location = new Point(216, 28);
            pc.nicList.Size = new Size(190, 200);
            pc.nicList.HorizontalScrollbar = true;
            pc.nicList.ItemCheck += NicCheckChanged;
            p.Controls.Add(pc.nicList);
            FillNicList(pc.nicList);

            Button btnRefresh = new Button();
            btnRefresh.Text = "刷新网卡";
            btnRefresh.Location = new Point(216, 236);
            btnRefresh.Size = new Size(88, 28);
            btnRefresh.Click += delegate { FillAllNicLists(); };
            p.Controls.Add(btnRefresh);

            Label tip = new Label();
            tip.Text = "网卡名单是全局的托盘显示设置：\n取消勾选的网卡不出现在\n悬停/菜单的网卡详情里。\n主界面下拉不受影响。\n新插入的网卡点「刷新网卡」。";
            tip.Location = new Point(216, 268);
            tip.Size = new Size(190, 60);
            tip.ForeColor = Color.Gray;
            p.Controls.Add(tip);
            return p;
        }

        /// <summary>把系统网卡名填进勾选列表；全局隐藏名单里的取消勾选，其余全勾</summary>
        void FillNicList(CheckedListBox lb)
        {
            List<string> names = NetUtil.AllAdapterNames();
            List<string> keepChecked = new List<string>();
            // 刷新时记住已勾选但当前不在系统列表里的名字（如刚拔掉的网卡），避免丢失
            foreach (object it in lb.Items)
                if (lb.GetItemChecked(lb.Items.IndexOf(it)) && !names.Contains((string)it))
                    keepChecked.Add((string)it);
            List<string> hidden = AppCore.Store.Settings.HiddenNics;
            nicSyncing = true;
            lb.BeginUpdate();
            lb.Items.Clear();
            foreach (string s in names) lb.Items.Add(s, !hidden.Contains(s));
            foreach (string s in keepChecked) if (!names.Contains(s)) lb.Items.Add(s, true);
            lb.EndUpdate();
            nicSyncing = false;
        }

        /// <summary>三个动作页的网卡列表一起刷新（同一份全局名单）</summary>
        void FillAllNicLists()
        {
            if (pgHover != null && pgHover.nicList != null) FillNicList(pgHover.nicList);
            if (pgLeft != null && pgLeft.nicList != null) FillNicList(pgLeft.nicList);
            if (pgRight != null && pgRight.nicList != null) FillNicList(pgRight.nicList);
        }

        /// <summary>任何一个网卡列表勾选变化，同步到另外两个（编辑的是同一份全局名单）</summary>
        void NicCheckChanged(object sender, ItemCheckEventArgs e)
        {
            if (nicSyncing) return;
            CheckedListBox src = (CheckedListBox)sender;
            if (e.Index < 0 || e.Index >= src.Items.Count) return;
            string name = (string)src.Items[e.Index];
            bool val = e.NewValue == CheckState.Checked;
            nicSyncing = true;
            CheckedListBox[] all = new CheckedListBox[] { pgHover.nicList, pgLeft.nicList, pgRight.nicList };
            foreach (CheckedListBox lb in all)
            {
                if (lb == null || lb == src) continue;
                int i = lb.Items.IndexOf(name);
                if (i >= 0) lb.SetItemChecked(i, val);
            }
            nicSyncing = false;
        }

        /// <summary>快捷入口面板（父项 + 子项全部列出勾选）</summary>
        Panel MakeMenuPanel(GroupBox g, PageControls pc, ContentSettings cs)
        {
            Panel p = NewPanel(g);
            pc.pMenu = p;

            pc.mMain = MakeCheck(p, "打开主界面", 16, 6, cs.MenuMain, 300);
            pc.mTools = MakeCheck(p, "快捷工具", 16, 27, cs.MenuTools, 300);
            pc.mPing = MakeCheck(p, "多 Ping（网段扫描）", 40, 48, cs.MenuMultiPing, 300);
            pc.mMask = MakeCheck(p, "子网掩码计算器", 40, 69, cs.MenuMask, 300);
            pc.mPortScan = MakeCheck(p, "TCP / UDP 端口扫描", 40, 90, cs.MenuPortScan, 300);
            pc.mWin = MakeCheck(p, "Windows 位置", 16, 111, cs.MenuWin, 300);
            pc.mNcpa = MakeCheck(p, "网络连接", 40, 132, cs.MenuNcpa, 300);
            pc.mShare = MakeCheck(p, "网络和共享中心", 40, 153, cs.MenuNetSharing, 300);
            pc.mPanel = MakeCheck(p, "控制面板", 40, 174, cs.MenuPanel, 300);
            pc.mDev = MakeCheck(p, "设备管理器", 40, 195, cs.MenuDevMgr, 300);
            pc.mStatus = MakeCheck(p, "网络状态（顶部显示当前 IP）", 16, 216, cs.MenuStatus, 300);
            pc.mExit = MakeCheck(p, "显示「退出」", 16, 237, cs.MenuExit, 300);

            Label tip = new Label();
            tip.Text = "取消勾选的项不会出现在菜单里；父项下所有子项都取消时，父项也不显示。";
            tip.Location = new Point(16, 262);
            tip.Size = new Size(386, 40);
            tip.ForeColor = Color.Gray;
            p.Controls.Add(tip);
            return p;
        }

        Panel NewPanel(GroupBox g)
        {
            Panel p = new Panel();
            p.Location = PANEL_LOC;
            p.Size = PANEL_SIZE;
            g.Controls.Add(p);
            return p;
        }

        NumericUpDown MakeNum(Panel p, int x, int y, int val)
        {
            NumericUpDown n = new NumericUpDown();
            n.Minimum = 0; n.Maximum = 99;
            n.Location = new Point(x, y);
            n.Size = new Size(60, 25);
            n.Value = Clamp(val, n);
            p.Controls.Add(n);
            return n;
        }

        // ---------- 切换 / 工具 ----------

        void PageChanged()
        {
            if (g1 == null || g2 == null || g3 == null) return;
            int idx = cboPage.SelectedIndex;
            g1.Visible = idx == 0;
            g2.Visible = idx == 1;
            g3.Visible = idx == 2;
        }

        int ClampIdx(int v, int max)
        {
            if (v < 0) return 0;
            if (v > max) return max;
            return v;
        }

        CheckBox MakeCheck(Control parent, string text, int x, int y, bool val, int width)
        {
            CheckBox c = new CheckBox();
            c.Text = text;
            c.Location = new Point(x, y);
            c.Size = new Size(width, 22);
            c.Checked = val;
            parent.Controls.Add(c);
            return c;
        }

        decimal Clamp(int v, NumericUpDown n)
        {
            if (v < n.Minimum) return n.Minimum;
            if (v > n.Maximum) return n.Maximum;
            return v;
        }

        // ---------- 保存 ----------

        void SavePage(PageControls pc, ContentSettings cs, ComboBox cbo)
        {
            cs.ShowIp = pc.ip.Checked; cs.ShowMask = pc.mask.Checked;
            cs.ShowGw = pc.gw.Checked; cs.ShowDns = pc.dns.Checked;
            cs.ShowMac = pc.mac.Checked; cs.ShowDown = pc.down.Checked;
            // 未勾选的网卡名 → 全局隐藏名单（三页列表实时同步，取本页即可）
            List<string> hidden = new List<string>();
            for (int i = 0; i < pc.nicList.Items.Count; i++)
                if (!pc.nicList.GetItemChecked(i)) hidden.Add((string)pc.nicList.Items[i]);
            AppCore.Store.Settings.HiddenNics = hidden;
            cs.SwGrouped = pc.swGrouped.Checked;
            cs.SwMaxRows = (int)pc.swMax.Value;
            cs.SwRowsPerGroup = (int)pc.swPer.Value;
            cs.SwShowExit = pc.swShowExit.Checked;
            cs.MenuMain = pc.mMain.Checked; cs.MenuTools = pc.mTools.Checked;
            cs.MenuMultiPing = pc.mPing.Checked; cs.MenuMask = pc.mMask.Checked;
            cs.MenuPortScan = pc.mPortScan.Checked;
            cs.MenuWin = pc.mWin.Checked;
            cs.MenuNcpa = pc.mNcpa.Checked; cs.MenuNetSharing = pc.mShare.Checked;
            cs.MenuPanel = pc.mPanel.Checked; cs.MenuDevMgr = pc.mDev.Checked;
            cs.MenuStatus = pc.mStatus.Checked; cs.MenuExit = pc.mExit.Checked;
        }

        void DoSave()
        {
            TraySettings st = AppCore.Store.Settings;
            st.HoverContent = pgHover.cbo.SelectedIndex;
            st.LeftContent = pgLeft.cbo.SelectedIndex;
            st.RightContent = pgRight.cbo.SelectedIndex;
            SavePage(pgHover, st.Hover, pgHover.cbo);
            SavePage(pgLeft, st.Left, pgLeft.cbo);
            SavePage(pgRight, st.Right, pgRight.cbo);

            try
            {
                if (chkAutoStart.Checked != NetUtil.IsAutoStart())
                    NetUtil.SetAutoStart(chkAutoStart.Checked);
                AppCore.Store.Save();
            }
            catch (Exception ex)
            {
                MessageBox.Show("保存失败: " + ex.Message, "提示");
                return;
            }
            AppCore.RefreshTrayTip();
            Close();
        }
    }
}
