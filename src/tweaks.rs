//! `tweaks.<name>`: changes without a page in Settings, mostly policies and
//! boot or hardware behavior. Each tweak is one option, shown in the plan by
//! its own name like a setting.
//!
//! For tweaks made of policies, the Windows default is the policy not being
//! set, so turning such a tweak back to the default deletes the values
//! instead of writing the opposite ones.

use std::process::Command;
use std::sync::OnceLock;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};
use windows_sys::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

use crate::features::Feature;
use crate::registry::RegistryBits;
use crate::resource::{Context, Effect, Resource, Status};
use crate::settings::{
    Resources, Setting, absent, absent_key, bits, capture_option, dword, flag, option_values,
    qword, string,
};

const RESTART: Effect = Effect::Note("Some changes take effect after Windows restarts.");

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tweaks {
    /// The Windows 10 style right-click menu in Explorer, with every entry
    /// shown instead of behind "Show more options". Takes effect after
    /// Explorer restarts, which `apply` offers to do.
    pub classic_context_menu: Option<bool>,
    /// The Start menu layout from before the 2025 redesign, through a
    /// Windows feature override. A later Windows update may ignore it.
    /// Machine-wide: needs admin. Takes effect after a restart.
    pub classic_start_menu: Option<bool>,
    /// The "Recommended" section in Start. Hiding it uses a policy Windows
    /// only honors in education environments, so it also marks the PC as
    /// one, which turns off Windows Spotlight on the lock screen.
    /// Machine-wide: needs admin.
    pub show_start_recommended_section: Option<bool>,
    /// The Home page in the Settings app. Edits the user's Settings page
    /// visibility policy, keeping any other pages listed there. Needs admin.
    pub show_settings_home: Option<bool>,
    /// The notification center and calendar flyout from the taskbar clock.
    /// `false` sets a policy that removes them. Needs admin.
    pub enable_notification_center: Option<bool>,
    /// The All apps list in Start. `false` sets a user policy that removes
    /// it. Needs admin.
    pub show_start_all_apps: Option<bool>,
    /// Microsoft 365 and account offers on the Home page of Settings.
    /// `false` sets a policy that hides them. Machine-wide: needs admin.
    pub show_microsoft365_ads_in_settings: Option<bool>,
    /// Widgets (news and interests). `false` sets a policy that turns them
    /// off and removes the taskbar button. Machine-wide: needs admin.
    pub enable_widgets: Option<bool>,
    /// Clicking a taskbar button of an app with several windows switches to
    /// its last active window, instead of showing thumbnails; clicking
    /// again cycles through them.
    pub taskbar_click_opens_last_window: Option<bool>,
    /// Windows Spotlight as a desktop background choice. `false` sets a user
    /// policy that removes it. Needs admin.
    pub enable_desktop_spotlight: Option<bool>,

    /// The lock screen before the sign-in screen. `false` sets a policy that
    /// Windows honors on the Enterprise and Education editions.
    /// Machine-wide: needs admin.
    pub enable_lock_screen: Option<bool>,
    /// The blurred (acrylic) background of the sign-in screen. Machine-wide:
    /// needs admin.
    pub blur_logon_background: Option<bool>,
    /// Detailed status messages while signing in and out ("Applying user
    /// settings", ...). Machine-wide: needs admin.
    pub show_detailed_logon_status: Option<bool>,
    /// The delay before startup apps run after signing in. `false` starts
    /// them right away.
    pub delay_startup_apps: Option<bool>,
    /// Num Lock on at startup, on the sign-in screen (needs admin) and for
    /// this user.
    pub num_lock_on_startup: Option<bool>,
    /// The stop code parameters on the blue screen, instead of a sad face
    /// and a QR code. Machine-wide: needs admin.
    pub show_bsod_details: Option<bool>,

    /// Hibernation, and with it the hibernation file and Fast startup. Set
    /// with `powercfg /hibernate`. Needs admin.
    pub enable_hibernation: Option<bool>,
    /// Fast startup: shutting down hibernates the system part of Windows,
    /// so the next start is faster. Turning it off makes every shutdown a
    /// full one, which dual booting needs. Can't be `true` with
    /// `enableHibernation: false`. Machine-wide: needs admin.
    pub enable_fast_startup: Option<bool>,
    /// Modern Standby (S0 low power idle). `false` makes Windows use S3
    /// sleep instead, on PCs whose firmware supports it. Machine-wide:
    /// needs admin. Takes effect after a restart.
    pub enable_modern_standby: Option<bool>,
    /// Network connectivity in Modern Standby, on battery and plugged in.
    /// Set as a power policy. Machine-wide: needs admin.
    pub enable_network_in_standby: Option<bool>,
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

    /// IPv6 on every network adapter. Machine-wide: needs admin. Takes
    /// effect after a restart.
    pub ipv6: Option<Ipv6>,
    /// IPv6 tunnel adapters (Teredo, 6to4 and ISATAP). Can't be `true` with
    /// `ipv6: disabled`. Machine-wide: needs admin. Takes effect after a
    /// restart.
    pub enable_ipv6_tunnels: Option<bool>,
    /// Delivery Optimization: sharing Windows and Store updates with other
    /// PCs. `false` sets a policy that downloads updates from Microsoft
    /// only. Machine-wide: needs admin.
    pub enable_delivery_optimization: Option<bool>,
    /// The warning about the connections a Remote Desktop (.rdp) file asks
    /// for, added in 2025. `false` goes back to the earlier, shorter
    /// warning. Needs admin.
    pub warn_on_rdp_files: Option<bool>,
    /// Windows Update checking for, downloading and installing updates on
    /// its own. `false` sets a policy that leaves updating to you: Check for
    /// updates in Settings still works. Windows Home may ignore it.
    /// Machine-wide: needs admin.
    pub enable_automatic_updates: Option<bool>,
    /// Restarting automatically to finish updates while someone is signed
    /// in. `false` sets a policy that waits for you to restart.
    /// Machine-wide: needs admin.
    pub restart_for_updates_while_signed_in: Option<bool>,
    /// Driver updates through Windows Update. `false` sets a policy that
    /// leaves them out. Machine-wide: needs admin.
    pub include_drivers_in_updates: Option<bool>,

    /// Recall: saving snapshots of the screen, on Copilot+ PCs. `false` sets
    /// policies that turn off snapshots and remove Recall, and unpins it
    /// from the taskbar. Machine-wide: needs admin.
    pub enable_recall: Option<bool>,
    /// Copilot in Windows. `false` sets policies that turn off the older
    /// built-in Copilot, and hides "Ask Copilot" from Explorer's
    /// right-click menu. The Copilot app itself is a package: remove it in
    /// `packages`. Needs admin.
    pub enable_copilot: Option<bool>,
    /// Click to Do: actions on what's on screen, on Copilot+ PCs.
    /// Machine-wide: needs admin.
    pub enable_click_to_do: Option<bool>,
    /// AI features in Notepad (Rewrite, Summarize). Machine-wide: needs
    /// admin.
    pub enable_notepad_ai: Option<bool>,
    /// AI features in Paint (Cocreator, Generative fill, Generative erase,
    /// Image creator, Remove background). Machine-wide: needs admin.
    pub enable_paint_ai: Option<bool>,

    /// Hyper-V, with its management tools (Windows features). Not on the
    /// Home edition. Needs admin. Takes effect after a restart.
    pub enable_hyper_v: Option<bool>,
    /// Windows Sandbox: a throwaway desktop in a window (Windows features).
    /// Not on the Home edition. Needs admin. Takes effect after a restart.
    pub enable_sandbox: Option<bool>,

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
    /// Device encryption turning on by itself, which happens on some PCs
    /// when you sign in with a Microsoft account. `false` prevents it; it
    /// doesn't decrypt a drive that is already encrypted. Machine-wide:
    /// needs admin.
    pub automatic_device_encryption: Option<bool>,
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
pub enum Ipv6 {
    /// IPv6 on, and preferred over IPv4 (the Windows default).
    Enabled,
    /// IPv6 on, but IPv4 used first where both work.
    PreferIpv4,
    /// IPv6 off, except on the loopback adapter.
    Disabled,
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
    const EXPLORER_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Explorer";
    const SYSTEM_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System";
    const WINDOWS_AI: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI";
    const CONTROL: &str = r"HKLM\SYSTEM\CurrentControlSet\Control";
    const CLOUD_CONTENT: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent";
    let explorer = [Effect::RestartExplorer];
    let restart = [RESTART];

    // A policy that is set to `value` when the tweak is off, and not set
    // (the Windows default) when it is on.
    let policy = |out: &mut Resources,
                  on: bool,
                  key: &str,
                  name: &str,
                  value: u32,
                  effects: &[Effect]|
     -> Result<()> {
        if on {
            absent(out, key, name, effects)
        } else {
            dword(out, key, name, value, effects)
        }
    };

    if let Some(on) = t.classic_context_menu {
        // The second key keeps the classic menu on newer builds.
        for clsid in [
            "{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}",
            "{51668040-5e31-4023-bbe3-149163bd80f1}",
        ] {
            let key = format!(r"HKCU\Software\Classes\CLSID\{clsid}");
            if on {
                string(out, &format!(r"{key}\InprocServer32"), "", "", &explorer)?;
            } else {
                absent_key(out, &key, &explorer)?;
            }
        }
    }
    if let Some(on) = t.classic_start_menu {
        // The Start menu redesign's feature flag, turned off.
        let state = on.then_some(DISABLED);
        feature_override(out, 47205210, state, &restart)?;
    }
    if let Some(on) = t.show_start_recommended_section {
        for (key, name) in [
            (
                r"HKLM\SOFTWARE\Microsoft\PolicyManager\current\device\Start",
                "HideRecommendedSection",
            ),
            (
                r"HKLM\SOFTWARE\Microsoft\PolicyManager\current\device\Education",
                "IsEducationEnvironment",
            ),
            (EXPLORER_POLICY, "HideRecommendedSection"),
        ] {
            policy(out, on, key, name, 1, &explorer)?;
        }
    }
    if let Some(on) = t.show_settings_home {
        out.push(Box::new(PageVisibility {
            page: "home",
            shown: on,
        }));
    }
    if let Some(on) = t.enable_notification_center {
        policy(
            out,
            on,
            r"HKCU\Software\Policies\Microsoft\Windows\Explorer",
            "DisableNotificationCenter",
            1,
            &explorer,
        )?;
    }

    if let Some(on) = t.show_start_all_apps {
        policy(
            out,
            on,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer",
            "NoStartMenuMorePrograms",
            1,
            &explorer,
        )?;
    }
    if let Some(on) = t.show_microsoft365_ads_in_settings {
        policy(
            out,
            on,
            CLOUD_CONTENT,
            "DisableConsumerAccountStateContent",
            1,
            &[],
        )?;
    }
    if let Some(on) = t.enable_widgets {
        // Windows blocks writing this one to the registry directly.
        out.push(Box::new(crate::group_policy::MachinePolicy::new(
            r"HKLM\SOFTWARE\Policies\Microsoft\Dsh",
            "AllowNewsAndInterests",
            (!on).then_some(0),
            &explorer,
        )?));
    }
    if let Some(on) = t.taskbar_click_opens_last_window {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "LastActiveClick",
            flag(on),
            &explorer,
        )?;
    }
    if let Some(on) = t.enable_desktop_spotlight {
        policy(
            out,
            on,
            r"HKCU\Software\Policies\Microsoft\Windows\CloudContent",
            "DisableSpotlightCollectionOnDesktop",
            1,
            &[],
        )?;
    }

    if let Some(on) = t.enable_lock_screen {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Personalization",
            "NoLockScreen",
            1,
            &[],
        )?;
    }
    if let Some(on) = t.blur_logon_background {
        policy(
            out,
            on,
            SYSTEM_POLICY,
            "DisableAcrylicBackgroundOnLogon",
            1,
            &[],
        )?;
    }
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
    if let Some(on) = t.num_lock_on_startup {
        // A number stored as text; bit 1 is Num Lock. Windows ships with
        // 2147483648 (a high flag bit) on the sign-in screen, so only that
        // bit is compared and set.
        for key in [
            r"HKU\.DEFAULT\Control Panel\Keyboard",
            r"HKCU\Control Panel\Keyboard",
        ] {
            let bits = RegistryBits::text(key, "InitialKeyboardIndicators", 2, 2 * flag(on))?;
            out.push(Box::new(bits));
        }
    }
    if let Some(on) = t.show_bsod_details {
        let key = format!(r"{CONTROL}\CrashControl");
        dword(out, &key, "DisplayParameters", flag(on), &[])?;
        dword(out, &key, "DisableEmoticon", flag(on), &[])?;
    }

    if let Some(on) = t.enable_hibernation {
        out.push(Box::new(Hibernation { on }));
    }
    if t.enable_hibernation == Some(false) && t.enable_fast_startup == Some(true) {
        bail!("tweaks.enableFastStartup can't be true with tweaks.enableHibernation: false");
    }
    if let Some(on) = t.enable_fast_startup {
        dword(
            out,
            &format!(r"{CONTROL}\Session Manager\Power"),
            "HiberbootEnabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = t.enable_modern_standby {
        policy(
            out,
            on,
            &format!(r"{CONTROL}\Power"),
            "PlatformAoAcOverride",
            0,
            &restart,
        )?;
    }
    if let Some(on) = t.enable_network_in_standby {
        // "Allow network connectivity during connected-standby".
        let key = r"HKLM\SOFTWARE\Policies\Microsoft\Power\PowerSettings\f15576e8-98b7-4186-b944-eafa664402d9";
        dword(out, key, "ACSettingIndex", flag(on), &[])?;
        dword(out, key, "DCSettingIndex", flag(on), &[])?;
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

    const TCPIP6: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters";
    if t.ipv6 == Some(Ipv6::Disabled) && t.enable_ipv6_tunnels == Some(true) {
        bail!("tweaks.enableIpv6Tunnels can't be true with tweaks.ipv6: disabled");
    }
    if let Some(ipv6) = t.ipv6 {
        // DisabledComponents: 0x20 prefers IPv4, 0xFF turns IPv6 off; bit
        // 0x01 (tunnels) belongs to enableIpv6Tunnels unless IPv6 is off.
        let (mask, value) = match ipv6 {
            Ipv6::Enabled => (0xFE, 0x00),
            Ipv6::PreferIpv4 => (0xFE, 0x20),
            Ipv6::Disabled => (0xFF, 0xFF),
        };
        bits(out, TCPIP6, "DisabledComponents", mask, value, &restart)?;
    }
    if let Some(on) = t.enable_ipv6_tunnels {
        bits(out, TCPIP6, "DisabledComponents", 0x01, flag(!on), &restart)?;
    }
    if let Some(on) = t.enable_delivery_optimization {
        // Download mode 0: HTTP only, no peers.
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization",
            "DODownloadMode",
            0,
            &[],
        )?;
    }
    if let Some(on) = t.warn_on_rdp_files {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services\Client",
            "RedirectionWarningDialogVersion",
            1,
            &[],
        )?;
        // The one-time explanation shown before the first warning.
        policy(
            out,
            on,
            r"HKCU\Software\Microsoft\Terminal Server Client",
            "RdpLaunchConsentAccepted",
            1,
            &[],
        )?;
    }

    const WINDOWS_UPDATE: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    if let Some(on) = t.enable_automatic_updates {
        policy(
            out,
            on,
            &format!(r"{WINDOWS_UPDATE}\AU"),
            "NoAutoUpdate",
            1,
            &[],
        )?;
    }
    if let Some(on) = t.restart_for_updates_while_signed_in {
        policy(
            out,
            on,
            &format!(r"{WINDOWS_UPDATE}\AU"),
            "NoAutoRebootWithLoggedOnUsers",
            1,
            &[],
        )?;
    }
    if let Some(on) = t.include_drivers_in_updates {
        policy(
            out,
            on,
            WINDOWS_UPDATE,
            "ExcludeWUDriversInQualityUpdate",
            1,
            &[],
        )?;
    }

    if let Some(on) = t.enable_recall {
        policy(out, on, WINDOWS_AI, "DisableAIDataAnalysis", 1, &[])?;
        policy(out, on, WINDOWS_AI, "AllowRecallEnablement", 0, &restart)?;
        policy(out, on, WINDOWS_AI, "TurnOffSavingSnapshots", 1, &[])?;
        policy(
            out,
            on,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "RecallPin",
            0,
            &explorer,
        )?;
    }
    if let Some(on) = t.enable_copilot {
        for key in [
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot",
            r"HKCU\Software\Policies\Microsoft\Windows\WindowsCopilot",
        ] {
            policy(out, on, key, "TurnOffWindowsCopilot", 1, &[])?;
        }
        // The "Ask Copilot" shell extension, blocked by listing its CLSID.
        let blocked = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";
        let clsid = "{CB3B0003-8088-4EDE-8769-8B354AB2FF8C}";
        if on {
            absent(out, blocked, clsid, &explorer)?;
        } else {
            string(out, blocked, clsid, "", &explorer)?;
        }
    }
    if let Some(on) = t.enable_click_to_do {
        policy(out, on, WINDOWS_AI, "DisableClickToDo", 1, &[])?;
    }
    if let Some(on) = t.enable_notepad_ai {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\WindowsNotepad",
            "DisableAIFeatures",
            1,
            &[],
        )?;
    }
    if let Some(on) = t.enable_paint_ai {
        let key = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Paint";
        for name in [
            "DisableCocreator",
            "DisableGenerativeFill",
            "DisableGenerativeErase",
            "DisableImageCreator",
            "DisableRemoveBackground",
        ] {
            policy(out, on, key, name, 1, &[])?;
        }
    }

    for (on, name) in [
        (t.enable_hyper_v, "Microsoft-Hyper-V-All"),
        (t.enable_sandbox, "Containers-DisposableClientVM"),
    ] {
        if let Some(on) = on {
            out.push(Box::new(Feature { name, on }));
        }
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
    if let Some(on) = t.automatic_device_encryption {
        policy(
            out,
            on,
            &format!(r"{CONTROL}\BitLocker"),
            "PreventDeviceEncryption",
            1,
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

/// Hibernation, read from the registry and set with `powercfg`, which also
/// creates or deletes the hibernation file.
struct Hibernation {
    on: bool,
}

impl Resource for Hibernation {
    fn label(&self) -> String {
        "hibernation".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let key = windows_registry::LOCAL_MACHINE
            .open(r"SYSTEM\CurrentControlSet\Control\Power")
            .context("could not read the power settings")?;
        let current = key
            .get_u32("HibernateEnabled")
            .or_else(|_| key.get_u32("HibernateEnabledDefault"))
            .ok()
            .map(|v| v != 0);
        Ok(if current == Some(self.on) {
            Status::Ok
        } else {
            Status::Change {
                from: current.map(|c| c.to_string()),
                to: self.on.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let output = Command::new("powercfg.exe")
            .args(["/hibernate", if self.on { "on" } else { "off" }])
            .output()
            .context("could not run powercfg")?;
        if !output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            bail!("powercfg failed ({}): {}", output.status, text.trim());
        }
        Ok(())
    }

    fn needs_admin(&self) -> bool {
        true
    }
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
            "tweaks:\n  classicContextMenu: true\n  ipv6: preferIpv4\n  enableRecall: false\n",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.tweaks, &mut out).unwrap();
        let labels: Vec<_> = out.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "tweaks.classicContextMenu",
                "tweaks.ipv6",
                "tweaks.enableRecall"
            ]
        );
    }

    #[test]
    fn rejects_bad_tweaks() {
        assert!(Config::parse("tweaks:\n  classicContextMenus: true\n").is_err());
        assert!(Config::parse("tweaks:\n  ipv6: off\n").is_err());
        let config =
            Config::parse("tweaks:\n  ipv6: disabled\n  enableIpv6Tunnels: true\n").unwrap();
        let err = resources(&config.tweaks, &mut Resources::new()).unwrap_err();
        assert!(err.to_string().contains("enableIpv6Tunnels"));
        let config =
            Config::parse("tweaks:\n  enableHibernation: false\n  enableFastStartup: true\n")
                .unwrap();
        let err = resources(&config.tweaks, &mut Resources::new()).unwrap_err();
        assert!(err.to_string().contains("enableFastStartup"));
    }

    #[test]
    fn builds_every_tweak() {
        let config = Config::parse(
            "
tweaks:
  classicContextMenu: false
  classicStartMenu: true
  showStartRecommendedSection: false
  showSettingsHome: false
  enableNotificationCenter: false
  showStartAllApps: false
  showMicrosoft365AdsInSettings: false
  enableWidgets: false
  taskbarClickOpensLastWindow: true
  enableDesktopSpotlight: false
  enableLockScreen: false
  blurLogonBackground: false
  showDetailedLogonStatus: true
  delayStartupApps: false
  numLockOnStartup: true
  showBsodDetails: true
  enableHibernation: false
  enableFastStartup: false
  enableModernStandby: false
  enableNetworkInStandby: true
  hardwareClockUtc: true
  enableSvchostSplitting: false
  multiplaneOverlay: fullyDisabled
  ipv6: preferIpv4
  enableIpv6Tunnels: false
  enableDeliveryOptimization: false
  warnOnRdpFiles: false
  enableAutomaticUpdates: false
  restartForUpdatesWhileSignedIn: false
  includeDriversInUpdates: false
  enableRecall: false
  enableCopilot: false
  enableClickToDo: false
  enableNotepadAi: false
  enablePaintAi: false
  enableHyperV: true
  enableSandbox: true
  enableConsumerFeatures: false
  downloadDeviceApps: false
  automaticDeviceEncryption: false
  enableWpbt: false
  useNewOutlook: false
",
        )
        .unwrap();
        let mut out = Resources::new();
        resources(&config.tweaks, &mut out).unwrap();
        assert_eq!(out.len(), 42);
        assert!(out.iter().any(|r| r.needs_admin()));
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
