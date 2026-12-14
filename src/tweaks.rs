//! `tweaks.<name>`: changes that fit no settings area: sign-in, boot,
//! hardware and app behavior. Each tweak is one option, shown in the plan by
//! its own name like a setting.
//!
//! For tweaks made of policies, the Windows default is the policy not being
//! set, so turning such a tweak back to the default deletes the values
//! instead of writing the opposite ones.

use std::sync::OnceLock;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};
use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

use crate::resource::{Context, Effect};
use crate::settings::{
    RESTART, Resources, Setting, absent, absent_key, capture_option, dword, flag, option_values,
    policy, qword,
};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tweaks {
    /// Detailed status messages while signing in and out ("Applying user
    /// settings", ...). Machine-wide: needs admin.
    pub show_detailed_logon_status: Option<bool>,
    /// The delay before startup apps run after signing in. `false` starts
    /// them right away.
    pub delay_startup_apps: Option<bool>,
    /// The stop code parameters on the blue screen, instead of a sad face
    /// and a QR code. Machine-wide: needs admin.
    pub show_bsod_details: Option<bool>,

    /// The hardware clock in UTC instead of local time, as Linux expects
    /// when dual booting. Machine-wide: needs admin. Takes effect after a
    /// restart.
    pub hardware_clock_utc: Option<bool>,
    /// Running services in separate svchost.exe processes. `false` groups
    /// them into fewer processes, which saves some memory on PCs with
    /// little of it, and can break some Xbox services. Machine-wide: needs
    /// admin. Takes effect after a restart.
    pub enable_svchost_splitting: Option<bool>,
    /// Multiplane overlay in the display driver. Turning it off can fix
    /// flicker and stutter with some graphics cards. Machine-wide: needs
    /// admin. Takes effect after a restart.
    pub multiplane_overlay: Option<MultiplaneOverlay>,

    /// Windows consumer features: apps and links Windows installs or pins
    /// for you, such as suggested Store apps, and app suggestions in Start.
    /// `false` turns them off for this user on every edition, and also sets
    /// a policy that Windows honors on the Enterprise and Education
    /// editions, which needs admin.
    pub enable_consumer_features: Option<bool>,
    /// Downloading the manufacturer's apps and custom icons for devices
    /// (System Properties > Hardware > Device Installation Settings), and
    /// running the installers some devices come with, such as Razer
    /// Synapse. Machine-wide: needs admin.
    pub download_device_apps: Option<bool>,
    /// Running programs the PC firmware provides through the Windows
    /// Platform Binary Table, such as vendor update tools. Machine-wide:
    /// needs admin. Takes effect after a restart.
    pub enable_wpbt: Option<bool>,
    /// The new Outlook instead of classic Outlook (Microsoft 365). `false`
    /// also hides the "Try the new Outlook" toggle and turns off automatic
    /// migration with a policy, which needs admin.
    pub use_new_outlook: Option<bool>,

    /// The `tweaks` section as written, so each tweak can be shown in the
    /// plan by its own name and value.
    #[serde(skip)]
    pub yaml: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MultiplaneOverlay {
    /// Windows decides (the default).
    Enabled,
    /// Off through the DWM test mode, the gentler way.
    Disabled,
    /// Off through the DWM test mode and the graphics driver.
    FullyDisabled,
}

/// `EnabledState` of a feature override: 1 disabled, 2 enabled.
pub const DISABLED: u32 = 1;
pub const ENABLED: u32 = 2;

/// A feature flag override in the "user" group, as ViVeTool writes it for
/// the next start, or `None` to remove the override. `id` is the ViVeTool
/// ID; the registry key is named after an obfuscated form of it.
pub fn feature_override(
    out: &mut Resources,
    id: u32,
    state: Option<u32>,
    effects: &[Effect],
) -> Result<()> {
    let key = format!(
        r"HKLM\SYSTEM\CurrentControlSet\Control\FeatureManagement\Overrides\8\{}",
        obfuscate(id)
    );
    match state {
        Some(state) => dword(out, &key, "EnabledState", state, effects),
        None => absent_key(out, &key, effects),
    }
}

/// The registry name of feature `id`, as in ViVe's `ObfuscateFeatureId`.
fn obfuscate(id: u32) -> u32 {
    ((id ^ 0x7416_1A4E).swap_bytes() ^ 0x8FB2_3D4F).rotate_left(1) ^ 0x833E_A8FF
}

/// Turns every configured tweak into one resource named after it, e.g.
/// `tweaks.classicContextMenu`.
pub fn resources(tweaks: &Tweaks, out: &mut Resources) -> Result<()> {
    // Checked together first, for rules that span several tweaks.
    tweak_resources(tweaks, &mut Resources::new())?;

    let Value::Mapping(options) = &tweaks.yaml else {
        return Ok(());
    };
    let schema = schema();
    for (option, value) in options {
        let Some(option) = option.as_str() else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let candidates = option_values(schema, schema, option);
        let name = option.to_string();
        out.push(Box::new(Setting::new(
            format!("tweaks.{option}"),
            value.clone(),
            candidates,
            Box::new(move |value| option_resources(&name, value)),
        )?));
    }
    Ok(())
}

/// The current value of every tweak, as a `tweaks` section. Tweaks whose
/// value can't be worked out are left out.
pub fn capture(ctx: &mut Context) -> Mapping {
    let schema = schema();
    let mut out = Mapping::new();
    for option in schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
    {
        let path = format!("tweaks.{option}");
        let value = crate::progress::spin(&format!("reading {path}"), || {
            capture_option(schema, schema, option, ctx, &|value| {
                option_resources(option, value)
            })
        });
        if let Some(value) = value {
            out.insert(option.as_str().into(), value);
        }
    }
    out
}

/// The JSON schema of the `tweaks` section.
fn schema() -> &'static serde_json::Value {
    static SCHEMA: OnceLock<serde_json::Value> = OnceLock::new();
    SCHEMA.get_or_init(|| schemars::schema_for!(Tweaks).to_value())
}

