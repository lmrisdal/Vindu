//! `settings.explorer`: File Explorer > Folder Options, and Settings > System >
//! For developers > File Explorer.
//!
//! Value names and checked/unchecked values follow the Folder Options
//! definitions under
//! `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Advanced\Folder`
//! and `...\NavPane`.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, absent_key, dword, flag, string};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Explorer {
    /// Show file extensions such as `.txt`.
    pub show_file_extensions: Option<bool>,
    /// Show hidden files and folders.
    pub show_hidden: Option<bool>,
    /// Show protected operating system files (the inverse of "Hide protected
    /// operating system files").
    pub show_protected_system_files: Option<bool>,
    /// What a new Explorer window opens to.
    pub launch_to: Option<LaunchTo>,
    /// "Decrease space between items (compact view)".
    pub compact_view: Option<bool>,
    /// "Use check boxes to select items".
    pub show_check_boxes: Option<bool>,
    /// "Display the full path in the title bar".
    pub show_full_path_in_title_bar: Option<bool>,
    /// Show recently used files in Home (Quick access).
    pub show_recent_files: Option<bool>,
    /// Show frequently used folders in Home (Quick access).
    pub show_frequent_folders: Option<bool>,
    /// Show files from Office.com in Home (Quick access).
    pub show_office_files: Option<bool>,
    /// "Show sync provider notifications" (e.g. OneDrive ads in Explorer).
    pub show_sync_provider_notifications: Option<bool>,
    /// "Show preview handlers in preview pane".
    pub show_preview_handlers: Option<bool>,
    /// "Show status bar" at the bottom of Explorer windows.
    pub show_status_bar: Option<bool>,
    /// Where drive letters appear next to drive names.
    pub drive_letters: Option<DriveLetters>,
    /// Show drives with no media, such as an empty card reader (the inverse
    /// of "Hide empty drives").
    pub show_empty_drives: Option<bool>,
    /// Show folder merge conflicts when copying (the inverse of "Hide folder
    /// merge conflicts").
    pub show_folder_merge_conflicts: Option<bool>,
    /// "Launch folder windows in a separate process".
    pub separate_process: Option<bool>,
    /// "Restore previous folder windows at logon".
    pub restore_previous_folders: Option<bool>,
    /// "Display file size information in folder tips".
    pub show_folder_size_in_tips: Option<bool>,
    /// "Show pop-up description for folder and desktop items".
    pub show_pop_up_descriptions: Option<bool>,
    /// "Show encrypted or compressed NTFS files in color".
    pub show_encrypted_or_compressed_in_color: Option<bool>,
    /// Show thumbnails (the inverse of "Always show icons, never
    /// thumbnails").
    pub show_thumbnails: Option<bool>,
    /// "Display file icon on thumbnails".
    pub show_file_icon_on_thumbnails: Option<bool>,
    /// "Use Sharing Wizard".
    pub enable_sharing_wizard: Option<bool>,
    /// "When typing into list view": select the matching item, or type into
    /// the search box.
    pub when_typing: Option<WhenTyping>,
    /// Navigation pane: "Show libraries".
    pub show_libraries: Option<bool>,
    /// Navigation pane: show Network.
    pub show_network: Option<bool>,
    /// Navigation pane: show Gallery.
    pub show_gallery: Option<bool>,
    /// Navigation pane: show Home.
    pub show_home: Option<bool>,
    /// Navigation pane: show OneDrive.
    pub show_one_drive: Option<bool>,
    /// Navigation pane: "Expand to open folder".
    pub expand_to_open_folder: Option<bool>,
    /// Navigation pane: "Show all folders".
    pub show_all_folders: Option<bool>,
    /// Navigation pane: "Always show availability status" for cloud files.
    pub show_availability_status: Option<bool>,
    /// The Windows 10 style right-click menu, with every entry shown instead
    /// of behind "Show more options". Takes effect after Explorer restarts,
    /// which `apply` offers to do.
    pub classic_context_menu: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LaunchTo {
    Home,
    ThisPc,
    Downloads,
    /// The OneDrive folder, when OneDrive is set up.
    OneDrive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DriveLetters {
    /// After the drive name, e.g. "Local Disk (C:)" (the Windows default).
    AfterName,
    /// Before the drive name, e.g. "(C:) Local Disk".
    BeforeName,
    /// Before the name for network drives only.
    NetworkBeforeName,
    /// Don't show drive letters.
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WhenTyping {
    /// Select the typed item in the view (the Windows default).
    SelectItem,
    /// Type into the search box.
    SearchBox,
}

pub fn resources(explorer: &Explorer, out: &mut Resources) -> Result<()> {
    if let Some(on) = explorer.classic_context_menu {
        // The second key keeps the classic menu on newer builds.
        for clsid in [
            "{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}",
            "{51668040-5e31-4023-bbe3-149163bd80f1}",
        ] {
            let key = format!(r"HKCU\Software\Classes\CLSID\{clsid}");
            let restart = [Effect::RestartExplorer];
            if on {
                string(out, &format!(r"{key}\InprocServer32"), "", "", &restart)?;
            } else {
                absent_key(out, &key, &restart)?;
            }
        }
    }

    const EXPLORER: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer";
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    const CABINET: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\CabinetState";
    let restart = [Effect::RestartExplorer];

    if let Some(show) = explorer.show_file_extensions {
        dword(out, KEY, "HideFileExt", if show { 0 } else { 1 }, &restart)?;
    }
    if let Some(show) = explorer.show_hidden {
        dword(out, KEY, "Hidden", if show { 1 } else { 2 }, &restart)?;
    }
    if let Some(launch_to) = explorer.launch_to {
        let value = match launch_to {
            LaunchTo::ThisPc => 1,
            LaunchTo::Home => 2,
            LaunchTo::Downloads => 3,
            LaunchTo::OneDrive => 4,
        };
        dword(out, KEY, "LaunchTo", value, &restart)?;
    }
    if let Some(letters) = explorer.drive_letters {
        let value = match letters {
            DriveLetters::AfterName => 0,
            DriveLetters::NetworkBeforeName => 1,
            DriveLetters::Hidden => 2,
            DriveLetters::BeforeName => 4,
        };
        dword(out, EXPLORER, "ShowDriveLettersFirst", value, &restart)?;
    }
    if let Some(typing) = explorer.when_typing {
        let value = match typing {
            WhenTyping::SelectItem => 0,
            WhenTyping::SearchBox => 1,
        };
        dword(out, KEY, "TypeAhead", value, &restart)?;
    }

    // Plain on/off values: (option, key, value name, value is "show" (true)
    // or "hide" (false)).
    let toggles = [
        (
            explorer.show_protected_system_files,
            KEY,
            "ShowSuperHidden",
            true,
        ),
        (explorer.compact_view, KEY, "UseCompactMode", true),
        (explorer.show_check_boxes, KEY, "AutoCheckSelect", true),
        (
            explorer.show_full_path_in_title_bar,
            CABINET,
            "FullPath",
            true,
        ),
        (explorer.show_recent_files, EXPLORER, "ShowRecent", true),
        (
            explorer.show_frequent_folders,
            EXPLORER,
            "ShowFrequent",
            true,
        ),
        (
            explorer.show_office_files,
            EXPLORER,
            "ShowCloudFilesInQuickAccess",
            true,
        ),
        (
            explorer.show_sync_provider_notifications,
            KEY,
            "ShowSyncProviderNotifications",
            true,
        ),
        (
            explorer.show_preview_handlers,
            KEY,
            "ShowPreviewHandlers",
            true,
        ),
        (explorer.show_status_bar, KEY, "ShowStatusBar", true),
        (
            explorer.show_empty_drives,
            KEY,
            "HideDrivesWithNoMedia",
            false,
        ),
        (
            explorer.show_folder_merge_conflicts,
            KEY,
            "HideMergeConflicts",
            false,
        ),
        (explorer.separate_process, KEY, "SeparateProcess", true),
        (
            explorer.restore_previous_folders,
            KEY,
            "PersistBrowsers",
            true,
        ),
        (
            explorer.show_folder_size_in_tips,
            KEY,
            "FolderContentsInfoTip",
            true,
        ),
        (explorer.show_pop_up_descriptions, KEY, "ShowInfoTip", true),
        (
            explorer.show_encrypted_or_compressed_in_color,
            KEY,
            "ShowEncryptCompressedColor",
            true,
        ),
        (explorer.show_thumbnails, KEY, "IconsOnly", false),
        (
            explorer.show_file_icon_on_thumbnails,
            KEY,
            "ShowTypeOverlay",
            true,
        ),
        (explorer.enable_sharing_wizard, KEY, "SharingWizardOn", true),
        (
            explorer.expand_to_open_folder,
            KEY,
            "NavPaneExpandToCurrentFolder",
            true,
        ),
        (
            explorer.show_all_folders,
            KEY,
            "NavPaneShowAllFolders",
            true,
        ),
        (
            explorer.show_availability_status,
            KEY,
            "NavPaneShowAllCloudStates",
            true,
        ),
    ];
    for (option, key, name, positive) in toggles {
        if let Some(on) = option {
            dword(out, key, name, flag(on == positive), &restart)?;
        }
    }

    // Navigation pane entries: a per-user override of the shell folder's
    // `System.IsPinnedToNameSpaceTree`.
    let nav_pane = [
        (
            explorer.show_libraries,
            "{031E4825-7B94-4dc3-B131-E946B44C8DD5}",
        ),
        (
            explorer.show_network,
            "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}",
        ),
        (
            explorer.show_gallery,
            "{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}",
        ),
        (explorer.show_home, "{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"),
        (
            explorer.show_one_drive,
            "{018D5C66-4533-4307-9B53-224DE2ED1FE6}",
        ),
    ];
    for (option, clsid) in nav_pane {
        if let Some(show) = option {
            let key = format!(r"HKCU\Software\Classes\CLSID\{clsid}");
            dword(
                out,
                &key,
                "System.IsPinnedToNameSpaceTree",
                flag(show),
                &restart,
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parses_all_options() {
        let cfg = Config::parse(
            "settings:
  explorer:
    showFileExtensions: true
    showHidden: true
    showProtectedSystemFiles: false
    launchTo: thisPc
    compactView: true
    showCheckBoxes: false
    showFullPathInTitleBar: true
    showRecentFiles: false
    showFrequentFolders: false
    showOfficeFiles: false
    showSyncProviderNotifications: false
    showPreviewHandlers: true
    showStatusBar: true
    driveLetters: beforeName
    showEmptyDrives: false
    showFolderMergeConflicts: true
    separateProcess: true
    restorePreviousFolders: true
    showFolderSizeInTips: true
    showPopUpDescriptions: true
    showEncryptedOrCompressedInColor: true
    showThumbnails: true
    showFileIconOnThumbnails: true
    enableSharingWizard: false
    whenTyping: searchBox
    showLibraries: true
    showNetwork: false
    showGallery: false
    showHome: true
    showOneDrive: false
    expandToOpenFolder: true
    showAllFolders: false
    showAvailabilityStatus: true
",
        )
        .unwrap();
        let explorer = cfg.settings.explorer.unwrap();
        assert_eq!(explorer.drive_letters, Some(DriveLetters::BeforeName));
        assert_eq!(explorer.when_typing, Some(WhenTyping::SearchBox));
        assert_eq!(explorer.show_empty_drives, Some(false));
        let mut out = Resources::new();
        resources(&explorer, &mut out).unwrap();
        assert_eq!(out.len(), 33);
    }

    #[test]
    fn rejects_bad_drive_letters() {
        let err = Config::parse("settings: { explorer: { driveLetters: first } }\n");
        assert!(err.is_err());
    }
}
