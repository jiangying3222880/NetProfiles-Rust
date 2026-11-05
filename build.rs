use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// ============================================================================
// 资源（图标 / 清单 / VERSIONINFO）的生成与编译
// ============================================================================
//
// 本文件负责三件事：
//
// 1. **图标 + 清单**（app.rc）用 windres 编成 COFF 目标文件并链入 exe。
//    找不到 windres 时必须让构建失败，不能静默跳过 —— 详见下面 main() 的注释。
//
// 2. **VERSIONINFO 资源块**（P1-8）：
//    exe 右键 → 属性 → 详细信息，之前显示 0.0.0.0，CompanyName/FileDescription/
//    ProductName/LegalCopyright/OriginalFilename 全空。
//    同事之间传文件时没法确认这是不是新版；部分杀软的信誉模型读 VersionInfo，
//    空白元数据更像"随手打包的工具"。
//    版本号从 Cargo.toml 单一来源来（env!("CARGO_PKG_VERSION")），不手抄。
//
// 3. **清单版本号模板化**（P1-8）：
//    app.manifest 里的 assemblyIdentity version 原来写死 "1.2.0.0"，
//    改版本号时容易漏。现在由 build.rs 生成，app.manifest 只留占位符。
//
// ---------------------------------------------------------------------------
// 【编码坑，务必保留 -c 65001】
//
// windres 在 Windows 上默认按**系统 ANSI 代码页**解释 .rc 文件的文本。
// 本机 ANSI = GBK(936)，CI（windows-latest）= 1252 —— 两者都把 UTF-8 的中文
// 当成本地代码页字节读，VersionInfo 里的中文会变成
// "缃戠粶閰嶇疆绠＄悊鍣?" 这种 UTF-8 被当 GBK 解的乱码（实测确认）。
//
// windres 有 `-c/--codepage` 选项，显式指定 65001(UTF-8) 后中文完全正确，
// 且**与运行 windres 的机器的 ANSI 代码页无关**（本机与 CI 结果一致）。
// 这个参数不能省。
// ---------------------------------------------------------------------------

/// app.manifest 里 assemblyIdentity 的版本占位符。
/// build.rs 用 Cargo.toml 的版本号替换它；占位符丢了 = 构建失败（fail-fast）。
const MANIFEST_VERSION_TOKEN: &str = "@NP_ASSEMBLY_VERSION@";

/// VERSIONINFO 里的公司名。发版前按需改成你司名称，重新打包即可。
const COMPANY_NAME: &str = "NetProfiles";

/// VERSIONINFO 里的版权年份。发版前按需更新。
const COPYRIGHT_YEAR: &str = "2026";

/// exe 的原始文件名（VERSIONINFO 的 OriginalFilename）。
const ORIGINAL_FILENAME: &str = "NetProfiles.exe";

/// 把语义化版本号拆成 Windows 需要的 4 段数字（major.minor.build.revision）。
///
/// Windows 的 FILEVERSION / assemblyIdentity version 只认 4 段十进制数，
/// "1.2.0" 这种 3 段会被判为非法版本（清单整体失效 → requireAdministrator 丢失）。
/// 带预发布后缀的版本（1.2.0-beta.1）取其数字主干。
fn four_part_version(v: &str) -> (u32, u32, u32, u32) {
    let core = v.split(['-', '+']).next().unwrap_or(v);
    let mut it = core.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    let major = it.next().unwrap_or(0);
    let minor = it.next().unwrap_or(0);
    let build = it.next().unwrap_or(0);
    let revision = it.next().unwrap_or(0);
    (major, minor, build, revision)
}

