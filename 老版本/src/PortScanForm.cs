using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using WinTimer = System.Windows.Forms.Timer;

namespace NetProfiles
{
    /// <summary>端口扫描：TCP 连接扫描 + UDP 探测（并发、实时结果、可停止、可导出）</summary>
    public class PortScanForm : Form
    {
        class PortResult
        {
            public int Port;
            public string Proto = "TCP";
            public string State = "";     // 开放 / 关闭 / 被过滤 / 开放|被过滤
            public long Ms = -1;
            public uint Order = 0;
            public string Note = "";
            public bool Open = false;
        }

        TextBox txtHost, txtPorts;
        NumericUpDown numTimeout, numThreads;
        CheckBox chkTcp, chkUdp, chkOnlyOpen;
        ComboBox cboPreset;
        Button btnStart, btnStop, btnExport;
        ProgressBar bar;
        Label lblStat, lblHint;
        DataGridView grid;
        WinTimer uiTimer;

        readonly List<PortResult> all = new List<PortResult>();
        readonly List<PortResult> pending = new List<PortResult>();
        readonly object locker = new object();
        volatile bool cancel = false;
        volatile bool running = false;
        int total = 0;
        int done = 0;

        static readonly int[] COMMON_PORTS = new int[] {
            21, 22, 23, 25, 53, 80, 110, 135, 139, 143, 443, 445, 993, 995,
            1433, 1521, 3306, 3389, 5432, 5900, 6379, 8080, 8443, 9000, 27017 };

