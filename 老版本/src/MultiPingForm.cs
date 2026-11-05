using System;
using System.Collections.Generic;
using System.Drawing;
using System.Net.NetworkInformation;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using WinTimer = System.Windows.Forms.Timer;

namespace NetProfiles
{
    /// <summary>多 Ping 工具：支持整段扫描（CIDR / 范围 / 通配），并发探测，实时出结果</summary>
    public class MultiPingForm : Form
    {
        private class PingResult
        {
            public string Ip = "";
            public bool Alive = false;
            public long Ms = -1;
            public string Status = "";
            public uint Order = 0;
        }

        TextBox txtTarget;
        NumericUpDown numTimeout, numThreads;
        Button btnStart, btnStop, btnExport;
        CheckBox chkOnlyAlive;
        ProgressBar bar;
        Label lblStat, lblHint;
        DataGridView grid;
        WinTimer uiTimer;

        readonly List<PingResult> all = new List<PingResult>();
        readonly List<PingResult> pending = new List<PingResult>();
        readonly object locker = new object();
        volatile bool cancel = false;
        volatile bool running = false;
        int total = 0;
        int done = 0;

        public MultiPingForm()
        {
            Text = "多 Ping 工具 - 网段扫描";
            Font = new Font("微软雅黑", 9f);
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(760, 600);
            MaximizeBox = false;
            MinimumSize = new Size(620, 460);
            Icon = AppCore.GetIcon();

            Label l1 = new Label();
            l1.Text = "目标";
            l1.Location = new Point(16, 20);
            l1.Size = new Size(44, 18);
            Controls.Add(l1);

            txtTarget = new TextBox();
            txtTarget.Location = new Point(62, 16);
            txtTarget.Size = new Size(432, 25);
            txtTarget.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            txtTarget.Text = "192.168.1.0/24";
            txtTarget.KeyDown += delegate(object s, KeyEventArgs e)
            {
                if (e.KeyCode == Keys.Enter) { e.SuppressKeyPress = true; StartScan(); }
            };
            Controls.Add(txtTarget);

            Label l2 = new Label();
            l2.Text = "超时(ms)";
            l2.Location = new Point(506, 20);
            l2.Size = new Size(64, 18);
            l2.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(l2);

            numTimeout = new NumericUpDown();
            numTimeout.Location = new Point(572, 16);
            numTimeout.Size = new Size(62, 25);
            numTimeout.Minimum = 100;
            numTimeout.Maximum = 5000;
            numTimeout.Increment = 100;
            numTimeout.Value = 600;
            numTimeout.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(numTimeout);

            Label l3 = new Label();
            l3.Text = "并发";
            l3.Location = new Point(652, 20);
            l3.Size = new Size(40, 18);
            l3.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(l3);

            numThreads = new NumericUpDown();
            numThreads.Location = new Point(692, 16);
            numThreads.Size = new Size(52, 25);
            numThreads.Minimum = 4;
            numThreads.Maximum = 128;
            numThreads.Increment = 4;
            numThreads.Value = 48;
            numThreads.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(numThreads);

            lblHint = new Label();
            lblHint.Location = new Point(16, 46);
            lblHint.Size = new Size(728, 20);
            lblHint.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            lblHint.ForeColor = Color.FromArgb(140, 140, 140);
            lblHint.Text = "支持：192.168.1.0/24　|　192.168.1.1-254　|　192.168.1.*　|　单个 IP；多个用逗号分隔（最多 4096 个）";
            Controls.Add(lblHint);

            btnStart = new Button();
            btnStart.Text = "开始扫描";
            btnStart.Location = new Point(16, 72);
            btnStart.Size = new Size(96, 30);
            btnStart.Click += delegate { StartScan(); };
            Controls.Add(btnStart);

            btnStop = new Button();
            btnStop.Text = "停止";
            btnStop.Location = new Point(120, 72);
            btnStop.Size = new Size(84, 30);
            btnStop.Enabled = false;
            btnStop.Click += delegate { cancel = true; lblStat.Text = "正在停止…"; };
            Controls.Add(btnStop);

            btnExport = new Button();
            btnExport.Text = "导出结果";
            btnExport.Location = new Point(212, 72);
            btnExport.Size = new Size(96, 30);
            btnExport.Click += delegate { ExportResults(); };
            Controls.Add(btnExport);

            chkOnlyAlive = new CheckBox();
            chkOnlyAlive.Text = "只显示在线";
            chkOnlyAlive.Location = new Point(320, 76);
            chkOnlyAlive.Size = new Size(110, 24);
            chkOnlyAlive.CheckedChanged += delegate { RebuildGrid(); };
            Controls.Add(chkOnlyAlive);

            bar = new ProgressBar();
            bar.Location = new Point(16, 112);
            bar.Size = new Size(728, 16);
            bar.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            Controls.Add(bar);

            lblStat = new Label();
            lblStat.Location = new Point(16, 134);
            lblStat.Size = new Size(728, 20);
            lblStat.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            lblStat.Text = "就绪。点【开始扫描】或按回车开始。";
            Controls.Add(lblStat);

            grid = new DataGridView();
            grid.Location = new Point(16, 160);
            grid.Size = new Size(728, 420);
            grid.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right | AnchorStyles.Bottom;
            grid.AllowUserToAddRows = false;
            grid.AllowUserToDeleteRows = false;
            grid.AllowUserToResizeRows = false;
            grid.ReadOnly = true;
            grid.RowHeadersVisible = false;
            grid.SelectionMode = DataGridViewSelectionMode.FullRowSelect;
            grid.MultiSelect = false;
            grid.BackgroundColor = Color.White;
            grid.BorderStyle = BorderStyle.FixedSingle;
            grid.AutoSizeColumnsMode = DataGridViewAutoSizeColumnsMode.Fill;
            DataGridViewTextBoxColumn c1 = new DataGridViewTextBoxColumn();
            c1.HeaderText = "IP 地址";
            c1.FillWeight = 40;
            c1.SortMode = DataGridViewColumnSortMode.NotSortable;
            grid.Columns.Add(c1);
            DataGridViewTextBoxColumn c2 = new DataGridViewTextBoxColumn();
            c2.HeaderText = "状态";
            c2.FillWeight = 35;
            c2.SortMode = DataGridViewColumnSortMode.NotSortable;
            grid.Columns.Add(c2);
            DataGridViewTextBoxColumn c3 = new DataGridViewTextBoxColumn();
            c3.HeaderText = "延迟 (ms)";
            c3.FillWeight = 25;
            c3.SortMode = DataGridViewColumnSortMode.NotSortable;
            grid.Columns.Add(c3);
            grid.CellDoubleClick += delegate(object s, DataGridViewCellEventArgs e)
            {
                if (e.RowIndex < 0) return;
                object v = grid.Rows[e.RowIndex].Cells[0].Value;
                if (v == null) return;
                try { Clipboard.SetText(v.ToString()); lblStat.Text = "已复制 " + v.ToString(); }
                catch { }
            };
            Controls.Add(grid);

            uiTimer = new WinTimer();
            uiTimer.Interval = 300;
            uiTimer.Tick += delegate { FlushPending(); };
        }

