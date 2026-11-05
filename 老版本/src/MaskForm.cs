using System;
using System.Drawing;
using System.Windows.Forms;

namespace NetProfiles
{
    /// <summary>子网掩码计算器：拖动滑块实时联动掩码/CIDR/网络地址/可用范围</summary>
    public class MaskForm : Form
    {
        TrackBar slider;
        TextBox txtIp, txtMask;
        Label lblBig, lblWild, lblHosts, lblNet, lblBcast, lblRange, lblCidr;
        Button btnCopyMask, btnCopyCidr, btnClose;
        bool loading = false;

        public MaskForm()
        {
            Text = "子网掩码计算器";
            Font = new Font("微软雅黑", 9f);
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(560, 424);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            MinimizeBox = false;
            Icon = AppCore.GetIcon();

            Label l1 = MakeLabel(20, 24, 60, "IP 地址");
            txtIp = new TextBox();
            txtIp.Location = new Point(82, 20);
            txtIp.Size = new Size(210, 25);
            txtIp.Text = "192.168.1.100";
            txtIp.TextChanged += delegate { Recalc(); };
            Controls.Add(txtIp);

            MakeLabel(310, 24, 40, "掩码");
            txtMask = new TextBox();
            txtMask.Location = new Point(352, 20);
            txtMask.Size = new Size(180, 25);
            txtMask.Text = "255.255.255.0";
            txtMask.TextChanged += MaskTextChanged;
            Controls.Add(txtMask);

            slider = new TrackBar();
            slider.Location = new Point(14, 56);
            slider.Size = new Size(532, 45);
            slider.Minimum = 0;
            slider.Maximum = 32;
            slider.Value = 24;
            slider.TickFrequency = 4;
            slider.LargeChange = 1;
            slider.SmallChange = 1;
            slider.ValueChanged += delegate
            {
                if (loading) return;
                loading = true;
                txtMask.Text = NetUtil.BitsToMask(slider.Value);
                loading = false;
                Recalc();
            };
            Controls.Add(slider);

            lblBig = new Label();
            lblBig.Location = new Point(20, 104);
            lblBig.Size = new Size(520, 38);
            lblBig.Font = new Font("微软雅黑", 17f, FontStyle.Bold);
            lblBig.ForeColor = Color.FromArgb(31, 111, 235);
            lblBig.TextAlign = ContentAlignment.MiddleLeft;
            Controls.Add(lblBig);

            Panel line = new Panel();
            line.Location = new Point(20, 148);
            line.Size = new Size(520, 1);
            line.BackColor = Color.FromArgb(220, 220, 220);
            Controls.Add(line);

            lblWild = MakeInfo(20, 160);
            lblHosts = MakeInfo(20, 190);
            lblNet = MakeInfo(20, 220);
            lblBcast = MakeInfo(20, 250);
            lblRange = MakeInfo(20, 280);
            lblCidr = MakeInfo(20, 310);

            Label hint = new Label();
            hint.Location = new Point(20, 340);
            hint.Size = new Size(520, 34);
            hint.ForeColor = Color.FromArgb(140, 140, 140);
            hint.Text = "提示：掩码框里可以直接输入 24 这样的前缀长度；把上面的 IP 换成任意地址，下面会同步算出该网段的网络地址和可用范围。";
            Controls.Add(hint);

            btnCopyMask = new Button();
            btnCopyMask.Text = "复制掩码";
            btnCopyMask.Location = new Point(20, 380);
            btnCopyMask.Size = new Size(110, 30);
            btnCopyMask.Click += delegate { Copy(NetUtil.BitsToMask(slider.Value)); };
            Controls.Add(btnCopyMask);

            btnCopyCidr = new Button();
            btnCopyCidr.Text = "复制 CIDR";
            btnCopyCidr.Location = new Point(138, 380);
            btnCopyCidr.Size = new Size(110, 30);
            btnCopyCidr.Click += delegate
            {
                uint ip;
                string ipText = txtIp.Text.Trim();
                if (!NetUtil.TryIpToUInt(ipText, out ip)) { Copy(ipText + "/" + slider.Value); return; }
                uint mask = NetUtil.MaskBitsToUInt(slider.Value);
                Copy(NetUtil.UIntToIp(ip & mask) + "/" + slider.Value);
            };
            Controls.Add(btnCopyCidr);

            btnClose = new Button();
            btnClose.Text = "关闭";
            btnClose.Location = new Point(458, 380);
            btnClose.Size = new Size(82, 30);
            btnClose.Click += delegate { Close(); };
            Controls.Add(btnClose);

            Recalc();
        }

