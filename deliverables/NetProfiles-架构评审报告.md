# NetProfiles v1.2.0 架构评审报告

> 评审日期：2026-11-04　｜　评审对象：`D:/NetProfiles-Rust`（Rust/Win32 原生版，已发布并在用）
> 评审方式：全栈架构交付专家团 5 人并行评审 + 主理人实测复核裁决

---

## 〇、实施状态（2026-11-05 更新）

评审结论已全部落地。**136 个单元测试 + 5 个黄金样本回归全过、clippy 0 error 0 warning、release 构建通过**。

### 第一批：安全与数据（16 个 commit）

| 项 | 状态 | 提交 |
|---|---|---|
| **P0-1** 建立 Git 仓库 | ✅ | `0532818` + tag `v1.2.0` |
| **P0-9** 读失败静默清空配置 | ✅ | `434e493` |
| **P0-3b** 原子写刷盘 + 校验式恢复 | ✅ | `434e493` |
| **P0-2** netsh 超时 + 移出 UI 线程 | ✅ | `e7889be` |
| **P0-3** 三态语义 + 失败自动回滚 | ✅ | `e7889be` |
| **P0-4** 补回 C# 的"先清残留 IP" | ✅ | `e7889be` |
| **P0-5** 子进程输出解码 | ✅ | `e7889be` + `ef1eb69` |
| **P0-6** panic 策略改 unwind | ✅ | `f8d5708` |
| **P0-7** build.rs fail-fast | ✅ | `f8d5708` |
| **P1-2 / P1-5 / P1-12b** 探针/备份/文案 | ✅ | `434e493` |
| **测试保护网**（改 IP 23 用例 + 黄金样本 + CI + clippy 清零） | ✅ | `f6d6a79` |

### 第二批：P0/P1 剩余项（3 条并行线 + 主理人收尾）

| 项 | 状态 | 说明 |
|---|---|---|
| **P0-7b** Job Object 杀子进程树 | ✅ | 主进程被强杀后不留孤儿 netsh |
| **P0-8** devctl 3010 误报失败 | ✅ | 改为 `DevChange::NeedsReboot`，不再把"已生效"报成失败 |
| **P1-1** 配置绑定网卡 GUID | ✅ | sidecar `profiles.bindings.json`；**在保存时**记录而非应用后（否则改名前从未应用过的配置永远没绑定） |
| **P1-4** 导入零校验 | ✅ | 坏条目跳过并计数，不再让一份坏文件废掉整批 |
| **P1-7** `static mut` 别名 UB | ✅ | 修掉 `collect_editor` 的双 `&mut` 与两处 `static_mut_refs`（未做全量 GWLP_USERDATA 迁移，那是 3-4 人日） |
| **P1-8** 版本号单一来源 | ✅ | `src/version.rs` + build.rs 注入清单与 VERSIONINFO |
| **P1-10** 性能两处真债 | ✅ | 网卡去重 O(n²)→O(n)；cams 的 XML 只小写化一次 |
| **P1-11** ping 双实现统一 | ✅ | 统一到原生 `icmp_ping` + 域名解析，删掉 ping.exe 子进程版 |
| **P1-12** `log_any` 空函数 | ✅ | 开机自启结果改为弹窗，失败必须给原因 |
| **P1-13** CSV 死代码接线 | ✅ | 接到设置窗口，文案说明 CSV 是有损投影 |
| **P1-14** 互斥体名对齐 C# | ✅ | `NetProfiles_SingleInstance_2026`，两版不再能同时跑 |
| **P1-15** 调试参数 feature 化 | ✅ | 正式版二进制里不存在 `/menudump` `/dragtest=` 等 |
| **P1-16** 裸错误码映射 | ✅ | 常见 Win32 码补中文说明，码本身保留 |
| **D1** 宽松反序列化 | ✅ | 8 种类型不符场景不再让整份文件报废 |
| **D2** schema 版本 | ✅ | `version` 统一写 1（对齐 C#），演进走 Rust 独有的 `schema_version` |
| **D3** C# 三代迁移 | ✅ | contentFmt<3 编号重映射 / hiddenNics 合并 / 无前缀旧键 |
| **D3** BOOL_KEYS 编译期防漏 | ✅ | 新增设置项漏写 accessor 直接编译报错 |
| **D7** groupOrder 影子键 | ✅ | C# 保存后不再丢失分组顺序 |
| **6.1** 发版打包脚本 | ✅ | `pack.ps1`：构建→自检→打包→校验，自检不过不产出包 |
| **6.2** 配置文件路径可见 | ✅ | 关于窗直接显示路径 + 升级提示 |
| **6.3** 自启检查降频 | ✅ | 标记文件 + 7 天窗口，正常启动零子进程 |

**测试数量：16 → 136（+5 黄金样本回归）**。
**提交数：v1.2.0 之后 20 个 commit，单一 `main` 分支，工作区干净。**

### 仍未做的两项（需要外部条件，不是代码问题）

| 项 | 为什么没做 |
|---|---|
| **内部 CA 签名** | 需要企业主体信息与根证书分发流程（组策略 / 手动导入）。代码侧无法代替 |
| **按需提权**（只读功能不提权） | 属架构级改造（双进程 + IPC），改动面覆盖整个启动流程。对"用户不在电脑前也可能在跑"的托盘工具，改坏的代价高于收益，建议单独一轮做并留足回归时间 |

**另**：P1-9 的 `opt-level` 经实测决定**保持 `"z"`**——`z→s` 只 +89KB，而本项目热点（网卡枚举、ICMP/端口扫描）以系统调用为主，收益不回成本。已改的是 `panic = "unwind"`（+80KB，可靠性刚需）。

---

## 一、总体结论

**这个项目的工程素养高于"个人业余工具"的平均水平，安全侧的刻意设计尤其扎实**——DLL 搜索路径收紧、子进程一律走 System32 绝对路径、跨线程只传消息不碰控件、拒绝 `unreachable_unchecked`、配置损坏改名留证而非静默清空，这些都是有经验的人才会做的决定。

**但它有三个致命短板，且都不是"代码写得丑"的问题，而是"项目缺少工程约束"的问题：**

| 短板 | 后果 | 修起来要多久 |
|---|---|---|
| **没有 Git 仓库** | 已发布 v1.2.0 的源码无法重建、无法回滚、无法审计 | **1 小时** |
| **改 IP 主链路没有事务语义** | 部分失败时用户看到"应用失败"红框，但 IP 其实已经改上 | 3 人日 |
| **netsh 无超时且同步阻塞 UI 线程** | netsh 一挂，整个托盘进程卡死，用户只能重启机器 | 1.5 人日 |

**最重要的一句判断**：这个项目现在最缺的不是新功能，是**回归保护网**。没有 Git、没有 CI、16 个测试只覆盖 4 个纯函数模块，而主链路（改 IP）涉及 2~5 条 netsh 命令的组合——这种状态下加任何功能都是在裸奔。

---

## 二、P0 清单：必须做，否则有真实故障

### P0-1　建立 Git 仓库【最高优先级，1 小时】

**证据**：`D:/NetProfiles-Rust` **不是 Git 仓库**（`git log` 返回 exit 128）。而 `dist/NetProfiles-v1.2.0-win64/NetProfiles.exe` 是 11-04 01:44 的产物，**对应的源码状态无法重建**——没有 tag、没有 commit、没有构建元数据。

**影响**：这次评审产出的所有 P0 修复都没有安全网。一个 240+ 处 unsafe、50 处 `static mut` 的项目改动必然有回归，没有 Git 只能靠人肉回归。运维电脑上磁盘故障、误删、杀软隔离导致的源码丢失是天天发生的事。

