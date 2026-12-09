//! Post-apply effects that make changes visible without signing out.

use std::process::Command;

use anyhow::{Context, Result, bail};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SPI_SETDESKWALLPAPER, SPI_SETMOUSE, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SendMessageTimeoutW, SystemParametersInfoW, WM_SETTINGCHANGE,
};

use crate::resource::Effect;

/// What `apply` was allowed to restart.
pub struct Restarts {
    pub explorer: bool,
    pub wsl: bool,
}

pub fn run(effect: &Effect, restarts: &Restarts) -> Result<()> {
    match effect {
        Effect::ApplyMouse {
            speed,
            threshold1,
            threshold2,
        } => {
            let mut params: [i32; 3] = [*threshold1 as i32, *threshold2 as i32, *speed as i32];
            // SAFETY: SPI_SETMOUSE takes a pointer to an array of three ints.
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_SETMOUSE,
                    0,
                    params.as_mut_ptr().cast(),
                    SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
                )
            };
            if ok == 0 {
                bail!("SystemParametersInfo(SPI_SETMOUSE) failed");
            }
            println!("  applied mouse settings to the current session");
        }
        Effect::RestartExplorer if restarts.explorer => {
            println!("  restarting Explorer");
            let _ = Command::new("taskkill")
                .args(["/f", "/im", "explorer.exe"])
                .output();
            Command::new("explorer.exe").spawn()?;
        }
        Effect::RestartExplorer => {
            println!(
                "  Explorer settings take effect after Explorer restarts (pass --restart-explorer)"
            );
        }
        Effect::RestartWsl if restarts.wsl => {
            println!("  shutting down WSL");
            let status = Command::new("wsl.exe")
                .arg("--shutdown")
                .status()
                .context("could not run wsl.exe")?;
            if !status.success() {
                bail!("wsl --shutdown failed ({status})");
            }
        }
        Effect::RestartWsl => {
            println!(
                "  WSL settings take effect after WSL restarts (pass --restart-wsl, or run `wsl --shutdown`)"
            );
        }
        Effect::SettingChange(area) => {
            let area = wide(area);
            let mut result = 0;
            // SAFETY: `area` is a NUL-terminated UTF-16 string that outlives the call.
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    area.as_ptr() as isize,
                    SMTO_ABORTIFHUNG,
                    5000,
                    &mut result,
                )
            };
        }
        Effect::SystemParameter {
            action,
            ui_param,
            pv_param,
        } => {
            // SAFETY: the caller picked an action that takes its value in
            // `pv_param` itself (or ignores it), not a pointer to memory.
            let ok = unsafe {
                SystemParametersInfoW(*action, *ui_param, *pv_param as *mut _, SPIF_SENDCHANGE)
            };
            if ok == 0 {
                bail!("SystemParametersInfo({action:#x}) failed");
            }
        }
        Effect::SetWallpaper(path) => {
            let mut path = wide(path);
            // SAFETY: SPI_SETDESKWALLPAPER takes a NUL-terminated UTF-16 path.
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_SETDESKWALLPAPER,
                    0,
                    path.as_mut_ptr().cast(),
                    SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
                )
            };
            if ok == 0 {
                bail!("could not set the wallpaper");
            }
            println!("  applied the wallpaper");
        }
        Effect::Note(text) => println!("  {text}"),
        Effect::Run { name, run } => run().with_context(|| format!("could not {name}"))?,
    }
    Ok(())
}

/// `s` as a NUL-terminated UTF-16 string.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
