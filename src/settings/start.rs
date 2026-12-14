//! `settings.start`: Settings > Personalization > Start.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{RESTART, Resources, dword, flag, policy};
use crate::resource::Effect;
use crate::tweaks::{DISABLED, feature_override};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Start {
    /// Start layout: room for pins versus recommendations. Used by the
    /// Windows 11 23H2/24H2 Start menu; the redesigned Start menu ignores it.
    pub layout: Option<Layout>,
    /// Show recently added apps.
    pub show_recently_added_apps: Option<bool>,
    /// Show most used apps.
    pub show_most_used_apps: Option<bool>,
    /// Show recommended files in Start, recent files in File Explorer, and
    /// items in Jump Lists.
    pub show_recommended_files: Option<bool>,
    /// Show recommendations for tips, shortcuts, new apps, and more.
    pub show_recommendations: Option<bool>,
    /// Show websites from your browsing history.
    pub show_websites: Option<bool>,
    /// Show account-related notifications.
    pub show_account_notifications: Option<bool>,
    /// "Show mobile device in Start": the Phone Link panel beside Start.
    pub show_mobile_device: Option<bool>,
    /// How the All apps list in Start is shown: by category, as a grid, or
    /// as a list (the View menu in All apps). Used by the redesigned Start
    /// menu.
    pub all_apps_view: Option<AllAppsView>,
    /// The Start menu layout from before the 2025 redesign, through a
    /// Windows feature override. A later Windows update may ignore it.
    /// Machine-wide: needs admin. Takes effect after a restart.
    pub classic_start_menu: Option<bool>,
    /// The "Recommended" section. Hiding it uses a policy Windows only
    /// honors in education environments, so it also marks the PC as one,
    /// which turns off Windows Spotlight on the lock screen. Machine-wide:
    /// needs admin.
    pub show_recommended_section: Option<bool>,
    /// The All apps list. `false` sets a user policy that removes it. Needs
    /// admin.
    pub show_all_apps: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Layout {
    Default,
    MorePins,
    MoreRecommendations,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AllAppsView {
    /// Apps grouped into categories (the Windows default).
    Category,
    Grid,
    List,
}

pub fn resources(start: &Start, out: &mut Resources) -> Result<()> {
    let restart_explorer = [Effect::RestartExplorer];
    if let Some(on) = start.classic_start_menu {
        // The Start menu redesign's feature flag, turned off.
        let state = on.then_some(DISABLED);
        feature_override(out, 47205210, state, &[RESTART])?;
    }
    if let Some(on) = start.show_recommended_section {
        for (key, name) in [
            (
                r"HKLM\SOFTWARE\Microsoft\PolicyManager\current\device\Start",
                "HideRecommendedSection",
            ),
            (
                r"HKLM\SOFTWARE\Microsoft\PolicyManager\current\device\Education",
                "IsEducationEnvironment",
            ),
            (
                r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Explorer",
                "HideRecommendedSection",
            ),
        ] {
            policy(out, on, key, name, 1, &restart_explorer)?;
        }
    }
    if let Some(on) = start.show_all_apps {
        policy(
            out,
            on,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer",
            "NoStartMenuMorePrograms",
            1,
            &restart_explorer,
        )?;
    }

    const ADVANCED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const START: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Start";
    let tray = [Effect::SettingChange("TraySettings")];

    if let Some(layout) = start.layout {
        let value = match layout {
            Layout::Default => 0,
            Layout::MorePins => 1,
            Layout::MoreRecommendations => 2,
        };
        dword(out, ADVANCED, "Start_Layout", value, &tray)?;
    }
    if let Some(view) = start.all_apps_view {
        let value = match view {
            AllAppsView::Category => 0,
            AllAppsView::Grid => 1,
            AllAppsView::List => 2,
        };
        dword(out, START, "AllAppsViewMode", value, &tray)?;
    }
    if let Some(show) = start.show_mobile_device {
        dword(
            out,
            &format!(r"{START}\Companions\Microsoft.YourPhone_8wekyb3d8bbwe"),
            "IsEnabled",
            flag(show),
            &tray,
        )?;
    }
    let flags = [
        (start.show_recently_added_apps, START, "ShowRecentList"),
        (start.show_most_used_apps, START, "ShowFrequentList"),
        (start.show_recommended_files, ADVANCED, "Start_TrackDocs"),
        (
            start.show_recommendations,
            ADVANCED,
            "Start_IrisRecommendations",
        ),
        (start.show_websites, ADVANCED, "Start_RecoPersonalizedSites"),
        (
            start.show_account_notifications,
            ADVANCED,
            "Start_AccountNotifications",
        ),
    ];
    for (option, key, name) in flags {
        if let Some(on) = option {
            dword(out, key, name, flag(on), &tray)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_start() {
        let config = Config::parse(
            "settings:
  start:
    layout: morePins
    showRecentlyAddedApps: false
    showMostUsedApps: false
    showRecommendedFiles: false
    showRecommendations: false
    showWebsites: false
    showAccountNotifications: false
    showMobileDevice: false
    allAppsView: list
",
        )
        .unwrap();
        let start = config.settings.start.unwrap();
        assert_eq!(start.layout, Some(Layout::MorePins));
        assert_eq!(start.show_most_used_apps, Some(false));
        assert_eq!(start.all_apps_view, Some(AllAppsView::List));
        let mut out = Vec::new();
        resources(&start, &mut out).unwrap();
        assert_eq!(out.len(), 9);

        assert!(Config::parse("settings:\n  start:\n    layout: compact\n").is_err());
        assert!(Config::parse("settings:\n  start:\n    showRecent: false\n").is_err());
    }
}