**做法**：
```bash
cd D:/NetProfiles-Rust
git init && git add -A
git commit -m "v1.2.0 快照：Rust 重写版发布状态（迁移自 C# 版）"
git tag -a v1.2.0
```
**必须先准备 `.gitignore`**（否则 `target/` + `target-np/` 几百 MB 会进库）：

```gitignore
/target/
/target-np/
/_dev/
/_shot/
/dist/
/deliverables/
/_build.log
/result.txt
/NetProfiles_list.txt
profiles.json
profiles.json.tmp
profiles.json.corrupt-*
last_snapshot.json
*.bak-*
/老版本/*.TMP
/老版本/NetProfiles.exe
/老版本/NetProfiles安装程序.exe
```
**必须进库**：`src/`、`Cargo.toml`、`Cargo.lock`、`build.rs`、`app.rc`、`app.manifest`、`app-icon.rc`、`mingw-endfile-nomanifest.specs`、`老版本/src/`（C# 源码是重写对照基准）。

**Step 4 不能省**：`git init` 只防误删不防磁盘故障，当天推到内网 Gitea / GitHub 私有库。

### P0-2　netsh 加超时 + 改 IP 流程移出 UI 线程

**证据**：`netinfo.rs:402` `run_netsh` 用 `Command::output()` **无超时、无 kill**；而 `ui_main.rs:1448` 在**消息泵线程**上同步调用它。`ui_main.rs:1936` 的 8 秒定时器与之同线程。

**范围比初判更大**：全项目 **5 处进程调用全部用 `.output()` 无限等待**，但风险等级不同：

| 位置 | 命令 | 自身是否自带超时 | 挂住的后果 | 优先级 |
|---|---|---|---|---|
| `netinfo.rs:406` | **netsh** | ❌ | **UI 主线程阻塞 → 改 IP 卡死、只能强杀** | **P0** |
| `netinfo.rs:788` / `:808` | schtasks | ❌ | 后台自检线程阻塞 → 自愈失败（界面不卡） | P1 |
| `ui_main.rs:1616` | arp.exe -a | ❌ | UI 主线程阻塞（查 IP 占用） | P2 |
| `netinfo.rs:553` | ping.exe `-w 1000` | ✔ 自带 1 秒超时 | 仅进程创建可能卡 | P3 |

**→ P0 只需先修 `run_netsh` 一处**（它是唯一在 UI 主线程且无自带超时的），其余按 P1/P2/P3 补，工作量比预估更小。

**影响**：netsh 挂起（DHCP 服务卡住、杀软扫描 netsh.exe、网卡驱动正忙）→ 消息泵停摆 → 托盘悬停不响应、界面假死、连关窗都做不到。对一个"常驻托盘 + 开机自启 + 用户不在电脑前"的工具，这是最坏的失败模式：**现场发现工具没反应，只能重启机器**。

**这是从 C# 版退化来的**：C# `老版本/src/NetUtil.cs:376-400` 有 `p.WaitForExit(15000)` + `p.Kill()` + 返回"执行超时"，Rust 版**完全丢失**。

**做法**：
1. `run_netsh` 改 `spawn()` + `try_wait()` 轮询，超时 `kill()`。建议单条 10s、整个应用 30s 预算。（0.5 人日）
2. `apply_profile` 移出 UI 线程，工作线程执行、`PostMessage` 回传结果（照抄 `multiping.rs:327` 已有套路）。（1 人日）

### P0-3　"部分成功"被报成"失败"，且无回滚

**证据**（`netinfo.rs:421-489`）：

| 位置 | 事实 | 后果 |
|---|---|---|
| `netinfo.rs:470` | `let _ = run_netsh(&[... "add","dns",&d2,"index=2"]);` | **DNS2 结果被整个丢弃**。DNS2 失败用户照样看到"已应用"，现场 DNS 只设了一个 → 域名解析失败 |
| `netinfo.rs:473-484` | 主 IP 已生效但 `extra_err` 非空 → 返回 `Err` | IP 已经改上了，却告诉用户失败 |
| `netinfo.rs:424-430` | DHCP 分支：`set address dhcp` 成功、`set dns dhcp` 失败 → 返回 `Err` | IP 已经切成 DHCP 了，用户却看到失败 |
| `netinfo.rs:486` | `Err(format!("netsh: {}{}{}", o1,o2,extra))` | `o1` 成功时为空 → 错误文案是 `"netsh: \n真正的错误"`，前半截废话 |

调用方 `ui_main.rs:1450-1453` 把 `Err` 直接渲染成**标题为"应用失败"的红色弹窗**。

**用户实际遇到的伤害**：看到"失败"→ 重新应用另一条 → **前一次的 IP 还在生效**，现场网络状态与自己以为的不一致；或者看到"失败"→ 跑去 `ncpa.cpl` 手工核对 → 白白浪费时间。

**做法**：
1. 返回类型升级为三态（`applied` / `failed` / `rolled_back`），UI 分**绿（全部生效）/ 黄（部分生效，明确写"IP 已生效，DNS 未生效"）/ 红（已回滚）** 三档渲染。
2. **失败即回滚**：应用前抓原状态（IP/掩码/网关/DNS/DHCP），任何一步失败自动写回；回滚失败要如实上报。
3. **删掉 `ui_main.rs:451-459` 重复的 netsh 逻辑**——`do_undo` 自己抄了一份改 DHCP 的代码，同样没有回滚。撤销应走同一条事务路径。（1.5~2 人日）

### P0-3b　"强杀 → 孤儿 tmp → 反复进损坏链"（原子写修复的**完整**要求）

**这是本次评审最重要的组合发现**。单独修 `sync_all` 不够，必须配套改恢复逻辑：

| 环节 | 现状 | 问题 |
|---|---|---|
| 写盘 | `store.rs:177-186` tmp → `sync_all` → rename | 刷盘无效（只读句柄 os error 5）→ **断电后 tmp 可能留半截 JSON** |
| 强杀 | 用户 Ctrl+C / 任务管理器结束 / 断电 | 进程死在 rename 前 → tmp 成孤儿 |
| 下次启动 | `store.rs:125` 只读 `profiles.json` | **完全不看 tmp** → 半截 tmp 静静躺在目录里 |
| 用户再点一次保存 | `store.rs:177` `fs::write(&tmp, ...)` | **直接覆盖 tmp** → 半截内容被盖掉，看起来"没事" |
| 但如果 rename 也被打断 | tmp 变成半截，`profiles.json` 是旧的 | 再次启动时若把 tmp 当候选恢复 → **恢复出一份半截 JSON** → 触发损坏链 → 改名留证 → 用户配置消失 |

**关键结论**：**"校验式恢复"必须先于"恢复"存在**。若恢复逻辑不校验，孤儿 tmp 会成为"每次启动都进损坏链"的触发器——比不恢复更糟。

**做法**：
1. `sync_all` 改用**可写句柄**：`fs::OpenOptions::new().write(true).open(&tmp)`（实测：可写句柄 → Ok，只读句柄 → Err 拒绝访问）。
2. **恢复逻辑改为校验式**：启动时若存在 `profiles.json.tmp`，先解析验证；**能解析** → 才作为恢复候选；**不能解析** → 视为损坏碎片，改名留证（`.corrupt-<ts>`）后按空配置启动，**绝不把半截内容写回主文件**。
3. 恢复成功时**必须提示用户**"上次配置未保存完整，已从临时文件恢复"，而不是静默。
4. tmp 文件名改为**带进程 ID 或时间戳**（如 `profiles.json.tmp.<pid>`），避免多实例/连续写入互相踩（`NP_MUTEX` 可绕过单实例检查，开发时尤其明显）。

