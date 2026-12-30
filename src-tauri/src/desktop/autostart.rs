//! 开机自启（HKCU Run）。

use anyhow::{Context, Result};
use std::process::Command;

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "InlayLyric";

#[cfg(windows)]
fn reg(args: &[&str]) -> Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Ok(Command::new("reg")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("run reg.exe")?)
}

/// 写入或移除开机自启项。
pub fn apply(enabled: bool) -> Result<()> {
    #[cfg(windows)]
    {
        if enabled {
            let exe = std::env::current_exe()?;
            let cmd = format!("\"{}\" --tray", exe.display());
            let out = reg(&["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &cmd, "/f"])?;
            if !out.status.success() {
                anyhow::bail!("reg add failed: {}", String::from_utf8_lossy(&out.stderr));
            }
        } else {
            let _ = reg(&["delete", RUN_KEY, "/v", VALUE_NAME, "/f"]);
        }
    }
    #[cfg(not(windows))]
    let _ = enabled;
    Ok(())
}

/// 查询当前是否已写入自启项。
pub fn is_enabled() -> bool {
    #[cfg(windows)]
    {
        return reg(&["query", RUN_KEY, "/v", VALUE_NAME]).map(|o| o.status.success()).unwrap_or(false);
    }
    #[cfg(not(windows))]
    false
}