//! `settings.gaming.xboxMode`: which Xbox mode (the full screen experience)
//! Windows offers, through its feature flags.
//!
//! The PC version (flag 59765208) always opens the Xbox app. The handheld
//! version adds "Choose home app" and starting in Xbox mode; Windows only
//! offers it on handhelds, so besides its flags the PC is marked as one
//! (`DeviceForm` 46), and a startup task marks it again at every start,
//! since Windows can reset it. The other versions delete `DeviceForm`.
//! In the EU, the EEA and Switzerland the
//! handheld version may also want a small built-in screen, so there the
//! task also reports a 7-inch one (155 x 87 mm) through the
//! `WNF_DX_INTERNAL_PANEL_DIMENSIONS` notification, which lasts until
//! Windows restarts.
//!
//! The handheld steps are those the Xbox Full Screen Experience Tool
//! (github.com/8bit2qubit/XboxFullScreenExperienceTool) takes on current
//! builds.

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::Globalization::{GEOCLASS_NATION, GetUserGeoID};

use windows::ApplicationModel::AppExtensions::AppExtensionCatalog;
use windows::core::HSTRING;

use crate::resource::{Context, Effect, Resource, Status};
use crate::scheduled_tasks::StartupTask;
use crate::settings::{Resources, absent, dword};
use crate::tweaks::{DISABLED, ENABLED, feature_override};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum XboxMode {
    /// Xbox mode turned off with its feature flags, even where Windows has
    /// rolled it out.
    Off,
    /// The version for PCs, which always opens the Xbox app.
    Pc,
    /// The version for handhelds, with "Choose home app" and starting in
    /// Xbox mode. The PC is marked as a handheld, by a task that runs as
    /// SYSTEM at every start; `off` and `pc` remove the mark.
    Handheld,
}

/// The PC version's feature flag (ViVeTool ID).
const PC: u32 = 59765208;
/// The handheld version's other feature flags.
const HANDHELD_FEATURES: [u32; 2] = [52580392, 50902630];

const OEM: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\OEM";
/// `DeviceForm` of a handheld.
const HANDHELD: u32 = 46;

const RESTART: Effect = Effect::Note("Xbox mode changes take effect after Windows restarts.");

pub fn resources(mode: XboxMode, out: &mut Resources) -> Result<()> {
    let handheld = mode == XboxMode::Handheld;
    let pc = if mode == XboxMode::Off {
        DISABLED
    } else {
        ENABLED
    };
    feature_override(out, PC, Some(pc), &[RESTART])?;
    // Off unless overridden, on PCs other than handhelds.
    for id in HANDHELD_FEATURES {
        feature_override(out, id, handheld.then_some(ENABLED), &[RESTART])?;
    }
    if handheld {
        dword(out, OEM, "DeviceForm", HANDHELD, &[RESTART])?;
    } else {
        absent(out, OEM, "DeviceForm", &[RESTART])?;
    }
    out.push(Box::new(StartupTask {
        name: "Xbox mode",
        description: "Marks this PC as a handheld at startup, for Xbox mode. Made by vindu.",
        command: r"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
        arguments: format!(
            "-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
            encode(&script(strict_region()))
        ),
        enable: handheld,
        effects: vec![RESTART],
    }));
    Ok(())
}

/// Where Xbox mode's per-user settings are.
const GAMING_CONFIGURATION: &str = r"Software\Microsoft\Windows\CurrentVersion\GamingConfiguration";

/// The apps Xbox mode can open, as (name, AUMID): those that declare the
/// `windows.gamingApp` extension, as listed in "Choose home app".
pub fn home_apps() -> Result<Vec<(String, String)>> {
    let catalog = AppExtensionCatalog::Open(&HSTRING::from("windows.gamingApp"))
        .context("could not open the list of Xbox mode home apps")?;
    let mut apps = Vec::new();
    for extension in catalog.FindAllAsync()?.join()? {
        let info = extension.AppInfo()?;
        let aumid = info.AppUserModelId()?.to_string_lossy();
        let name = info.DisplayInfo()?.DisplayName()?.to_string_lossy();
        apps.push((name, aumid));
    }
    Ok(apps)
}

