//! `settings.ai`: AI features across Windows and its apps, all set through
//! policies.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{RESTART, Resources, absent, policy, string};
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Ai {
    /// Recall: saving snapshots of the screen, on Copilot+ PCs. `false` sets
    /// policies that turn off snapshots and remove Recall, and unpins it
    /// from the taskbar. Machine-wide: needs admin.
    pub enable_recall: Option<bool>,
    /// Click to Do: actions on what's on screen, on Copilot+ PCs.
    /// Machine-wide: needs admin.
    pub enable_click_to_do: Option<bool>,
    /// Copilot in Windows. `false` sets policies that turn off the older
    /// built-in Copilot, and hides "Ask Copilot" from Explorer's
    /// right-click menu. The Copilot app itself is a package: remove it in
    /// `packages`. Needs admin.
    pub enable_copilot: Option<bool>,
    /// AI features in Notepad (Rewrite, Summarize). Machine-wide: needs
    /// admin.
    pub enable_notepad_ai: Option<bool>,
    /// AI features in Paint (Cocreator, Generative fill, Generative erase,
    /// Image creator, Remove background). Machine-wide: needs admin.
    pub enable_paint_ai: Option<bool>,
}

const WINDOWS_AI: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsAI";

pub fn resources(ai: &Ai, out: &mut Resources) -> Result<()> {
    let explorer = [Effect::RestartExplorer];
    if let Some(on) = ai.enable_recall {
        policy(out, on, WINDOWS_AI, "DisableAIDataAnalysis", 1, &[])?;
        policy(out, on, WINDOWS_AI, "AllowRecallEnablement", 0, &[RESTART])?;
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
    if let Some(on) = ai.enable_click_to_do {
        policy(out, on, WINDOWS_AI, "DisableClickToDo", 1, &[])?;
    }
    if let Some(on) = ai.enable_copilot {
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
    if let Some(on) = ai.enable_notepad_ai {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\WindowsNotepad",
            "DisableAIFeatures",
            1,
            &[],
        )?;
    }
    if let Some(on) = ai.enable_paint_ai {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    #[test]
    fn parses_ai() {
        let config = Config::parse(
            "settings:\n  ai:\n    enableRecall: false\n    enableClickToDo: false\n    \
             enableCopilot: false\n    enableNotepadAi: false\n    enablePaintAi: false\n",
        )
        .unwrap();
        let ai = config.settings.ai.unwrap();
        let mut out = Vec::new();
        super::resources(&ai, &mut out).unwrap();
        assert_eq!(out.len(), 14);
    }
}
