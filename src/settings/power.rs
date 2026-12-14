//! `settings.power`: System > Power & battery (power mode, screen and sleep
//! timeouts, lid and power button controls, energy saver).
//!
//! Everything except the power mode is a value of the active power plan,
//! read and written through the power management API, separately for
//! plugged in (AC) and on battery (DC). The power mode is the plan's
//! overlay, set the way Settings does.

use std::process::Command;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows_sys::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
    PowerWriteACValueIndex, PowerWriteDCValueIndex,
};
use windows_sys::Win32::System::SystemServices::{
    GUID_ENERGY_SAVER_BATTERY_THRESHOLD, GUID_ENERGY_SAVER_SUBGROUP, GUID_HIBERNATE_TIMEOUT,
    GUID_LIDCLOSE_ACTION, GUID_POWERBUTTON_ACTION, GUID_SLEEP_SUBGROUP, GUID_SLEEPBUTTON_ACTION,
    GUID_STANDBY_TIMEOUT, GUID_SYSTEM_BUTTON_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT,
    GUID_VIDEO_SUBGROUP,
};
use windows_sys::core::GUID;

use super::{RESTART, Resources, dword, flag, in_range, policy};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Power {
    /// "Power mode". On builds that keep separate modes for plugged in and
    /// on battery, this sets the one for the current power source. Windows
    /// default: `balanced`.
    pub power_mode: Option<PowerMode>,
    /// "Turn my screen off after", plugged in: minutes, or `never`.
    pub screen_off_after: Option<Minutes>,
    /// "Turn my screen off after", on battery: minutes, or `never`.
    pub screen_off_after_on_battery: Option<Minutes>,
    /// "Make my device sleep after", plugged in: minutes, or `never`.
    pub sleep_after: Option<Minutes>,
    /// "Make my device sleep after", on battery: minutes, or `never`.
    pub sleep_after_on_battery: Option<Minutes>,
    /// "Make my device hibernate after", plugged in: minutes, or `never`.
    /// Only used while hibernation is on (`enableHibernation`).
    pub hibernate_after: Option<Minutes>,
    /// "Make my device hibernate after", on battery: minutes, or `never`.
    pub hibernate_after_on_battery: Option<Minutes>,
    /// "Closing the lid will make my PC", plugged in.
    pub lid_close_action: Option<LidAction>,
    /// "Closing the lid will make my PC", on battery.
    pub lid_close_action_on_battery: Option<LidAction>,
    /// "Pressing the power button will make my PC", plugged in.
    pub power_button_action: Option<ButtonAction>,
    /// "Pressing the power button will make my PC", on battery.
    pub power_button_action_on_battery: Option<ButtonAction>,
    /// "Pressing the sleep button will make my PC", plugged in.
    pub sleep_button_action: Option<ButtonAction>,
    /// "Pressing the sleep button will make my PC", on battery.
    pub sleep_button_action_on_battery: Option<ButtonAction>,
    /// "Turn energy saver on automatically at" this battery percentage,
    /// 1 to 100, or `never`. Windows default: 20 or 30, depending on the
    /// plan.
    pub energy_saver_at: Option<Percent>,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PowerMode {
    BestPowerEfficiency,
    Balanced,
    BestPerformance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Minutes {
    Minutes(u32),
    Never(Never),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Percent {
    Percent(u32),
    Never(Never),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Never {
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LidAction {
    DoNothing,
    Sleep,
    Hibernate,
    ShutDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ButtonAction {
    DoNothing,
    Sleep,
    Hibernate,
    ShutDown,
    TurnOffDisplay,
}

/// The overlay GUIDs behind the power modes. Balanced is no overlay.
const BEST_POWER_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::from_u128(0);
const BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

pub fn resources(power: &Power, out: &mut Resources) -> Result<()> {
    const CONTROL: &str = r"HKLM\SYSTEM\CurrentControlSet\Control";
    if let Some(on) = power.enable_hibernation {
        out.push(Box::new(Hibernation { on }));
    }
    if power.enable_hibernation == Some(false) && power.enable_fast_startup == Some(true) {
        bail!(
            "settings.power.enableFastStartup can't be true with settings.power.enableHibernation: false"
        );
    }
    if let Some(on) = power.enable_fast_startup {
        dword(
            out,
            &format!(r"{CONTROL}\Session Manager\Power"),
            "HiberbootEnabled",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = power.enable_modern_standby {
        policy(
            out,
            on,
            &format!(r"{CONTROL}\Power"),
            "PlatformAoAcOverride",
            0,
            &[RESTART],
        )?;
    }
    if let Some(on) = power.enable_network_in_standby {
        // "Allow network connectivity during connected-standby".
        let key = r"HKLM\SOFTWARE\Policies\Microsoft\Power\PowerSettings\f15576e8-98b7-4186-b944-eafa664402d9";
        dword(out, key, "ACSettingIndex", flag(on), &[])?;
        dword(out, key, "DCSettingIndex", flag(on), &[])?;
    }

    if let Some(mode) = power.power_mode {
        out.push(Box::new(Overlay(mode)));
    }

    const SCREEN: (GUID, GUID, &str) = (
        GUID_VIDEO_SUBGROUP,
        GUID_VIDEO_POWERDOWN_TIMEOUT,
        "screen off after",
    );
    const SLEEP: (GUID, GUID, &str) = (GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT, "sleep after");
    const HIBERNATE: (GUID, GUID, &str) = (
        GUID_SLEEP_SUBGROUP,
        GUID_HIBERNATE_TIMEOUT,
        "hibernate after",
    );
    let timeouts = [
        (power.screen_off_after, Source::Ac, "screenOffAfter", SCREEN),
        (
            power.screen_off_after_on_battery,
            Source::Dc,
            "screenOffAfterOnBattery",
            SCREEN,
        ),
        (power.sleep_after, Source::Ac, "sleepAfter", SLEEP),
        (
            power.sleep_after_on_battery,
            Source::Dc,
            "sleepAfterOnBattery",
            SLEEP,
        ),
        (
            power.hibernate_after,
            Source::Ac,
            "hibernateAfter",
            HIBERNATE,
        ),
        (
            power.hibernate_after_on_battery,
            Source::Dc,
            "hibernateAfterOnBattery",
            HIBERNATE,
        ),
    ];
    for (minutes, source, option, (subgroup, setting, name)) in timeouts {
        let Some(minutes) = minutes else { continue };
        let seconds = match minutes {
            Minutes::Minutes(m) => {
                in_range(&format!("settings.power.{option}"), m, 1..=u32::MAX / 60)? * 60
            }
            Minutes::Never(Never::Never) => 0,
        };
        out.push(Box::new(PowerValue {
            name,
            subgroup,
            setting,
            source,
            value: seconds,
            show: show_seconds,
        }));
    }

    let lid = [
        (power.lid_close_action, Source::Ac),
        (power.lid_close_action_on_battery, Source::Dc),
    ];
    for (action, source) in lid {
        let Some(action) = action else { continue };
        let value = match action {
            LidAction::DoNothing => 0,
            LidAction::Sleep => 1,
            LidAction::Hibernate => 2,
            LidAction::ShutDown => 3,
        };
        out.push(Box::new(PowerValue {
            name: "lid close action",
            subgroup: GUID_SYSTEM_BUTTON_SUBGROUP,
            setting: GUID_LIDCLOSE_ACTION,
            source,
            value,
            show: show_action,
        }));
    }

    let buttons = [
        (
            power.power_button_action,
            Source::Ac,
            GUID_POWERBUTTON_ACTION,
            "power button action",
        ),
        (
            power.power_button_action_on_battery,
            Source::Dc,
            GUID_POWERBUTTON_ACTION,
            "power button action",
        ),
        (
            power.sleep_button_action,
            Source::Ac,
            GUID_SLEEPBUTTON_ACTION,
            "sleep button action",
        ),
        (
            power.sleep_button_action_on_battery,
            Source::Dc,
            GUID_SLEEPBUTTON_ACTION,
            "sleep button action",
        ),
    ];
    for (action, source, setting, name) in buttons {
        let Some(action) = action else { continue };
        let value = match action {
            ButtonAction::DoNothing => 0,
            ButtonAction::Sleep => 1,
            ButtonAction::Hibernate => 2,
            ButtonAction::ShutDown => 3,
            ButtonAction::TurnOffDisplay => 4,
        };
        out.push(Box::new(PowerValue {
            name,
            subgroup: GUID_SYSTEM_BUTTON_SUBGROUP,
            setting,
            source,
            value,
            show: show_action,
        }));
    }

    if let Some(percent) = power.energy_saver_at {
        let value = match percent {
            Percent::Percent(p) => in_range("settings.power.energySaverAt", p, 1..=100)?,
            Percent::Never(Never::Never) => 0,
        };
        out.push(Box::new(PowerValue {
            name: "energy saver at",
            subgroup: GUID_ENERGY_SAVER_SUBGROUP,
            setting: GUID_ENERGY_SAVER_BATTERY_THRESHOLD,
            source: Source::Dc,
            value,
            show: show_percent,
        }));
    }
    Ok(())
}

/// A timeout as written in the config: minutes, or `never`.
fn show_seconds(seconds: u32) -> String {
    match seconds {
        0 => "never".to_string(),
        s if s % 60 == 0 => (s / 60).to_string(),
        s => format!("{s} seconds"),
    }
}

/// An action index as written in the config.
fn show_action(index: u32) -> String {
    match index {
        0 => "doNothing",
        1 => "sleep",
        2 => "hibernate",
        3 => "shutDown",
        4 => "turnOffDisplay",
        _ => return format!("action {index}"),
    }
    .to_string()
}

fn show_percent(percent: u32) -> String {
    match percent {
        0 => "never".to_string(),
        p => p.to_string(),
    }
}

#[derive(Clone, Copy)]
enum Source {
    /// Plugged in.
    Ac,
    /// On battery.
    Dc,
}

/// One value of the active power plan, for one power source.
struct PowerValue {
    name: &'static str,
    subgroup: GUID,
    setting: GUID,
    source: Source,
    value: u32,
    /// The value as written in the config.
    show: fn(u32) -> String,
}

impl PowerValue {
    fn read(&self, scheme: &GUID) -> Result<u32> {
        let mut value = 0u32;
        // SAFETY: every GUID pointer refers to a live GUID and `value` is a
        // valid u32 to write to.
        let error = unsafe {
            match self.source {
                Source::Ac => PowerReadACValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &self.subgroup,
                    &self.setting,
                    &mut value,
                ),
                Source::Dc => PowerReadDCValueIndex(
                    std::ptr::null_mut(),
                    scheme,
                    &self.subgroup,
                    &self.setting,
                    &mut value,
                ),
            }
        };
        check_error(error, "read")?;
        Ok(value)
    }
}

impl Resource for PowerValue {
    fn label(&self) -> String {
        let source = match self.source {
            Source::Ac => "plugged in",
            Source::Dc => "on battery",
        };
        format!("power plan {} ({source})", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = self.read(&active_scheme()?)?;
        Ok(if current == self.value {
            Status::Ok
        } else {
            Status::Change {
                from: Some((self.show)(current)),
                to: (self.show)(self.value),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let scheme = active_scheme()?;
        // SAFETY: every GUID pointer refers to a live GUID.
        let error = unsafe {
            match self.source {
                Source::Ac => PowerWriteACValueIndex(
                    std::ptr::null_mut(),
                    &scheme,
                    &self.subgroup,
                    &self.setting,
                    self.value,
                ),
                Source::Dc => PowerWriteDCValueIndex(
                    std::ptr::null_mut(),
                    &scheme,
                    &self.subgroup,
                    &self.setting,
                    self.value,
                ),
            }
        };
        check_error(error, "change")
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Run {
            name: "apply the power plan",
            run: reapply_scheme,
        }]
    }
}

/// The GUID of the active power plan.
fn active_scheme() -> Result<GUID> {
    let mut scheme: *mut GUID = std::ptr::null_mut();
    // SAFETY: on success Windows allocates the GUID with LocalAlloc; it is
    // copied out and freed here.
    unsafe {
        check_error(
            PowerGetActiveScheme(std::ptr::null_mut(), &mut scheme),
            "find the active power plan",
        )?;
        let guid = *scheme;
        LocalFree(scheme as HLOCAL);
        Ok(guid)
    }
}

/// Activates the active plan again, so changed values take effect.
fn reapply_scheme() -> Result<()> {
    let scheme = active_scheme()?;
    // SAFETY: `scheme` is a live GUID.
    check_error(
        unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &scheme) },
        "activate the power plan",
    )
}

fn check_error(error: u32, what: &str) -> Result<()> {
    if error != ERROR_SUCCESS {
        bail!(
            "could not {what} the power setting: {}",
            std::io::Error::from_raw_os_error(error as i32)
        );
    }
    Ok(())
}

// Not in the Windows SDK headers, but exported by powrprof.dll and used by
// Settings for the power mode. On x64 a GUID passed by value goes by
// pointer, so the set function is declared with a pointer.
windows_link::link!("powrprof.dll" "system" fn PowerGetActualOverlayScheme(overlay : *mut GUID) -> u32);
windows_link::link!("powrprof.dll" "system" fn PowerSetActiveOverlayScheme(overlay : *const GUID) -> u32);

/// "Power mode": the overlay on the active plan.
struct Overlay(PowerMode);

impl Overlay {
    fn guid(mode: PowerMode) -> GUID {
        match mode {
            PowerMode::BestPowerEfficiency => BEST_POWER_EFFICIENCY,
            PowerMode::Balanced => BALANCED,
            PowerMode::BestPerformance => BEST_PERFORMANCE,
        }
    }
}

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

impl Resource for Overlay {
    fn label(&self) -> String {
        "power mode".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let mut current = BALANCED;
        // SAFETY: `current` is a valid GUID to write to.
        check_error(unsafe { PowerGetActualOverlayScheme(&mut current) }, "read")?;
        if same(&current, &Self::guid(self.0)) {
            return Ok(Status::Ok);
        }
        let from = [
            PowerMode::BestPowerEfficiency,
            PowerMode::Balanced,
            PowerMode::BestPerformance,
        ]
        .into_iter()
        .find(|m| same(&current, &Self::guid(*m)))
        .map(|m| show_mode(m).to_string());
        Ok(Status::Change {
            from,
            to: show_mode(self.0).to_string(),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let guid = Self::guid(self.0);
        // SAFETY: `guid` is a live GUID.
        check_error(unsafe { PowerSetActiveOverlayScheme(&guid) }, "change")
    }
}

fn show_mode(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::BestPowerEfficiency => "bestPowerEfficiency",
        PowerMode::Balanced => "balanced",
        PowerMode::BestPerformance => "bestPerformance",
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Power> {
        let cfg = Config::parse(&format!("settings:\n  power:\n{yaml}"))?;
        Ok(cfg.settings.power.unwrap())
    }

    #[test]
    fn parses_all_options() {
        let p = parse(
            "    powerMode: bestPerformance\n    screenOffAfter: 10\n    \
             screenOffAfterOnBattery: 5\n    sleepAfter: never\n    sleepAfterOnBattery: 15\n    \
             hibernateAfter: never\n    hibernateAfterOnBattery: 180\n    \
             lidCloseAction: doNothing\n    lidCloseActionOnBattery: sleep\n    \
             powerButtonAction: shutDown\n    powerButtonActionOnBattery: hibernate\n    \
             sleepButtonAction: turnOffDisplay\n    sleepButtonActionOnBattery: sleep\n    \
             energySaverAt: never\n",
        )
        .unwrap();
        assert_eq!(p.sleep_after, Some(Minutes::Never(Never::Never)));
        assert_eq!(p.screen_off_after, Some(Minutes::Minutes(10)));
        assert_eq!(p.sleep_button_action, Some(ButtonAction::TurnOffDisplay));
        let mut out = Resources::new();
        resources(&p, &mut out).unwrap();
        assert_eq!(out.len(), 14);
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(parse("    lidCloseAction: turnOffDisplay\n").is_err());
        assert!(parse("    sleepAfter: forever\n").is_err());
        for bad in ["sleepAfter: 0", "energySaverAt: 0", "energySaverAt: 101"] {
            let p = parse(&format!("    {bad}\n")).unwrap();
            assert!(resources(&p, &mut Resources::new()).is_err(), "{bad}");
        }
    }

    #[test]
    fn shows_values_as_in_the_config() {
        assert_eq!(show_seconds(0), "never");
        assert_eq!(show_seconds(600), "10");
        assert_eq!(show_seconds(90), "90 seconds");
        assert_eq!(show_action(4), "turnOffDisplay");
        assert_eq!(show_percent(0), "never");
    }

    #[test]
    fn reads_the_active_plan() {
        let scheme = active_scheme().unwrap();
        let value = PowerValue {
            name: "sleep after",
            subgroup: GUID_SLEEP_SUBGROUP,
            setting: GUID_STANDBY_TIMEOUT,
            source: Source::Ac,
            value: 0,
            show: show_seconds,
        };
        value.read(&scheme).unwrap();
        let mut overlay = BALANCED;
        assert_eq!(unsafe { PowerGetActualOverlayScheme(&mut overlay) }, 0);
    }

    #[test]
    fn rejects_fast_startup_without_hibernation() {
        let config = crate::config::Config::parse(
            "settings:\n  power:\n    enableHibernation: false\n    enableFastStartup: true\n",
        )
        .unwrap();
        let power = config.settings.power.unwrap();
        let err = resources(&power, &mut Resources::new()).unwrap_err();
        assert!(err.to_string().contains("enableFastStartup"));
    }
}