        public PortScanForm(string initialHost)
        {
            Text = "端口扫描 - TCP / UDP";
            Font = new Font("微软雅黑", 9f);
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(780, 620);
            MaximizeBox = false;
            MinimumSize = new Size(660, 480);
            Icon = AppCore.GetIcon();

            Label l1 = new Label();
            l1.Text = "目标主机";
            l1.Location = new Point(16, 20);
            l1.Size = new Size(64, 18);
            Controls.Add(l1);

            txtHost = new TextBox();
            txtHost.Location = new Point(84, 16);
            txtHost.Size = new Size(200, 25);
            txtHost.Text = string.IsNullOrEmpty(initialHost) ? "127.0.0.1" : initialHost;
            Controls.Add(txtHost);

            Label l2 = new Label();
            l2.Text = "端口";
            l2.Location = new Point(296, 20);
            l2.Size = new Size(34, 18);
            Controls.Add(l2);

            txtPorts = new TextBox();
            txtPorts.Location = new Point(332, 16);
            txtPorts.Size = new Size(180, 25);
            txtPorts.Text = "1-1024";
            Controls.Add(txtPorts);

            Label l3 = new Label();
            l3.Text = "超时(ms)";
            l3.Location = new Point(524, 20);
            l3.Size = new Size(60, 18);
            l3.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(l3);

            numTimeout = new NumericUpDown();
            numTimeout.Location = new Point(586, 16);
            numTimeout.Size = new Size(60, 25);
            numTimeout.Minimum = 100;
            numTimeout.Maximum = 5000;
            numTimeout.Increment = 100;
            numTimeout.Value = 500;
            numTimeout.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(numTimeout);

            Label l4 = new Label();
            l4.Text = "并发";
            l4.Location = new Point(656, 20);
            l4.Size = new Size(34, 18);
            l4.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(l4);

            numThreads = new NumericUpDown();
            numThreads.Location = new Point(692, 16);
            numThreads.Size = new Size(56, 25);
            numThreads.Minimum = 4;
            numThreads.Maximum = 256;
            numThreads.Increment = 8;
            numThreads.Value = 64;
            numThreads.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            Controls.Add(numThreads);

            lblHint = new Label();
            lblHint.Location = new Point(16, 46);
            lblHint.Size = new Size(748, 20);
            lblHint.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            lblHint.ForeColor = Color.FromArgb(140, 140, 140);
            lblHint.Text = "端口写法：1-1024　|　80,443,8000-8100　|　单个 3389；UDP 结果为「开放|被过滤」表示无响应（对方可能开放但服务不回应空包）";
            Controls.Add(lblHint);

            // 第二行：协议 + 预设 + 过滤
            chkTcp = new CheckBox();
            chkTcp.Text = "TCP";
            chkTcp.Location = new Point(16, 76);
            chkTcp.Size = new Size(64, 24);
            chkTcp.Checked = true;
            Controls.Add(chkTcp);

            chkUdp = new CheckBox();
            chkUdp.Text = "UDP";
            chkUdp.Location = new Point(88, 76);
            chkUdp.Size = new Size(64, 24);
            Controls.Add(chkUdp);

            cboPreset = new ComboBox();
            cboPreset.DropDownStyle = ComboBoxStyle.DropDownList;
            cboPreset.Location = new Point(160, 74);
            cboPreset.Size = new Size(200, 25);
            cboPreset.Items.Add("预设：常用 25 个端口");
            cboPreset.Items.Add("预设：1 - 1024");
            cboPreset.Items.Add("预设：1 - 10000");
            cboPreset.Items.Add("预设：1 - 65535（慢）");
            cboPreset.Items.Add("预设：Web 常用端口");
            cboPreset.SelectedIndex = 1;
            cboPreset.SelectedIndexChanged += delegate
            {
                switch (cboPreset.SelectedIndex)
                {
                    case 0: txtPorts.Text = JoinPorts(COMMON_PORTS); break;
                    case 1: txtPorts.Text = "1-1024"; break;
                    case 2: txtPorts.Text = "1-10000"; break;
                    case 3: txtPorts.Text = "1-65535"; break;
                    case 4: txtPorts.Text = "80,443,8000,8008,8080,8081,8443,8888,9000,9090"; break;
                }
            };
            Controls.Add(cboPreset);

            chkOnlyOpen = new CheckBox();
            chkOnlyOpen.Text = "只显示开放端口";
            chkOnlyOpen.Location = new Point(376, 78);
            chkOnlyOpen.Size = new Size(140, 24);
            chkOnlyOpen.Checked = true;
            chkOnlyOpen.CheckedChanged += delegate { RebuildGrid(); };
            Controls.Add(chkOnlyOpen);

            btnStart = new Button();
            btnStart.Text = "开始扫描";
            btnStart.Location = new Point(528, 74);
            btnStart.Size = new Size(84, 28);
            btnStart.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnStart.Click += delegate { StartScan(); };
            Controls.Add(btnStart);

            btnStop = new Button();
            btnStop.Text = "停止";
            btnStop.Location = new Point(616, 74);
            btnStop.Size = new Size(64, 28);
            btnStop.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnStop.Enabled = false;
            btnStop.Click += delegate { cancel = true; lblStat.Text = "正在停止…"; };
            Controls.Add(btnStop);

            btnExport = new Button();
            btnExport.Text = "导出";
            btnExport.Location = new Point(684, 74);
            btnExport.Size = new Size(64, 28);
            btnExport.Anchor = AnchorStyles.Right | AnchorStyles.Top;
            btnExport.Click += delegate { ExportResults(); };
            Controls.Add(btnExport);

            bar = new ProgressBar();
            bar.Location = new Point(16, 112);
            bar.Size = new Size(748, 16);
            bar.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            Controls.Add(bar);

            lblStat = new Label();
            lblStat.Location = new Point(16, 134);
            lblStat.Size = new Size(748, 20);
            lblStat.Anchor = AnchorStyles.Left | AnchorStyles.Top | AnchorStyles.Right;
            lblStat.Text = "就绪。填目标主机和端口范围后点【开始扫描】。";
            Controls.Add(lblStat);

            grid = new DataGridView();
            grid.Location = new Point(16, 160);
            grid.Size = new Size(748, 440);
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
            AddColumn("端口", 15);
            AddColumn("协议", 12);
            AddColumn("状态", 20);
            AddColumn("耗时(ms)", 15);
            AddColumn("说明", 38);
            grid.CellDoubleClick += delegate(object s, DataGridViewCellEventArgs e)
            {
                if (e.RowIndex < 0) return;
                object v = grid.Rows[e.RowIndex].Cells[0].Value;
                if (v == null) return;
                try { Clipboard.SetText(v.ToString()); lblStat.Text = "已复制端口 " + v.ToString(); }
                catch { }
            };
            Controls.Add(grid);

            uiTimer = new WinTimer();
            uiTimer.Interval = 250;
            uiTimer.Tick += delegate { FlushPending(); };
        }

