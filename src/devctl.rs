//! 网卡启停：直接操作 PnP 设备实例（与设备管理器同一条路径）。
//!
//! 为什么不用 netsh：`netsh interface set interface name="X" admin=disable`
//! 只认识 NetCfg 当前登记的接口名。USB 共享网卡（手机 RNDIS）、
//! 刚拔掉的蓝牙 PAN 等，在 `netsh interface show interface` 里根本不出现，
//! 于是必然报"此网络连接不存在"。SetupAPI 按设备实例 ID 操作，与界面是否登记无关。

use std::mem::{size_of, zeroed};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiCallClassInstaller, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiSetClassInstallParamsW,
    CM_Get_DevNode_Status, CM_PROB_DISABLED, DICS_DISABLE, DICS_ENABLE, DICS_FLAG_GLOBAL,
    DIF_PROPERTYCHANGE, DIGCF_PRESENT, GUID_DEVCLASS_NET, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA,
    SP_PROPCHANGE_PARAMS,
};
use windows_sys::Win32::Foundation::{GetLastError, ERROR_SUCCESS};

/// 一次枚举得到的设备条目
struct Dev {
    set: isize,
    info: SP_DEVINFO_DATA,
}

impl Drop for Dev {
    fn drop(&mut self) {
        if self.set != 0 && self.set != -1 {
            unsafe { SetupDiDestroyDeviceInfoList(self.set) };
        }
    }
}

/// 在"当前在位"的网卡设备里按实例 ID 找设备（不区分大小写）。
/// 已被禁用的设备仍然在位（设备管理器里显示红叉），所以能找得到。
fn find(pnp_id: &str) -> Option<Dev> {
    unsafe {
        let mut dev = Dev {
            set: SetupDiGetClassDevsW(
                &GUID_DEVCLASS_NET,
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_PRESENT,
            ),
            info: zeroed(),
        };
        if dev.set == 0 || dev.set == -1 {
            return None;
        }
        let mut i = 0u32;
        loop {
            let mut info: SP_DEVINFO_DATA = zeroed();
            info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(dev.set, i, &mut info) == 0 {
                return None;
            }
            i += 1;
            let mut buf = [0u16; 512];
            let mut need = 0u32;
            if SetupDiGetDeviceInstanceIdW(dev.set, &info, buf.as_mut_ptr(), buf.len() as u32, &mut need) == 0 {
                continue;
            }
            let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            let id = String::from_utf16_lossy(&buf[..len]);
            if id.eq_ignore_ascii_case(pnp_id) {
                dev.info = info;
                return Some(dev);
            }
        }
    }
}

/// 设备是否存在 / 是否被用户禁用
pub struct DevState {
    pub present: bool,
    pub disabled: bool,
}

pub fn dev_state(pnp_id: &str) -> DevState {
    match find(pnp_id) {
        Some(d) => {
            let mut status: u32 = 0;
            let mut problem: u32 = 0;
            let cr = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, d.info.DevInst, 0) };
            DevState {
                present: true,
                // 只有"被禁用"（代码 22）才算禁用；拔网线、驱动未加载都不算
                disabled: cr == 0 && problem == CM_PROB_DISABLED,
            }
        }
        None => DevState { present: false, disabled: false },
    }
}

/// 启用/禁用网卡设备。成功返回 Ok；失败返回中文原因。
pub fn set_enabled(pnp_id: &str, enable: bool) -> Result<(), String> {
    let d = match find(pnp_id) {
        Some(d) => d,
        None => {
            return Err("该网卡当前不在位（设备已拔出/已移除），无法启用或禁用。".into());
        }
    };
    unsafe {
        let mut pp: SP_PROPCHANGE_PARAMS = zeroed();
        pp.ClassInstallHeader.cbSize = size_of::<SP_CLASSINSTALL_HEADER>() as u32;
        pp.ClassInstallHeader.InstallFunction = DIF_PROPERTYCHANGE;
        pp.StateChange = if enable { DICS_ENABLE } else { DICS_DISABLE };
        pp.Scope = DICS_FLAG_GLOBAL;
        pp.HwProfile = 0;

        if SetupDiSetClassInstallParamsW(
            d.set,
            &d.info,
            &pp.ClassInstallHeader as *const SP_CLASSINSTALL_HEADER,
            size_of::<SP_PROPCHANGE_PARAMS>() as u32,
        ) == 0
        {
            return Err(format!("设置设备参数失败（错误码 {}）", GetLastError()));
        }
        if SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, d.set, &d.info) == 0 {
            let e = GetLastError();
            // 3010 = ERROR_SUCCESS_REBOOT_REQUIRED，其实已经生效，只是要重启
            if e != ERROR_SUCCESS {
                return Err(match e {
                    5 => "需要管理员权限才能启用/禁用网卡。".to_string(),
                    _ => format!("设备管理器拒绝该操作（错误码 {}）", e),
                });
            }
        }
    }
    Ok(())
}
