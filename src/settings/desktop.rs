//! `settings.desktop`: desktop icons (Personalization > Themes > Desktop icon
//! settings) and the desktop's View menu.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Desktop {
    /// Show desktop icons at all (right-click the desktop > View > "Show
    /// desktop icons").
    pub show_icons: Option<bool>,
    /// Show the "This PC" (Computer) icon on the desktop.
    pub show_computer: Option<bool>,
    /// Show the user's files (your user folder) icon on the desktop.
    pub show_user_files: Option<bool>,
    /// Show the Network icon on the desktop.
    pub show_network: Option<bool>,
    /// Show the Recycle Bin icon on the desktop.
    pub show_recycle_bin: Option<bool>,
    /// Show the Control Panel icon on the desktop.
    pub show_control_panel: Option<bool>,
    /// Show the "Learn about this picture" icon on the desktop while the
    /// background is Windows Spotlight.
    pub show_spotlight_icon: Option<bool>,
    /// Show the Windows edition and build number in the bottom-right corner of
    /// the desktop.
    pub show_windows_version: Option<bool>,
}

/// Desktop icon CLSIDs, as used by Desktop icon settings.
const COMPUTER: &str = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const USER_FILES: &str = "{59031a47-3f72-44a7-89c5-5595fe6b30ee}";
const NETWORK: &str = "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";
const RECYCLE_BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";
const CONTROL_PANEL: &str = "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
const SPOTLIGHT: &str = "{2cc5ca98-6485-489a-920e-b3e88a6ccce3}";

pub fn resources(desktop: &Desktop, out: &mut Resources) -> Result<()> {
    const ADVANCED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const ICONS: &str =
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel";
    let restart = [Effect::RestartExplorer];
    let refresh = [Effect::Run {
        name: "refresh the desktop",
        run: refresh_desktop,
    }];

    if let Some(show) = desktop.show_icons {
        dword(out, ADVANCED, "HideIcons", flag(!show), &restart)?;
    }
    for (show, clsid) in [
        (desktop.show_computer, COMPUTER),
        (desktop.show_user_files, USER_FILES),
        (desktop.show_network, NETWORK),
        (desktop.show_recycle_bin, RECYCLE_BIN),
        (desktop.show_control_panel, CONTROL_PANEL),
        (desktop.show_spotlight_icon, SPOTLIGHT),
    ] {
        if let Some(show) = show {
            // The value hides the icon: 1 hidden, 0 shown.
            dword(out, ICONS, clsid, flag(!show), &refresh)?;
        }
    }
    if let Some(show) = desktop.show_windows_version {
        dword(
            out,
            r"HKCU\Control Panel\Desktop",
            "PaintDesktopVersion",
            flag(show),
            &restart,
        )?;
    }
    Ok(())
}

/// Tells Explorer to redraw the desktop so icon changes show up.
fn refresh_desktop() -> Result<()> {
    use windows_sys::Win32::UI::Shell::{
        SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST, SHChangeNotify,
    };
    // SAFETY: SHCNE_ASSOCCHANGED takes no items; both pointers may be null.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as _,
            SHCNF_IDLIST | SHCNF_FLUSH,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn parses_desktop() {
        let config = Config::parse(
            "settings:\n  desktop:\n    showIcons: true\n    showComputer: true\n    \
             showUserFiles: false\n    showNetwork: false\n    showRecycleBin: true\n    \
             showControlPanel: false\n    showSpotlightIcon: false\n    showWindowsVersion: false\n",
        )
        .unwrap();
        let desktop = config.settings.desktop.unwrap();
        assert_eq!(desktop.show_computer, Some(true));
        assert_eq!(desktop.show_control_panel, Some(false));
        let mut out = Vec::new();
        super::resources(&desktop, &mut out).unwrap();
        assert_eq!(out.len(), 8);

        assert!(Config::parse("settings:\n  desktop:\n    showThisPc: true\n").is_err());
    }
}
