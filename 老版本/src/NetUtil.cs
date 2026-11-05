using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Text;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace NetProfiles
{
    public class NicInfo
    {
        public string Name = "";
        public string Desc = "";
        public string Status = "";
        public List<string> Ips = new List<string>();
        public List<string> Masks = new List<string>();
        public List<string> Gateways = new List<string>();
        public List<string> Dns = new List<string>();
        public bool Dhcp = false;
        public string Mac = "";

        public bool IsUp
        {
            get { return Status == "Up"; }
        }

        public string MainIp
        {
            get { return Ips.Count > 0 ? Ips[0] : ""; }
        }

        public string Summary()
        {
            if (Ips.Count == 0) return "无 IP";
            string s = Ips[0];
            int bits = NetUtil.MaskToBits(Masks.Count > 0 ? Masks[0] : "");
            if (bits > 0) s += "/" + bits.ToString();
            return s;
        }

        public string FullInfo()
        {
            StringBuilder sb = new StringBuilder();
            sb.Append(Name).Append("  [").Append(Dhcp ? "DHCP" : "静态").Append("]  ").Append(Status == "Up" ? "已连接" : "未连接");
            sb.AppendLine();
            if (Ips.Count == 0) { sb.Append("  无 IP 地址"); return sb.ToString(); }
            for (int i = 0; i < Ips.Count; i++)
            {
                sb.Append("  IP: ").Append(Ips[i]);
                if (i < Masks.Count && Masks[i].Length > 0)
                {
                    int b = NetUtil.MaskToBits(Masks[i]);
                    if (b > 0) sb.Append("/").Append(b);
                }
                sb.AppendLine();
            }
            if (Gateways.Count > 0) sb.Append("  网关: ").Append(string.Join(", ", Gateways.ToArray())).AppendLine();
            if (Dns.Count > 0) sb.Append("  DNS: ").Append(string.Join(", ", Dns.ToArray())).AppendLine();
            return sb.ToString();
        }
    }

    public static class NetUtil
    {
        // ---------- 掩码换算 ----------

        public static int MaskToBits(string mask)
        {
            if (mask == null || mask.Length == 0) return 0;
            string[] parts = mask.Split('.');
            if (parts.Length != 4) return 0;
            int bits = 0;
            foreach (string p in parts)
            {
                int v;
                if (!int.TryParse(p, out v) || v < 0 || v > 255) return 0;
                bits += CountBits(v);
            }
            if (bits == 0 || bits > 32) return 0;
            return bits;
        }

        static int CountBits(int v)
        {
            int c = 0;
            while (v != 0) { c += v & 1; v >>= 1; }
            return c;
        }

        public static string BitsToMask(int bits)
        {
            if (bits <= 0) return "0.0.0.0";
            if (bits > 32) bits = 32;
            uint m = bits == 32 ? 0xFFFFFFFFu : (0xFFFFFFFFu << (32 - bits));
            return string.Format("{0}.{1}.{2}.{3}",
                (m >> 24) & 255, (m >> 16) & 255, (m >> 8) & 255, m & 255);
        }

        /// <summary>兼容 "24" 与 "255.255.255.0" 两种写法，非法返回 null</summary>
        public static string MaskToDotted(string input)
        {
            if (input == null) return null;
            input = input.Trim();
            if (input.Length == 0) return "255.255.255.0";
            int bits;
            if (int.TryParse(input, out bits))
            {
                if (bits < 1 || bits > 32) return null;
                return BitsToMask(bits);
            }
            string[] parts = input.Split('.');
            if (parts.Length != 4) return null;
            foreach (string p in parts)
            {
                int v;
                if (!int.TryParse(p, out v) || v < 0 || v > 255) return null;
            }
            return input;
        }

        // ---------- 网卡信息 ----------

        public static List<NicInfo> GetNics()
        {
            List<NicInfo> list = new List<NicInfo>();
            try
            {
                NetworkInterface[] nics = NetworkInterface.GetAllNetworkInterfaces();
                foreach (NetworkInterface nic in nics)
                {
                    if (nic.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
                    if (nic.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
                    NicInfo n = new NicInfo();
                    n.Name = nic.Name;
                    n.Desc = nic.Description;
                    n.Status = nic.OperationalStatus.ToString();
                    IPInterfaceProperties ip = nic.GetIPProperties();
                    foreach (UnicastIPAddressInformation u in ip.UnicastAddresses)
                    {
                        if (u.Address.AddressFamily == AddressFamily.InterNetwork)
                        {
                            n.Ips.Add(u.Address.ToString());
                            n.Masks.Add(u.IPv4Mask == null ? "" : u.IPv4Mask.ToString());
                        }
                    }
                    foreach (GatewayIPAddressInformation g in ip.GatewayAddresses)
                        if (g.Address.AddressFamily == AddressFamily.InterNetwork)
                            n.Gateways.Add(g.Address.ToString());
                    if (ip.DnsAddresses != null)
                        foreach (System.Net.IPAddress d in ip.DnsAddresses)
                            if (d.AddressFamily == AddressFamily.InterNetwork)
                                n.Dns.Add(d.ToString());
                    n.Dhcp = ip.DhcpServerAddresses != null && ip.DhcpServerAddresses.Count > 0;
                    try
                    {
                        byte[] mac = nic.GetPhysicalAddress().GetAddressBytes();
                        string[] hex = new string[mac.Length];
                        for (int i = 0; i < mac.Length; i++) hex[i] = mac[i].ToString("X2");
                        n.Mac = string.Join("-", hex);
                    }
                    catch { }
                    list.Add(n);
                }
            }
            catch { }
            return list;
        }

        public static NicInfo FindNic(string name)
        {
            foreach (NicInfo n in GetNics())
                if (n.Name == name) return n;
            return null;
        }

        /// <summary>当前网络的一行摘要（用于状态栏 / 托盘 tooltip）</summary>
        public static string OneLineSummary(int maxNics)
        {
            StringBuilder sb = new StringBuilder();
            int count = 0;
            foreach (NicInfo n in GetNics())
            {
                if (!n.IsUp) continue;
                if (count >= maxNics) break;
                if (sb.Length > 0) sb.Append("   |   ");
                sb.Append(n.Name).Append(" ").Append(n.Summary());
                if (n.Gateways.Count > 0) sb.Append(" → ").Append(n.Gateways[0]);
                count++;
            }
            if (sb.Length == 0) return "当前没有已连接的网络";
            return sb.ToString();
        }

        /// <summary>托盘 tooltip 文本（自动截断到 63 字符内）</summary>
        public static string TrayTip()
        {
            StringBuilder sb = new StringBuilder();
            foreach (NicInfo n in GetNics())
            {
                if (!n.IsUp) continue;
                string line = n.Name + ": " + n.Summary();
                if (n.Dhcp) line += " (DHCP)";
                if (sb.Length > 0) sb.Append("\n");
                if (sb.Length + line.Length > 59) { sb.Append("…"); break; }
                sb.Append(line);
            }
            if (sb.Length == 0) return "网络配置管理器\n（当前无已连接网络）";
            string s = sb.ToString();
            if (s.Length > 63) s = s.Substring(0, 63);
            return s;
        }

        /// <summary>信息窗内容：网卡详情，按该动作自己的 ContentSettings 逐项勾选显示（网卡隐藏名单为全局设置）</summary>
        public static string NicDetailText(ContentSettings c)
        {
            List<string> hidden = AppCore.Store.Settings.HiddenNics;
            List<string> connNames = AllAdapterNames();   // 只显示"网络连接"文件夹里存在的网卡
            StringBuilder sb = new StringBuilder();
            int count = 0;
            foreach (NicInfo n in GetNics())
            {
                if (hidden != null && hidden.Contains(n.Name)) continue;
                if (!connNames.Contains(n.Name)) continue;
                if (c.MaxNics > 0 && count >= c.MaxNics) break;
                if (!n.IsUp && !c.ShowDown) continue;
                if (sb.Length > 0) sb.AppendLine();
                count++;
                if (!n.IsUp) { sb.Append(n.Name).Append("   【未连接】"); continue; }
                sb.Append(n.Name).Append("   【已连接").Append(n.Dhcp ? " · DHCP" : " · 静态").Append("】");
                for (int i = 0; i < n.Ips.Count; i++)
                {
                    if (c.ShowIp)
                    {
                        sb.AppendLine();
                        sb.Append("    IP:   ").Append(n.Ips[i]);
                        if (c.ShowMask && i < n.Masks.Count && n.Masks[i].Length > 0)
                            sb.Append(" / ").Append(n.Masks[i]);
                    }
                    else if (c.ShowMask && i < n.Masks.Count && n.Masks[i].Length > 0)
                    {
                        sb.AppendLine();
                        sb.Append("    掩码: ").Append(n.Masks[i]);
                    }
                }
                if (c.ShowGw && n.Gateways.Count > 0)
                {
                    sb.AppendLine();
                    sb.Append("    网关: ").Append(string.Join(", ", n.Gateways.ToArray()));
                }
                if (c.ShowDns && n.Dns.Count > 0)
                {
                    sb.AppendLine();
                    sb.Append("    DNS:  ").Append(string.Join(", ", n.Dns.ToArray()));
                }
                if (c.ShowMac && n.Mac.Length > 0)
                {
                    sb.AppendLine();
                    sb.Append("    MAC:  ").Append(n.Mac);
                }
            }
            if (sb.Length == 0) sb.Append("没有需要显示的网卡信息");
            return sb.ToString();
        }

        /// <summary>信息窗内容：快捷入口以纯文本列出（悬停/信息窗模式下菜单不可点，仅展示）</summary>
        public static string MenuListText(ContentSettings c)
        {
            StringBuilder sb = new StringBuilder();
            if (c.MenuMain) sb.AppendLine("▸ 打开主界面");
            if (c.MenuTools)
            {
                sb.AppendLine("▸ 快捷工具");
                if (c.MenuMultiPing) sb.AppendLine("    · 多 Ping（网段扫描）");
                if (c.MenuMask) sb.AppendLine("    · 子网掩码计算器");
                if (c.MenuPortScan) sb.AppendLine("    · TCP / UDP 端口扫描");
            }
            if (c.MenuWin)
            {
                sb.AppendLine("▸ Windows 位置");
                if (c.MenuNcpa) sb.AppendLine("    · 网络连接");
                if (c.MenuNetSharing) sb.AppendLine("    · 网络和共享中心");
                if (c.MenuPanel) sb.AppendLine("    · 控制面板");
                if (c.MenuDevMgr) sb.AppendLine("    · 设备管理器");
            }
            if (c.MenuStatus) sb.AppendLine("▸ 网络状态");
            if (c.MenuAbout) sb.AppendLine("▸ 关于（v" + AppCore.AppVersion + "）");
            if (c.MenuExit) sb.AppendLine("▸ 退出");
            if (sb.Length == 0) return "（快捷入口已在设置中全部关闭）";
            return sb.ToString().TrimEnd();
        }

        /// <summary>信息窗内容：配置切换列表（与右键切换菜单同一套规则：分组/平铺、条数上限、● 标记）</summary>
        public static string SwitchListText(ContentSettings c)
        {
            List<Profile> list = AppCore.Store.Profiles;
            if (list.Count == 0) return "（还没有保存的配置）";
            StringBuilder sb = new StringBuilder();
            int shown = 0;
            int maxTotal = c.SwMaxRows;

            if (c.SwGrouped)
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
                    if (sb.Length > 0) sb.AppendLine();
                    sb.Append("【").Append(g).Append("】");
                    List<Profile> ps = byGroup[g];
                    int cap = c.SwRowsPerGroup;
                    int take = cap > 0 ? Math.Min(cap, ps.Count) : ps.Count;
                    if (maxTotal > 0) take = Math.Min(take, maxTotal - shown);
                    for (int i = 0; i < take; i++)
                    {
                        sb.AppendLine();
                        sb.Append(IsProfileActive(ps[i]) ? "● " : "   ");
                        sb.Append(ps[i].Name).Append("    ").Append(ps[i].IpSummary);
                        shown++;
                    }
                    if (take < ps.Count)
                    {
                        sb.AppendLine();
                        sb.Append("… 其余 ").Append(ps.Count - take).Append(" 条在主界面查看");
                    }
                }
            }
            else
            {
                int take = maxTotal > 0 ? Math.Min(maxTotal, list.Count) : list.Count;
                for (int i = 0; i < take; i++)
                {
                    if (sb.Length > 0) sb.AppendLine();
                    sb.Append(IsProfileActive(list[i]) ? "● " : "   ");
                    sb.Append(list[i].Name).Append("    ").Append(list[i].IpSummary);
                    shown++;
                }
            }

            if (shown < list.Count)
            {
                if (sb.Length > 0) sb.AppendLine();
                sb.Append("… 其余 ").Append(list.Count - shown).Append(" 条在主界面查看");
            }
            if (sb.Length == 0) sb.Append("（没有可显示的配置）");
            return sb.ToString();
        }

        /// <summary>该配置的 IP 是否正用在某块已连接网卡上</summary>
        public static bool IsProfileActive(Profile p)
        {
            if (p.Ips.Count == 0) return false;
            foreach (NicInfo n in GetNics())
            {
                if (!n.IsUp) continue;
                foreach (string ip in p.Ips)
                    if (n.Ips.Contains(ip)) return true;
            }
            return false;
        }

        // ---------- 进程调用 ----------

        public static string Run(string exe, string args, out int code)
        {
            ProcessStartInfo psi = new ProcessStartInfo();
            psi.FileName = exe;
            psi.Arguments = args;
            psi.UseShellExecute = false;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            psi.CreateNoWindow = true;
            try { psi.StandardOutputEncoding = Encoding.GetEncoding(0); } catch { }
            try { psi.StandardErrorEncoding = Encoding.GetEncoding(0); } catch { }
            try
            {
                using (Process p = Process.Start(psi))
                {
                    string so = p.StandardOutput.ReadToEnd();
                    string se = p.StandardError.ReadToEnd();
                    if (!p.WaitForExit(15000)) { try { p.Kill(); } catch { } code = -1; return "执行超时"; }
                    code = p.ExitCode;
                    string outp = (so + "\n" + se).Trim();
                    return outp.Length == 0 ? "OK" : outp;
                }
            }
            catch (Exception ex)
            {
                code = -1;
                return ex.Message;
            }
        }

        // ---------- 应用配置 ----------

        public static string Apply(Profile p, string adapter)
        {
            string q = "\"" + adapter + "\"";
            string mask = MaskToDotted(p.Mask);
            if (mask == null) return "子网掩码不合法: " + p.Mask;
            StringBuilder log = new StringBuilder();
            int code;
            string outp;

            // 第一步：先还原 DHCP，清掉可能残留的多余 IP
            outp = Run("netsh", "interface ipv4 set address name=" + q + " source=dhcp", out code);
            log.Append("清空旧地址: ").Append(code == 0 ? "完成" : outp).AppendLine();

            // 第二步：设置主 IP
            if (p.Ips.Count > 0)
            {
                string cmd = "interface ipv4 set address name=" + q + " source=static address=" + p.Ips[0] + " mask=" + mask;
                if (!string.IsNullOrEmpty(p.Gateway)) cmd += " gateway=" + p.Gateway;
                outp = Run("netsh", cmd, out code);
                log.Append("设置 IP ").Append(p.Ips[0]).Append(": ").Append(code == 0 ? "成功" : outp).AppendLine();
                if (code != 0) return log.ToString();

                for (int i = 1; i < p.Ips.Count; i++)
                {
                    outp = Run("netsh", "interface ipv4 add address name=" + q + " address=" + p.Ips[i] + " mask=" + mask, out code);
                    log.Append("追加 IP ").Append(p.Ips[i]).Append(": ").Append(code == 0 ? "成功" : outp).AppendLine();
                }
            }

            // 第三步：DNS
            if (!string.IsNullOrEmpty(p.Dns1))
            {
                outp = Run("netsh", "interface ipv4 set dnsservers name=" + q + " source=static address=" + p.Dns1 + " register=primary validate=no", out code);
                log.Append("DNS1 ").Append(p.Dns1).Append(": ").Append(code == 0 ? "成功" : outp).AppendLine();
                if (!string.IsNullOrEmpty(p.Dns2))
                {
                    outp = Run("netsh", "interface ipv4 add dnsservers name=" + q + " address=" + p.Dns2 + " index=2 validate=no", out code);
                    log.Append("DNS2 ").Append(p.Dns2).Append(": ").Append(code == 0 ? "成功" : outp).AppendLine();
                }
            }
            else
            {
                outp = Run("netsh", "interface ipv4 set dnsservers name=" + q + " source=dhcp", out code);
                log.Append("DNS 还原自动获取: ").Append(code == 0 ? "完成" : outp).AppendLine();
            }
            return log.ToString();
        }

        public static string SetDhcp(string adapter)
        {
            int code;
            string a = Run("netsh", "interface ipv4 set address name=\"" + adapter + "\" source=dhcp", out code);
            string b = Run("netsh", "interface ipv4 set dnsservers name=\"" + adapter + "\" source=dhcp", out code);
            return "IP: " + (code == 0 ? "已还原 DHCP" : a) + "\r\nDNS: " + b;
        }

        // ----- GetAdaptersAddresses P/Invoke（实时枚举，USB 手机网卡热插拔能同步） -----
        // IP_ADAPTER_ADDRESSES_LH 头部布局（按指针大小自适应 x86/x64）：
        //   [0]=Length [4]=IfIndex [8]=Next [+8+7P]=Description [+8+8P]=FriendlyName [+8+9P+20]=IfType [+8+9P+24]=OperStatus
        const uint GAA_INCLUDE_ALL_INTERFACES = 0x0100;
        const uint GAA_ERROR_OVERFLOW = 111;

        [System.Runtime.InteropServices.DllImport("iphlpapi.dll")]
        static extern uint GetAdaptersAddresses(uint family, uint flags, IntPtr reserved, IntPtr adapterAddresses, ref uint sizePointer);

        /// <summary>ncpa.cpl（网络连接文件夹）会显示的 IfType：以太网(6)、Wi-Fi(71)、propVirtual(53, Tailscale)、USB(231)</summary>
        static bool TypeAllowed(int ifType)
        {
            return ifType == 6 || ifType == 71 || ifType == 53 || ifType == 231;
        }

        /// <summary>排除 ncpa.cpl 不显示的虚拟项（与 Rust 版同一套黑名单）</summary>
        static bool IsVirtualJunk(string s)
        {
            if (string.IsNullOrEmpty(s)) return false;
            string n = s.ToLowerInvariant();
            return n.Contains("*")
                || n.Contains("wfp ")
                || n.Contains("lightweight filter")
                || n.Contains("qos packet scheduler")
                || n.Contains("filter driver")
                || n.Contains("microsoft wi-fi direct")
                || n.Contains("kernel debug")
                || n.Contains("内核调试")
                || n.Contains("虚拟交换机")
                || n.Contains("vethernet")
                || n.Contains("伪接口")
                || n.Contains("pseudo-interface")
                || n.Contains("tunneling");
        }

        /// <summary>实时枚举网卡名：GetAdaptersAddresses + IfType 白名单 + 虚拟项黑名单</summary>
        static List<string> AllAdapterNamesApi()
        {
            List<string> names = new List<string>();
            IntPtr buf = IntPtr.Zero;
            try
            {
                uint flags = GAA_INCLUDE_ALL_INTERFACES | 0x000F; // 0x000F = 跳过地址/DNS，只要名字，更快
                uint size = 0;
                uint rc = GetAdaptersAddresses(0, flags, IntPtr.Zero, IntPtr.Zero, ref size);
                if (size == 0) return names;
                for (int attempt = 0; attempt < 3; attempt++)
                {
                    if (buf != IntPtr.Zero) Marshal.FreeHGlobal(buf);
                    buf = Marshal.AllocHGlobal((int)size);
                    rc = GetAdaptersAddresses(0, flags, IntPtr.Zero, buf, ref size);
                    if (rc == 0) break;
                    if (rc != GAA_ERROR_OVERFLOW) return names;
                }
                if (rc != 0) return names;

                int P = IntPtr.Size;
                int offNext = 8;
                int offDesc = 8 + 7 * P;
                int offFriendly = 8 + 8 * P;
                int offIfType = 8 + 9 * P + 20;
                IntPtr cur = Marshal.ReadIntPtr(buf, offNext);
                while (cur != IntPtr.Zero)
                {
                    IntPtr fn = Marshal.ReadIntPtr(cur, offFriendly);
                    IntPtr ds = Marshal.ReadIntPtr(cur, offDesc);
                    int ifType = Marshal.ReadInt32(cur, offIfType);
                    string name = fn == IntPtr.Zero ? "" : Marshal.PtrToStringUni(fn);
                    string desc = ds == IntPtr.Zero ? "" : Marshal.PtrToStringUni(ds);
                    cur = Marshal.ReadIntPtr(cur, offNext);
                    if (string.IsNullOrEmpty(name)) continue;
                    if (!TypeAllowed(ifType)) continue;
                    if (IsVirtualJunk(name) || IsVirtualJunk(desc)) continue;
                    if (!names.Contains(name)) names.Add(name);
                }
            }
            catch { }
            finally { if (buf != IntPtr.Zero) Marshal.FreeHGlobal(buf); }
            return names;
        }

        /// <summary>注册表精确枚举（ncpa.cpl 自己的数据源，PnP 实时维护、无缓存）。
        /// 规则：{4D36E972} 网卡类的 Connection 键 → 排除 ① Characteristics 带 NCF_HIDDEN(0x8)
        /// （WAN Miniport/Wi-Fi Direct/内核调试等）② 无 PnpInstanceID 的伪接口（Teredo/6to4/IP-HTTPS）。
        /// Tailscale、蓝牙、USB 手机网卡等正常显示。</summary>
        static List<string> AllAdapterNamesReg()
        {
            List<string> names = new List<string>();
            try
            {
                string baseKey = @"SYSTEM\CurrentControlSet\Control\Network\{4D36E972-E325-11CE-BFC1-08002BE10318}";
                using (Microsoft.Win32.RegistryKey root = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(baseKey))
                {
                    if (root == null) return names;
                    // Characteristics 表：Class\{4D36E972}\<nnnn>\NetCfgInstanceId → Characteristics
                    Dictionary<string, int> chars = new Dictionary<string, int>();
                    using (Microsoft.Win32.RegistryKey cls = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(
                        @"SYSTEM\CurrentControlSet\Control\Class\{4D36E972-E325-11CE-BFC1-08002BE10318}"))
                    {
                        if (cls != null)
                            foreach (string sub in cls.GetSubKeyNames())
                                using (Microsoft.Win32.RegistryKey k = cls.OpenSubKey(sub))
                                {
                                    string guid = k == null ? null : k.GetValue("NetCfgInstanceId") as string;
                                    if (guid == null) continue;
                                    object c = k.GetValue("Characteristics");
                                    if (c is int) chars[guid] = (int)c;
                                }
                    }
                    foreach (string guid in root.GetSubKeyNames())
                    {
                        if (guid.Length != 38 || !guid.StartsWith("{")) continue;  // 跳过 Descriptions 等
                        using (Microsoft.Win32.RegistryKey conn = root.OpenSubKey(guid + @"\Connection"))
                        {
                            if (conn == null) continue;
                            string name = conn.GetValue("Name") as string;
                            if (string.IsNullOrEmpty(name)) continue;
                            string pnp = conn.GetValue("PnpInstanceID") as string;
                            if (string.IsNullOrEmpty(pnp)) continue;               // 伪接口
                            int c;
                            if (chars.TryGetValue(guid, out c) && (c & 0x8) != 0) continue;  // NCF_HIDDEN
                            if (!names.Contains(name)) names.Add(name);
                        }
                    }
                }
            }
            catch { }
            return names;
        }

        /// <summary>当前网络连接名（含已禁用的）。
        /// 主路：注册表精确枚举（= ncpa.cpl 数据源，USB 手机网卡插拔立即同步）；
        /// 兜底：GetAdaptersAddresses 实时枚举 → Shell COM（有缓存）→ netsh。</summary>
        public static List<string> AllAdapterNames()
        {
            List<string> names = AllAdapterNamesReg();
            if (names.Count > 0) return names;
            names = AllAdapterNamesApi();
            if (names.Count > 0) return names;

            try
            {
                Type t = Type.GetTypeFromProgID("Shell.Application");
                object shell = Activator.CreateInstance(t);
                object folder = t.InvokeMember("NameSpace",
                    System.Reflection.BindingFlags.InvokeMethod, null, shell,
                    new object[] { "::{7007ACC7-3202-11D1-AAD2-00805FC1270E}" });
                if (folder != null)
                {
                    object items = folder.GetType().InvokeMember("Items",
                        System.Reflection.BindingFlags.InvokeMethod, null, folder, null);
                    object countObj = items.GetType().InvokeMember("Count",
                        System.Reflection.BindingFlags.GetProperty, null, items, null);
                    int count = Convert.ToInt32(countObj);
                    for (int i = 0; i < count; i++)
                    {
                        object item = items.GetType().InvokeMember("Item",
                            System.Reflection.BindingFlags.InvokeMethod, null, items, new object[] { i });
                        if (item == null) continue;
                        object nm = item.GetType().InvokeMember("Name",
                            System.Reflection.BindingFlags.GetProperty, null, item, null);
                        string name = nm == null ? "" : nm.ToString().Trim();
                        if (name.Length > 0 && !names.Contains(name)) names.Add(name);
                    }
                }
            }
            catch { }
            if (names.Count > 0) return names;

            // 回退：netsh 全量名单（过滤掉含 * 的虚拟适配器，ncpa.cpl 不显示它们）
            int code;
            string outp = Run("netsh", "interface show interface", out code);
            if (code != 0) return names;
            foreach (string raw in outp.Split('\n'))
            {
                string line = raw.Trim();
                if (line.Length == 0) continue;
                if (line.StartsWith("---")) continue;
                if (line.IndexOf("管理员状态") >= 0 || line.IndexOf("Admin State") >= 0) continue;
                string[] parts = line.Split(new char[] { ' ' }, StringSplitOptions.RemoveEmptyEntries);
                if (parts.Length < 4) continue;
                string name = string.Join(" ", parts, 3, parts.Length - 3);
                if (name.IndexOf('*') >= 0) continue;
                if (!names.Contains(name)) names.Add(name);
            }
            return names;
        }

        /// <summary>网卡当前是否处于启用状态（管理员状态，解析 netsh 输出）</summary>
        public static bool IsAdapterEnabled(string adapter)
        {
            int code;
            string outp = Run("netsh", "interface show interface name=\"" + adapter + "\"", out code);
            if (code != 0) return true;
            return outp.IndexOf("已禁用") < 0
                && outp.IndexOf("disabled", StringComparison.OrdinalIgnoreCase) < 0;
        }

        /// <summary>启用/禁用网卡。返回给日志的结果文本</summary>
        public static string SetAdapterEnabled(string adapter, bool enable)
        {
            int code;
            string outp = Run("netsh", "interface set interface name=\"" + adapter + "\" admin=" + (enable ? "enabled" : "disabled"), out code);
            return code == 0 ? (enable ? "已启用" : "已禁用") : outp;
        }

        public static bool PingHost(string host, int timeoutMs)
        {
            try
            {
                using (Ping ping = new Ping())
                {
                    PingReply r = ping.Send(host, timeoutMs);
                    return r.Status == IPStatus.Success;
                }
            }
            catch { return false; }
        }

        // ---------- 快捷入口 ----------

        public static void OpenExe(string exe, string args)
        {
            try { Process.Start(exe, args ?? ""); }
            catch (Exception ex) { MessageBox.Show("打不开: " + ex.Message, "网络配置管理器"); }
        }

        public static void OpenNcpa() { OpenExe("control.exe", "ncpa.cpl"); }

        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        static extern int SendMessage(IntPtr hWnd, int msg, IntPtr wParam, string lParam);
        /// <summary>给单行输入框加灰色水印提示（获得输入焦点后自动消失）</summary>
        public static void SetCueBanner(Control c, string text)
        {
            try { SendMessage(c.Handle, 0x1501, (IntPtr)0, text); } catch { }
        }
        public static void OpenNetSharing() { OpenExe("control.exe", "/name Microsoft.NetworkAndSharingCenter"); }
        public static void OpenControlPanel() { OpenExe("control.exe", null); }
        public static void OpenDeviceManager() { OpenExe("devmgmt.msc", null); }
        public static void OpenAdapterSettings() { OpenNcpa(); }

        // ---------- 开机自启（计划任务，静默提权） ----------

        public static bool IsAutoStart()
        {
            int code;
            Run("schtasks", "/Query /TN \"NetProfiles_AutoStart\"", out code);
            return code == 0;
        }

        public static string SetAutoStart(bool on)
        {
            int code;
            if (on)
            {
                string exe = Application.ExecutablePath;
                string args = "/Create /F /RL HIGHEST /SC ONLOGON /TN \"NetProfiles_AutoStart\" /TR \"\\\"" + exe + "\\\"\"";
                string outp = Run("schtasks", args, out code);
                return code == 0 ? "开机自启已开启" : "创建计划任务失败: " + outp;
            }
            Run("schtasks", "/Delete /F /TN \"NetProfiles_AutoStart\"", out code);
            return "开机自启已关闭";
        }

        // ---------- CSV 导入导出 ----------

        // ---------- IP 工具 ----------

        public static bool TryIpToUInt(string s, out uint v)
        {
            v = 0;
            if (s == null) return false;
            string[] p = s.Trim().Split('.');
            if (p.Length != 4) return false;
            for (int i = 0; i < 4; i++)
            {
                int x;
                if (!int.TryParse(p[i], out x) || x < 0 || x > 255) return false;
                v = (v << 8) | (uint)x;
            }
            return true;
        }

        public static string UIntToIp(uint v)
        {
            return ((v >> 24) & 255).ToString() + "." + ((v >> 16) & 255).ToString() + "." +
                   ((v >> 8) & 255).ToString() + "." + (v & 255).ToString();
        }

        public static uint MaskBitsToUInt(int bits)
        {
            if (bits <= 0) return 0;
            if (bits >= 32) return 0xFFFFFFFFu;
            return 0xFFFFFFFFu << (32 - bits);
        }

        /// <summary>判断掩码是否连续（如 255.255.240.0 合法，255.0.255.0 非法）</summary>
        public static bool IsContiguousMask(string mask)
        {
            string dotted = MaskToDotted(mask);
            if (dotted == null) return false;
            uint m;
            if (!TryIpToUInt(dotted, out m)) return false;
            uint inv = ~m;
            return (inv & (inv + 1)) == 0;
        }

        /// <summary>
        /// 展开 ping 目标。支持：
        /// 192.168.1.0/24 、192.168.1.1-192.168.1.254 、192.168.1.1-254 、192.168.1.* 、单个 IP
        /// 多个目标用逗号/空格/换行分隔
        /// </summary>
        public static List<string> ExpandTargets(string input, int maxCount, out string error)
        {
            error = "";
            List<string> list = new List<string>();
            HashSet<string> seen = new HashSet<string>();
            if (input == null) input = "";
            string[] tokens = input.Split(
                new char[] { ',', ';', ' ', '\t', '\r', '\n', '，', '；', '、' },
                StringSplitOptions.RemoveEmptyEntries);
            if (tokens.Length == 0)
            {
                error = "请输入要 Ping 的目标，例如 192.168.1.0/24";
                return list;
            }

            foreach (string raw in tokens)
            {
                string t = raw.Trim();
                if (t.Length == 0) continue;

                // --- CIDR ---
                if (t.IndexOf('/') > 0)
                {
                    string[] ab = t.Split('/');
                    int bits;
                    uint ipv;
                    if (!TryIpToUInt(ab[0], out ipv) || !int.TryParse(ab[1], out bits) || bits < 0 || bits > 32)
                    {
                        error = "无法识别: " + t;
                        return new List<string>();
                    }
                    uint mask = MaskBitsToUInt(bits);
                    uint net = ipv & mask;
                    uint bc = net | ~mask;
                    uint start = net, end = bc;
                    if (bits <= 30)
                    {
                        start = net + 1;
                        end = bc - 1;
                    }
                    if (end < start || ((ulong)(end - start) + 1) > (ulong)maxCount)
                    {
                        error = "范围太大: " + t + "（最多 " + maxCount + " 个地址，请用更小的网段）";
                        return new List<string>();
                    }
                    for (uint v = start; ; v++)
                    {
                        string s2 = UIntToIp(v);
                        if (seen.Add(s2)) list.Add(s2);
                        if (v == end) break;
                    }
                    continue;
                }

                // --- 范围 ---
                if (t.IndexOf('-') > 0)
                {
                    string[] ab = t.Split('-');
                    uint a, b;
                    if (!TryIpToUInt(ab[0].Trim(), out a))
                    {
                        error = "无法识别: " + t;
                        return new List<string>();
                    }
                    string right = ab[1].Trim();
                    if (right.IndexOf('.') < 0)
                    {
                        int last;
                        if (!int.TryParse(right, out last) || last < 0 || last > 255)
                        {
                            error = "无法识别: " + t;
                            return new List<string>();
                        }
                        b = (a & 0xFFFFFF00u) | (uint)last;
                    }
                    else if (!TryIpToUInt(right, out b))
                    {
                        error = "无法识别: " + t;
                        return new List<string>();
                    }
                    if (b < a)
                    {
                        error = "起止颠倒: " + t;
                        return new List<string>();
                    }
                    if (((ulong)(b - a) + 1) > (ulong)maxCount)
                    {
                        error = "范围太大: " + t + "（最多 " + maxCount + " 个地址）";
                        return new List<string>();
                    }
                    for (uint v = a; ; v++)
                    {
                        string s2 = UIntToIp(v);
                        if (seen.Add(s2)) list.Add(s2);
                        if (v == b) break;
                    }
                    continue;
                }

                // --- 通配 * ---
                if (t.IndexOf('*') >= 0)
                {
                    int dot = t.LastIndexOf('.');
                    if (dot < 0)
                    {
                        error = "无法识别: " + t;
                        return new List<string>();
                    }
                    string pre = t.Substring(0, dot + 1);
                    for (int i = 1; i <= 254; i++)
                    {
                        string s2 = pre + i.ToString();
                        uint dummy;
                        if (!TryIpToUInt(s2, out dummy))
                        {
                            error = "无法识别: " + t;
                            return new List<string>();
                        }
                        if (seen.Add(s2)) list.Add(s2);
                    }
                    continue;
                }

                // --- 单个 IP ---
                uint one;
                if (!TryIpToUInt(t, out one))
                {
                    error = "无法识别: " + t;
                    return new List<string>();
                }
                string ss = UIntToIp(one);
                if (seen.Add(ss)) list.Add(ss);
            }

            if (list.Count == 0) error = "没有解析出任何地址";
            return list;
        }
    }
}