/// The resources for `tweaks.<option>: <value>` on its own.
fn option_resources(option: &str, value: &Value) -> Result<Resources> {
    let mut options = Mapping::new();
    options.insert(option.into(), value.clone());
    let tweaks: Tweaks = serde_norway::from_value(Value::Mapping(options))?;
    let mut out = Resources::new();
    tweak_resources(&tweaks, &mut out)?;
    Ok(out)
}

fn tweak_resources(t: &Tweaks, out: &mut Resources) -> Result<()> {
    const CONTROL: &str = r"HKLM\SYSTEM\CurrentControlSet\Control";
    const CLOUD_CONTENT: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent";
    let restart = [RESTART];

    if let Some(on) = t.show_detailed_logon_status {
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
            "VerboseStatus",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = t.delay_startup_apps {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize";
        policy(out, on, key, "Startupdelayinmsec", 0, &[])?;
        policy(out, on, key, "WaitForIdleState", 0, &[])?;
    }
    if let Some(on) = t.show_bsod_details {
        let key = format!(r"{CONTROL}\CrashControl");
        dword(out, &key, "DisplayParameters", flag(on), &[])?;
        dword(out, &key, "DisableEmoticon", flag(on), &[])?;
    }

    if let Some(on) = t.hardware_clock_utc {
        let key = format!(r"{CONTROL}\TimeZoneInformation");
        if on {
            qword(out, &key, "RealTimeIsUniversal", 1, &restart)?;
        } else {
            absent(out, &key, "RealTimeIsUniversal", &restart)?;
        }
    }
    if let Some(on) = t.enable_svchost_splitting {
        // Services share a process when memory is above this threshold, so
        // a threshold of all the memory there is turns splitting off.
        let threshold = if on { 0x380000 } else { installed_memory_kb()? };
        dword(
            out,
            CONTROL,
            "SvcHostSplitThresholdInKB",
            threshold,
            &restart,
        )?;
    }
    if let Some(mpo) = t.multiplane_overlay {
        let dwm = r"HKLM\SOFTWARE\Microsoft\Windows\Dwm";
        let drivers = format!(r"{CONTROL}\GraphicsDrivers");
        if mpo == MultiplaneOverlay::Enabled {
            absent(out, dwm, "OverlayTestMode", &restart)?;
        } else {
            dword(out, dwm, "OverlayTestMode", 5, &restart)?;
        }
        policy(
            out,
            mpo != MultiplaneOverlay::FullyDisabled,
            &drivers,
            "DisableOverlays",
            1,
            &restart,
        )?;
    }

    if let Some(on) = t.enable_consumer_features {
        policy(
            out,
            on,
            CLOUD_CONTENT,
            "DisableWindowsConsumerFeatures",
            1,
            &[],
        )?;
        // Per user, which every edition honors: apps installed or pinned
        // without asking, and suggestions in Start.
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
        for name in [
            "SilentInstalledAppsEnabled",
            "PreInstalledAppsEnabled",
            "OemPreInstalledAppsEnabled",
            "SubscribedContent-338388Enabled",
            "SystemPaneSuggestionsEnabled",
        ] {
            dword(out, key, name, flag(on), &[])?;
        }
    }
    if let Some(on) = t.download_device_apps {
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Device Metadata",
            "PreventDeviceMetadataFromNetwork",
            flag(!on),
            &[],
        )?;
        dword(
            out,
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Device Installer",
            "DisableCoInstallers",
            flag(!on),
            &[],
        )?;
    }
    if let Some(on) = t.enable_wpbt {
        policy(
            out,
            on,
            &format!(r"{CONTROL}\Session Manager"),
            "DisableWpbtExecution",
            1,
            &restart,
        )?;
    }
    if let Some(on) = t.use_new_outlook {
        const OFFICE: &str = r"HKCU\Software\Microsoft\Office\16.0\Outlook";
        dword(
            out,
            &format!(r"{OFFICE}\Preferences"),
            "UseNewOutlook",
            flag(on),
            &[],
        )?;
        dword(
            out,
            &format!(r"{OFFICE}\Options\General"),
            "HideNewOutlookToggle",
            flag(!on),
            &[],
        )?;
        // Set to 0 (don't migrate) when staying on classic Outlook.
        policy(
            out,
            on,
            r"HKCU\Software\Policies\Microsoft\Office\16.0\Outlook\Options\General",
            "DoNewOutlookAutoMigration",
            0,
            &[],
        )?;
    }
    Ok(())
}

