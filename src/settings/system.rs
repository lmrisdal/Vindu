//! `settings.system`: System > About (the PC's name), Clipboard, Storage,
//! Nearby sharing, For developers.

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, SetComputerNameExW,
};

use super::{Resources, dword, flag};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct System {
    /// About: "Rename this PC". At most 15 letters, digits and hyphens, not
    /// only digits. Takes effect after a restart; needs vindu to run as
    /// administrator. Install media made with `vindu media` names the PC
    /// with it during Setup; without it, Setup picks a random name.
    #[schemars(example = "my-desktop")]
    pub computer_name: Option<String>,
    /// Clipboard: "Clipboard history" (Win+V).
    pub enable_clipboard_history: Option<bool>,
    /// Clipboard: "Share across your devices" (sync clipboard through your
    /// Microsoft account).
    pub sync_clipboard_across_devices: Option<bool>,
    /// Storage: "Storage Sense" (automatically free up space).
    pub enable_storage_sense: Option<bool>,
    /// Storage Sense: "Run Storage Sense".
    pub storage_sense_cadence: Option<StorageSenseCadence>,
    /// Storage Sense: "Keep Windows running smoothly by automatically cleaning
    /// up temporary system and app files".
    pub storage_sense_delete_temp_files: Option<bool>,
    /// Storage Sense: "Delete files in my recycle bin if they have been there
    /// for over" this many days: 0 (never), 1, 14, 30 or 60.
    pub storage_sense_recycle_bin_days: Option<u32>,
    /// Storage Sense: "Delete files in my Downloads folder if they haven't
    /// been opened for more than" this many days: 0 (never), 1, 14, 30 or 60.
    pub storage_sense_downloads_days: Option<u32>,
    /// Nearby sharing: who can share files with this PC.
    pub nearby_sharing: Option<NearbySharing>,
    /// For developers: "Developer Mode" (install apps from any source,
    /// including loose files). Machine-wide (HKLM): needs vindu to run as
    /// administrator.
    pub enable_developer_mode: Option<bool>,
    /// For developers: "Enable sudo" and how it runs (Windows 11 24H2 and
    /// later). Machine-wide (HKLM): needs vindu to run as administrator.
    pub sudo: Option<Sudo>,
    /// For developers: "Enable long paths" (paths longer than 260
    /// characters, for apps that opt in). Machine-wide (HKLM): needs vindu
    /// to run as administrator.
    pub enable_long_paths: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StorageSenseCadence {
    EveryDay,
    EveryWeek,
    EveryMonth,
    /// During low free disk space (the Windows default).
    LowDiskSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NearbySharing {
    Off,
    MyDevicesOnly,
    EveryoneNearby,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Sudo {
    Off,
    /// Run the elevated command in a new window.
    NewWindow,
    /// Run inline, with input to the elevated process disabled.
    InputDisabled,
    /// Run inline, like sudo on other systems.
    Inline,
}

pub fn resources(system: &System, out: &mut Resources) -> Result<()> {
    if let Some(name) = &system.computer_name {
        check_computer_name(name)?;
        out.push(Box::new(ComputerName { name: name.clone() }));
    }
    const CLIPBOARD: &str = r"HKCU\Software\Microsoft\Clipboard";
    const STORAGE: &str =
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy";
    if let Some(on) = system.enable_clipboard_history {
        dword(out, CLIPBOARD, "EnableClipboardHistory", flag(on), &[])?;
    }
    if let Some(on) = system.sync_clipboard_across_devices {
        dword(out, CLIPBOARD, "EnableCloudClipboard", flag(on), &[])?;
    }
    if let Some(on) = system.enable_storage_sense {
        dword(out, STORAGE, "01", flag(on), &[])?;
    }
    if let Some(cadence) = system.storage_sense_cadence {
        let days = match cadence {
            StorageSenseCadence::EveryDay => 1,
            StorageSenseCadence::EveryWeek => 7,
            StorageSenseCadence::EveryMonth => 30,
            StorageSenseCadence::LowDiskSpace => 0,
        };
        dword(out, STORAGE, "2048", days, &[])?;
    }
    if let Some(on) = system.storage_sense_delete_temp_files {
        dword(out, STORAGE, "04", flag(on), &[])?;
    }
    if let Some(days) = system.storage_sense_recycle_bin_days {
        cleanup_days(
            out,
            STORAGE,
            "08",
            "256",
            days,
            "settings.system.storageSenseRecycleBinDays",
        )?;
    }
    if let Some(days) = system.storage_sense_downloads_days {
        cleanup_days(
            out,
            STORAGE,
            "32",
            "512",
            days,
            "settings.system.storageSenseDownloadsDays",
        )?;
    }
    if let Some(sharing) = system.nearby_sharing {
        let value = match sharing {
            NearbySharing::Off => 0,
            NearbySharing::MyDevicesOnly => 1,
            NearbySharing::EveryoneNearby => 2,
        };
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\CDP",
            "NearShareChannelUserAuthzPolicy",
            value,
            &[],
        )?;
    }
    if let Some(on) = system.enable_developer_mode {
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
            "AllowDevelopmentWithoutDevLicense",
            flag(on),
            &[],
        )?;
    }
    if let Some(sudo) = system.sudo {
        let value = match sudo {
            Sudo::Off => 0,
            Sudo::NewWindow => 1,
            Sudo::InputDisabled => 2,
            Sudo::Inline => 3,
        };
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Sudo",
            "Enabled",
            value,
            &[],
        )?;
    }
    if let Some(on) = system.enable_long_paths {
        dword(
            out,
            r"HKLM\SYSTEM\CurrentControlSet\Control\FileSystem",
            "LongPathsEnabled",
            flag(on),
            &[],
        )?;
    }
    Ok(())
}

