use std::env;
use std::path::PathBuf;
use std::process::Command;

/// 把 app.rc（图标 + 清单资源）用 windres 编成 COFF 目标文件并链入 exe。
/// 找不到 windres 时静默跳过（exe 仍可构建，只是无图标）。
///
/// 清单说明：mingw-w64 gcc 的 endfile 规格会无条件链入系统自带 default-manifest.o
/// （asInvoker、无 comctl32 v6），与我们的清单冲突成双份。
/// 通过 mingw-endfile-nomanifest.specs（-specs 传给链接用的 gcc）覆盖 *endfile* 规格，
/// 摘掉 default-manifest.o 那一段，exe 里就只剩我们的清单。
///
/// 测试例外：设 NP_SKIP_MANIFEST=1 时跳过清单（测试二进制不带 requireAdministrator，
/// 否则 cargo test 的测试 exe 会因 os error 740 无法在非提权 shell 里启动）。
fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-env-changed=NP_SKIP_MANIFEST");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out.join("app_res.o");
    let mut candidates = vec!["windres".to_string()];
    if let Ok(w) = env::var("WINDRES") {
        candidates.insert(0, w);
    }
    candidates.push(r"D:\Rust\mingw64\bin\windres.exe".to_string());

    let skip_manifest = env::var("NP_SKIP_MANIFEST").is_ok();
    let rc = if skip_manifest { "app-icon.rc" } else { "app.rc" };
    for c in &candidates {
        let st = Command::new(c)
            .args(["-O", "coff", "-i", rc, "-o"])
            .arg(&obj)
            .status();
        if matches!(st, Ok(s) if s.success()) && obj.exists() {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
            break;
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