/// Installed memory in KB, for the svchost split threshold.
fn installed_memory_kb() -> Result<u32> {
    let mut kb = 0u64;
    // SAFETY: `kb` is a valid out pointer.
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kb) } == 0 {
        bail!(
            "could not read the installed memory: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(u32::try_from(kb).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obfuscates_feature_ids_like_vive() {
        // Known pair: the Start menu redesign flag and its registry key.
        assert_eq!(obfuscate(47205210), 3036241548);
    }
    use crate::config::Config;

    #[test]
    fn one_resource_per_tweak() {
        let config = Config::parse(
            "tweaks:\n  showBsodDetails: true\n  hardwareClockUtc: true\n  useNewOutlook: false\n",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.tweaks, &mut out).unwrap();
        let labels: Vec<_> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "tweaks.showBsodDetails",
                "tweaks.hardwareClockUtc",
                "tweaks.useNewOutlook"
            ]
        );
    }

    #[test]
    fn rejects_bad_tweaks() {
        assert!(Config::parse("tweaks:\n  showBsodDetail: true\n").is_err());
        assert!(Config::parse("tweaks:\n  multiplaneOverlay: off\n").is_err());
        // Moved to settings.
        assert!(Config::parse("tweaks:\n  classicContextMenu: true\n").is_err());
    }

    #[test]
    fn builds_every_tweak() {
        let config = Config::parse(
            "
tweaks:
  showDetailedLogonStatus: true
  delayStartupApps: false
  showBsodDetails: true
  hardwareClockUtc: true
  enableSvchostSplitting: false
  multiplaneOverlay: fullyDisabled
  enableConsumerFeatures: false
  downloadDeviceApps: false
  enableWpbt: false
  useNewOutlook: false
",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.tweaks, &mut out).unwrap();
        assert_eq!(out.len(), 10);
        assert!(out.iter().any(|r| r.needs_admin()));
    }
}
