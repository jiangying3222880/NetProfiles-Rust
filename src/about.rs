//! 关于窗口

use crate::util::{w, working_set_bytes};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW;

pub fn show(parent: HWND) {
    let ws = working_set_bytes();
    let mem = if ws > 0 {
        format!("{:.1} MB", ws as f64 / 1048576.0)
    } else {
        "未知".into()
    };
    let text = format!(
        "网络配置管理器  v1.2.0（Rust 原生版）\r\n\r\n\
功能：多网卡 IP 配置切换、DHCP 切换、禁用/启用网卡、\r\n\
Ping 网关、查 IP 占用、掩码计算器、多 Ping、TCP/UDP 端口扫描、\r\n\
托盘悬停信息、配置菜单快速切换、热插拔自动刷新。\r\n\r\n\
作者：暴强的楼主\r\n\
开发者：WorkBuddy\r\n\
当前运行内存：{}\r\n\r\n\
原生重写：单文件、零运行时依赖、低内存占用。",
        mem
    );
    unsafe {
        MessageBoxW(parent, w(&text).as_ptr(), w("关于 网络配置管理器").as_ptr(), 0x40);
    }
}
