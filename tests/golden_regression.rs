//! 黄金样本回归（L2 黑盒 CLI 层）
//!
//! 背景：项目自带的调试参数（`/menudump` `/dragtest=`）一直只是"人工看一眼"，
//! 从来没有跟任何基线比对过 —— CI 里"跑一遍不报错"只能证明**没崩**，
//! 证明不了**行为没变**。这个文件把那些输出变成可回归的基线。
//!
//! ## 确定部分 vs 易变部分
//!
//! | 部分 | 内容 | 能否做基线 |
//! |---|---|---|
//! | 确定 | 菜单项顺序与文案、配置分组顺序、拖拽后的顺序、拖拽结果 | ✅ 本文件做的 |
//! | 易变 | **● 激活标记**（取决于本机真实网卡）、IP/MAC/网关/路由/接口索引 | ❌ 归一化掉 |
//!
//! 归一化规则：把 `●` 换成空格 —— 激活与否取决于本机网卡状态，
//! 不是被测代码的行为；抹掉它之后，菜单输出在**任何机器上都完全一致**。
//!
//! ## ⚠ 隔离工作目录（硬性要求）
//!
//! `/dragtest=` 会真的调用 `store.save()` **改写 profiles.json**。
//! 如果在真实工作目录里跑，就会破坏用户（或开发机）的配置。
//! 所以每个用例都在**独立临时目录**里跑：
//!   1. 新建临时目录；
//!   2. 把 exe **复制**进去（`current_exe().parent()` 变了 →
//!      `exe_dir_file()` 写出来的 menu_dump.txt 落在临时目录；
//!      `Store::resolve_data_file()` 也解析到临时目录的 profiles.json）；
//!   3. 把夹具 profiles.json 复制进去；
//!   4. 以临时目录为工作目录运行 exe，用完删掉整个目录。
//!
//! ## 更新基线
//!
//! 输出变了但**行为是对的**时，重新生成基线：
//!
//! ```text
//! NP_GOLDEN_UPDATE=1 cargo test --test golden_regression
//! ```
//!
//! 然后把 `tests/golden/*.expected.txt` 的改动一起提交，
//! 在提交信息里写清楚"为什么输出该变"。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 夹具与基线所在目录
const GOLDEN_DIR: &str = "tests/golden";
/// 夹具 profiles.json
const FIXTURE: &str = "profiles.fixture.json";

/// 隔离沙箱：临时目录 + exe + 夹具
struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    /// 建一个全新的隔离目录，把 exe 与夹具放进去
    fn new(tag: &str) -> Sandbox {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "np-golden-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("建临时目录失败");

        // exe 必须**复制**进去：current_exe().parent() 决定 dump 文件落在哪、
        // Store::resolve_data_file() 决定 profiles.json 在哪。
        let src_exe = Path::new(env!("CARGO_BIN_EXE_NetProfiles"));
        let dst_exe = dir.join("NetProfiles.exe");
        fs::copy(src_exe, &dst_exe).expect("复制 exe 到临时目录失败");

        // 夹具
        let src_fix = Path::new(env!("CARGO_MANIFEST_DIR")).join(GOLDEN_DIR).join(FIXTURE);
        fs::copy(&src_fix, dir.join("profiles.json")).expect("复制夹具 profiles.json 失败");

        Sandbox { dir }
    }

    /// 以本沙箱为工作目录跑 exe（带超时看门狗，防模态框把测试挂死）
    fn run(&self, args: &[&str]) -> String {
        let exe = self.dir.join("NetProfiles.exe");
        let mut child = Command::new(&exe)
            .args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 exe 失败");

        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => {
                    if Instant::now() > deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        panic!("exe 执行超时（60s），参数 {:?}；多半是弹了模态框", args);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("等待子进程失败: {}", e),
            }
        };
        if !status.success() {
            panic!("exe 退出码 {:?}，参数 {:?}", status.code(), args);
        }
        String::new()
    }

    /// 读沙箱里 exe 产出的文件
    fn read_out(&self, name: &str) -> String {
        let p = self.dir.join(name);
        let mut s = String::new();
        fs::File::open(&p)
            .unwrap_or_else(|e| panic!("读取 {} 失败: {}", p.display(), e))
            .read_to_string(&mut s)
            .expect("读输出文件失败");
        s
    }

    /// 沙箱里的 profiles.json（验证 /dragtest= 真的改写了它）
    fn profiles_json(&self) -> String {
        let p = self.dir.join("profiles.json");
        fs::read_to_string(&p).expect("读沙箱 profiles.json 失败")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // 用完即删，绝不留下垃圾
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// 归一化：抹掉「● 激活标记」。
///
/// 激活与否取决于**本机真实网卡**的 IP，不是被测代码的行为；
/// 不抹掉的话，这台机器生成的基线在别的机器上必然 diff。
fn normalize_menudump(s: &str) -> String {
    s.replace('●', " ")
}

/// 与基线比对；`NP_GOLDEN_UPDATE=1` 时改写基线
fn assert_golden(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(GOLDEN_DIR)
        .join(format!("{}.expected.txt", name));
    let updating = std::env::var_os("NP_GOLDEN_UPDATE").is_some();

    if updating {
        fs::write(&path, actual).expect("写基线文件失败");
        eprintln!("[golden] 已更新基线 {}", path.display());
        return;
    }

    let expected = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "读基线 {} 失败: {}\n提示：第一次跑请用 NP_GOLDEN_UPDATE=1 cargo test --test golden_regression 生成基线",
            path.display(),
            e
        )
    });
    if expected != actual {
        panic!(
            "黄金样本不一致：{}\n{}\n--- 期望 ---\n{}\n--- 实际 ---\n{}",
            name,
            diff_hint(&expected, actual),
            expected,
            actual
        );
    }
}

