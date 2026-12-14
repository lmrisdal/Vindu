//! `settings.gaming`: Gaming > Game Bar, Captures, Game Mode and Xbox mode.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_norway::{Mapping, Value};

use super::{Resources, absent, dword, flag};
use crate::resource::Effect;
use crate::xbox_mode::{HomeApp, XboxMode};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Gaming {
    /// Game Bar: "Allow your controller to open Game Bar" (the Xbox button).
    pub open_game_bar_with_controller: Option<bool>,
    /// Game recording with Game Bar (clips, screenshots, broadcasts). This is
    /// the Windows 10 switch "Record game clips, screenshots, and broadcast
    /// using Game Bar"; Windows 11 has no switch for it but still honors it.
    /// `false` turns off capturing; Win+G still opens Game Bar.
    pub enable_game_recording: Option<bool>,
    /// "Game Mode": prioritize the game that is running.
    pub enable_game_mode: Option<bool>,
    /// Captures: "Record what happened" (keep recording in the background so
    /// the last moments can be saved).
    pub record_what_happened: Option<bool>,
    /// Captures: "Capture audio when recording a game".
    pub capture_audio: Option<bool>,
    /// Captures: turn the microphone on by default when recording.
    pub capture_microphone: Option<bool>,
    /// Captures: "Capture mouse cursor when recording a game".
    pub capture_mouse_cursor: Option<bool>,
    /// Which Xbox mode Windows offers, with its feature flags. Machine-wide:
    /// needs admin. Takes effect after a restart.
    pub xbox_mode: Option<XboxMode>,
    /// Xbox mode: "Choose home app", the app Xbox mode opens, by its name in
    /// that list or its ID (AUMID). `xbox` is the Xbox app; `none` is no
    /// home app. Only has an effect with `xboxMode: handheld`. Default: the
    /// Xbox app, or `none` with `xboxMode: off`.
    #[schemars(example = &"xbox", example = &"none")]
    pub xbox_mode_home_app: Option<String>,
    /// Xbox mode: start in Xbox mode when you sign in, instead of the
    /// desktop. Needs a home app and `xboxMode: handheld`.
    pub start_in_xbox_mode: Option<bool>,
    /// Xbox mode: "Show XBOX mode in Task View". Counts as `false` with
    /// `xboxMode: off`.
    pub show_xbox_mode_in_task_view: Option<bool>,
    /// Xbox mode: the confirmation when entering Xbox mode. `false` skips
    /// it, as if it had been answered with "remember" ticked.
    pub confirm_enter_xbox_mode: Option<bool>,
    /// Xbox mode: the confirmation when leaving Xbox mode. `false` skips it,
    /// as if it had been answered with "remember" ticked.
    pub confirm_exit_xbox_mode: Option<bool>,
}

/// Options that depend on others, as they take effect: with `xboxMode: off`
/// there is no Xbox mode to show in Task View.
pub fn effective(options: &mut Mapping) {
    if options.get("xboxMode").and_then(Value::as_str) == Some("off")
        && options.contains_key("showXboxModeInTaskView")
    {
        options.insert("showXboxModeInTaskView".into(), false.into());
    }
}

