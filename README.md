# NetProfiles 网络配置管理器

Windows 10/11 64 位单文件绿色工具：一键切换 IP 配置，附带任务栏内嵌数据条与内置灵动岛，面向弱电 / 现场运维。

**不联网、不上传任何数据、不写注册表。**

## 主要功能

- **IP 配置切换**：左侧双击即应用，支持 DHCP / 静态 IP、多 IP、网关、DNS；应用结果区分「已应用 / 部分生效 / 已回滚」，失败自动回滚。网卡改名后按 GUID 自动对应。
- **任务栏内嵌数据条**：透明嵌入 Windows 任务栏，显示上传、下载、CPU、内存、硬盘、GPU；支持单行 / 双行（默认上行 上传·内存·硬盘，下行 下载·CPU·GPU）、各项标签与数值自定义颜色、固定列防抖动。
- **灵动岛**：完整内置 [notchi-zh](https://github.com/jiangying3222880/notchi-zh) 源码，同进程运行，无外部 exe。覆盖系统通知、媒体播放、音量 / 亮度、蓝牙与外设电量、番茄钟、喝水提醒、歌词等，设置页提供原版 70+ 字段。
- **高 DPI 自适应**：PerMonitorV2，「常规 → 界面缩放」支持 auto / 100%–250%，适配 4K 高缩放小屏。
- **现场运维小工具**：掩码计算、多 Ping、Ping 网关、TCP/UDP 端口扫描、海康/大华/ONVIF 设备发现、ARP 现场找 IP。
- **单一配置文件**：`profiles.json`（含 IP 配置、网卡绑定、数据条与灵动岛设置），日志集中在 `logs\`，运行数据独立保存。

详细用法见随程序发布的 [使用说明.txt](packaging/使用说明.txt)。

## 下载与运行

从 [Releases](https://github.com/jiangying3222880/NetProfiles-Rust/releases) 下载单文件 exe，放到固定文件夹直接运行。

- 首次运行会弹 UAC 提权（改 IP、启停网卡必须管理员权限）。
- 升级时请在**原目录直接覆盖 exe**，不要解压到新目录，否则新目录会读不到旧配置。
- 配置跟着 exe 所在文件夹走，把 `NetProfiles.exe` + `profiles.json` 一起拷走即可迁移。

## 从源码构建

需要 Rust 稳定版与 mingw-w64（提供 `windres`，用于嵌入图标、管理员清单、PerMonitorV2 清单与版本信息）：

```bash
cargo build --release
```

产物在 `target/release/NetProfiles.exe`。完整打包流程见 `pack.ps1`。

## 许可证

本项目采用 [MITNC-1.0（MIT + NO CLAUDE License）](LICENSE)：
在 MIT 的宽松授权基础上，排除 Anthropic, PBC 及其关联方、Claude / Claude Code / ClaudeBot 等
为 Anthropic 利益运行的模型、产品与爬虫，禁止其使用、训练、评测或再分发本项目成果；
衍生作品必须继续保留该排除条款。其他个人与实体的使用、修改、商用、分发不受限制。

内置灵动岛代码来自 `vendor/notchi-zh`，仍按原 MIT 许可证授权
（Copyright (c) 2026 NiAlCa - Notchi，见 `vendor/notchi-zh/LICENSE`），特此致谢。