/// Checks that `name` can be a computer name.
pub fn check_computer_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 15
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.chars().all(|c| c.is_ascii_digit());
    if !ok {
        bail!(
            "settings.system.computerName `{name}`: use at most 15 letters, digits and hyphens, not only digits"
        );
    }
    Ok(())
}

/// The PC's name. Windows renames the PC at the next restart; until then
/// the new name is what counts.
struct ComputerName {
    name: String,
}

impl ComputerName {
    /// The name the PC has, or will have after a restart.
    fn current() -> Result<String> {
        Ok(windows_registry::LOCAL_MACHINE
            .open(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters")?
            .get_string("NV Hostname")?)
    }
}

impl Resource for ComputerName {
    fn label(&self) -> String {
        "computer name".into()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = Self::current()?;
        // Windows compares computer names without case.
        Ok(if current.eq_ignore_ascii_case(&self.name) {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current),
                to: self.name.clone(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let name: Vec<u16> = self.name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name that outlives the call.
        if unsafe { SetComputerNameExW(ComputerNamePhysicalDnsHostname, name.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Note(
            "The new computer name takes effect after Windows restarts.",
        )]
    }

    fn needs_admin(&self) -> bool {
        true
    }
}

/// A Storage Sense cleanup: an on/off value plus the age in days. 0 is
/// "Never", which turns the cleanup off and leaves the age alone.
fn cleanup_days(
    out: &mut Resources,
    key: &str,
    enabled: &str,
    age: &str,
    days: u32,
    option: &str,
) -> Result<()> {
    if ![0, 1, 14, 30, 60].contains(&days) {
        bail!("{option}: must be 0 (never), 1, 14, 30 or 60, got {days}");
    }
    dword(out, key, enabled, flag(days > 0), &[])?;
    if days > 0 {
        dword(out, key, age, days, &[])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn checks_computer_names() {
        assert!(super::check_computer_name("my-desktop").is_ok());
        assert!(super::check_computer_name("this-name-is-too-long").is_err());
        assert!(super::check_computer_name("1234").is_err());
        assert!(super::check_computer_name("a_b").is_err());
    }

    use super::{NearbySharing, StorageSenseCadence, Sudo};

    #[test]
    fn parses_system() {
        let config = Config::parse(
            "
settings:
  system:
    enableClipboardHistory: true
    syncClipboardAcrossDevices: false
    enableStorageSense: true
    storageSenseCadence: everyWeek
    storageSenseDeleteTempFiles: true
    storageSenseRecycleBinDays: 30
    storageSenseDownloadsDays: 0
    nearbySharing: myDevicesOnly
    enableDeveloperMode: true
    sudo: inline
    enableLongPaths: true
",
        )
        .unwrap();
        let system = config.settings.system.unwrap();
        assert_eq!(
            system.storage_sense_cadence,
            Some(StorageSenseCadence::EveryWeek)
        );
        assert_eq!(system.nearby_sharing, Some(NearbySharing::MyDevicesOnly));
        assert_eq!(system.sudo, Some(Sudo::Inline));
        let mut out = Vec::new();
        super::resources(&system, &mut out).unwrap();
        // Recycle bin adds two values, Downloads "never" adds one.
        assert_eq!(out.len(), 12);
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Config::parse("settings:\n  system:\n    sudo: always\n").is_err());
        let config =
            Config::parse("settings:\n  system:\n    storageSenseRecycleBinDays: 7\n").unwrap();
        let mut out = Vec::new();
        let err = super::resources(&config.settings.system.unwrap(), &mut out).unwrap_err();
        assert!(err.to_string().contains("storageSenseRecycleBinDays"));
    }
}
