using System;
using System.Collections.Generic;
using System.Drawing;
using System.Text;
using System.Windows.Forms;

namespace NetProfiles
{
    public class MainForm : Form
    {
        // 左侧
        TextBox search;
        TreeView tree;
        Button btnNew, btnDel;

        // 右侧编辑区
        ComboBox cboGroup, cboAdapter, cboMode;
        TextBox txtName, txtIps, txtMask, txtGw, txtDns1, txtNote;
        Button btnApply, btnSave, btnUndo;
        Button btnMask, btnMultiPing, btnPing, btnNcpa, btnPortScan;
        Button btnProbe, btnToggleNic;
        Button btnRename;
        RichTextBox logBox;

        // 顶部
        Label lblNet;
        Button btnRefresh;
        Button btnSettings;
        Button btnAbout;

        ToolTip tip;
        Profile current = null;
        bool isNew = false;
        bool loading = false;
        ContextMenuStrip nodeMenu;      // 配置节点右键
        ContextMenuStrip groupMenu;     // 分组节点右键
        ContextMenuStrip blankMenu;     // 树空白处右键
        TreeNode lastGroupNode;
        DateTime lastDblClick = DateTime.MinValue;

        public MainForm()
        {
            BuildUi();
            RefreshAdapters();
            ReloadTree();
            RefreshStatus();
            Log("网络配置管理器已启动。双击树里的配置即可快速应用；窗口关闭会缩到托盘。");
        }