/// 生成清单：读 app.manifest 模板，替换版本占位符，写到 OUT_DIR。
fn generate_manifest(out_dir: &Path, version: &str) -> Result<(), String> {
    let src = fs::read_to_string("app.manifest").map_err(|e| format!("读 app.manifest 失败: {}", e))?;
    if !src.contains(MANIFEST_VERSION_TOKEN) {
        return Err(format!(
            "app.manifest 里找不到版本占位符 {MANIFEST_VERSION_TOKEN}。\n\
             说明 app.manifest 被手工改坏了：清单的版本号必须由 build.rs 从 \
             Cargo.toml 的 version 注入，不能写死在清单里。\n\
             请把 assemblyIdentity 的 version 属性改回 version=\"{MANIFEST_VERSION_TOKEN}\"。"
        ));
    }
    let (a, b, c, d) = four_part_version(version);
    let v = format!("{}.{}.{}.{}", a, b, c, d);
    let text = src.replace(MANIFEST_VERSION_TOKEN, &v);
    if !text.contains(&format!("version=\"{}\"", v)) {
        return Err(format!("生成的清单里没有 version=\"{v}\"，模板化失败。"));
    }
    fs::write(out_dir.join("app.gen.manifest"), text.as_bytes())
        .map_err(|e| format!("写 app.gen.manifest 失败: {}", e))
}

/// app.rc 里引入 VERSIONINFO 的那一行（build.rs 生成完整脚本时把它展开）。
const VERSIONINFO_INCLUDE: &str = r#"#include "app.gen.ver""#;

/// 生成 VERSIONINFO 资源块。
///
/// 语言块用 080404b0 = 简体中文(0x0804) + Unicode(0x04B0)，
/// Translation = 0x804, 1200（1200 = 0x04B0）。
fn versioninfo_block(version: &str) -> String {
    let (a, b, c, d) = four_part_version(version);
    let v = format!("{}.{}.{}.{}", a, b, c, d);
    format!(
        r#"1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "080404b0"
        BEGIN
            VALUE "CompanyName", "{company}"
            VALUE "FileDescription", "网络配置管理器"
            VALUE "FileVersion", "{ver}"
            VALUE "InternalName", "NetProfiles"
            VALUE "LegalCopyright", "Copyright (C) {year} {company}"
            VALUE "OriginalFilename", "{orig}"
            VALUE "ProductName", "网络配置管理器"
            VALUE "ProductVersion", "{ver}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x804, 1200
    END
END
"#,
        a = a,
        b = b,
        c = c,
        d = d,
        company = COMPANY_NAME,
        year = COPYRIGHT_YEAR,
        ver = v,
        orig = ORIGINAL_FILENAME,
    )
}

