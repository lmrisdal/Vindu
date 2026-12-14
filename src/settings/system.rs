//! `settings.system`: System > About (the PC's name), Clipboard, Storage,
//! Nearby sharing, For developers.

use anyhow::{Context as _, Result, bail};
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
    /// The Home page in the Settings app. Edits the user's Settings page
    /// visibility policy, keeping any other pages listed there. Needs admin.
    pub show_settings_home: Option<bool>,
    /// Hyper-V, with its management tools (System > Optional features). Not
    /// on the Home edition. Needs admin. Takes effect after a restart.
    pub enable_hyper_v: Option<bool>,
    /// Windows Sandbox: a throwaway desktop in a window (System > Optional
    /// features). Not on the Home edition. Needs admin. Takes effect after a
    /// restart.
    pub enable_sandbox: Option<bool>,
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
    if let Some(on) = system.show_settings_home {
        out.push(Box::new(PageVisibility {
            page: "home",
            shown: on,
        }));
    }
    for (on, name) in [
        (system.enable_hyper_v, "Microsoft-Hyper-V-All"),
        (system.enable_sandbox, "Containers-DisposableClientVM"),
    ] {
        if let Some(on) = on {
            out.push(Box::new(crate::features::Feature { name, on }));
        }
    }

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

/// One page in the user's Settings page visibility policy
/// (`hide:a;b` or `showonly:a;b`), leaving other pages alone.
struct PageVisibility {
    page: &'static str,
    shown: bool,
}

const VISIBILITY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
const VISIBILITY: &str = "SettingsPageVisibility";

impl PageVisibility {
    fn read() -> Option<String> {
        let key = windows_registry::CURRENT_USER.open(VISIBILITY_KEY).ok()?;
        key.get_string(VISIBILITY).ok().filter(|v| !v.is_empty())
    }

    /// The value with this page shown or hidden, or `None` for no value.
    fn updated(&self, current: Option<&str>) -> Result<Option<String>> {
        let current = current.unwrap_or("");
        let (mode, list) = current.split_once(':').unwrap_or(("hide", ""));
        let mut pages: Vec<&str> = list.split(';').filter(|p| !p.is_empty()).collect();
        let listed = pages.iter().any(|p| p.eq_ignore_ascii_case(self.page));
        let want_listed = match mode.to_ascii_lowercase().as_str() {
            "hide" => !self.shown,
            "showonly" => self.shown,
            _ => bail!("unknown {VISIBILITY} value \"{current}\""),
        };
        if want_listed && !listed {
            pages.push(self.page);
        } else if !want_listed {
            pages.retain(|p| !p.eq_ignore_ascii_case(self.page));
        }
        if pages.is_empty() {
            if mode.eq_ignore_ascii_case("showonly") {
                bail!("{VISIBILITY} would show no pages at all");
            }
            return Ok(None);
        }
        Ok(Some(format!("{mode}:{}", pages.join(";"))))
    }
}

impl Resource for PageVisibility {
    fn label(&self) -> String {
        format!("registry HKCU\\{VISIBILITY_KEY}\\{VISIBILITY}")
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = Self::read();
        let wanted = self.updated(current.as_deref())?;
        let show = |v: Option<String>| v.map_or("(not set)".to_string(), |v| format!("\"{v}\""));
        Ok(if wanted == current {
            Status::Ok
        } else {
            Status::Change {
                from: current.map(|c| format!("\"{c}\"")),
                to: show(wanted),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let key = windows_registry::CURRENT_USER
            .create(VISIBILITY_KEY)
            .context("could not open the Explorer policies key")?;
        match self.updated(Self::read().as_deref())? {
            Some(value) => key.set_string(VISIBILITY, value)?,
            None => key.remove_value(VISIBILITY)?,
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        // Users can only read their own policy keys.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::PageVisibility;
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

    #[test]
    fn edits_page_visibility() {
        let hide = PageVisibility {
            page: "home",
            shown: false,
        };
        let show = PageVisibility {
            page: "home",
            shown: true,
        };
        assert_eq!(hide.updated(None).unwrap().as_deref(), Some("hide:home"));
        assert_eq!(
            hide.updated(Some("hide:about")).unwrap().as_deref(),
            Some("hide:about;home")
        );
        assert_eq!(
            hide.updated(Some("hide:Home")).unwrap().as_deref(),
            Some("hide:Home")
        );
        assert_eq!(show.updated(Some("hide:home")).unwrap(), None);
        assert_eq!(
            show.updated(Some("hide:home;about")).unwrap().as_deref(),
            Some("hide:about")
        );
        assert_eq!(
            hide.updated(Some("showonly:home;about"))
                .unwrap()
                .as_deref(),
            Some("showonly:about")
        );
        assert!(hide.updated(Some("showonly:home")).is_err());
    }
}
