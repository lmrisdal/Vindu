//! `settings.<area>.<option>`: Windows settings, one file per area.
//!
//! Each area file holds its config struct (deserialized from YAML, also used
//! for `schema.json`) and a `resources` function that turns the options into
//! resources. Add an option by adding a field to the area's struct and a few
//! lines to its `resources`.

pub mod accessibility;
pub mod desktop;
pub mod explorer;
pub mod gaming;
pub mod keyboard;
pub mod mouse;
pub mod multitasking;
pub mod notifications;
pub mod personalization;
pub mod privacy;
pub mod region;
pub mod search;
pub mod start;
pub mod system;
pub mod taskbar;

use std::ffi::c_void;
use std::ops::RangeInclusive;

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::config::RegistryData;
use crate::registry::RegistryValue;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
};

use crate::resource::{Context, Effect, Resource, Status};

/// The resources an area adds to.
pub type Resources = Vec<Box<dyn Resource>>;

/// Windows settings, grouped by the part of Windows they belong to.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Settings {
    /// Accessibility: visual effects, keyboard helpers and text size.
    pub accessibility: Option<accessibility::Accessibility>,
    /// Desktop icons and desktop behavior.
    pub desktop: Option<desktop::Desktop>,
    /// File Explorer settings (Folder Options).
    pub explorer: Option<explorer::Explorer>,
    /// Gaming: Game Bar, Game Mode, captures.
    pub gaming: Option<gaming::Gaming>,
    /// Keyboard settings.
    pub keyboard: Option<keyboard::Keyboard>,
    /// Mouse settings.
    pub mouse: Option<mouse::Mouse>,
    /// Multitasking: snap windows, Alt+Tab, title bar shake.
    pub multitasking: Option<multitasking::Multitasking>,
    /// Notifications and Do not disturb.
    pub notifications: Option<notifications::Notifications>,
    /// Personalization: colors, theme, background, lock screen.
    pub personalization: Option<personalization::Personalization>,
    /// Privacy & security: ads, diagnostics, activity history.
    pub privacy: Option<privacy::Privacy>,
    /// Region formats: time, date, first day of week.
    pub region: Option<region::Region>,
    /// Search settings: web results, search history, highlights.
    pub search: Option<search::Search>,
    /// Start menu.
    pub start: Option<start::Start>,
    /// System: clipboard, storage, and other System pages.
    pub system: Option<system::System>,
    /// Taskbar.
    pub taskbar: Option<taskbar::Taskbar>,
}

/// Turns every configured area into resources.
pub fn resources(settings: &Settings, out: &mut Resources) -> Result<()> {
    macro_rules! area {
        ($($field:ident),* $(,)?) => {
            $(if let Some(area) = &settings.$field {
                $field::resources(area, out)?;
            })*
        };
    }
    area!(
        accessibility,
        desktop,
        explorer,
        gaming,
        keyboard,
        mouse,
        multitasking,
        notifications,
        personalization,
        privacy,
        region,
        search,
        start,
        system,
        taskbar,
    );
    Ok(())
}

/// Adds a REG_DWORD value with the given effects.
pub fn dword(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: u32,
    effects: &[Effect],
) -> Result<()> {
    push(out, key, name, RegistryData::Dword(value), effects)
}

/// Adds a REG_SZ value with the given effects.
pub fn string(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: &str,
    effects: &[Effect],
) -> Result<()> {
    push(
        out,
        key,
        name,
        RegistryData::String(value.to_string()),
        effects,
    )
}

fn push(
    out: &mut Resources,
    key: &str,
    name: &str,
    value: RegistryData,
    effects: &[Effect],
) -> Result<()> {
    let mut resource = RegistryValue::new(key, name, value)?;
    for effect in effects {
        resource = resource.with_effect(effect.clone());
    }
    out.push(Box::new(resource));
    Ok(())
}

/// `1` for true, `0` for false.
pub fn flag(on: bool) -> u32 {
    u32::from(on)
}

/// `value` if it is in `range`, else an error naming the option.
pub fn in_range(option: &str, value: u32, range: RangeInclusive<u32>) -> Result<u32> {
    if !range.contains(&value) {
        bail!(
            "{option} must be between {} and {}, got {value}",
            range.start(),
            range.end()
        );
    }
    Ok(value)
}

/// Calls `SystemParametersInfoW`, turning failure into an error.
fn spi(action: u32, ui_param: u32, pv_param: *mut c_void, flags: u32) -> Result<()> {
    // SAFETY: callers pass a `pv_param` that `action` accepts: a pointer to
    // a buffer of the right size, or a plain value for set actions that take
    // their value there.
    let ok = unsafe { SystemParametersInfoW(action, ui_param, pv_param, flags) };
    if ok == 0 {
        bail!(
            "SystemParametersInfo({action:#x}) failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

/// An on/off setting read with a `SPI_GET*` action that fills a BOOL, and
/// written with the matching `SPI_SET*` action that takes TRUE/FALSE in
/// `pvParam`. Setting it also saves it to the user profile.
pub struct SpiToggle {
    name: &'static str,
    get: u32,
    set: u32,
    value: bool,
}

impl SpiToggle {
    pub fn new(name: &'static str, get: u32, set: u32, value: bool) -> Self {
        Self {
            name,
            get,
            set,
            value,
        }
    }
}

impl Resource for SpiToggle {
    fn label(&self) -> String {
        format!("system parameter {}", self.name)
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let mut current: i32 = 0;
        spi(self.get, 0, (&raw mut current).cast(), 0)?;
        let current = current != 0;
        Ok(if current == self.value {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current.to_string()),
                to: self.value.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        spi(
            self.set,
            0,
            usize::from(self.value) as *mut c_void,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
}