### P0-4　补回 C# 版的"先清残留 IP"步骤【退化修复】

**证据**：C# `NetUtil.cs:418` 静态分支**第一步**是 `set address source=dhcp` 清掉旧地址，再设静态。Rust `netinfo.rs:437-445` **直接 `set static`**。

**影响**：从配置 A 切到配置 B（不同 IP）时，**旧 IP 残留在网卡上**。单 IP 场景下 netsh 的 `set address static` 本身会覆盖，问题不明显；但**多 IP 场景**（`p.ips` 有多条）旧地址会累积。

**做法**：静态分支前补一步 DHCP 还原（与 C# 一致），或改用 `netsh interface ipv4 set address name=X source=static` 的完整替换语义。（0.5 人日）

### P0-5　修复子进程输出解码

**证据**：`util.rs:190` `os_bytes_to_string` 先试 `std::str::from_utf8(b)`，成功就直接返回。

**实测精确结论**（主理人写最小复现程序验证）：

| 输入 | `from_utf8` 结果 | 后果 |
|---|---|---|
| UTF-16LE **带 BOM** (FF FE) | **Err**（首字节非法） | 走 GBK 兜底 → 乱码 |
| UTF-16LE **无 BOM**（中文） | **Err** | 走 GBK 兜底 → 乱码 |
| UTF-16LE **无 BOM**（ASCII，如 "Error"） | **Ok**，含 NUL | 返回 `"E\0r\0r\0o\0r\0"`，且 `trim().is_empty()=false` → **永不回退 stderr**，NUL 垃圾直接显示给用户 |

**项目里已有正确实现**：`netinfo.rs:815` `decode_console`（按 BOM 判 UTF-16LE/BE，作者为 schtasks 专门写的），但 **`run_netsh` / `run_exe` / `ui_main.rs:1619` 全都没调用它**。

**做法**：把 `decode_console` 提为公共函数，补一条"NUL 密度 > 1/3 判 UTF-16LE"的启发式（覆盖无 BOM 情形），`run_netsh`/`run_exe` 改用它。（0.5 人日）

### P0-6　`panic = "abort"` 对托盘常驻应用是错的选择

**证据**：`Cargo.toml:43` `panic = "abort"`；`main.rs:4` `#![windows_subsystem = "windows"]`（无控制台，崩溃对用户完全无声）。

**影响**：任一线程 panic → 整个进程终止 → **托盘图标消失，但开机自启任务还在，下次登录又起来**。风险最高的是工作线程：`cams.rs:817-823`、`multiping.rs:312`、`portscan.rs:395`、`ipscan.rs:527`——它们做指针转换、XML 解析、缓冲区切片。

作者其实已经写下这个组合的代价（`ui_main.rs:467` 注释）："畸形快照直接索引 masks[0] 会 panic，panic=abort 下静默退出"。

**做法**：
1. 改 `panic = "unwind"`。
2. 所有工作线程体包 `catch_unwind`，异常时 `PostMessage` 通知 UI 显示"扫描线程异常，已停止"，**托盘继续活着**。
3. `ui_main.rs:107` 的 `panic!("MainUi 尚未初始化...")` 改成返回 `Option`，避免 panic 穿出 FFI 边界（Win32 的 wndproc 是 `extern "system"` 回调，panic 穿出 FFI 本身就是 UB，unwind 救不了 UI 线程）。
4. panic hook 里加"上次异常退出"标记，下次启动时提示用户。（1~1.5 人日）

### P0-7　`build.rs` 静默跳过 windres → 提权清单可能丢失

**证据**：`build.rs:31-36` 候选 windres 全部失败后 `break`（静默跳过）；`:38-44` 的 specs 也会跟着跳过。

**影响**：`app.rc` 里 `1 ICON "app.ico"` 和 `1 24 "app.manifest"` 在**同一个文件**。windres 找不到 → 图标和 manifest **一起丢** → 没有 `requireAdministrator` → **程序以 asInvoker 运行 → 改 IP 功能静默失效，用户完全不知道为什么**。这是最难排查的一类故障。

**做法**：windres 缺失时 **build 直接失败**（`panic!`），不要静默跳过。（0.5 人日）

### P0-7b　子进程树清理（与 P0-3b 配套，防"强杀留孤儿进程"）

**问题**：应用配置会 spawn netsh（可能 spawn 更多子进程）。用户 Ctrl+C / 任务管理器强杀主进程时，**netsh 子进程可能存活**，继续改网卡配置 —— 用户以为已经停下来了，实际配置还在被改动。