        /// <summary>可预填目标（例如从当前选中的配置算出 192.168.1.0/24）</summary>
        public MultiPingForm(string initialTarget) : this()
        {
            if (!string.IsNullOrEmpty(initialTarget)) txtTarget.Text = initialTarget;
        }

        // ---------- 扫描 ----------

        void StartScan()
        {
            if (running) return;
            string err;
            List<string> ips = NetUtil.ExpandTargets(txtTarget.Text, 4096, out err);
            if (err.Length > 0)
            {
                MessageBox.Show(err, "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }

            all.Clear();
            lock (locker) { pending.Clear(); }
            grid.Rows.Clear();
            total = ips.Count;
            done = 0;
            cancel = false;
            running = true;
            bar.Maximum = total;
            bar.Value = 0;
            lblStat.Text = "正在 Ping 0 / " + total + " …";
            btnStart.Enabled = false;
            btnStop.Enabled = true;

            int timeout = (int)numTimeout.Value;
            int threads = (int)numThreads.Value;
            Thread th = new Thread(delegate() { Scan(ips, timeout, threads); });
            th.IsBackground = true;
            th.Start();
            uiTimer.Start();
        }

        void Scan(List<string> ips, int timeout, int threads)
        {
            try
            {
                ParallelOptions opt = new ParallelOptions();
                opt.MaxDegreeOfParallelism = threads;
                Parallel.ForEach(ips, opt, delegate(string ip)
                {
                    if (cancel) return;
                    PingResult r = PingOne(ip, timeout);
                    lock (locker) { pending.Add(r); }
                    Interlocked.Increment(ref done);
                });
            }
            catch { }
            try
            {
                if (IsHandleCreated && !IsDisposed) BeginInvoke(new Action(FinishScan));
            }
            catch { }
        }

        static PingResult PingOne(string ip, int timeout)
        {
            PingResult r = new PingResult();
            r.Ip = ip;
            uint order;
            if (NetUtil.TryIpToUInt(ip, out order)) r.Order = order;
            try
            {
                using (Ping p = new Ping())
                {
                    PingReply rep = p.Send(ip, timeout);
                    if (rep.Status == IPStatus.Success)
                    {
                        r.Alive = true;
                        r.Ms = rep.RoundtripTime;
                        r.Status = "在线";
                    }
                    else
                    {
                        r.Status = StatusText(rep.Status);
                    }
                }
            }
            catch (Exception ex)
            {
                r.Status = ex.Message.Length > 12 ? ex.Message.Substring(0, 12) : ex.Message;
            }
            return r;
        }

        static string StatusText(IPStatus st)
        {
            switch (st)
            {
                case IPStatus.TimedOut: return "超时";
                case IPStatus.DestinationHostUnreachable: return "主机不可达";
                case IPStatus.DestinationNetworkUnreachable: return "网络不可达";
                case IPStatus.DestinationPortUnreachable: return "端口不可达";
                case IPStatus.TtlExpired: return "TTL 过期";
                default: return st.ToString();
            }
        }

        void FinishScan()
        {
            FlushPending();
            uiTimer.Stop();
            running = false;
            btnStart.Enabled = true;
            btnStop.Enabled = false;
            bar.Value = bar.Maximum;
            int alive = 0;
            foreach (PingResult r in all) if (r.Alive) alive++;
            lblStat.Text = "扫描完成：" + alive + " / " + total + " 在线" + (cancel ? "（已中断）" : "");
            RebuildGrid();
        }

        void FlushPending()
        {
            List<PingResult> batch = new List<PingResult>();
            lock (locker)
            {
                if (pending.Count == 0) return;
                batch.AddRange(pending);
                pending.Clear();
            }
            grid.SuspendLayout();
            foreach (PingResult r in batch)
            {
                all.Add(r);
                if (!chkOnlyAlive.Checked) AddRow(r);
            }
            grid.ResumeLayout();
            if (total > 0)
            {
                int d = done;
                if (d > total) d = total;
                bar.Value = d;
                if (running) lblStat.Text = "正在 Ping " + d + " / " + total + " …";
            }
        }

        void AddRow(PingResult r)
        {
            int idx = grid.Rows.Add(r.Ip, r.Status, r.Ms >= 0 ? r.Ms.ToString() : "");
            DataGridViewRow row = grid.Rows[idx];
            if (r.Alive) row.DefaultCellStyle.ForeColor = Color.FromArgb(0, 128, 60);
            else row.DefaultCellStyle.ForeColor = Color.FromArgb(150, 150, 150);
        }

        void RebuildGrid()
        {
            List<PingResult> list = new List<PingResult>(all);
            list.Sort(delegate(PingResult a, PingResult b) { return a.Order.CompareTo(b.Order); });
            grid.SuspendLayout();
            grid.Rows.Clear();
            foreach (PingResult r in list)
            {
                if (chkOnlyAlive.Checked && !r.Alive) continue;
                AddRow(r);
            }
            grid.ResumeLayout();
        }

        void ExportResults()
        {
            if (all.Count == 0)
            {
                MessageBox.Show("还没有结果可导出。", "提示");
                return;
            }
            SaveFileDialog sfd = new SaveFileDialog();
            sfd.Filter = "CSV 文件 (*.csv)|*.csv";
            sfd.FileName = "Ping结果_" + DateTime.Now.ToString("yyyyMMdd_HHmmss") + ".csv";
            if (sfd.ShowDialog() != DialogResult.OK) return;
            List<PingResult> list = new List<PingResult>(all);
            list.Sort(delegate(PingResult a, PingResult b) { return a.Order.CompareTo(b.Order); });
            StringBuilder sb = new StringBuilder();
            sb.AppendLine("IP地址,状态,延迟(ms)");
            foreach (PingResult r in list)
            {
                sb.Append(r.Ip).Append(',').Append(r.Status).Append(',')
                  .Append(r.Ms >= 0 ? r.Ms.ToString() : "").Append("\r\n");
            }
            try
            {
                System.IO.File.WriteAllText(sfd.FileName, sb.ToString(), new UTF8Encoding(true));
                lblStat.Text = "已导出 " + list.Count + " 条结果到 " + sfd.FileName;
            }
            catch (Exception ex)
            {
                MessageBox.Show("导出失败: " + ex.Message, "提示");
            }
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            cancel = true;
            uiTimer.Stop();
            base.OnFormClosing(e);
        }
    }
}