pub fn resources(gaming: &Gaming, out: &mut Resources) -> Result<()> {
    const GAME_BAR: &str = r"HKCU\Software\Microsoft\GameBar";
    const GAME_DVR: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR";

    if let Some(on) = gaming.open_game_bar_with_controller {
        dword(out, GAME_BAR, "UseNexusForGameBarEnabled", flag(on), &[])?;
    }
    if let Some(on) = gaming.enable_game_recording {
        let note = [Effect::Note(
            "Game recording changes fully take effect after you sign out.",
        )];
        dword(out, GAME_DVR, "AppCaptureEnabled", flag(on), &note)?;
        dword(
            out,
            r"HKCU\System\GameConfigStore",
            "GameDVR_Enabled",
            flag(on),
            &note,
        )?;
    }
    if let Some(on) = gaming.enable_game_mode {
        dword(out, GAME_BAR, "AutoGameModeEnabled", flag(on), &[])?;
    }
    let captures = [
        (gaming.record_what_happened, "HistoricalCaptureEnabled"),
        (gaming.capture_audio, "AudioCaptureEnabled"),
        (gaming.capture_microphone, "MicrophoneCaptureEnabled"),
        (gaming.capture_mouse_cursor, "CursorCaptureEnabled"),
    ];
    for (option, name) in captures {
        if let Some(on) = option {
            dword(out, GAME_DVR, name, flag(on), &[])?;
        }
    }

    const GAMING: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\GamingConfiguration";
    if let Some(app) = &gaming.xbox_mode_home_app {
        out.push(Box::new(HomeApp { app: app.clone() }));
    }
    if let Some(on) = gaming.start_in_xbox_mode {
        dword(out, GAMING, "StartupToGamingHome", flag(on), &[])?;
    }
    if let Some(on) = gaming.show_xbox_mode_in_task_view {
        dword(out, GAMING, "ShowOnDesktopSwitcher", flag(on), &[])?;
    }
    // Answers Windows keeps for its Xbox mode dialogs, each of which comes
    // in two variants; no value means ask. `_Config` 2 is what the Xbox Full
    // Screen Experience Tool writes to skip entering.
    let dialogs = format!(r"{GAMING}\SystemDialogResults");
    let answers = [
        (
            gaming.confirm_enter_xbox_mode,
            "EnterGamingPostureConfirmation",
            1,
        ),
        (
            gaming.confirm_enter_xbox_mode,
            "EnterGamingPostureConfirmation_NoReboot",
            1,
        ),
        (
            gaming.confirm_enter_xbox_mode,
            "EnterGamingPostureConfirmation_Config",
            2,
        ),
        (
            gaming.confirm_exit_xbox_mode,
            "ExitGamingPostureConfirmation",
            1,
        ),
        (
            gaming.confirm_exit_xbox_mode,
            "ExitGamingPostureConfirmation_Minimal",
            1,
        ),
    ];
    for (on, name, skip) in answers {
        match on {
            Some(true) => absent(out, &dialogs, name, &[])?,
            Some(false) => dword(out, &dialogs, name, skip, &[])?,
            None => {}
        }
    }
    if let Some(mode) = gaming.xbox_mode {
        crate::xbox_mode::resources(mode, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use serde_norway::Value;

    #[test]
    fn parses_gaming() {
        let config = Config::parse(
            "settings:
  gaming:
    openGameBarWithController: false
    enableGameRecording: false
    enableGameMode: true
    recordWhatHappened: false
    captureAudio: true
    captureMicrophone: false
    captureMouseCursor: true
    xboxModeHomeApp: xbox
    startInXboxMode: true
    showXboxModeInTaskView: true
    confirmEnterXboxMode: false
    confirmExitXboxMode: false
",
        )
        .unwrap();
        let gaming = config.settings.gaming.unwrap();
        let mut out = Vec::new();
        super::resources(&gaming, &mut out).unwrap();
        assert_eq!(out.len(), 16);
    }

    #[test]
    fn hides_xbox_mode_in_task_view_when_off() {
        let mut options: serde_norway::Mapping =
            serde_norway::from_str("{ xboxMode: off, showXboxModeInTaskView: true }").unwrap();
        super::effective(&mut options);
        assert_eq!(options["showXboxModeInTaskView"], Value::Bool(false));
        let mut options: serde_norway::Mapping =
            serde_norway::from_str("{ xboxMode: pc, showXboxModeInTaskView: true }").unwrap();
        super::effective(&mut options);
        assert_eq!(options["showXboxModeInTaskView"], Value::Bool(true));
    }

    #[test]
    fn rejects_non_boolean() {
        assert!(Config::parse("settings: { gaming: { enableGameMode: maybe } }").is_err());
    }
}