        void AddColumn(string title, int weight)
        {
            DataGridViewTextBoxColumn c = new DataGridViewTextBoxColumn();
            c.HeaderText = title;
            c.FillWeight = weight;
            c.SortMode = DataGridViewColumnSortMode.NotSortable;
            grid.Columns.Add(c);
        }

        static string JoinPorts(int[] arr)
        {
            StringBuilder sb = new StringBuilder();
            foreach (int p in arr)
            {
                if (sb.Length > 0) sb.Append(',');
                sb.Append(p);
            }
            return sb.ToString();
        }

        // ---------- 扫描 ----------

        void StartScan()
        {
            if (running) return;
            if (!chkTcp.Checked && !chkUdp.Checked)
            {
                MessageBox.Show("请至少勾选 TCP 或 UDP。", "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            string host = txtHost.Text.Trim();
            if (host.Length == 0)
            {
                MessageBox.Show("请填写目标主机（IP 或域名）。", "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            string err;
            List<int> ports = ParsePorts(txtPorts.Text, out err);
            if (err.Length > 0)
            {
                MessageBox.Show(err, "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }

            IPAddress ip = null;
            try
            {
                IPAddress[] ips = Dns.GetHostAddresses(host);
                foreach (IPAddress a in ips)
                    if (a.AddressFamily == AddressFamily.InterNetwork) { ip = a; break; }
            }
            catch (Exception ex)
            {
                MessageBox.Show("解析主机失败：" + ex.Message, "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }
            if (ip == null)
            {
                MessageBox.Show("该主机没有 IPv4 地址。", "提示", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }

            all.Clear();
            lock (locker) { pending.Clear(); }
            grid.Rows.Clear();

            List<PortResult> tasks = new List<PortResult>();
            foreach (int p in ports)
            {
                if (chkTcp.Checked) tasks.Add(new PortResult { Port = p, Proto = "TCP", Order = (uint)p * 2 });
                if (chkUdp.Checked) tasks.Add(new PortResult { Port = p, Proto = "UDP", Order = (uint)p * 2 + 1 });
            }
            total = tasks.Count;
            done = 0;
            cancel = false;
            running = true;
            bar.Maximum = total;
            bar.Value = 0;
            lblStat.Text = "正在扫描 " + ip.ToString() + "  " + ports.Count + " 个端口 × " +
                           ((chkTcp.Checked ? 1 : 0) + (chkUdp.Checked ? 1 : 0)) + " 协议 …";
            btnStart.Enabled = false;
            btnStop.Enabled = true;

            int timeout = (int)numTimeout.Value;
            int threads = (int)numThreads.Value;
            Thread th = new Thread(delegate() { Scan(ip, tasks, timeout, threads); });
            th.IsBackground = true;
            th.Start();
            uiTimer.Start();
        }

        void Scan(IPAddress ip, List<PortResult> tasks, int timeout, int threads)
        {
            try
            {
                ParallelOptions opt = new ParallelOptions();
                opt.MaxDegreeOfParallelism = threads;
                Parallel.ForEach(tasks, opt, delegate(PortResult t)
                {
                    if (cancel) return;
                    PortResult r = t.Proto == "TCP" ? ScanTcp(ip, t.Port, timeout) : ScanUdp(ip, t.Port, timeout);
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

        static PortResult ScanTcp(IPAddress ip, int port, int timeout)
        {
            PortResult r = new PortResult();
            r.Port = port; r.Proto = "TCP"; r.Order = (uint)port * 2;
            Stopwatch sw = Stopwatch.StartNew();
            Socket s = null;
            try
            {
                s = new Socket(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp);
                IAsyncResult ar = s.BeginConnect(new IPEndPoint(ip, port), null, null);
                bool ok = ar.AsyncWaitHandle.WaitOne(timeout, false);
                if (!ok)
                {
                    r.State = "被过滤";
                    r.Note = "超时无响应（防火墙丢包或主机不在线）";
                }
                else
                {
                    try
                    {
                        s.EndConnect(ar);
                        r.State = "开放";
                        r.Open = true;
                        r.Note = "三次握手成功";
                    }
                    catch (SocketException ex)
                    {
                        r.State = "关闭";
                        r.Note = ex.SocketErrorCode == SocketError.ConnectionRefused ? "连接被拒绝（RST）" : ex.SocketErrorCode.ToString();
                    }
                }
            }
            catch (Exception ex)
            {
                r.State = "错误";
                r.Note = ex.Message.Length > 40 ? ex.Message.Substring(0, 40) : ex.Message;
            }
            finally
            {
                if (s != null) try { s.Close(); } catch { }
                sw.Stop();
                r.Ms = sw.ElapsedMilliseconds;
            }
            return r;
        }

        static PortResult ScanUdp(IPAddress ip, int port, int timeout)
        {
            PortResult r = new PortResult();
            r.Port = port; r.Proto = "UDP"; r.Order = (uint)port * 2 + 1;
            Stopwatch sw = Stopwatch.StartNew();
            UdpClient u = null;
            try
            {
                u = new UdpClient();
                u.Client.ReceiveTimeout = timeout;
                u.Connect(new IPEndPoint(ip, port));
                u.Send(new byte[1], 1);      // 发 1 字节空包，多数服务会回错误或响应

                IPEndPoint remote = new IPEndPoint(IPAddress.Any, 0);
                byte[] data = u.Receive(ref remote);
                r.State = "开放";
                r.Open = true;
                r.Note = "收到响应 " + (data == null ? 0 : data.Length) + " 字节";
            }
            catch (SocketException ex)
            {
                if (ex.SocketErrorCode == SocketError.ConnectionReset)
                {
                    r.State = "关闭";
                    r.Note = "端口不可达（ICMP）";
                }
                else if (ex.SocketErrorCode == SocketError.TimedOut)
                {
                    r.State = "开放|被过滤";
                    r.Note = "无响应：可能开放但服务不回空包";
                }
                else
                {
                    r.State = "错误";
                    r.Note = ex.SocketErrorCode.ToString();
                }
            }
            catch (Exception ex)
            {
                r.State = "错误";
                r.Note = ex.Message.Length > 40 ? ex.Message.Substring(0, 40) : ex.Message;
            }
            finally
            {
                if (u != null) try { u.Close(); } catch { }
                sw.Stop();
                r.Ms = sw.ElapsedMilliseconds;
            }
            return r;
        }

        /// <summary>解析 "1-1024" / "80,443,8000-8100" / "3389"，最多 65535 个</summary>
        static List<int> ParsePorts(string text, out string err)
        {
            err = "";
            List<int> ports = new List<int>();
            HashSet<int> seen = new HashSet<int>();
            string[] parts = text.Replace("，", ",").Split(',');
            foreach (string raw in parts)
            {
                string seg = raw.Trim();
                if (seg.Length == 0) continue;
                int a, b;
                int dash = seg.IndexOf('-');
                if (dash > 0)
                {
                    if (!int.TryParse(seg.Substring(0, dash).Trim(), out a) ||
                        !int.TryParse(seg.Substring(dash + 1).Trim(), out b))
                    {
                        err = "端口范围格式不对：" + seg;
                        return ports;
                    }
                    if (a < 1 || b > 65535 || a > b)
                    {
                        err = "端口范围超出 1-65535：" + seg;
                        return ports;
                    }
                    for (int p = a; p <= b; p++)
                        if (seen.Add(p)) ports.Add(p);
                }
                else
                {
                    if (!int.TryParse(seg, out a) || a < 1 || a > 65535)
                    {
                        err = "端口无效：" + seg;
                        return ports;
                    }
                    if (seen.Add(a)) ports.Add(a);
                }
            }
            if (ports.Count == 0) err = "请填写要扫描的端口。";
            else if (ports.Count > 65535) err = "端口数量过多。";
            return ports;
        }

        void FinishScan()
        {
            FlushPending();
            uiTimer.Stop();
            running = false;
            btnStart.Enabled = true;
            btnStop.Enabled = false;
            bar.Value = bar.Maximum;
            int open = 0;
            foreach (PortResult r in all) if (r.Open) open++;
            lblStat.Text = "扫描完成：共 " + total + " 项，开放 " + open + " 个" + (cancel ? "（已中断）" : "");
            RebuildGrid();
        }

        void FlushPending()
        {
            List<PortResult> batch = new List<PortResult>();
            lock (locker)
            {
                if (pending.Count == 0) return;
                batch.AddRange(pending);
                pending.Clear();
            }
            grid.SuspendLayout();
            foreach (PortResult r in batch)
            {
                all.Add(r);
                if (!chkOnlyOpen.Checked || r.Open) AddRow(r);
            }
            grid.ResumeLayout();
            if (total > 0)
            {
                int d = done;
                if (d > total) d = total;
                bar.Value = d;
                if (running) lblStat.Text = "正在扫描 " + d + " / " + total + " …";
            }
        }

        void AddRow(PortResult r)
        {
            string ms = r.Ms >= 0 ? r.Ms.ToString() : "";
            int idx = grid.Rows.Add(r.Port.ToString(), r.Proto, r.State, ms, r.Note);
            DataGridViewRow row = grid.Rows[idx];
            if (r.Open) row.DefaultCellStyle.ForeColor = Color.FromArgb(0, 128, 60);
            else if (r.State == "开放|被过滤") row.DefaultCellStyle.ForeColor = Color.FromArgb(190, 130, 0);
            else row.DefaultCellStyle.ForeColor = Color.FromArgb(150, 150, 150);
        }

        void RebuildGrid()
        {
            List<PortResult> list = new List<PortResult>(all);
            list.Sort(delegate(PortResult a, PortResult b) { return a.Order.CompareTo(b.Order); });
            grid.SuspendLayout();
            grid.Rows.Clear();
            foreach (PortResult r in list)
            {
                if (chkOnlyOpen.Checked && !r.Open) continue;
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
            sfd.FileName = "端口扫描_" + txtHost.Text.Trim().Replace(":", "_") + "_" +
                           DateTime.Now.ToString("yyyyMMdd_HHmmss") + ".csv";
            if (sfd.ShowDialog() != DialogResult.OK) return;
            List<PortResult> list = new List<PortResult>(all);
            list.Sort(delegate(PortResult a, PortResult b) { return a.Order.CompareTo(b.Order); });
            StringBuilder sb = new StringBuilder();
            sb.AppendLine("端口,协议,状态,耗时(ms),说明");
            foreach (PortResult r in list)
            {
                sb.Append(r.Port).Append(',').Append(r.Proto).Append(',').Append(r.State).Append(',')
                  .Append(r.Ms >= 0 ? r.Ms.ToString() : "").Append(',').Append(r.Note).Append("\r\n");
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
