using System;
using System.Diagnostics;
using System.Drawing;
using System.Windows.Forms;

namespace NetProfiles
{
    /// <summary>关于：版本、功能、作者、开发者，附运行内存信息</summary>
    public class AboutForm : Form
    {
        public AboutForm()
        {
            Text = "关于 网络配置管理器";
            Font = new Font("微软雅黑", 9f);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            MinimizeBox = false;
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(460, 400);
            Icon = AppCore.GetIcon();
            BackColor = Color.White;

            Panel head = new Panel();
            head.Location = new Point(0, 0);
            head.Size = new Size(460, 92);
            head.BackColor = Color.FromArgb(24, 98, 173);
            Controls.Add(head);

            PictureBox pic = new PictureBox();
            pic.Location = new Point(20, 20);
            pic.Size = new Size(52, 52);
            pic.SizeMode = PictureBoxSizeMode.Zoom;
            try { pic.Image = AppCore.GetIcon().ToBitmap(); } catch { }
            head.Controls.Add(pic);

            Label name = new Label();
            name.Text = "网络配置管理器";
            name.ForeColor = Color.White;
            name.Font = new Font("微软雅黑", 15f, FontStyle.Bold);
            name.Location = new Point(86, 18);
            name.Size = new Size(340, 32);
            head.Controls.Add(name);

            Label ver = new Label();
            ver.Text = "NetProfiles  v" + AppCore.AppVersion;
            ver.ForeColor = Color.FromArgb(210, 228, 245);
            ver.Location = new Point(88, 52);
            ver.Size = new Size(340, 20);
            head.Controls.Add(ver);

            Label featTitle = new Label();
            featTitle.Text = "功能";
            featTitle.Font = new Font("微软雅黑", 9f, FontStyle.Bold);
            featTitle.ForeColor = Color.FromArgb(95, 106, 122);
            featTitle.Location = new Point(24, 108);
            featTitle.Size = new Size(200, 20);
            Controls.Add(featTitle);

            Label feat = new Label();
            feat.Text = "· 网卡 IP 配置多套保存、分组管理与一键切换（静态 / DHCP）\n" +
                        "· 系统托盘常驻：悬停详情、左键快捷入口、右键快速切换\n" +
                        "· 网卡详情按全局勾选显示，蓝牙等不用的网卡可隐藏\n" +
                        "· 多 Ping 网段扫描（CIDR / 范围 / 通配，并发探测）\n" +
                        "· TCP / UDP 端口扫描（并发、可停止、CSV 导出）\n" +
                        "· 子网掩码计算器、IP 占用检测、网卡禁用/启用\n" +
                        "· 配置全量导入导出（config.ini，功能升级后依然全量）";
            feat.Location = new Point(28, 130);
            feat.Size = new Size(408, 150);
            Controls.Add(feat);

            Label line = new Label();
            line.BorderStyle = BorderStyle.Fixed3D;
            line.Location = new Point(24, 288);
            line.Size = new Size(412, 2);
            Controls.Add(line);

            Label author = new Label();
            author.Text = "作者：暴强的楼主        开发者：WorkBuddy";
            author.Location = new Point(24, 300);
            author.Size = new Size(412, 20);
            Controls.Add(author);

            Label mem = new Label();
            mem.Text = "运行内存：" + MemoryText() + "        运行环境：" + Environment.OSVersion.VersionString;
            mem.ForeColor = Color.FromArgb(140, 140, 140);
            mem.Location = new Point(24, 324);
            mem.Size = new Size(412, 36);
            Controls.Add(mem);

            Button ok = new Button();
            ok.Text = "确定";
            ok.Size = new Size(88, 30);
            ok.Location = new Point(348, 358);
            ok.DialogResult = DialogResult.OK;
            Controls.Add(ok);
            AcceptButton = ok;
            CancelButton = ok;
        }

        static string MemoryText()
        {
            try
            {
                Process p = Process.GetCurrentProcess();
                p.Refresh();
                long ws = p.WorkingSet64 / (1024 * 1024);
                long priv = p.PrivateMemorySize64 / (1024 * 1024);
                return ws + " MB（工作集） / " + priv + " MB（私有）";
            }
            catch { return "未知"; }
        }
    }
}
