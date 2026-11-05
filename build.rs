use std::env;
use std::path::PathBuf;
use std::process::Command;

/// 把 app.rc（图标 + 清单资源）用 windres 编成 COFF 目标文件并链入 exe。
///
/// **找不到 windres 时必须让构建失败，不能静默跳过。**
///
/// 原因：图标与清单在**同一个 .rc、同一个 .o** 里（app.rc 的 `1 ICON` 与 `1 24`）。
/// windres 缺失 → 这个 .o 不会被链接 → exe 里**既没有图标，也没有清单**：
///
/// - 丢 requireAdministrator → 程序以 asInvoker 运行 → 改 IP 静默失效（用户不知道为什么）
/// - 丢 comctl32 v6 → 所有控件退化成 Win95 经典灰样式
/// - 丢 PerMonitorV2 DPI → 高分屏文字糊
///
/// 而且这个失败是完全静默的：编译成功、exe 生成，跑起来才发现不对。
/// 宁可构建失败并给出明确指引，也不要产出"能跑但功能坏了"的 exe。
///
/// 清单说明：mingw-w64 gcc 的 endfile 规格会无条件链入系统自带 default-manifest.o
/// （asInvoker、无 comctl32 v6），与我们的清单冲突成双份。
/// 通过 mingw-endfile-nomanifest.specs（-specs 传给链接用的 gcc）覆盖 *endfile* 规格，
/// 摘掉 default-manifest.o 那一段，exe 里就只剩我们的清单。
///
/// 测试例外：设 NP_SKIP_MANIFEST=1 时跳过清单（测试二进制不带 requireAdministrator，
/// 否则 cargo test 的测试 exe 会因 os error 740 无法在非提权 shell 里启动）。
/// **判定必须是 == "1"**：原来用 is_ok()，只要变量存在（哪怕是空串或 "0"）都会跳过，
/// 容易在发布构建里误关清单。
fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=app-icon.rc");
    println!("cargo:rerun-if-changed=mingw-endfile-nomanifest.specs");
    println!("cargo:rerun-if-env-changed=NP_SKIP_MANIFEST");
    println!("cargo:rerun-if-env-changed=WINDRES");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out.join("app_res.o");
    let mut candidates = vec!["windres".to_string()];
    if let Ok(w) = env::var("WINDRES") {
        candidates.insert(0, w);
    }
    candidates.push(r"D:\Rust\mingw64\bin\windres.exe".to_string());

    let skip_manifest = env::var("NP_SKIP_MANIFEST").as_deref() == Ok("1");
    let rc = if skip_manifest { "app-icon.rc" } else { "app.rc" };

    let mut linked = false;
    for c in &candidates {
        let st = Command::new(c)
            .args(["-O", "coff", "-i", rc, "-o"])
            .arg(&obj)
            .status();
        if matches!(st, Ok(s) if s.success()) && obj.exists() {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
            linked = true;
            break;
        }
    }

    if !linked {
        // 跳过清单的测试构建只需要图标，不影响（但仍要能编出来）。
        if !skip_manifest {
            panic!(
                "找不到可用的 windres，无法把 {rc} 编入 exe。\n\
                 后果：exe 会**同时丢失图标与清单**——没有 requireAdministrator（改 IP 会静默失效）、\
                 没有 comctl32 v6（控件退化成 Win95 灰样式）、没有高 DPI 支持。\n\
                 请安装 mingw-w64 并确保 windres 在 PATH 里，或用 WINDRES 环境变量指定其完整路径。\n\
                 已尝试的候选路径：{:?}",
                candidates
            );
        }
    }

    // 摘掉 gcc endfile 规格里的系统默认清单（spec 文件在项目根目录）
    if !skip_manifest {
        let specs = PathBuf::from("mingw-endfile-nomanifest.specs");
        if specs.exists() {
            let full = env::current_dir().map(|d| d.join(&specs)).unwrap_or(specs);
            println!("cargo:rustc-link-arg-bins=-specs={}", full.display());
        }
    }
}