/// 生成一个简洁的差异提示（第一处不同的行）
fn diff_hint(expected: &str, actual: &str) -> String {
    let e: Vec<&str> = expected.lines().collect();
    let a: Vec<&str> = actual.lines().collect();
    for i in 0..e.len().max(a.len()) {
        let le = e.get(i).copied().unwrap_or("<无>");
        let la = a.get(i).copied().unwrap_or("<无>");
        if le != la {
            return format!(
                "首个差异在第 {} 行：\n  期望：{}\n  实际：{}",
                i + 1,
                le,
                la
            );
        }
    }
    "行数不同".to_string()
}

// ---------------------------------------------------------------- 用例

/// 托盘菜单：顺序、分组、文案、灰显项
///
/// 覆盖：菜单项顺序与文案、分组子菜单、swMaxRows 截断、
/// 灰显项（menuCam/menuStatus 被关掉）、配置名与 IP 的渲染。
#[test]
fn golden_menudump() {
    let sb = Sandbox::new("menudump");
    sb.run(&["/menudump"]);
    let actual = normalize_menudump(&sb.read_out("menu_dump.txt"));
    assert!(
        actual.contains("快捷入口"),
        "菜单 dump 结构异常，期望含「快捷入口」：\n{}",
        actual
    );
    assert_golden("menudump", &actual);
}

/// 拖出分组：配置移到未分组段末尾
#[test]
fn golden_drag_out_of_group() {
    let sb = Sandbox::new("dragout");
    sb.run(&["/dragtest=out:0"]);
    let actual = sb.read_out("dragtest_result.txt");
    assert!(
        actual.contains("out 0 -> new_idx="),
        "拖拽结果异常：\n{}",
        actual
    );
    assert_golden("dragtest_out", &actual);
    // 隔离验证：/dragtest= 真的改写了 profiles.json，
    // 但改的是**沙箱里的**那份，不是用户的。
    // 注意 serde_json::to_string_pretty 输出的是 `"group": ""`（冒号后有空格），
    // 断言要匹配真实序列化格式，否则永远不成立。
    assert!(
        sb.profiles_json().contains("\"group\": \"\""),
        "拖出分组后沙箱内的 profiles.json 应已更新"
    );
}

/// 拖入分组：归属改为 g 并移到该组现有成员之后
#[test]
fn golden_drag_into_group() {
    let sb = Sandbox::new("draginto");
    sb.run(&["/dragtest=into:0:分公司"]);
    let actual = sb.read_out("dragtest_result.txt");
    assert!(
        actual.contains("into 0 -> 分公司 new_idx="),
        "拖拽结果异常：\n{}",
        actual
    );
    assert_golden("dragtest_into", &actual);
}

/// 拖到某配置前/后：归属跟随目标
#[test]
fn golden_drag_adjacent() {
    let sb = Sandbox::new("dragadj");
    sb.run(&["/dragtest=adj:0,2,1"]);
    let actual = sb.read_out("dragtest_result.txt");
    assert!(
        actual.contains("adj 0,2,1 -> new_idx="),
        "拖拽结果异常：\n{}",
        actual
    );
    assert_golden("dragtest_adj", &actual);
}

/// 隔离性自检：沙箱之外的 profiles.json 不该被碰到
///
/// 这条是给"隔离工作目录"这条硬性要求兜底的：
/// 万一将来有人把沙箱改成直接在仓库根目录跑，这个用例会立刻炸。
#[test]
fn golden_sandbox_does_not_touch_repo() {
    let repo_profiles = Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles.json");
    let before = fs::read(&repo_profiles).ok();

    let sb = Sandbox::new("iso");
    sb.run(&["/dragtest=out:0"]);

    let after = fs::read(&repo_profiles).ok();
    assert_eq!(
        before, after,
        "沙箱运行不得影响仓库根目录的 profiles.json"
    );
    // 沙箱里的那份必须被改过 —— 否则说明 /dragtest= 根本没生效，测试是假的
    assert_ne!(
        sb.profiles_json(),
        fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(GOLDEN_DIR)
                .join(FIXTURE)
        )
        .unwrap_or_default(),
        "沙箱里的 profiles.json 应已被 /dragtest= 改写"
    );
}