/// "Choose home app": `none`, or an app by name or AUMID, looked up when
/// checked so an app installed in the same run is found.
pub struct HomeApp {
    pub app: String,
}

impl HomeApp {
    /// The AUMID to write, empty for `none`.
    fn aumid(&self) -> Result<String> {
        if self.app.eq_ignore_ascii_case("none") {
            return Ok(String::new());
        }
        let apps = home_apps()?;
        if let Some((_, aumid)) = apps.iter().find(|(name, aumid)| {
            name.eq_ignore_ascii_case(&self.app) || aumid.eq_ignore_ascii_case(&self.app)
        }) {
            return Ok(aumid.clone());
        }
        let names: Vec<_> = apps.iter().map(|(name, _)| name.as_str()).collect();
        bail!(
            "{}: no such Xbox mode home app; installed: none, {}",
            self.app,
            names.join(", ")
        )
    }

    fn current() -> String {
        windows_registry::CURRENT_USER
            .open(GAMING_CONFIGURATION)
            .and_then(|key| key.get_string("GamingHomeApp"))
            .unwrap_or_default()
    }
}

impl Resource for HomeApp {
    fn label(&self) -> String {
        format!(r"registry HKCU\{GAMING_CONFIGURATION}\GamingHomeApp")
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let want = self.aumid()?;
        let current = Self::current();
        Ok(if current.eq_ignore_ascii_case(&want) {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current),
                to: want,
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let aumid = self.aumid()?;
        windows_registry::CURRENT_USER
            .create(GAMING_CONFIGURATION)?
            .set_string("GamingHomeApp", &aumid)
            .context("could not set the home app")
    }
}

/// The startup task's PowerShell script.
fn script(small_screen: bool) -> String {
    let mut script = format!(
        "[Microsoft.Win32.Registry]::SetValue('HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\OEM', 'DeviceForm', {HANDHELD}, 'DWord')\n"
    );
    if small_screen {
        script.push_str(
            r#"Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class VinduPanel {
    [DllImport("ntdll.dll")]
    public static extern int NtUpdateWnfStateData(ref ulong name, ref ulong data, uint length, IntPtr type, IntPtr scope, uint stamp, int check);
}
'@
$name = [uint64]0x41C61629A3BC4875
$size = ([uint64]87 -shl 32) -bor 155
[void][VinduPanel]::NtUpdateWnfStateData([ref]$name, [ref]$size, 8, [IntPtr]::Zero, [IntPtr]::Zero, 0, 0)
"#,
        );
    }
    script
}

/// `script` for `powershell -EncodedCommand`: UTF-16LE in base64.
fn encode(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    crate::media::unattend::base64(&bytes)
}

/// Whether the PC's region is one where Windows also checks the screen
/// size: the EU, the EEA and Switzerland.
fn strict_region() -> bool {
    const GEO_IDS: [i32; 31] = [
        14, 21, 35, 59, 61, 68, 70, 75, 77, 84, 94, 98, 108, 109, 118, 140, 141, 143, 147, 163,
        176, 191, 193, 200, 212, 217, 221, // EU
        110, 145, 177, // Iceland, Liechtenstein, Norway
        223, // Switzerland
    ];
    let device = windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Control Panel\DeviceRegion")
        .and_then(|key| key.get_u32("DeviceRegion"))
        .ok()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&id| id > 0);
    // SAFETY: plain call without pointers.
    let geo = device.unwrap_or_else(|| unsafe { GetUserGeoID(GEOCLASS_NATION) });
    GEO_IDS.contains(&geo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_for_powershell() {
        assert_eq!(encode("ab"), "YQBiAA==");
    }

    #[test]
    fn makes_resources() {
        let mut out = Resources::new();
        resources(XboxMode::Handheld, &mut out).unwrap();
        // Three flags, DeviceForm and the task.
        assert_eq!(out.len(), 5);
        for mode in [XboxMode::Pc, XboxMode::Off] {
            let mut out = Resources::new();
            resources(mode, &mut out).unwrap();
            // Three flags, DeviceForm removed and the task.
            assert_eq!(out.len(), 5);
        }
    }
}
