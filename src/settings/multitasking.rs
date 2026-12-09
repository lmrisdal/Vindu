//! `settings.multitasking`: System > Multitasking.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::UI::WindowsAndMessaging::SPI_SETWINARRANGING;

use super::{Resources, dword, flag, string};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Multitasking {
    /// "Snap windows": drag windows to the screen edges or corners to arrange
    /// them. The other snap options only matter while this is on.
    pub snap_windows: Option<bool>,
    /// "Show snap layouts when I hover over a window's maximize button".
    pub show_snap_layouts_on_maximize_button: Option<bool>,
    /// "Show snap layouts when I drag a window to the top of my screen".
    pub show_snap_layouts_on_drag_to_top: Option<bool>,
    /// "When I snap a window, suggest what I can snap next to it".
    pub show_what_to_snap_next: Option<bool>,
    /// "Show my snapped windows when I hover over taskbar apps, in Task View,
    /// and when I press Alt+Tab".
    pub show_snapped_window_groups: Option<bool>,
    /// "When I resize a snapped window, simultaneously resize any adjacent
    /// snapped window". Not shown in the Settings app on recent Windows 11
    /// builds, but still honored.
    pub resize_adjacent_snapped_windows: Option<bool>,
    /// "Title bar window shake": shaking a window by its title bar minimizes
    /// all other windows.
    pub enable_title_bar_window_shake: Option<bool>,
    /// "Show tabs from apps when snapping or pressing Alt+Tab" (browser tabs
    /// in Microsoft Edge).
    pub show_tabs_from_apps: Option<AppTabs>,
    /// Desktops: "On the taskbar, show all the open windows" on the desktop
    /// in use or on all desktops.
    pub taskbar_shows_windows_from: Option<DesktopFilter>,
    /// Desktops: "Show all open windows when I press Alt+Tab" on the desktop
    /// in use or on all desktops.
    pub alt_tab_shows_windows_from: Option<DesktopFilter>,
}

/// How many app tabs Alt+Tab and snap show next to open windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AppTabs {
    /// Open windows only.
    None,
    /// The 3 most recent tabs (the Windows default).
    MostRecent3,
    /// The 5 most recent tabs.
    MostRecent5,
    /// The 20 most recent tabs.
    MostRecent20,
}

/// Which virtual desktops' windows to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DesktopFilter {
    /// Only the desktop I'm using (the Windows default).
    OnlyThisDesktop,
    /// All desktops.
    AllDesktops,
}

impl DesktopFilter {
    fn value(self) -> u32 {
        match self {
            DesktopFilter::AllDesktops => 0,
            DesktopFilter::OnlyThisDesktop => 1,
        }
    }
}

pub fn resources(multitasking: &Multitasking, out: &mut Resources) -> Result<()> {
    const ADVANCED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    let restart = [Effect::RestartExplorer];

    if let Some(on) = multitasking.snap_windows {
        // SPI_SETWINARRANGING takes the new state in pvParam.
        let effect = Effect::SystemParameter {
            action: SPI_SETWINARRANGING,
            ui_param: flag(on),
            pv_param: flag(on) as usize,
        };
        string(
            out,
            r"HKCU\Control Panel\Desktop",
            "WindowArrangementActive",
            &flag(on).to_string(),
            &[effect],
        )?;
    }

    let flags = [
        (
            multitasking.show_snap_layouts_on_maximize_button,
            "EnableSnapAssistFlyout",
        ),
        (
            multitasking.show_snap_layouts_on_drag_to_top,
            "EnableSnapBar",
        ),
        (multitasking.show_what_to_snap_next, "SnapAssist"),
        (multitasking.show_snapped_window_groups, "EnableTaskGroups"),
        (multitasking.resize_adjacent_snapped_windows, "JointResize"),
    ];
    for (option, name) in flags {
        if let Some(on) = option {
            dword(out, ADVANCED, name, flag(on), &restart)?;
        }
    }

    if let Some(on) = multitasking.enable_title_bar_window_shake {
        dword(out, ADVANCED, "DisallowShaking", flag(!on), &restart)?;
    }
    if let Some(tabs) = multitasking.show_tabs_from_apps {
        let value = match tabs {
            AppTabs::MostRecent20 => 1,
            AppTabs::MostRecent5 => 2,
            AppTabs::MostRecent3 => 3,
            AppTabs::None => 4,
        };
        dword(out, ADVANCED, "MultiTaskingAltTabFilter", value, &restart)?;
    }
    if let Some(filter) = multitasking.taskbar_shows_windows_from {
        dword(
            out,
            ADVANCED,
            "VirtualDesktopTaskbarFilter",
            filter.value(),
            &restart,
        )?;
    }
    if let Some(filter) = multitasking.alt_tab_shows_windows_from {
        dword(
            out,
            ADVANCED,
            "VirtualDesktopAltTabFilter",
            filter.value(),
            &restart,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn parses_multitasking() {
        let config = Config::parse(
            "settings:
  multitasking:
    snapWindows: true
    showSnapLayoutsOnMaximizeButton: true
    showSnapLayoutsOnDragToTop: false
    showWhatToSnapNext: true
    showSnappedWindowGroups: false
    resizeAdjacentSnappedWindows: true
    enableTitleBarWindowShake: false
    showTabsFromApps: mostRecent5
    taskbarShowsWindowsFrom: allDesktops
    altTabShowsWindowsFrom: onlyThisDesktop
",
        )
        .unwrap();
        let multitasking = config.settings.multitasking.unwrap();
        let mut out = Vec::new();
        super::resources(&multitasking, &mut out).unwrap();
        assert_eq!(out.len(), 10);
    }

    #[test]
    fn rejects_unknown_tab_count() {
        assert!(Config::parse("settings: { multitasking: { showTabsFromApps: all } }").is_err());
    }
}