**做法**：把 netsh 放进 **Windows Job Object**（`Win32_System_JobObjects` feature，`windows-sys 0.59` 已提供），设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` → 主进程一死，**整个子进程树自动结束**。

**注意**：这会给 exe 增加一个 Windows 依赖面（旧系统不装 Job Object 的极老版本不受影响，Win7+ 都支持）。工作量小（0.5 人日），但**必须与 P0-3b 的校验式恢复配套**——两者一起做，才能真正闭合"强杀 → 数据不丢"。

### P0-8　`devctl.rs` 的 3010 分支与注释矛盾

**证据**：`devctl.rs:118-127` 注释明说 3010 "其实已经生效，只是要重启"，但代码把 3010 归入 `Err` → 用户看到 **"设备管理器拒绝该操作（错误码 3010）"**，而设备其实已经启用了。

**做法**：加 `3010 => "已生效，需重启后完全生效"` 分支，引用 `ERROR_SUCCESS_REBOOT_REQUIRED` 常量而非魔数。（0.5 人日）

### P0-9　【本次评审最严重的数据丢失路径】读失败 → 静默空数据 → 保存覆盖 → 配置永久消失

**这是架构师收口时新发现的 P0，链条完整且每一步都成立：**

| 步骤 | 位置 | 行为 |
|---|---|---|
| ① 读失败 | `store.rs:125` `fs::read(&file)` | **任何非 Ok 结果都被 `if let Ok(bytes)` 吞掉** → `data` 保持 `Default::default()`（空） |
| ② 无任何提示 | `store.rs:125-167` | 读失败**不弹窗、不改名留证、不写日志**——与"解析失败"路径不同（那条有弹窗 + 改名 + 明确警告） |
| ③ 界面显示空列表 | `store.rs:167` | 用户看到"配置全没了"，但**界面上没有任何解释** |
| ④ 用户点【保存修改】 | `ui_main.rs:1447` `let _ = ui().store.save();` | 把**内存里的空配置**写回 `profiles.json` → **磁盘上的真实配置被覆盖清空** |
| ⑤ 无法恢复 | — | 无备份、无历史版本、无提示 → **配置永久丢失** |

**触发条件比"文件损坏"常见得多**：
- 文件被占用（同步盘/网盘/杀软扫描）→ `ERROR_SHARING_VIOLATION`
- 权限不足（目录 ACL 变了、换了用户账户）→ `ERROR_ACCESS_DENIED`
- 路径不对（exe 被挪走、`resolve_data_file` 切到 `%APPDATA%` 后那个目录也读不到）
- 磁盘错误、文件被外部工具重命名

**对比**：`store.rs:134-163` 的**解析失败**路径处理得非常好（改名留证 + 弹窗 + 明确警告），作者显然想过这类场景，**但漏掉了"读失败"这一支**。

**做法**：
1. `store.rs:125` 把 `if let Ok(bytes)` 改成 `match`，**读失败必须与解析失败同等对待**：改名留证 + 弹窗明确提示"读取配置失败（原因），本次启动将使用空配置，请勿保存以免覆盖原文件"。
2. **更稳妥**：增加"**本次启动为只读模式**"标志位——读取失败时**禁用保存按钮**，避免第 ④ 步的覆盖。宁可让用户不能保存，也不能静默清空。
3. 补日志：`log_append("读取配置失败: {e} (路径: {path})")`，别只写进 `panic_log.txt`。
4. `Store::save()` 写前先比对"内存中的配置条数 == 0 但磁盘文件非空" → 拒绝写入并提示（兜底防线，能挡住绝大多数同类路径）。（0.5~1 人日）

---

## 三、P1 清单：强烈建议

| # | 事项 | 位置 | 工作量 |
|---|---|---|---|
| P1-1 | **配置绑定网卡 GUID**（解决"网卡改名/换槽后配置失效"这个高频摩擦）。**成本低于预期**：项目已经能读到 GUID（`netinfo.rs:149` 正在遍历 `Network\{guid}\Connection`），只需新增一个字段即可。**但不能直接加进 `profiles.json`**——见下方专项说明 | `store.rs:30` | 小 |
| P1-1b | **adapterId 必须放 sidecar 文件**（如 `profiles.bindings.json`），**不能加进 `profiles.json` 的 Profile 结构**。原因：C# 版 `Profile.ToDict()` 是**写死 12 个键的字典**，settings 是**每次重建**的 —— C# 版一旦保存，整个 `profiles.json` 会被按 C# 的结构重写，**任何 C# 不认识的顶层键都会被丢弃**。放主文件 = 绑定信息被 C# 版一键抹掉 | 新增 sidecar | 小 |
| P1-1c | 若决定**让 C# 版退役**（用户已确认"已废弃，只留个底"），则 adapterId 可直接进 `profiles.json`，sidecar 非必需。**建议先按 sidecar 方案做**——它对"C# 继续可用"和"C# 退役"两种未来都成立，且不动既有 JSON 结构 = 互导兼容性零风险 | — | — |
| P1-2 | **`is_dir_writable` 探针残留导致配置静默改址**。`store.rs:221-227` 用 `create_new` 探测，**残留时第二次必失败** → 目录被判不可写 → 配置悄悄存到 `%APPDATA%`。实测已复现 | `store.rs:218-230` | 小 |
| P1-3 | **原子写刷盘无效**。`store.rs:179` 用 `fs::File::open`（**只读**句柄）调 `sync_all()` → Windows 返回 **os error 5 (ERROR_ACCESS_DENIED)**，**刷盘根本没发生**。实测已复现（只读句柄 Err / 可写句柄 Ok）。rename 的原子性成立，但"防断电"那半是失效的 | `store.rs:179-181` | 小 |
| P1-4 | **导入配置零校验**。`settings.rs:381+` `do_import` 直接反序列化就写盘，导入 `ips:["999.999.999.999"]` 要到现场应用时才炸。复用 `ui_main.rs:1380-1400` 已有的校验逻辑 | `settings.rs:381+` | 小 |
| P1-5 | **备份名只到分钟**。`ui_main.rs:358-361` 用 `now_full()` = `yyyy-MM-dd HH:mm`，同分钟内两次导入互相覆盖。C# 版 `AppCore.cs:152` 是 `yyyyMMdd-HHmmss`（秒） | `ui_main.rs:358` | 小 |
| P1-6 | **（已排除，勿改）** 关于 netsh 参数是否需要引号，见下方专项裁决 | — | — |
| P1-7 | **`static mut UI` 的别名 UB**。`ui_main.rs:100-109` 的 `ui()` 从裸指针解引用出 `&'static mut MainUi`，编译器无法发现两个 `&mut` 并存。**代码里已有实例**：`ui_main.rs:1284` 与 `1287` 各取一次 `&mut MainUi`，而 1284 的那个在 1292 还在用。作者在 `settings.rs:351` 已知 `static_mut_refs` 风险，但这条最热路径（113 个调用点）未规避 | `ui_main.rs:100` | 中 |
| P1-8 | **版本号硬编码 7 处**：`Cargo.toml:3`、`app.manifest:3`、`ui_main.rs:130`、`tray.rs:62/223/285/411`、`about.rs:15` + dist 目录名 + 使用说明。改用 `env!("CARGO_PKG_VERSION")` + `build.rs` 生成 manifest | 7 处 | 小 |
| P1-9 | **`opt-level = "z"` 不合适，建议改 `"s"`**。exe 753KB 的大头是 CRT 和导入表而非 Rust 代码；真正的省体积杠杆（`panic=abort`/`strip`/`lto`）已经用尽。"z" 关闭内联会伤到 `netinfo::get_nics()`（每 8 秒一次）、`tools::parse_ipv4`（IPScan 每地址多次）等热点。**实测**：`z`→`s` 仅 +79KB(+10.5%)，`z`→`3` 则 +270KB(+36%)。既然 `panic=unwind` 本就要 +68~89KB，两项合计约 +150KB（753KB→约 900KB），绿色版完全可接受 | `Cargo.toml:40` | 小 |
| P1-10 | **性能两处真债**：`netinfo.rs:177` 的 `out.iter().any()` 是 O(n²)；`cams.rs:368` 的 `tag()` 每查一个标签就把整个 XML 小写化复制一遍（每设备约 10 次） | 同左 | 小 |
| P1-11 | **ping 双实现统一**。`netinfo.rs:545 ping()` 走 ping.exe 子进程（`ui_main.rs:1596/1610` 调用），`netinfo.rs:572 icmp_ping()` 是原生 API（`multiping.rs:321` 调用）。统一到 `icmp_ping` 可去掉子进程 | `netinfo.rs:545` | 小 |
| P1-12 | **`settings.rs:379` `log_any` 是空函数** `unsafe fn log_any(_s: &str) {}` | `settings.rs:379` | 小 |
| P1-12b | **损坏提示指向不存在的文件**。弹窗文案说"再从 **.bak** 备份或导入恢复"，但实际生成的是 `profiles.json.corrupt-<时间戳>`（`store.rs:143` `with_extension`）→ **用户按提示去找 .bak 根本找不到**。文案改为实际文件名，或同时生成一个 `.bak` 别名 | `store.rs:155` | 小 |
| P1-12c | **DNS 校验与执行语义不一致**。校验层（`ui_main.rs:1392-1398`）把 `dns1`/`dns2` 按 `;`/`；` 拆分后**逐段**验合法性；执行层（`netinfo.rs:461`）却把 `p.dns1` **原样整串**传给 netsh（不拆），`dns2` 只取**第一段**。结果：用户填 `8.8.8.8;8.8.4.4` 在 DNS1 里，校验通过但 netsh 收到的是带分号的非法参数 → **校验形同虚设**。修法：执行层与校验层共用同一个拆分函数 | `netinfo.rs:461` | 小 |
| P1-12d | **`mask_to_bits` 无法区分 `/0` 与非法掩码**。`tools.rs:30` 对 `"0"` 返回 0，而"非法"也返回 0 → `ui_main.rs:1386` 的 `mask_to_bits(&p.mask) == 0` 判定会**误拒合法的 /0 掩码**（虽然 /0 场景罕见，但 /1~/32 都会被 `leading_ones` 正确处理，问题只在 /0）。建议改用 `Option<u32>` 返回 | `tools.rs:30` | 小 |
| P1-13 | **CSV 导入导出是死代码**。`settings.rs:497/588` 带 `#[allow(dead_code)]`，而按钮 IDC_IMPORT/IDC_EXPORT 实际走 `do_import`/`do_export`（JSON 格式）。要么接上按钮，要么删掉模块 | `settings.rs:497/588` | 小 |
| P1-14 | **C# 与 Rust 互斥体名不同**（`NetProfiles_SingleInstance_2026` vs `NetProfiles_Rust_DevMutex`）→ 两版可同时运行。自启任务名两版**一致**（都是 `NetProfiles_AutoStart`）→ Rust 版会直接覆盖 C# 遗留任务，不会双开 | `main.rs:134` | 小 |
| P1-15 | **调试参数收进 `#[cfg(feature = "dev")]`**。`main.rs:63-301` 十几个分支都在管理员权限下运行（`/autostart=off` 能删自启任务、`/shotwindow=` 能写 BMP），且都在单实例检查**之前**执行，常驻实例运行时也能被触发并并发写同一 txt | `main.rs:63-301` | 中 |
| P1-16 | **`devctl.rs` 之外补 `EW_*` 错误码映射**（现有模式在 `devctl.rs:122-125`） | `devctl.rs` | 小 |