        void BuildUi()
        {
            Text = "网络配置管理器  v" + AppCore.AppVersion;
            Font = new Font("微软雅黑", 9f);
            StartPosition = FormStartPosition.CenterScreen;
            // 本界面全部控件按 980x640 基准绝对定位：
            // 宽度锁死（取设置 ClientSize 后的实际窗宽），只允许纵向拉高看日志，避免拉伸后布局错乱
            ClientSize = new Size(980, 640);
            int lockedWidth = Width;               // 含边框的实际宽度
            int maxH = SystemInformation.WorkingArea.Height + SystemInformation.CaptionHeight + 16;
            MinimumSize = new Size(lockedWidth, 580);
            MaximumSize = new Size(lockedWidth, maxH); // 高度上限=整屏（注意：0 才是真正的"不限"，但不能写 0，会被钳成高度 0）
            MaximizeBox = false;
            Icon = AppCore.GetIcon();
            ShowInTaskbar = true;

            tip = new ToolTip();
            tip.AutoPopDelay = 8000;
            tip.InitialDelay = 400;

            // ===== 顶部状态栏 =====
            lblNet = new Label();
            lblNet.AutoSize = false;
            lblNet.Location = new Point(10, 12);
            lblNet.Size = new Size(620, 20);
            lblNet.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            lblNet.ForeColor = Color.FromArgb(40, 90, 160);
            lblNet.AutoEllipsis = true;
            Controls.Add(lblNet);

            btnRefresh = new Button();
            btnRefresh.Text = "刷新";
            btnRefresh.Size = new Size(64, 26);
            btnRefresh.Location = new Point(ClientSize.Width - 74 - 70, 9);
            btnRefresh.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnRefresh.Click += delegate { RefreshStatus(); RefreshAdapters(); ReloadTree(); Log("已刷新。"); };
            Controls.Add(btnRefresh);

            btnSettings = new Button();
            btnSettings.Text = "设置";
            btnSettings.Size = new Size(64, 26);
            btnSettings.Location = new Point(ClientSize.Width - 74 - 70 - 70, 9);
            btnSettings.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnSettings.Click += delegate { OpenSettings(); };
            Controls.Add(btnSettings);

            btnAbout = new Button();
            btnAbout.Text = "关于";
            btnAbout.Size = new Size(64, 26);
            btnAbout.Location = new Point(ClientSize.Width - 74, 9);
            btnAbout.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnAbout.Click += delegate { DoAbout(); };
            Controls.Add(btnAbout);

            // ===== 分区 =====
            AddSeparator(8, 44, 980 - 16, false);
            AddSeparator(310, 56, 0, true);

            // ===== 左列：配置列表 =====
            AddZoneTitle(10, 54, 288, "配置列表（双击应用 · 再点重命名 · 右键更多）");

            search = new TextBox();
            search.Location = new Point(8, 78);
            search.Size = new Size(292, 25);
            search.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            search.TextChanged += delegate { ReloadTree(); };
            Controls.Add(search);
            NetUtil.SetCueBanner(search, "🔍 搜索配置名、分组、IP、备注");

            tree = new TreeView();
            tree.Location = new Point(8, 110);
            tree.Size = new Size(292, 602 - 110);
            tree.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right | AnchorStyles.Bottom;
            tree.HideSelection = false;
            tree.FullRowSelect = true;
            tree.ShowLines = true;
            tree.LabelEdit = true;
            tree.AfterSelect += TreeAfterSelect;
            tree.DoubleClick += TreeDoubleClick;
            tree.MouseDown += TreeMouseDown;
            tree.BeforeLabelEdit += TreeBeforeLabelEdit;
            tree.AfterLabelEdit += TreeAfterLabelEdit;
            tree.KeyDown += TreeKeyDown;
            Controls.Add(tree);

            nodeMenu = new ContextMenuStrip();
            nodeMenu.Items.Add("应用配置", null, delegate { DoApply(); });
            nodeMenu.Items.Add("重命名", null, delegate { StartRename(); });
            nodeMenu.Items.Add("删除", null, delegate { DoDelete(); });

            groupMenu = new ContextMenuStrip();
            groupMenu.Items.Add("在此分组新建配置", null, delegate { NewInGroup(lastGroupNode == null ? "" : lastGroupNode.Text); });

            blankMenu = new ContextMenuStrip();
            blankMenu.Items.Add("新建配置", null, delegate { DoNew(); });
            blankMenu.Items.Add("新建分组…", null, delegate { NewGroup(); });

            btnNew = new Button();
            btnNew.Text = "新建配置";
            btnNew.Size = new Size(92, 30);
            btnNew.Location = new Point(8, 602);
            btnNew.Anchor = AnchorStyles.Left | AnchorStyles.Bottom;
            btnNew.Click += delegate { DoNew(); };
            Controls.Add(btnNew);

            btnRename = new Button();
            btnRename.Text = "重命名";
            btnRename.Size = new Size(92, 30);
            btnRename.Location = new Point(104, 602);
            btnRename.Anchor = AnchorStyles.Left | AnchorStyles.Bottom;
            btnRename.Click += delegate { StartRename(); };
            Controls.Add(btnRename);

            btnDel = new Button();
            btnDel.Text = "删除配置";
            btnDel.Size = new Size(100, 30);
            btnDel.Location = new Point(200, 602);
            btnDel.Anchor = AnchorStyles.Left | AnchorStyles.Bottom;
            btnDel.Click += delegate { DoDelete(); };
            Controls.Add(btnDel);

            // ===== 右侧编辑区 =====
            AddZoneTitle(322, 54, 300, "配置编辑");

            AddLabel(320, 78, 50, "分组");
            cboGroup = new ComboBox();
            cboGroup.Location = new Point(372, 74);
            cboGroup.Size = new Size(150, 25);
            cboGroup.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            Controls.Add(cboGroup);

            AddLabel(540, 78, 40, "名称");
            txtName = new TextBox();
            txtName.Location = new Point(582, 74);
            txtName.Size = new Size(980 - 582 - 8, 25);
            txtName.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            Controls.Add(txtName);

            AddLabel(320, 110, 50, "网卡");
            cboAdapter = new ComboBox();
            cboAdapter.Location = new Point(372, 106);
            cboAdapter.Size = new Size(980 - 372 - 8, 25);
            cboAdapter.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            cboAdapter.DropDownStyle = ComboBoxStyle.DropDownList;
            cboAdapter.SelectedIndexChanged += delegate { UpdateToggleNicText(); };
            Controls.Add(cboAdapter);
            tip.SetToolTip(cboAdapter, "要应用这条配置的网卡（列表来自右上角【刷新】）");

            AddLabel(320, 142, 52, "获取方式");
            cboMode = new ComboBox();
            cboMode.Location = new Point(372, 138);
            cboMode.Size = new Size(180, 25);
            cboMode.DropDownStyle = ComboBoxStyle.DropDownList;
            cboMode.Items.Add("手动指定（静态 IP）");
            cboMode.Items.Add("自动获取（DHCP）");
            cboMode.SelectedIndex = 0;
            cboMode.SelectedIndexChanged += delegate { ModeChanged(); };
            Controls.Add(cboMode);
            tip.SetToolTip(cboMode, "选 DHCP 时下面的 IP 等只作记录，应用时会把网卡改成自动获取");

            btnToggleNic = new Button();
            btnToggleNic.Text = "禁用网卡";
            btnToggleNic.Location = new Point(560, 138);
            btnToggleNic.Size = new Size(100, 25);
            btnToggleNic.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            btnToggleNic.Click += delegate { DoToggleNic(); };
            Controls.Add(btnToggleNic);
            tip.SetToolTip(btnToggleNic, "禁用 / 启用当前选中的网卡（等于在网络连接里右键禁用）。按钮文字随网卡状态变化");

            // 四个网络输入框统一几何：标签宽 52，输入框 266x25，两列对齐
            AddLabel(320, 174, 52, "IP 地址");
            txtIps = new TextBox();
            txtIps.Location = new Point(372, 170);
            txtIps.Size = new Size(266, 25);
            txtIps.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            Controls.Add(txtIps);
            tip.SetToolTip(txtIps, "多个 IP 用分号 ; 分隔（如同时连监控网段和门禁网段：192.168.1.10;10.0.0.10）");

            AddLabel(646, 174, 52, "掩码");
            txtMask = new TextBox();
            txtMask.Location = new Point(706, 170);
            txtMask.Size = new Size(266, 25);
            txtMask.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            Controls.Add(txtMask);
            tip.SetToolTip(txtMask, "支持 255.255.255.0 或直接写 24");

            AddLabel(320, 206, 52, "网关");
            txtGw = new TextBox();
            txtGw.Location = new Point(372, 202);
            txtGw.Size = new Size(266, 25);
            txtGw.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            Controls.Add(txtGw);

            AddLabel(646, 206, 52, "DNS");
            txtDns1 = new TextBox();
            txtDns1.Location = new Point(706, 202);
            txtDns1.Size = new Size(266, 25);
            txtDns1.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            Controls.Add(txtDns1);
            tip.SetToolTip(txtDns1, "首选 DNS。备用 DNS 可在设置里不填，如需两个用分号分隔");

            AddLabel(320, 238, 52, "备注");
            txtNote = new TextBox();
            txtNote.Location = new Point(372, 234);
            txtNote.Size = new Size(980 - 372 - 8, 46);
            txtNote.Multiline = true;
            txtNote.Height = 46;
            txtNote.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            Controls.Add(txtNote);

            // 操作按钮（只保留对当前配置的动作）
            btnApply = MakeButton(320, 296, 86, "应用配置", DoApply, "保存并立即改到网卡上（双击左侧配置项同效）");
            btnSave = MakeButton(410, 296, 86, "保存修改", DoSave, "只保存到列表，不动网卡");
            btnProbe = MakeButton(500, 296, 96, "查 IP 占用", DoProbe, "检查 IP 地址栏里第一个 IP 是否已被占用");
            btnUndo = MakeButton(600, 296, 96, "撤销上次", DoUndo, "回到最近一次修改前的状态（含 IP/DNS）");

            // ===== 快捷工具分区 =====
            AddSeparator(320, 336, 980 - 320 - 8, false);
            AddZoneTitle(322, 342, 300, "快捷工具");

            btnMask = MakeButton(320, 366, 84, "掩码计算", DoMask, "子网掩码计算器：拖滑块实时看掩码/网段/可用范围");
            btnMultiPing = MakeButton(408, 366, 84, "多 Ping", DoMultiPing, "整段扫描：支持 192.168.1.0/24 这种整个网段");
            btnPing = MakeButton(496, 366, 88, "Ping 网关", DoPing, "测试当前网卡网关是否连通");
            btnPortScan = MakeButton(588, 366, 88, "端口扫描", DoPortScan, "TCP / UDP 端口扫描：支持端口范围、并发与 CSV 导出");

            // ===== 系统位置分区 =====
            AddZoneTitle(322, 404, 300, "系统位置");

            btnNcpa = MakeButton(320, 426, 88, "网络连接", delegate { NetUtil.OpenNcpa(); }, "打开 Windows 网络连接 (ncpa.cpl)");
            MakeButton(412, 426, 124, "网络和共享中心", delegate { NetUtil.OpenNetSharing(); }, "查看网络状态、共享与适配器设置");
            MakeButton(540, 426, 88, "控制面板", delegate { NetUtil.OpenControlPanel(); }, "打开 Windows 控制面板");
            MakeButton(632, 426, 88, "设备管理器", delegate { NetUtil.OpenDeviceManager(); }, "查看/管理网卡驱动");

            // ===== 运行日志 =====
            AddZoneTitle(322, 462, 300, "运行日志");

            logBox = new RichTextBox();
            logBox.Location = new Point(320, 484);
            logBox.Size = new Size(980 - 320 - 8, 640 - 484 - 40);
            logBox.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right | AnchorStyles.Bottom;
            logBox.ReadOnly = true;
            logBox.BackColor = Color.White;
            logBox.Font = new Font("微软雅黑", 8.5f);
            Controls.Add(logBox);

            AcceptButton = null;
        }

