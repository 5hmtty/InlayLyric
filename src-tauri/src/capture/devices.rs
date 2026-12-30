//! 输出（渲染）音频端点的枚举与解析。

use anyhow::Context;
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CoCreateInstance, CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

/// RPC_E_CHANGED_MODE：当前线程已用另一种单元模型初始化过 COM（继续，不重复初始化）。
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

/// 一个输出端点的枚举结果。
#[derive(Debug, Clone, serde::Serialize)]
pub struct OutputDevice {
    /// 端点标识（MMDevice ID，可作为配置项持久化，重开流时按它解析）。
    pub id: String,
    /// 端点友好名称（friendly name）。
    pub name: String,
    /// 是否为系统默认渲染端点（ERole=eConsole）。
    pub is_default: bool,
}

/// 在当前线程初始化 COM（多线程单元）；若本线程已用别的单元模型初始化，
/// 容忍 RPC_E_CHANGED_MODE，不重复初始化。
fn com_init() -> anyhow::Result<()> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() && hr.0 != RPC_E_CHANGED_MODE {
            anyhow::bail!("CoInitializeEx failed: {hr:?}");
        }
    }
    Ok(())
}

/// 创建 MMDeviceEnumerator（先在当前线程初始化 COM）。
fn enumerator() -> anyhow::Result<IMMDeviceEnumerator> {
    com_init()?;
    unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .context("failed to create MMDeviceEnumerator")
    }
}

/// 取端点 ID；取不到返回空串。
fn device_id(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(pw) = dev.GetId() else {
            return String::new();
        };
        let s = pw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pw.0.cast()));
        s
    }
}

/// 读取端点友好名称；属性存储取不到时回退到端点 ID。
pub(crate) fn device_name_of(dev: &IMMDevice) -> String {
    unsafe {
        let Ok(ps) = dev.OpenPropertyStore(STGM_READ) else {
            return device_id(dev);
        };
        let key = PROPERTYKEY {
            fmtid: DEVPKEY_Device_FriendlyName.fmtid,
            pid: DEVPKEY_Device_FriendlyName.pid,
        };
        match ps.GetValue(&key) {
            Ok(v) if !v.is_empty() => v.to_string(),
            _ => device_id(dev),
        }
    }
}

/// 枚举当前处于活动状态（DEVICE_STATE_ACTIVE）的渲染（输出）端点，并标出默认端点。
pub fn list_output_devices() -> Vec<OutputDevice> {
    let Ok(enumr) = enumerator() else {
        return Vec::new();
    };

    // 默认渲染端点 ID（取不到不影响枚举，只是无法标注 is_default）。
    let default_id = unsafe { enumr.GetDefaultAudioEndpoint(EDataFlow(0), ERole(0)) }
        .ok()
        .as_ref()
        .map(device_id)
        .unwrap_or_default();

    let mut out = Vec::new();
    unsafe {
        let Ok(coll) = enumr.EnumAudioEndpoints(EDataFlow(0), DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let count = coll.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = coll.Item(i) else { continue };
            let id = device_id(&dev);
            let name = device_name_of(&dev);
            let is_default = !default_id.is_empty() && default_id == id;
            out.push(OutputDevice {
                id,
                name,
                is_default,
            });
        }
    }
    out
}

/// 按名称或 ID 解析输出端点；`want` 为空 / 未匹配时回退系统默认渲染端点。
///
/// 返回 `(端点, 标签)`；标签在回退默认端点时会说明原因。
pub(crate) fn pick_output_device(
    want: Option<&str>,
) -> anyhow::Result<(IMMDevice, String)> {
    let enumr = enumerator()?;
    let default_dev = || -> anyhow::Result<(IMMDevice, String)> {
        unsafe {
            let d = enumr
                .GetDefaultAudioEndpoint(EDataFlow(0), ERole(0))
                .context("failed to get the default render device")?;
            let name = device_name_of(&d);
            Ok((d, name))
        }
    };

    let Some(want) = want.filter(|s| !s.is_empty()) else {
        return default_dev();
    };

    unsafe {
        let Ok(coll) = enumr.EnumAudioEndpoints(EDataFlow(0), DEVICE_STATE_ACTIVE) else {
            return default_dev();
        };
        let count = coll.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(dev) = coll.Item(i) else { continue };
            let id = device_id(&dev);
            let name = device_name_of(&dev);
            if name == want || id == want {
                return Ok((dev, name));
            }
        }
    }

    let (dev, name) = default_dev()?;
    Ok((
        dev,
        format!("{name} (the configured \"{want}\" was not found; using the default)"),
    ))
}