---

## 四、netsh 是否该换成 Win32 API：裁决结论

两位成员给出相反结论，主理人独立查证后裁决：**v1.3 不做改造**。

**事实**：windows-sys 0.59 **确实**导出 `SetIpForwardEntry2`(IpHelper/mod.rs:264)、`SetInterfaceDnsSettings`(:260)、`CreateIpForwardEntry2`(:37)、`DeleteIpForwardEntry2`(:54)，`Cargo.toml:23` 已启用对应 feature → **零新增依赖**。所以"Windows 没有公开改 IP API"的说法不成立。

**但仍然不做，理由是语义层面的**（主理人查证 `MIB_IPFORWARD_ROW2` 字段构成 :1816-1832）：

1. 它是**路由表项**结构——`DestinationPrefix` + `NextHop` + `Metric` + 生命周期，**没有"接口地址"概念，也没有 DHCP 属性**。配接口 IP 本质是"创建一条目的前缀=该IP、下一跳=网关的路由项"，属绕一层实现。
2. 默认网关要写 `0.0.0.0/0` 的项，与接口地址项语义不同 → 需同时管理两类项。
3. 掩码经 `IP_ADDRESS_PREFIX.PrefixLength` 表达，**接口地址掩码与路由前缀在多 IP 场景不等价**（且当前 `Profile` 只有单个 `mask` 字段）。
4. **DHCP 切换没有 API 等价物**（`netsh interface ip set address ... dhcp`），netsh 不可能彻底退场。改造只覆盖静态 IP + DNS 一半。

**结论**：在"无 Git、无 CI、无回归测试"的项目里替换**已在生产使用**的主链路，而收益只覆盖一半场景、语义尚未实机验证——风险不划算。**先把超时/部分成功语义/回滚三件 P0 做掉，那些改动是把退化补回去，风险低、收益立竿见影。**

### 4.1 补充：架构师收口时的**自我修正**（重要）

架构师在收口时主动撤回了原 §4.5 的方案，理由是**我指出的 API 选型问题成立**：

> 原方案把 `SetIpForwardEntry2` 当作"设置接口 IP"的 API 是**错的** —— 它的语义是**路由表项**（DestinationPrefix + NextHop + Metric + 生命周期），不是接口地址。
> 正确 API 是 **`CreateUnicastIpAddressEntry` / `DeleteUnicastIpAddressEntry`**（`MIB_UNICASTIPADDRESS_ROW`），它才直接表达"给某接口加一个 IP 前缀"。

他进一步自查发现 `MIB_UNICASTIPADDRESS_ROW` 也缺 DHCP 属性 → **DHCP 分支确实无 API 可替**（只有 `SetInterfaceDnsSettings` 能设 DNS）。

**同时他实测纠正了一条我原先的估算偏差**：

| 改动 | 实测体积影响 |
|---|---|
| `opt-level` `z` → `3` | **+270 KB（+36%）** —— 不是我原先估的 "<50KB" |
| `opt-level` `z` → `s` | +79 KB（+10.5%） |
| `panic` `abort` → `unwind` | +68~89 KB（因 unwinding 表） |

**这修正了我报告中 P1-9 的建议**：既然 `z`→`s` 只要 +79KB，而 `panic=unwind` 本来就要 +68~89KB，两项一起做总增量约 +150KB（753KB → 约 900KB），对绿色版完全可接受。**建议直接改 `opt-level = "s"` + `panic = "unwind"`，一次到位。**

**未来重新评估的触发条件**（满足任一）：
- 现场出现 netsh 不可用、或静态 IP 应用反复失败的实证案例；
- 需要实现"应用后自动验证"且必须拿到精确错误码；
- Windows 某版本上 netsh 输出编码问题无法绕过。

### 专项裁决：netsh 参数是否需要加引号 —— **双方前提都有误，结论是不用改**

这是本次评审中两位成员给出**相反结论**的问题（架构师认为 `netinfo.rs:422` 无引号是 P0 缺陷；数据工程师认为必须加引号），主理人用**生产代码完全相同的调用方式**（Rust `Command::args` 传 argv 数组 + `creation_flags(CREATE_NO_WINDOW)`）做了实测。

**决定性测试**（本机真实存在的网卡，含空格的「蓝牙网络连接」）：

```
name=以太网        | A无字面引号: ok=true bytes=209 | B带字面引号: ok=true bytes=209
name=WLAN           | A无字面引号: ok=true bytes=337 | B带字面引号: ok=true bytes=337
name=Tailscale      | A无字面引号: ok=true bytes=252 | B带字面引号: ok=true bytes=252
name=蓝牙网络连接    | A无字面引号: ok=true bytes=124 | B带字面引号: ok=true bytes=124
```
A 形态输出（netsh 正确解析出完整网卡名）：
```
接口 "蓝牙网络连接" 的配置
    DHCP 已启用:   是
```

**结论：两种形态都正确，`netinfo.rs:422` 与 `netinfo.rs:534` 都不需要改。**

**为什么双方都判断错了**：此前所有"失败"样本用的是**本机并不存在的网卡名**（如「以太网 2」「以太网 99」——实测确认本机真实连接名只有 以太网 / WLAN / Tailscale / 蓝牙网络连接）。netsh 收到不存在的名字时报的是「文件名、目录名或卷标语法不正确。」或「此命令提供的语法不正确」，这**看起来像语法错误，实际是"找不到该网卡"**——两种不同的错误消息被误读成同一个"引号问题"。

**方法论教训**：验证 netsh 参数时必须用**本机真实存在**的网卡名做对照，否则会把"名字不存在"误判成"参数格式错"。本报告已用此方法重测全部 netsh 相关结论。

---

## 五、数据层评审结论

### 5.1 正面结论：C# ↔ Rust 双向互导**已实测跑通**（这是重要的安心结论）

数据工程师把 C# 版的 `MiniJson.cs` 移植到 Rust 做了一个往返测试程序，**实测双向互导全部通过**：

| 场景 | 结果 |
|---|---|
| Rust 写 → C# 读 | ✅ profiles / groupOrder / settings（含 hiddenNics）全部正确解析 |
| C# 写 → Rust 读 | ✅ 正常 |
| C# 写带 `"ips": null` → Rust 读 | ✅ `deser_null` 正确回退为空数组 |
| Rust 读 C# 版 UTF-8 BOM 文件 | ✅ BOM 正确剥离 |
| C# 保留的 `menuStatus` 等废弃键 | ✅ Rust 侧透传正常 |

**这消除了"迁移到 Rust 会丢配置"的最大顾虑**。互导契约是成立的。

### 5.2 做得好的部分（保留）：字段 camelCase 与 C# 完全一致、`deser_null` 容忍 C# 遗留 null、损坏改名留证 + 弹窗、原子 rename、`groupOrder` 排序契约、`BOOL_KEYS` 常量数组驱动 23 个布尔项。

**问题**：