        /// <summary>切换 手动/DHCP 时，置灰不相关的输入框</summary>
        void ModeChanged()
        {
            if (loading) return;
            bool manual = cboMode.SelectedIndex == 0;
            txtIps.Enabled = manual;
            txtMask.Enabled = manual;
            txtGw.Enabled = manual;
            txtDns1.Enabled = manual;
        }

        /// <summary>分区标题（小号加粗灰字，超出宽度自动省略号）</summary>
        void AddZoneTitle(int x, int y, int w, string text)
        {
            Label l = new Label();
            l.Text = text;
            l.Location = new Point(x, y);
            l.Size = new Size(w, 20);
            l.Font = new Font("微软雅黑", 9f, FontStyle.Bold);
            l.ForeColor = Color.FromArgb(95, 106, 122);
            l.BackColor = Color.Transparent;
            l.AutoEllipsis = true;
            Controls.Add(l);
        }

        /// <summary>分隔线。horizontal=true 画横线（w=长度），否则画竖线（高度由 y 到底部）</summary>
        void AddSeparator(int x, int y, int w, bool vertical)
        {
            Label l = new Label();
            l.BackColor = Color.FromArgb(226, 231, 238);
            if (vertical)
            {
                l.Location = new Point(x, y);
                l.Size = new Size(1, ClientSize.Height - y - 40);
                l.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Bottom;
            }
            else
            {
                l.Location = new Point(x, y);
                l.Size = new Size(w, 1);
                l.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            }
            Controls.Add(l);
        }

