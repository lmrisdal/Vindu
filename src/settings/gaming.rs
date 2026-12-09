//! `settings.gaming`: Gaming > Game Bar, Captures and Game Mode.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag};
use crate::resource::Effect;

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
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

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
",
        )
        .unwrap();
        let gaming = config.settings.gaming.unwrap();
        let mut out = Vec::new();
        super::resources(&gaming, &mut out).unwrap();
        assert_eq!(out.len(), 8);
    }

    #[test]
    fn rejects_non_boolean() {
        assert!(Config::parse("settings: { gaming: { enableGameMode: maybe } }").is_err());
    }
}