        /// <summary>可预填初始 IP</summary>
        public string InitialIp
        {
            set
            {
                if (!string.IsNullOrEmpty(value)) txtIp.Text = value;
            }
        }

        Label MakeLabel(int x, int y, int w, string text)
        {
            Label l = new Label();
            l.Text = text;
            l.Location = new Point(x, y + 4);
            l.Size = new Size(w, 18);
            l.TextAlign = ContentAlignment.MiddleLeft;
            Controls.Add(l);
            return l;
        }

        Label MakeInfo(int x, int y)
        {
            Label l = new Label();
            l.Location = new Point(x, y);
            l.Size = new Size(520, 24);
            l.Font = new Font("微软雅黑", 9.5f);
            l.TextAlign = ContentAlignment.MiddleLeft;
            Controls.Add(l);
            return l;
        }

        void Copy(string s)
        {
            try { Clipboard.SetText(s); }
            catch { }
        }

        void MaskTextChanged(object sender, EventArgs e)
        {
            if (loading) return;
            string s = txtMask.Text.Trim();
            if (s.Length == 0) return;
            int bits;
            if (int.TryParse(s, out bits))
            {
                if (bits >= 0 && bits <= 32)
                {
                    loading = true;
                    slider.Value = bits;
                    loading = false;
                    Recalc();
                }
                return;
            }
            string dotted = NetUtil.MaskToDotted(s);
            if (dotted == null) return;
            if (!NetUtil.IsContiguousMask(dotted)) return;
            int b = NetUtil.MaskToBits(dotted);
            if (b <= 0 && !(dotted == "0.0.0.0")) return;
            loading = true;
            slider.Value = b;
            loading = false;
            Recalc();
        }

        void Recalc()
        {
            if (loading) return;
            int bits = slider.Value;
            string maskDotted = NetUtil.BitsToMask(bits);
            lblBig.Text = maskDotted + "    /" + bits.ToString();

            uint mask = NetUtil.MaskBitsToUInt(bits);
            lblWild.Text = "反掩码（通配符，配 ACL 常用）:   " + NetUtil.UIntToIp(~mask);

            long hosts;
            if (bits >= 32) hosts = 1;
            else if (bits == 31) hosts = 2;
            else hosts = (long)Math.Pow(2, 32 - bits) - 2;
            lblHosts.Text = "可用主机数:   " + hosts.ToString("#,0") + " 个";

            uint ip;
            if (!NetUtil.TryIpToUInt(txtIp.Text.Trim(), out ip))
            {
                lblNet.Text = "网络地址:   （上面的 IP 格式不对）";
                lblBcast.Text = "广播地址:   —";
                lblRange.Text = "可用范围:   —";
                lblCidr.Text = "CIDR 写法:   —";
                return;
            }
            uint net = ip & mask;
            uint bc = net | ~mask;
            lblNet.Text = "网络地址:   " + NetUtil.UIntToIp(net);
            lblBcast.Text = "广播地址:   " + NetUtil.UIntToIp(bc);
            if (bits >= 32)
                lblRange.Text = "地址范围:   " + NetUtil.UIntToIp(net) + "（单主机）";
            else if (bits == 31)
                lblRange.Text = "地址范围:   " + NetUtil.UIntToIp(net) + "  ~  " + NetUtil.UIntToIp(bc) + "（点对点，两个都可用）";
            else
                lblRange.Text = "可用范围:   " + NetUtil.UIntToIp(net + 1) + "  ~  " + NetUtil.UIntToIp(bc - 1);
            lblCidr.Text = "CIDR 写法:   " + NetUtil.UIntToIp(net) + "/" + bits.ToString();
        }
    }
}