        void AddLabel(int x, int y, int w, string text)
        {
            Label l = new Label();
            l.Text = text;
            l.Location = new Point(x, y + 4);
            l.Size = new Size(w, 18);
            l.TextAlign = ContentAlignment.MiddleLeft;
            Controls.Add(l);
        }

        Button MakeButton(int x, int y, int w, string text, MethodInvoker onClick, string tooltip)
        {
            Button b = new Button();
            b.Text = text;
            b.Location = new Point(x, y);
            b.Size = new Size(w, 30);
            b.Anchor = AnchorStyles.Left | AnchorStyles.Top;
            b.Click += delegate { onClick(); };
            Controls.Add(b);
            if (tooltip != null) tip.SetToolTip(b, tooltip);
            return b;
        }

        // ---------- 数据 ----------

        /// <summary>导入 config.ini 后由 AppCore 调用：数据已整体替换，全部界面刷新</summary>
        public void OnDataImported()
        {
            RefreshAdapters();
            ReloadTree();
            RefreshStatus();
            Log("已导入 config.ini 备份，全部配置已替换。");
        }

        public void RefreshStatus()
        {
            lblNet.Text = "当前网络:  " + NetUtil.OneLineSummary(2);
            AppCore.RefreshTrayTip();
        }

        public void RefreshAdapters()
        {
            string sel = cboAdapter.Text;
            cboAdapter.Items.Clear();
            // 主界面永远显示全部网卡：与设置页勾选列表同一数据源（netsh 全量名单，含已禁用），
            // 保证两处数量口径一致；设置里取消勾选只影响托盘显示，不影响这里
            List<NicInfo> nics = NetUtil.GetNics();
            foreach (string name in NetUtil.AllAdapterNames())
            {
                NicInfo n = null;
                foreach (NicInfo x in nics)
                    if (x.Name == name) { n = x; break; }
                string tag;
                if (n == null) tag = " [已禁用]";
                else tag = n.IsUp ? "" : " [未连接]";
                cboAdapter.Items.Add(name + tag);
            }
            if (sel.Length > 0 && cboAdapter.Items.Contains(sel)) cboAdapter.Text = sel;
        }

        void OpenSettings()
        {
            using (SettingsForm f = new SettingsForm())
            {
                f.ShowDialog(this);
            }
            Log("托盘显示设置已保存，左/右键菜单和悬停窗会按新设置显示。");
        }

        /// <summary>分组下拉加载已有分组（可编辑下拉，也允许直接输入新分组名）</summary>
        public void RefreshGroupItems()
        {
            if (cboGroup == null) return;
            string cur = cboGroup.Text;
            cboGroup.Items.Clear();
            List<string> groups = new List<string>();
            foreach (Profile p in AppCore.Store.Profiles)
            {
                string gname = p.GroupDisplay;
                if (groups.IndexOf(gname) < 0) groups.Add(gname);
            }
            groups.Sort();
            foreach (string g in groups) cboGroup.Items.Add(g);
            cboGroup.Text = cur;
        }

