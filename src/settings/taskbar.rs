//! `settings.taskbar`: Settings > Personalization > Taskbar.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Taskbar {
    /// Taskbar position on the screen. Top, left and right need Windows 11
    /// 25H2 or later with the "Taskbar position" setting.
    pub position: Option<Position>,
    /// Taskbar alignment: icons on the left or centered.
    pub alignment: Option<Alignment>,
    /// How Search appears on the taskbar.
    pub search: Option<SearchBox>,
    /// Show the Task view button.
    pub show_task_view: Option<bool>,
    /// Show the Copilot button. Only Windows builds that still have the
    /// Copilot taskbar button (23H2) use this.
    pub show_copilot: Option<bool>,
    /// Combine taskbar buttons and hide labels, on the main taskbar.
    pub combine_buttons: Option<Combine>,
    /// Combine taskbar buttons and hide labels, on other taskbars.
    pub combine_buttons_other_taskbars: Option<Combine>,
    /// Show my taskbar on all displays.
    pub show_on_all_displays: Option<bool>,
    /// When using multiple displays, which taskbars show an app's button.
    pub show_apps_on: Option<ShowAppsOn>,
    /// Automatically hide the taskbar.
    pub auto_hide: Option<bool>,
    /// Show seconds in the system tray clock.
    pub show_seconds_in_clock: Option<bool>,
    /// Show "End task" when you right-click an app on the taskbar.
    pub show_end_task: Option<bool>,
    /// Show badges (such as unread counts) on taskbar apps.
    pub show_badges: Option<bool>,
    /// Show flashing on taskbar apps that want attention.
    pub show_flashing: Option<bool>,
    /// Share any window from my taskbar (in calls in Teams and similar apps).
    pub share_any_window: Option<bool>,
    /// Select the far corner of the taskbar to show the desktop.
    pub show_desktop_from_corner: Option<bool>,
    /// Show recent searches when you hover over the search icon.
    pub show_recent_searches_on_hover: Option<bool>,
    /// Widgets (news and interests). `false` sets a policy that turns them
    /// off and removes the taskbar button. Machine-wide: needs admin.
    pub enable_widgets: Option<bool>,
    /// Clicking the button of an app with several windows switches to its
    /// last active window, instead of showing thumbnails; clicking again
    /// cycles through them.
    pub click_opens_last_window: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Alignment {
    Left,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Position {
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SearchBox {
    /// No search on the taskbar.
    Hidden,
    /// Search icon only.
    Icon,
    /// Search icon and label.
    IconAndLabel,
    /// Search box.
    Box,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Combine {
    Always,
    WhenFull,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ShowAppsOn {
    /// All taskbars.
    AllTaskbars,
    /// Main taskbar and the taskbar where the window is open.
    MainAndWhereOpen,
    /// Only the taskbar where the window is open.
    WhereOpen,
}

pub fn resources(taskbar: &Taskbar, out: &mut Resources) -> Result<()> {
    if let Some(on) = taskbar.enable_widgets {
        // Windows blocks writing this one to the registry directly.
        out.push(Box::new(crate::group_policy::MachinePolicy::new(
            r"HKLM\SOFTWARE\Policies\Microsoft\Dsh",
            "AllowNewsAndInterests",
            (!on).then_some(0),
            &[Effect::RestartExplorer],
        )?));
    }
    if let Some(on) = taskbar.click_opens_last_window {
        dword(
            out,
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
            "LastActiveClick",
            flag(on),
            &[Effect::RestartExplorer],
        )?;
    }

    const ADVANCED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const SEARCH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search";
    const DEVELOPER: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings";
    let tray = [Effect::SettingChange("TraySettings")];

    if let Some(alignment) = taskbar.alignment {
        let value = match alignment {
            Alignment::Left => 0,
            Alignment::Center => 1,
        };
        dword(out, ADVANCED, "TaskbarAl", value, &tray)?;
    }
    if let Some(position) = taskbar.position {
        let value = match position {
            Position::Left => 0,
            Position::Top => 1,
            Position::Right => 2,
            Position::Bottom => 3,
        };
        // Explorer only reads the position when it starts.
        dword(
            out,
            ADVANCED,
            "TaskbarLocation",
            value,
            &[Effect::RestartExplorer],
        )?;
    }
    if let Some(search) = taskbar.search {
        let value = match search {
            SearchBox::Hidden => 0,
            SearchBox::Icon => 1,
            SearchBox::Box => 2,
            SearchBox::IconAndLabel => 3,
        };
        dword(out, SEARCH, "SearchboxTaskbarMode", value, &tray)?;
    }
    let flags = [
        (taskbar.show_task_view, ADVANCED, "ShowTaskViewButton"),
        (taskbar.show_copilot, ADVANCED, "ShowCopilotButton"),
        (taskbar.show_on_all_displays, ADVANCED, "MMTaskbarEnabled"),
        (
            taskbar.show_seconds_in_clock,
            ADVANCED,
            "ShowSecondsInSystemClock",
        ),
        (taskbar.show_end_task, DEVELOPER, "TaskbarEndTask"),
        (taskbar.show_badges, ADVANCED, "TaskbarBadges"),
        (taskbar.show_flashing, ADVANCED, "TaskbarFlashing"),
        (taskbar.share_any_window, ADVANCED, "TaskbarSn"),
        (taskbar.show_desktop_from_corner, ADVANCED, "TaskbarSd"),
        (taskbar.show_recent_searches_on_hover, ADVANCED, "TaskbarSh"),
    ];
    for (option, key, name) in flags {
        if let Some(on) = option {
            dword(out, key, name, flag(on), &tray)?;
        }
    }
    let combine = [
        (taskbar.combine_buttons, "TaskbarGlomLevel"),
        (taskbar.combine_buttons_other_taskbars, "MMTaskbarGlomLevel"),
    ];
    for (option, name) in combine {
        if let Some(combine) = option {
            let value = match combine {
                Combine::Always => 0,
                Combine::WhenFull => 1,
                Combine::Never => 2,
            };
            dword(out, ADVANCED, name, value, &tray)?;
        }
    }
    if let Some(show_apps_on) = taskbar.show_apps_on {
        let value = match show_apps_on {
            ShowAppsOn::AllTaskbars => 0,
            ShowAppsOn::MainAndWhereOpen => 1,
            ShowAppsOn::WhereOpen => 2,
        };
        dword(out, ADVANCED, "MMTaskbarMode", value, &tray)?;
    }
    if let Some(on) = taskbar.auto_hide {
        out.push(Box::new(AutoHide(on)));
    }
    Ok(())
}

/// "Automatically hide the taskbar", through the app bar API. Explorer keeps
/// this in a binary blob (`StuckRects3`), so it is not set in the registry.
struct AutoHide(bool);

impl Resource for AutoHide {
    fn label(&self) -> String {
        "taskbar auto-hide".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = appbar::state()? & appbar::AUTOHIDE != 0;
        Ok(if current == self.0 {
            Status::Ok
        } else {
            Status::Change {
                from: Some(current.to_string()),
                to: self.0.to_string(),
            }
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let state = appbar::state()?;
        let state = if self.0 {
            state | appbar::AUTOHIDE
        } else {
            state & !appbar::AUTOHIDE
        };
        appbar::set_state(state)
    }
}

mod appbar {
    use anyhow::{Result, bail};
    use windows_sys::Win32::UI::Shell::{
        ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    pub const AUTOHIDE: u32 = ABS_AUTOHIDE;

    fn data() -> Result<APPBARDATA> {
        let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        // SAFETY: `class` is a NUL-terminated UTF-16 string that outlives the call.
        let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            bail!("the taskbar is not running");
        }
        Ok(APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            ..Default::default()
        })
    }

    /// The taskbar's `ABS_*` state bits.
    pub fn state() -> Result<u32> {
        let mut data = data()?;
        // SAFETY: `data` is a valid, initialized APPBARDATA.
        Ok(unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } as u32)
    }

    pub fn set_state(wanted: u32) -> Result<()> {
        let mut data = data()?;
        data.lParam = wanted as isize;
        // SAFETY: `data` is a valid, initialized APPBARDATA.
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
        if state()? & AUTOHIDE != wanted & AUTOHIDE {
            bail!("the taskbar did not accept the auto-hide change");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_taskbar() {
        let config = Config::parse(
            "settings:
  taskbar:
    position: right
    alignment: left
    search: iconAndLabel
    showTaskView: false
    showCopilot: false
    combineButtons: whenFull
    combineButtonsOtherTaskbars: never
    showOnAllDisplays: true
    showAppsOn: whereOpen
    autoHide: false
    showSecondsInClock: true
    showEndTask: true
    showBadges: true
    showFlashing: false
    shareAnyWindow: false
    showDesktopFromCorner: true
    showRecentSearchesOnHover: false
",
        )
        .unwrap();
        let taskbar = config.settings.taskbar.unwrap();
        assert_eq!(taskbar.position, Some(Position::Right));
        assert_eq!(taskbar.alignment, Some(Alignment::Left));
        assert_eq!(taskbar.search, Some(SearchBox::IconAndLabel));
        assert_eq!(taskbar.combine_buttons, Some(Combine::WhenFull));
        assert_eq!(taskbar.show_apps_on, Some(ShowAppsOn::WhereOpen));
        let mut out = Vec::new();
        resources(&taskbar, &mut out).unwrap();
        assert_eq!(out.len(), 17);

        assert!(Config::parse("settings:\n  taskbar:\n    alignment: right\n").is_err());
        assert!(Config::parse("settings:\n  taskbar:\n    search: bar\n").is_err());
        assert!(Config::parse("settings:\n  taskbar:\n    position: middle\n").is_err());
    }
}