| # | 问题 | 证据 | 影响 |
|---|---|---|---|
| D1 | `deser_null` 只处理 `null`，不处理**类型不符**。`"ips": "192.168.1.1"`（字符串而非数组）→ 整份反序列化失败 → 触发"损坏→改名"流程 → 用户配置被重命名后下次保存即**清空** | `store.rs:11-17` | **数据丢失** |
| D2 | `version` 字段被读取但**从未用于迁移判断** | `store.rs:83`（全项目仅此一处） | 无 schema 演进能力 |
| D3 | `settings` 节的 `ContentCfg::load` 用大 `match *k` 分配，新加键容易漏改，漏改则**静默失效无任何提示** | `store.rs:343-377` | 静默配置丢失 |
| D4 | 原子写刷盘无效（见 P1-3） | `store.rs:179` | 断电可能留半截 JSON |
| D5 | 探针残留导致静默改址（见 P1-2） | `store.rs:218-230` | 配置"消失" |
| D6 | 正常保存**不留历史版本**，只有损坏时才留证。用户被覆盖后无法回滚 | `store.rs:170` | 误操作不可逆 |
| D7 | `groupOrder` 在 C# 侧被忽略 → C# 保存会丢掉它 → 切回 Rust 版分组顺序丢失 | `store.rs:96` | 迁移期体验倒退 |
| D8 | `menuStatus` 已下线但保留透传位（正确做法），但需要在文档里写明，否则后来者会误删 | `store.rs:309-312` | 文档债 |

---

## 六、分发与可靠性评审结论

### 6.1 杀软误报（用户每台机器都要手工加信任 = 最大摩擦）

**现状**：无数字签名 + `requireAdministrator` + 会改网卡设置 + 会 spawn netsh/ping/arp 子进程。这个组合在火绒/360/Defender 上命中启发式是必然的，`使用说明.txt` 里已经写了"请添加信任"——**等于把成本推给了每一个使用者**。

**分层方案**：

| 层级 | 成本 | 效果 | 建议 |
|---|---|---|---|
| 工程降误报（补 VersionInfo、去掉不必要子进程、完整 exe 元数据） | 1 人日 | 减少但不能根治 | **建议做** |
| 自签名证书 + 导入信任 | 半天 | 本机有效，他人无效 | 可选 |
| 内部 CA 签名 + 分发根证书 | 2~3 人日 | 团队内无提示弹窗 | **建议做**（用户是运维，可推给同事） |
| EV 代码签名 | 3000+/年 | 完全免提示 | 不建议（单人内部工具不值） |

**已核实**：`app.rc` 只有 `1 ICON "app.ico"` 和 `1 24 "app.manifest"`，**没有 VERSIONINFO 资源块** → exe 属性面板看不到版本号，这对"发给同事时对方确认版本"是直接摩擦。

### 6.2 UAC 提权策略

**关键判断**：**"查看网卡信息 / 掩码计算 / 多 Ping / 端口扫描 / 摄像头发现"这些只读功能根本不需要管理员权限**，只有"改 IP / 启停网卡"需要。当前整个 exe 全程提权 → **每次启动都有 UAC 弹窗**，包括用户只是想用掩码计算器算个数的时候。

**方案**：主程序以普通权限运行，仅在执行改配置时用 `ShellExecuteW` 带 `runas` 提权重启一个子进程执行。中等工作量，收益明确（消除绝大多数场景下的 UAC 弹窗）。

### 6.3 开机自启（schtasks）

**已核实**：任务名 `NetProfiles_AutoStart`（`netinfo.rs:782`），**与 C# 版一致** → Rust 版会直接覆盖 C# 遗留任务，不会双开，这点是好的。

**问题**：`main.rs:171` spawn 的自检线程调 schtasks，**在受限环境里会被安全策略拦掉**（作者自己在 `main.rs:156-157` 注释里写了）。拦截时如何表现需要确认——如果静默失败，用户看到的现象是"exe 移动过但开机自启没恢复"，且没有任何提示。

### 6.4 最小可行 CI（单人开发者够用）

```yaml
# .github/workflows/ci.yml
jobs:
  test:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
      - run: cargo fmt --check
      - run: cargo clippy -- -D warnings
      - run: cargo test          # Windows 上需 NP_SKIP_MANIFEST=1
        env:
          NP_SKIP_MANIFEST: "1"
```

**坑（必须写进文档）**：项目 `app.manifest` 带 `requireAdministrator`，cargo test 生成的测试 exe 会因 **os error 740**（需要提权）在非提权 shell 里无法启动。`build.rs` 已提供 `NP_SKIP_MANIFEST=1` 跳过清单——**CI 里必须设这个环境变量**，否则测试直接跑不起来。

**本地实测**：`NP_SKIP_MANIFEST=1 cargo test` → **16 个测试全部通过**；`cargo build --release` 也通过，4 个 warning（2 个 `static_mut_refs` 在 `ui_main.rs:518/519`）。

**注意本机 cargo 路径**：`cargo`/`cargo fmt`/`cargo clippy` 必须把 `/d/Rust/rustup/toolchains/stable-x86_64-pc-windows-gnu/bin` 加进 PATH，否则报 `no such command`（rustup shim 目录 `/d/Rust/cargo/bin` 里只有 `rustup.exe` 和 `rust-analyzer.exe`，**没有 cargo.exe**）。实测 `cargo fmt --check` 有 **287 处**格式差异（不是 QA 说的 40 处）。

---

## 七、测试策略

**现状**：16 个单元测试，只覆盖 `csvio`(3) / `ipscan`(5) / `tools`(4) / `udpprobe`(4) 四个纯函数模块。**`netinfo`、`store`、`ui_main`、`settings`、全部 Win32 层零测试**。

**纯 Win32 下的务实分层**（不引入 Selenium/Playwright 之类不适用方案）：

| 层 | 放什么 | 工具 | 投入产出比 |
|---|---|---|---|
| L1 单元测试 | 纯逻辑：IP/掩码运算、CSV 解析、端口串展开、网段边界、netsh 参数拼装 | `cargo test` | **最高，立刻可做** |
| L2 黑盒 CLI 回归 | 用已有的调试参数做接口，断言输出 txt | `cargo test` + `assert_cmd` 或 PowerShell | **高**，接口已存在 |
| L3 纯逻辑与 Win32 分离 | 把"渲染逻辑"从"Win32 调用"里剥出来测前者 | 重构后 | 中 |
| L4 截图基线 | `/shotwindow=` 截图比对，**需容忍字体抗锯齿差异**（否则必 flaky） | 图像 diff + 容差 | 中，且易 flaky |
| L5 人工验收 | 改 IP 全流程、UAC、断网恢复 | 清单 | 必须保留 |

**L2 的现成接口**（项目已自带，不用新写）：`/list` `/nicdump` `/menudump` `/nicdetail` `/dragtest=` `/autostart=status`。

### 7.1 【方法论核心】NetshRunner trait：把 netsh 从"不可测"变成"可测"

**这是本次评审最有实操价值的一条方法论**，三位成员（架构师 / 运维 / 产品）从不同角度独立撞上了同一个需求，说明它确实是瓶颈。

**问题**：改 IP 的核心逻辑全在 `apply_profile` 里，内部直接调 `run_netsh` → 进程调用 → 无法在测试里断言"到底发了什么命令"。

**解法**（不改一行业务逻辑）：