        void ReloadTree()
        {
            RefreshGroupItems();
            string filter = search.Text.Trim().ToLower();
            tree.BeginUpdate();
            tree.Nodes.Clear();
            Dictionary<string, TreeNode> groups = new Dictionary<string, TreeNode>();
            TreeNode selected = null;
            foreach (Profile p in AppCore.Store.Profiles)
            {
                if (filter.Length > 0)
                {
                    string hay = (p.Group + " " + p.Name + " " + p.Adapter + " " + p.IpSummary + " " + p.Note).ToLower();
                    if (!hay.Contains(filter)) continue;
                }
                TreeNode g;
                if (!groups.TryGetValue(p.GroupDisplay, out g))
                {
                    g = tree.Nodes.Add(p.GroupDisplay);
                    g.ForeColor = Color.FromArgb(110, 110, 110);
                    g.NodeFont = new Font("微软雅黑", 9f, FontStyle.Bold);
                    groups[p.GroupDisplay] = g;
                }
                TreeNode n = g.Nodes.Add(p.Name + "    " + p.IpSummary);
                n.Tag = p;
                if (current != null && current.Id == p.Id) selected = n;
            }
            foreach (TreeNode g in tree.Nodes) g.Expand();
            if (selected != null) tree.SelectedNode = selected;
            tree.EndUpdate();
        }

        void TreeAfterSelect(object sender, TreeViewEventArgs e)
        {
            if (e.Node == null || e.Node.Tag == null) return;
            current = e.Node.Tag as Profile;
            isNew = false;
            FillEditor();
        }

        // ---------- 树内重命名 ----------
        // 双击 = 应用配置（原有行为保留）
        // 再点一次已选中的节点 = 进入重命名（同资源管理器）
        // 右键菜单里有"重命名"，或选中后按 F2

        void TreeDoubleClick(object s, EventArgs e)
        {
            lastDblClick = DateTime.Now;
            DoApply();
        }

        void TreeMouseDown(object s, MouseEventArgs e)
        {
            // 右键统一在这里处理：配置节点 / 分组节点 / 空白处 三种菜单
            if (e.Button == MouseButtons.Right)
            {
                TreeNode n = tree.GetNodeAt(e.X, e.Y);
                bool onNode = n != null && n.Bounds.Contains(e.X, e.Y);
                if (onNode && n.Tag != null)
                {
                    tree.SelectedNode = n;
                    nodeMenu.Show(tree, e.Location);
                }
                else if (onNode)
                {
                    lastGroupNode = n;
                    groupMenu.Show(tree, e.Location);
                }
                else
                {
                    tree.SelectedNode = null;
                    blankMenu.Show(tree, e.Location);
                }
                return;
            }
            if (e.Button != MouseButtons.Left) return;
            TreeNode ln = tree.GetNodeAt(e.X, e.Y);
            if (ln == null || ln.Tag == null || ln != tree.SelectedNode) return;
            TreeNode target = ln;
            BeginInvoke((MethodInvoker)delegate
            {
                if ((DateTime.Now - lastDblClick).TotalMilliseconds < 400) return;
                try { if (target.TreeView != null) target.BeginEdit(); }
                catch { }
            });
        }

        /// <summary>输入小对话框，返回 null 表示取消</summary>
        string PromptInput(string title, string label, string def)
        {
            Form f = new Form();
            f.Text = title;
            f.FormBorderStyle = FormBorderStyle.FixedDialog;
            f.StartPosition = FormStartPosition.CenterParent;
            f.ClientSize = new Size(320, 118);
            f.MaximizeBox = false; f.MinimizeBox = false;
            f.Font = new Font("微软雅黑", 9f);
            Label l = new Label();
            l.Text = label;
            l.Location = new Point(14, 12);
            l.Size = new Size(290, 20);
            f.Controls.Add(l);
            TextBox t = new TextBox();
            t.Location = new Point(14, 38);
            t.Size = new Size(290, 25);
            t.Text = def;
            f.Controls.Add(t);
            Button ok = new Button();
            ok.Text = "确定";
            ok.DialogResult = DialogResult.OK;
            ok.Location = new Point(140, 76);
            ok.Size = new Size(78, 28);
            f.Controls.Add(ok);
            Button cancel = new Button();
            cancel.Text = "取消";
            cancel.DialogResult = DialogResult.Cancel;
            cancel.Location = new Point(226, 76);
            cancel.Size = new Size(78, 28);
            f.Controls.Add(cancel);
            f.AcceptButton = ok;
            f.CancelButton = cancel;
            if (f.ShowDialog(this) != DialogResult.OK) return null;
            return t.Text.Trim();
        }

