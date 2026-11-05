//! 版本号单一来源。
//!
//! 背景：版本号此前**硬编码在 6 处源码**（主窗口标题、托盘 tooltip、
//! 托盘悬停快捷菜单、托盘左右键菜单 ×2、关于窗正文），
//! 每次发版要改 6 个地方，漏一处就会出现"标题写 1.2.1、关于窗写 1.2.0"的
//! 分裂版本 —— 用户截图反馈时我们自己也说不清当前到底是哪个版本。
//!
//! 单一来源 = `Cargo.toml` 的 `package.version`：
//! `env!("CARGO_PKG_VERSION")` 是**编译期常量**，改 Cargo.toml 即全量生效，
//! 不需要动任何源码。
//!
//! `app.manifest` 里的版本号由 `build.rs` 从同一份 Cargo.toml 生成，
//! 不要在 manifest 里再手写一份 —— 那样又会多出一个漂移点。

/// 版本号（来自 `Cargo.toml` 的 `package.version`，编译期常量）
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 程序名（主窗口标题 / 关于窗 / 托盘提示共用，避免各处各写各的）
pub const TITLE: &str = "网络配置管理器";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comes_from_cargo_toml() {
        // 版本号必须来自 Cargo.toml，不能在源码里再手写一份 ——
        // 手写的那份迟早会跟 Cargo.toml 漂移。
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"), "VERSION 必须等于 CARGO_PKG_VERSION");
    }

    #[test]
    fn version_is_numeric_dotted() {
        let parts: Vec<&str> = VERSION.split('.').collect();
        assert!(parts.len() >= 2, "版本号应形如 1.2.0，实际：{}", VERSION);
        for p in &parts {
            assert!(p.chars().all(|c| c.is_ascii_digit()), "版本号每段应为数字，实际：{}", VERSION);
        }
    }

    #[test]
    fn title_is_stable() {
        assert_eq!(TITLE, "网络配置管理器", "程序名是界面文案，改动会影响所有窗口标题");
    }

    #[test]
    fn display_form_is_title_space_v_version() {
        // 界面统一用这个形态：标题 v版本
        assert_eq!(
            format!("{}  v{}", TITLE, VERSION),
            format!("网络配置管理器  v{}", env!("CARGO_PKG_VERSION")),
            "界面显示形态必须是「标题␣␣v版本」"
        );
    }
}