```rust
// 1) 抽出 trait
pub trait NetshRunner {
    fn run(&self, args: &[&str]) -> (bool, String);
}
// 2) 生产实现：现有的 run_netsh
pub struct RealNetsh;
impl NetshRunner for RealNetsh {
    fn run(&self, args: &[&str]) -> (bool, String) { run_netsh(args) }
}
// 3) 测试实现：记录调用 + 回放预设响应（零进程、零权限）
pub struct RecordingNetsh { pub calls: Vec<Vec<String>>, pub responses: Vec<(bool, String)> }
impl NetshRunner for RecordingNetsh {
    fn run(&self, args: &[&str]) -> (bool, String) {
        self.calls.push(args.iter().map(|s| s.to_string()).collect());
        // 按预设脚本回放
    }
}
// 4) apply_profile 接受 &dyn NetshRunner
pub fn apply_profile_with(r: &dyn NetshRunner, adapter: &str, p: &Profile) -> Result<ApplyOutcome, String>
```

**收益**：
- 「发了哪些命令」「顺序对不对」「DNS2 有没有下发」「失败时回滚了没有」**全部变成可断言的单元测试**
- **不需要真实网卡、不需要管理员权限** → 能进 CI
- P0-3 的三态语义、P0-3b 的回滚逻辑**第一次变得可回归测试** —— 这直接解决"改 IP 没有测试保护"的核心痛点
- 工作量很小（0.5~1 人日），是 P0-3 的**前置条件**，建议与 P0-3 一起做

### 7.2 黄金样本回归：当前输出没有基线，任何改动都看不出差异

**现状**：所有 dump 都在**实时生成**（`netinfo.rs` 每次都调 GAA + 枚举注册表），且**从未与任何基线比对过**。所以 CI 里"跑一遍不报错"只能证明"没崩"，**证明不了"行为没变"**。

**方案**：把输出拆成**确定部分**与**易变部分**：

| 部分 | 内容 | 能否做基线 |
|---|---|---|
| 确定 | 网卡名排序、`masks` 与 `ips` 的**配对关系**、DHCP/静态标记、菜单项顺序与文案、拖拽数据操作结果、掩码计算输出、CSV 往返 | ✅ **可做基线** |
| 易变 | IP 地址、MAC、网关、路由、接口索引 | ❌ 用正则/占位符替换 |

**做法**：
1. dump 输出增加一个 `--json` 形态，或把易变字段统一替换为 `<IP>` `<MAC>` 占位符
2. 黄金样本存 `tests/golden/*.txt`
3. CI 里跑一遍比对，**diff 非空即失败**

**收益**：一次性把回归测试的边际成本从"写一个测试"降到"加一个样本文件"——这是单人维护项目最需要的杠杆。**前提是先做 NetshRunner trait**（7.1）。

### 7.3 改 IP 关键路径验收用例（节选 6 条核心）

| 编号 | 前置条件 | 步骤 | 预期 | 验证方式 |
|---|---|---|---|---|
| T-01 | 网卡接在目标网段 | 应用静态 IP 配置 | IP/掩码/网关/DNS 全部生效 | 手工 + `ipconfig` |
| T-02 | 同上 | 应用另一条不同 IP 的配置 | **旧 IP 不残留**（现版本有残留，见 P0-4） | 手工 + `ipconfig` |
| T-03 | 网卡名含空格（如"以太网 2"） | 应用配置 | netsh 不报语法错误 | 自动（现版本 534 行有 bug） |
| T-04 | 目标 IP 已被其他设备占用 | 应用配置 | **应用前给出冲突提示**（现无此功能） | 手工 |
| T-05 | DNS2 配了但第二个 DNS 不可达 | 应用配置 | **明确提示"IP 已生效，DNS2 未生效"**（现版本静默丢弃） | 自动 |
| T-06 | 模拟 netsh 挂起 | 应用配置 | 10s 内超时并提示，**界面不冻结**（现版本永久卡死） | 人工故障注入 |

**缺陷分级**（按运维场景定，不是按代码定）：

| 级 | 定义 | 本工具实例 | 时效 |
|---|---|---|---|
| P0 | 导致用户失联或配置永久丢失 | 改 IP 中途失败无回滚；netsh 挂起卡死进程 | 立即 |
| P1 | 核心功能错误但可自行恢复 | DNS2 静默失败；旧 IP 残留 | 本周 |
| P2 | 边缘场景错误 | 多 IP 追加部分失败；备份名同分钟覆盖 | 本月 |
| P3 | 体验问题 | 掩码计算器边界显示 | 随版本 |

---

## 八、功能优先级建议

### 8.1 减法先做（成本最低、收益最直接）

- **CSV 导入导出是死代码**（`settings.rs:497/588`）→ 要么接上按钮，要么删掉
- **重叠工具**：多 Ping 与 ARP 现场找 IP 边界模糊；端口扫描与摄像头发现边界模糊 → 建议**合并入口**（主界面一个"发现设备"入口，内部按类型分流），而不是砍功能
- **托盘菜单 23 个开关太细碎**（`store.rs:331-340`），普通用户不会用 → 收成"基础/高级"两档

### 8.2 功能候选（按 ROI 排序）

| 排名 | 功能 | 解决什么现场问题 | 成本 |
|---|---|---|---|
| **1** | **配置绑定网卡 GUID**（P1-1） | 网卡改名/换槽后配置失效——使用说明里专门写了 FAQ 教用户手工重选，说明这摩擦高频且真实 | **小**（GUID 已在手边） |
| **2** | **应用前 IP 冲突检测** | 改到一个已被占用的 IP → 现场设备连不上，且难排查 | 小（`do_probe` 已有雏形 `ui_main.rs:1603`） |
| **3** | **应用后自动验证** | 改完不知道通没通 → 一次给出"配置生效/未生效"结论，闭合现场工作流 | 中 |
| **4** | **应用失败自动回滚 + 明确三态提示** | 见 P0-3，直接消除"改坏了自己不知道" | 中 |
| **5** | **按需提权**（只读功能不提权） | 消除每次启动的 UAC 弹窗 | 中 |
| **6** | **配置自动备份轮转**（保留最近 5 版） | 误覆盖后能回滚 | 小 |
| **7** | **操作日志/审计**（谁在何时把哪台设备改成什么 IP） | 改坏了要复盘；交接时有用 | 中 |
| **8** | **设备台账**（IP/厂商/端口/用途） | 现场设备多时反复翻配置 | 中 |
| 9 | 定时切配置 | 上班切公司网、下班切家里 | 中 |
| 10 | 配置文件加密 | 配置含客户内网信息 | 中 |
| **不建议** | 多机配置同步 / 批量下发 | 需要服务端，单人维护项目，ROI 低 | 大 |

### 8.3 版本路线

**v1.3（工程基建 + 补退化）**——不追新功能，先把地基补上
1. **Git 仓库** + `.gitignore` + 推远端 + tag v1.2.0（1 小时）
2. **读失败保护**（P0-9）：读失败改名留证 + 弹窗 + **禁用保存**（防配置被空覆盖）
3. **netsh 超时** + 改 IP 流程移出 UI 线程（P0-2）
4. **部分成功三态提示** + **失败自动回滚**（P0-3）——**同时抽出 `NetshRunner` trait**（7.1，约 0.5~1 人日），这是让 P0-3 首次可被回归测试保护的**前置条件**，务必与 P0-3 一起做
5. **补回"先清残留 IP"**（P0-4，与 C# 版对齐）
6. **原子写修复**（P0-3b）：可写句柄 `sync_all` + **校验式恢复** + tmp 名带 PID
7. **输出解码修复**（P0-5）、`devctl` 3010（P0-8）、探针残留（P1-2）、备份名秒精度（P1-5）
8. **Job Object 杀进程树**（P0-7b）
9. **最小 CI**（fmt/clippy/test）+ 287 处 fmt 格式化 + `opt-level="s"` + `panic="unwind"` + 工作线程 `catch_unwind`
10. **补 VersionInfo** + windres 缺失时 build 失败（P0-7）
11. **devtools 分层**（QA 方案）：`src/devtools.rs` 全部调试参数收进 `#[cfg(feature = "dev")]`，正式包用 `--no-default-features` 构建；产物分 `netprofiles-full.exe`（含 devtools）/ `netprofiles-lite.exe`（不含）两个 zip，且**只有 lite 进 dist**，避免"调试参数能删自启任务"这类攻击面随包扩散