        /// <summary>新建分组：建一条属于该分组的空配置并进入编辑</summary>
        void NewGroup()
        {
            string g = PromptInput("新建分组", "分组名称：", "");
            if (string.IsNullOrEmpty(g)) return;
            foreach (Profile q in AppCore.Store.Profiles)
            {
                if (q.GroupDisplay == g) { MessageBox.Show("分组【" + g + "】已存在。", "提示"); return; }
            }
            Profile p = new Profile();
            p.Group = g;
            p.Name = "新配置";
            AppCore.Store.Profiles.Add(p);
            AppCore.Store.Save();
            ReloadTree();
            SelectProfileById(p.Id);
            Log("已新建分组【" + g + "】及其第一条配置，请继续填写右侧信息。");
        }

        /// <summary>在指定分组下新建配置</summary>
        void NewInGroup(string group)
        {
            DoNew();
            if (!string.IsNullOrEmpty(group)) cboGroup.Text = group;
        }

        void SelectProfileById(string id)
        {
            foreach (TreeNode g in tree.Nodes)
                foreach (TreeNode n in g.Nodes)
                    if (n.Tag is Profile && ((Profile)n.Tag).Id == id)
                    {
                        tree.SelectedNode = n;
                        return;
                    }
        }

        void TreeKeyDown(object s, KeyEventArgs e)
        {
            if (e.KeyCode == Keys.F2) { StartRename(); e.Handled = true; }
        }

        void StartRename()
        {
            if (tree.SelectedNode != null && tree.SelectedNode.Tag != null)
                tree.SelectedNode.BeginEdit();
        }

        void TreeBeforeLabelEdit(object s, NodeLabelEditEventArgs e)
        {
            if (e.Node == null || e.Node.Tag == null) { e.CancelEdit = true; return; }
            // 编辑时只显示名字，不带 IP 后缀
            e.Node.Text = ((Profile)e.Node.Tag).Name;
        }

        void TreeAfterLabelEdit(object s, NodeLabelEditEventArgs e)
        {
            Profile p = e.Node == null ? null : e.Node.Tag as Profile;
            if (p != null && e.Label != null)
            {
                string name = e.Label.Trim();
                if (name.Length == 0)
                {
                    MessageBox.Show("名称不能为空。", "提示");
                    e.CancelEdit = true;
                }
                else
                {
                    p.Name = name;
                    AppCore.Store.Save();
                    Log("已重命名为【" + name + "】。");
                }
            }
            tree.BeginInvoke((MethodInvoker)delegate { ReloadTree(); });
        }

        void FillEditor()
        {
            if (current == null) return;
            loading = true;
            cboGroup.Text = current.Group;
            txtName.Text = current.Name;
            if (cboAdapter.Items.Count == 0) RefreshAdapters();
            int idx = cboAdapter.FindString(current.Adapter);
            if (idx >= 0) cboAdapter.SelectedIndex = idx;
            cboMode.SelectedIndex = current.Dhcp ? 1 : 0;
            txtIps.Text = string.Join(";", current.Ips.ToArray());
            txtMask.Text = current.Mask;
            txtGw.Text = current.Gateway;
            txtDns1.Text = current.Dns1;
            txtNote.Text = current.Note;
            loading = false;
            ModeChanged();
            UpdateToggleNicText();
        }

        bool SaveFromEditor()
        {
            if (loading) return false;
            string name = txtName.Text.Trim();
            if (name.Length == 0) { MessageBox.Show("请先填配置名称。", "提示"); return false; }
            string adapterRaw = cboAdapter.Text;
            string adapter = adapterRaw;
            int cut = adapter.IndexOf(" [");
            if (cut > 0) adapter = adapter.Substring(0, cut);

            bool dhcp = cboMode.SelectedIndex == 1;

            List<string> ips = new List<string>();
            string raw = txtIps.Text.Replace('；', ';');
            string[] parts = raw.Split(new char[] { '\r', '\n', ';' });
            foreach (string p0 in parts)
            {
                string s = p0.Trim();
                if (s.Length == 0) continue;
                System.Net.IPAddress dummy;
                if (!System.Net.IPAddress.TryParse(s, out dummy))
                {
                    MessageBox.Show("IP 格式不对: " + s, "提示");
                    return false;
                }
                ips.Add(s);
            }
            string mask = txtMask.Text.Trim();
            if (mask.Length == 0) mask = "255.255.255.0";
            if (NetUtil.MaskToDotted(mask) == null)
            {
                MessageBox.Show("子网掩码格式不对: " + mask, "提示");
                return false;
            }
            string gw = txtGw.Text.Trim();
            if (gw.Length > 0)
            {
                System.Net.IPAddress dummy;
                if (!System.Net.IPAddress.TryParse(gw, out dummy))
                {
                    MessageBox.Show("网关格式不对: " + gw, "提示");
                    return false;
                }
            }

            if (isNew || current == null)
            {
                current = new Profile();
                AppCore.Store.Profiles.Add(current);
                isNew = false;
            }
            current.Group = cboGroup.Text.Trim();
            current.Name = name;
            current.Adapter = adapter;
            current.Dhcp = dhcp;
            current.Ips = ips;
            current.Mask = mask;
            current.Gateway = gw;
            current.Dns1 = txtDns1.Text.Trim();
            current.Dns2 = "";   // DNS2 已从界面移除
            current.Note = txtNote.Text.Trim();
            AppCore.Store.LastAdapter = adapter;
            AppCore.Store.Save();
            return true;
        }