/// 把路径写成资源脚本里安全的形式：正斜杠（`\` 在 .rc 字符串里是转义符）。
fn rc_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 生成**完整的**资源脚本（图标 + 清单 + 内联 VERSIONINFO）。
///
/// ## 为什么是"生成完整脚本"而不是 `#include`
///
/// 最初的做法是让 `app.rc` 用 `#include "app.gen.ver"` 引入生成的版本块。
/// **实测无效**：GNU windres 2.47 对 `#include` 的处理方式与 C 预处理器不同 ——
/// 它不按 `-I` 搜索，找不到时也**不报错**（退出码仍为 0），结果 exe 里
/// 只有 RT_ICON(3) / RT_GROUP_ICON(14) / RT_MANIFEST(24)，**没有 RT_VERSION(16)**，
/// 属性面板的 FileVersion 永远空白。这个失败完全静默，属于"看起来改了但没生效"。
///
/// 已验证的对比事实：同一个 `.rc` 里的**资源文件引用**（`1 ICON "app.ico"`、
/// `1 24 "app.gen.manifest"`）走 `-I` 是正常的 —— 所以问题只在 `#include`。
///
/// 因此这里改成：读 `app.rc` 模板 → 把 `#include` 那一行替换成内联的
/// VERSIONINFO 块 → 把两处资源文件名替换成绝对路径 → 写出一份自包含的
/// `app.gen.rc`，windres 只编这一个文件，没有任何 include 环节。
fn generate_full_rc(out_dir: &Path, pkg_dir: &Path, version: &str) -> Result<(), String> {
    let template =
        fs::read_to_string("app.rc").map_err(|e| format!("读 app.rc 失败: {e}"))?;
    if !template.contains(VERSIONINFO_INCLUDE) {
        return Err(format!(
            "app.rc 里找不到 `{VERSIONINFO_INCLUDE}` 这一行。\n\
             说明 app.rc 被手工改坏了：VERSIONINFO 必须由 build.rs 从 Cargo.toml 的 \
             version 生成并内联，不能在 app.rc 里写死版本号，也不能换成别的引入方式。"
        ));
    }

    let text = template
        .replace(VERSIONINFO_INCLUDE, &versioninfo_block(version))
        // 资源文件引用改绝对路径：生成出来的 app.gen.rc 在 OUT_DIR，
        // 靠相对路径找 app.ico 会依赖 windres 的搜索基准，不确定。
        .replace(r#""app.ico""#, &format!("\"{}\"", rc_path(&pkg_dir.join("app.ico"))))
        .replace(
            r#""app.gen.manifest""#,
            &format!("\"{}\"", rc_path(&out_dir.join("app.gen.manifest"))),
        );

    // 自检：版本号真的进到脚本里了吗？（防"生成了但内容不对"）
    let (a, b, c, d) = four_part_version(version);
    let needle = format!("FILEVERSION {a},{b},{c},{d}");
    if !text.contains(&needle) {
        return Err(format!("生成的资源脚本里没有 `{needle}`，版本号注入失败。"));
    }

    fs::write(out_dir.join("app.gen.rc"), text.as_bytes())
        .map_err(|e| format!("写 app.gen.rc 失败: {e}"))
}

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
    // 版本号变了要重新生成清单与 VERSIONINFO
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out.join("app_res.o");
    let pkg_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string()));

    // ---------- 生成资源（只有正式版构建需要；测试构建只要图标） ----------
    let skip_manifest = env::var("NP_SKIP_MANIFEST").as_deref() == Ok("1");
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());

    // rc 是要交给 windres 的那个文件；display 只用于报错信息。
    let (rc, rc_display) = if skip_manifest {
        (pkg_dir.join("app-icon.rc"), "app-icon.rc".to_string())
    } else {
        if let Err(e) = generate_manifest(&out, &version) {
            panic!("生成清单失败：{e}");
        }
        if let Err(e) = generate_full_rc(&out, &pkg_dir, &version) {
            panic!("生成资源脚本失败：{e}");
        }
        (out.join("app.gen.rc"), "app.gen.rc".to_string())
    };

    // ---------- 找 windres ----------
    let mut candidates = vec!["windres".to_string()];
    if let Ok(w) = env::var("WINDRES") {
        candidates.insert(0, w);
    }
    candidates.push(r"D:\Rust\mingw64\bin\windres.exe".to_string());

    let mut linked = false;
    let mut last_err = String::new();
    for c in &candidates {
        // -c 65001：把 .rc 文本按 UTF-8 解释（否则中文 VersionInfo 会按系统 ANSI
        // 代码页解成乱码，详见文件头【编码坑】注释）。
        // -I 两个目录：包目录给 app.ico，OUT_DIR 给 app.gen.manifest。
        // （生成脚本里这两处已改写成绝对路径，-I 只作兜底。）
        let st = Command::new(c)
            .args(["-c", "65001", "-O", "coff", "-I"])
            .arg(&pkg_dir)
            .args(["-I"])
            .arg(&out)
            .args(["-i"])
            .arg(&rc)
            .args(["-o"])
            .arg(&obj)
            .status();
        match st {
            Ok(s) if s.success() && obj.exists() => {
                println!("cargo:rustc-link-arg-bins={}", obj.display());
                linked = true;
                break;
            }
            Ok(s) => last_err = format!("退出码 {:?}", s.code()),
            Err(e) => last_err = format!("{}", e),
        }
    }

    if !linked {
        // 跳过清单的测试构建只需要图标，不影响（但仍要能编出来）。
        if !skip_manifest {
            panic!(
                "找不到可用的 windres，无法把 {rc_display} 编入 exe。\n\
                 后果：exe 会**同时丢失图标与清单**——没有 requireAdministrator（改 IP 会静默失效）、\
                 没有 comctl32 v6（控件退化成 Win95 灰样式）、没有高 DPI 支持、\
                 没有 VERSIONINFO（属性面板显示 0.0.0.0）。\n\
                 请安装 mingw-w64 并确保 windres 在 PATH 里，或用 WINDRES 环境变量指定其完整路径。\n\
                 已尝试的候选路径：{:?}\n最后一次失败原因：{}",
                candidates, last_err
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