**v1.4（闭环与信任）**
1. 应用前 IP 冲突检测
2. 应用后自动验证
3. 配置绑定网卡 GUID（**放 sidecar 文件**，不动 profiles.json 结构）
4. 按需提权（只读功能不提权）
5. 内部 CA 签名（团队内免提示）
6. 配置备份轮转（保留最近 5 版）

**v1.5（现场效率）**
1. 操作日志/审计
2. 设备台账
3. 工具入口合并
4. 定时切配置

**为什么基建排在 v1.3**：这个项目只有一个开发者，回归风险比功能缺失更致命——用户是运维，一旦工具失灵就等于现场没有工具。基建投入约 8 人日，但保护的是后续所有版本。

---

## 九、决策与权衡（被否决的方案及原因）

| 决策 | 被否决方案 | 原因 |
|---|---|---|
| 保持裸 Win32，不换 GUI 框架 | tauri / egui / slint | 引入 WebView2 或额外运行时，破坏"单 exe 零依赖 753KB 常驻托盘"的核心产品形态；现有 9 个窗口全是标准 Win32 控件，重写等于推倒 |
| v1.3 不改 netsh → API | 直接换 `SetIpForwardEntry2` | 该结构是路由表项无语义匹配、DHCP 分支仍需 netsh、无法彻底退场；在无 Git 无 CI 的项目里替换生产主链路风险大于收益 |
| 保持 `windows-sys` 直调 | 引入 `winapi`/`native-windows-gui` 等封装库 | 现有封装已足够，且这些库会增加依赖体积，与"零依赖"目标冲突 |
| 保持单文件 JSON 存储 | 引入 SQLite | 单用户工具，SQLite 的收益（并发、事务、查询）用不上，但会引入 C 依赖和体积膨胀 |
| 不做联网上报崩溃 | 上报自建 HTTP 端点 | 工具已承诺"不联网、不上传任何数据"，违约成本高于收益；用本地"上次异常退出"标记替代 |
| C# 老版本归档而非删除 | 直接删 `老版本/` | 13 个 .cs 是行为兼容性的对照基准（字段命名约定、互导格式的来源），应保留但移出主仓库路径 |

---

## 十、风险清单

| 风险 | 概率 | 影响 | 应对 |
|---|---|---|---|
| 改 IP 中途失败，用户失联 | 中 | **严重**（远程运维时） | P0-3 回滚 + 三态提示；P0-2 超时 |
| netsh 挂起导致进程卡死 | 中 | 严重（用户只能重启机器） | P0-2 超时 + 移出 UI 线程 |
| 源码丢失（磁盘故障/误删） | 低 | **致命**（项目不可恢复） | P0-1 Git + 远端备份 |
| 配置文件损坏或被静默改址 | 低 | 严重（配置"消失"） | P1-2 探针、P1-3 刷盘、P1-5 备份轮转 |
| 杀软误报导致同事装不上 | **高** | 中（每台机器都要手工处理） | 6.1 分层签名；工程降误报优先 |
| 改动引入回归且无测试保护 | **高** | 中 | v1.3 先建 CI 与 L1/L2 测试 |
| 架构师提议的 `GWLP_USERDATA` 重构引入新 bug | 中 | 中 | 增量迁移，每窗口独立提交，不与 P0 混在一个批次 |
| 性能优化（`opt-level` 改动）带来意外回归 | 低 | 低 | A/B 实测，只改一行且可秒回滚 |

---

## 十一、待确认事项

1. **现场是否真的出现过"改 IP 改到一半失败"**——决定 P0-3 回滚的紧迫度。建议向实际使用者确认。
2. **netsh 在具体 Windows 版本与区域设置下重定向到管道时输出什么编码**（OEM / ANSI / UTF-16LE）。P0-5 的修复对任何编码都正确，但"到底输出什么"需在真机抓一次 `netsh ... > out.bin` 才能定论。
3. **`MIB_IPFORWARD_ROW2` 配多 IP 的确切流程**（`CreateIpForwardEntry2`/`DeleteIpForwardEntry2` 如何组合、掩码如何表达）。已确认 API 存在，但语义需实机验证——这是 netsh 改造候选方案的前置条件。
4. **C# 版 `NetProfiles.ps1`（45KB）是否包含 Rust 版没有的安装/自启逻辑**——本次评审唯一未能覆盖的完整性风险点。
5. **`_dev/`、`_shot/`、`deliverables/`、`result.txt`、`NetProfiles_list.txt` 的归属**——建 `.gitignore` 时需确认哪些要保留。
6. **schtasks 在受限环境被拦截时的实际表现**——静默失败还是有提示？需要实测。

---

## 附：评审方法说明

本次评审由全栈架构交付专家团 5 个专业角色并行完成（系统架构 / 数据建模 / 部署运维 / 测试验收 / 场景产品），主理人负责需求确认、冲突裁决与最终汇编。

**所有关键结论均经主理人实测复核**（写最小复现程序，用与生产代码完全相同的调用方式执行），其中**四条推翻了成员原始判断**：

| 成员论断 | 实测结论 |
|---|---|
| 「netsh 参数因缺引号被空格拆开」（架构师 + 数据工程师） | **前提错误**——测试用的是本机**不存在**的网卡名，netsh 报的是"找不到网卡"而非语法错。用真实存在的「蓝牙网络连接」复测，**两种形态都正确**，`netinfo.rs:422` 与 `:534` 都不需要改 |
| 「UTF-16LE 带 BOM 能通过 UTF-8 校验」（QA） | **不成立**——带 BOM 反而会被拒绝（走 GBK 兜底 → 乱码）；准确形态是**无 BOM 的 ASCII 型 UTF-16LE** 通过校验并产出带 NUL 垃圾 |
| 「原子写质量很高、刷盘防断电」（运维工程师初版） | **实测证明刷盘从未发生**——只读句柄 `sync_all` 返回 os error 5 |
| 「opt-level 改 2/3 只增 <50KB」（架构师估算） | **实测 `z`→`3` 是 +270KB(+36%)**，`z`→`s` 是 +79KB(+10.5%)。已据此修正建议为 `"s"` |

**另外两条被撤回或降级的结论**：
- 运维工程师**主动撤回**"假配置比空列表更危险"的兜底逻辑——评估后认为双弹窗优于静默清空，维持现状。
- 架构师**主动撤回**原 §4.5 的 netsh→API 方案——承认 `SetIpForwardEntry2` 是路由表项 API、选型错误，正确 API 应为 `CreateUnicastIpAddressEntry`。

**一处重要的正面结论**：数据工程师把 C# 版 `MiniJson.cs` 移植到 Rust 做了往返测试，**实测 C# ↔ Rust 双向互导全部通过**（含 `null` 字段、BOM、废弃键透传）——"迁移到 Rust 会丢配置"的最大顾虑被排除。

**一条最重要的组合发现**：「强杀 → 孤儿 tmp → 恢复逻辑不校验 → 反复进损坏链」——`sync_all` 刷盘无效、恢复逻辑不校验、tmp 名固定三者叠加，会形成"每次启动都进损坏链"的触发器。**必须校验式恢复先于恢复存在**。