        // ---------- 动作 ----------

        void DoNew()
        {
            current = null;
            isNew = true;
            loading = true;
            cboGroup.Text = "";
            txtName.Text = "新配置";
            cboMode.SelectedIndex = 0;
            txtIps.Text = "";
            txtMask.Text = "255.255.255.0";
            txtGw.Text = "";
            txtDns1.Text = "";
            txtNote.Text = "";
            loading = false;
            ModeChanged();
            txtName.Focus();
            txtName.SelectAll();
            Log("新建模式：填好后点【保存修改】或直接【应用配置】。");
        }

        void DoDelete()
        {
            if (current == null || isNew)
            {
                MessageBox.Show("先在左边选中要删的配置。", "提示");
                return;
            }
            DialogResult dr = MessageBox.Show("确定删除【" + current.Name + "】？",
                "删除确认", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
            if (dr != DialogResult.OK) return;
            AppCore.Store.Profiles.Remove(current);
            AppCore.Store.Save();
            current = null;
            ReloadTree();
            Log("已删除。");
        }

        void DoApply()
        {
            if (current == null || isNew)
            {
                MessageBox.Show("先在左边选中一个配置（或点新建）。", "提示");
                return;
            }
            if (!SaveFromEditor()) return;
            UseWaitCursor = true;
            try
            {
                if (current.Dhcp)
                {
                    // DHCP 模式：把网卡改成自动获取
                    if (current.Adapter.Length == 0)
                    {
                        MessageBox.Show("先在编辑区选择网卡。", "提示");
                        return;
                    }
                    AppCore.TakeSnapshot(current.Adapter);
                    string log = NetUtil.SetDhcp(current.Adapter);
                    Log("【" + current.Adapter + "】" + log);
                    System.Threading.Thread.Sleep(1200);
                    ReloadTree();
                    RefreshStatus();
                    Log("应用完成（DHCP）。当前网络 → " + NetUtil.OneLineSummary(2));
                }
                else
                {
                    string log = AppCore.ApplyProfile(current);
                    if (log.Length > 0)
                    {
                        Log(log);
                        RefreshStatus();
                        ReloadTree();
                        Log("应用完成。当前网络 → " + NetUtil.OneLineSummary(2));
                    }
                    else Log("已取消。");
                }
            }
            finally { UseWaitCursor = false; }
        }

        void DoSave()
        {
            if (SaveFromEditor())
            {
                ReloadTree();
                Log("已保存【" + txtName.Text.Trim() + "】。");
            }
        }

        void DoUndo()
        {
            UseWaitCursor = true;
            try
            {
                string log = AppCore.UndoLast();
                Log(log);
                RefreshStatus();
            }
            finally { UseWaitCursor = false; }
        }

        void DoMask()
        {
            MaskForm f = new MaskForm();
            if (current != null && !isNew && current.Ips.Count > 0)
                f.InitialIp = current.Ips[0];
            f.ShowDialog(this);
        }

        void DoMultiPing()
        {
            string target = "";
            if (current != null && !isNew && current.Ips.Count > 0)
            {
                string ip = current.Ips[0];
                string mask = NetUtil.MaskToDotted(current.Mask);
                uint ipu, m;
                if (NetUtil.TryIpToUInt(ip, out ipu) && NetUtil.TryIpToUInt(mask, out m))
                {
                    int bits = NetUtil.MaskToBits(mask);
                    if (bits > 0) target = NetUtil.UIntToIp(ipu & m) + "/" + bits.ToString();
                }
                if (target.Length == 0) target = ip;
            }
            MultiPingForm f = new MultiPingForm(target);
            f.ShowDialog(this);
        }

        void DoPortScan()
        {
            // 目标默认取当前配置第一个 IP 或网关，方便直接扫对面设备
            string host = "";
            if (current != null && !isNew)
            {
                if (current.Ips.Count > 0) host = current.Ips[0];
                else if (current.Gateway.Length > 0) host = current.Gateway;
            }
            if (host.Length == 0)
            {
                NicInfo n = NetUtil.FindNic(StripTag(cboAdapter.Text));
                if (n != null && n.Gateways.Count > 0) host = n.Gateways[0];
                else if (n != null && n.Ips.Count > 0) host = n.Ips[0];
            }
            using (PortScanForm f = new PortScanForm(host)) { f.ShowDialog(this); }
            AppCore.TrimMemory();
        }

        void DoAbout()
        {
            using (AboutForm f = new AboutForm()) { f.ShowDialog(this); }
        }

        void DoPing()
        {
            NicInfo n = NetUtil.FindNic(StripTag(cboAdapter.Text));
            if (n == null || n.Gateways.Count == 0)
            {
                Log("该网卡当前没有网关，无法 Ping。");
                return;
            }
            string gw = n.Gateways[0];
            UseWaitCursor = true;
            bool ok;
            try { ok = NetUtil.PingHost(gw, 1500); }
            finally { UseWaitCursor = false; }
            Log(ok ? "Ping 网关 " + gw + " → 通 ✔" : "Ping 网关 " + gw + " → 不通 ✘");
        }

        /// <summary>按当前网卡的管理状态，更新"禁用/启用"按钮文字</summary>
        void UpdateToggleNicText()
        {
            if (btnToggleNic == null) return;
            string adapter = StripTag(cboAdapter.Text);
            if (adapter.Length == 0)
            {
                btnToggleNic.Enabled = false;
                btnToggleNic.Text = "禁用/启用";
                return;
            }
            UseWaitCursor = true;
            bool en;
            try { en = NetUtil.IsAdapterEnabled(adapter); }
            finally { UseWaitCursor = false; }
            btnToggleNic.Enabled = true;
            btnToggleNic.Text = en ? "禁用网卡" : "启用网卡";
        }

        void DoToggleNic()
        {
            string adapter = StripTag(cboAdapter.Text);
            if (adapter.Length == 0)
            {
                MessageBox.Show("先在【网卡】里选择要操作的网卡。", "提示");
                return;
            }
            bool en = NetUtil.IsAdapterEnabled(adapter);
            DialogResult dr = MessageBox.Show(
                "确定要" + (en ? "禁用" : "启用") + "网卡【" + adapter + "】吗？" + (en ? "\n\n禁用后该网卡会立即断网，可在网络连接里重新启用。" : ""),
                "确认", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
            if (dr != DialogResult.OK) return;
            UseWaitCursor = true;
            string r;
            try { r = NetUtil.SetAdapterEnabled(adapter, !en); }
            finally { UseWaitCursor = false; }
            Log("【" + adapter + "】" + r);
            if (en) System.Threading.Thread.Sleep(600);
            UpdateToggleNicText();
        }

        void DoProbe()
        {
            string ip = txtIps.Text.Trim().Split(new char[] { ';', '；' })[0].Trim();
            if (ip.Length == 0)
            {
                MessageBox.Show("先在 IP 地址栏填一个要检测的 IP。", "提示");
                return;
            }
            UseWaitCursor = true;
            bool used;
            try { used = NetUtil.PingHost(ip, 900); }
            finally { UseWaitCursor = false; }
            Log(used
                ? "IP " + ip + " → 有响应，可能已被占用 ✘"
                : "IP " + ip + " → 无响应，大概率空闲 ✔");
        }

        static string StripTag(string s)
        {
            int cut = s.IndexOf(" [");
            return cut > 0 ? s.Substring(0, cut) : s;
        }

        public void Log(string msg)
        {
            if (logBox == null) return;
            logBox.SelectionStart = logBox.TextLength;
            logBox.SelectionColor = Color.FromArgb(70, 70, 70);
            logBox.AppendText("[" + DateTime.Now.ToString("HH:mm:ss") + "] ");
            logBox.SelectionColor = Color.Black;
            logBox.AppendText(msg.Replace("\n", Environment.NewLine) + Environment.NewLine);
            logBox.ScrollToCaret();
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (e.CloseReason == CloseReason.UserClosing && AppCore.Tray != null)
            {
                e.Cancel = true;
                Hide();
                AppCore.TrimMemory();   // 收进托盘后归还工作集
                return;
            }
            base.OnFormClosing(e);
        }

        public void ShowUp()
        {
            Show();
            if (WindowState == FormWindowState.Minimized) WindowState = FormWindowState.Normal;
            Activate();
        }
    }
}
