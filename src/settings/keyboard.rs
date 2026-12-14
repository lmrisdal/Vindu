//! `settings.keyboard`: Bluetooth & devices > Typing, Keyboard Properties and
//! the input language hot keys.

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_SETKEYBOARDDELAY, SPI_SETKEYBOARDSPEED, SPI_SETLANGTOGGLE, SetCaretBlinkTime,
};

use super::{Resources, dword, flag, in_range, string};
use crate::registry::RegistryBits;
use crate::resource::Effect;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Keyboard {
    /// Character repeat "Repeat delay", 0 (shortest, about 250 ms) to 3
    /// (longest, about 1 second). Windows default: 1.
    pub repeat_delay: Option<u32>,
    /// Character repeat "Repeat rate", 0 (slowest, about 2.5 per second) to
    /// 31 (fastest, about 30 per second). Windows default: 31.
    pub repeat_rate: Option<u32>,
    /// "Cursor blink rate": milliseconds between blinks, 200 (fast) to 1200
    /// (slow), or `none` for a cursor that doesn't blink. Windows default: 530.
    pub cursor_blink_rate: Option<CursorBlinkRate>,
    /// Typing > "Autocorrect misspelled words".
    pub autocorrect_misspelled_words: Option<bool>,
    /// Typing > "Highlight misspelled words".
    pub highlight_misspelled_words: Option<bool>,
    /// Typing > "Show text suggestions when typing on the software keyboard".
    pub show_text_suggestions_on_software_keyboard: Option<bool>,
    /// Typing > "Show text suggestions when typing on the physical keyboard".
    pub show_text_suggestions_on_physical_keyboard: Option<bool>,
    /// Keyboard > "Use the Print screen key to open screen capture" (Snipping
    /// Tool). Takes effect after you sign out.
    pub print_screen_opens_snipping_tool: Option<bool>,
    /// Input language hot keys > "Between input languages".
    pub input_language_hotkey: Option<Hotkey>,
    /// Input language hot keys > "Switch Keyboard Layout" (between layouts of
    /// the same language). Must differ from `inputLanguageHotkey`.
    pub keyboard_layout_hotkey: Option<Hotkey>,
    /// Num Lock on at startup, on the sign-in screen (needs admin) and for
    /// this user.
    pub num_lock_on_startup: Option<bool>,
}

/// A number of milliseconds, or no blinking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum CursorBlinkRate {
    Milliseconds(u32),
    None(NoBlink),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NoBlink {
    None,
}

/// A hot key for switching input languages or keyboard layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Hotkey {
    /// Left Alt + Shift.
    LeftAltShift,
    /// Ctrl + Shift.
    CtrlShift,
    /// The grave accent key (`` ` ``), on layouts that have it.
    GraveAccent,
    /// Not assigned.
    None,
}

impl Hotkey {
    /// The value under `HKCU\Keyboard Layout\Toggle`.
    fn value(self) -> &'static str {
        match self {
            Hotkey::LeftAltShift => "1",
            Hotkey::CtrlShift => "2",
            Hotkey::None => "3",
            Hotkey::GraveAccent => "4",
        }
    }
}

pub fn resources(keyboard: &Keyboard, out: &mut Resources) -> Result<()> {
    if let Some(on) = keyboard.num_lock_on_startup {
        // A number stored as text; bit 1 is Num Lock. Windows ships with
        // 2147483648 (a high flag bit) on the sign-in screen, so only that
        // bit is compared and set.
        for key in [
            r"HKU\.DEFAULT\Control Panel\Keyboard",
            r"HKCU\Control Panel\Keyboard",
        ] {
            let bits = RegistryBits::text(key, "InitialKeyboardIndicators", 2, 2 * flag(on))?;
            out.push(Box::new(bits));
        }
    }

    const KEYBOARD: &str = r"HKCU\Control Panel\Keyboard";
    const TABLET_TIP: &str = r"HKCU\Software\Microsoft\TabletTip\1.7";
    const TOGGLE: &str = r"HKCU\Keyboard Layout\Toggle";

    if let Some(delay) = keyboard.repeat_delay {
        let delay = in_range("settings.keyboard.repeatDelay", delay, 0..=3)?;
        let live = Effect::SystemParameter {
            action: SPI_SETKEYBOARDDELAY,
            ui_param: delay,
            pv_param: 0,
        };
        string(out, KEYBOARD, "KeyboardDelay", &delay.to_string(), &[live])?;
    }
    if let Some(rate) = keyboard.repeat_rate {
        let rate = in_range("settings.keyboard.repeatRate", rate, 0..=31)?;
        let live = Effect::SystemParameter {
            action: SPI_SETKEYBOARDSPEED,
            ui_param: rate,
            pv_param: 0,
        };
        string(out, KEYBOARD, "KeyboardSpeed", &rate.to_string(), &[live])?;
    }
    if let Some(rate) = keyboard.cursor_blink_rate {
        let text = match rate {
            CursorBlinkRate::Milliseconds(ms) => {
                in_range("settings.keyboard.cursorBlinkRate", ms, 200..=1200)?.to_string()
            }
            CursorBlinkRate::None(NoBlink::None) => "-1".to_string(),
        };
        let live = Effect::Run {
            name: "apply the cursor blink rate",
            run: apply_cursor_blink_rate,
        };
        string(
            out,
            r"HKCU\Control Panel\Desktop",
            "CursorBlinkRate",
            &text,
            &[live],
        )?;
    }
    for (on, key, name) in [
        (
            keyboard.autocorrect_misspelled_words,
            TABLET_TIP,
            "EnableAutocorrection",
        ),
        (
            keyboard.highlight_misspelled_words,
            TABLET_TIP,
            "EnableSpellchecking",
        ),
        (
            keyboard.show_text_suggestions_on_software_keyboard,
            TABLET_TIP,
            "EnableTextPrediction",
        ),
        (
            keyboard.show_text_suggestions_on_physical_keyboard,
            r"HKCU\Software\Microsoft\Input\Settings",
            "EnableHwkbTextPrediction",
        ),
    ] {
        if let Some(on) = on {
            dword(out, key, name, flag(on), &[])?;
        }
    }
    if let Some(on) = keyboard.print_screen_opens_snipping_tool {
        dword(
            out,
            KEYBOARD,
            "PrintScreenKeyForSnippingEnabled",
            flag(on),
            &[Effect::Note(
                "The Print Screen key setting takes effect after you sign out.",
            )],
        )?;
    }

    if let (Some(language), Some(layout)) = (
        keyboard.input_language_hotkey,
        keyboard.keyboard_layout_hotkey,
    ) && language == layout
        && language != Hotkey::None
    {
        bail!(
            "settings.keyboard.inputLanguageHotkey and keyboardLayoutHotkey \
             must not use the same keys"
        );
    }
    // Windows rereads the hot keys from the registry on SPI_SETLANGTOGGLE.
    let reload = [Effect::SystemParameter {
        action: SPI_SETLANGTOGGLE,
        ui_param: 0,
        pv_param: 0,
    }];
    if let Some(hotkey) = keyboard.input_language_hotkey {
        // `Hotkey` is the older name of `Language Hotkey`; keep them equal.
        string(out, TOGGLE, "Language Hotkey", hotkey.value(), &reload)?;
        string(out, TOGGLE, "Hotkey", hotkey.value(), &reload)?;
    }
    if let Some(hotkey) = keyboard.keyboard_layout_hotkey {
        string(out, TOGGLE, "Layout Hotkey", hotkey.value(), &reload)?;
    }
    Ok(())
}

/// Pushes the saved `CursorBlinkRate` to the running session.
fn apply_cursor_blink_rate() -> Result<()> {
    let text = windows_registry::CURRENT_USER
        .open(r"Control Panel\Desktop")?
        .get_string("CursorBlinkRate")?;
    let rate: i32 = text
        .trim()
        .parse()
        .with_context(|| format!("CursorBlinkRate is not a number: {text:?}"))?;
    // -1 means no blinking, which SetCaretBlinkTime calls INFINITE.
    let ms = u32::try_from(rate).unwrap_or(u32::MAX);
    // SAFETY: plain value argument.
    if unsafe { SetCaretBlinkTime(ms) } == 0 {
        bail!("SetCaretBlinkTime failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Keyboard> {
        let cfg = Config::parse(&format!("settings:\n  keyboard:\n{yaml}"))?;
        Ok(cfg.settings.keyboard.unwrap())
    }

    #[test]
    fn parses_all_options() {
        let k = parse(
            "    repeatDelay: 0\n    repeatRate: 31\n    cursorBlinkRate: 530\n    \
             autocorrectMisspelledWords: false\n    highlightMisspelledWords: true\n    \
             showTextSuggestionsOnSoftwareKeyboard: false\n    \
             showTextSuggestionsOnPhysicalKeyboard: false\n    \
             printScreenOpensSnippingTool: true\n    inputLanguageHotkey: leftAltShift\n    \
             keyboardLayoutHotkey: none\n",
        )
        .unwrap();
        assert_eq!(
            k.cursor_blink_rate,
            Some(CursorBlinkRate::Milliseconds(530))
        );
        assert_eq!(k.input_language_hotkey, Some(Hotkey::LeftAltShift));
        let mut out = Resources::new();
        resources(&k, &mut out).unwrap();
        assert_eq!(out.len(), 11);

        let k = parse("    cursorBlinkRate: none\n").unwrap();
        assert_eq!(
            k.cursor_blink_rate,
            Some(CursorBlinkRate::None(NoBlink::None))
        );
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(parse("    inputLanguageHotkey: altGr\n").is_err());
        assert!(parse("    cursorBlinkRate: fast\n").is_err());
        for bad in [
            "repeatDelay: 4",
            "repeatRate: 32",
            "cursorBlinkRate: 50",
            "inputLanguageHotkey: ctrlShift\n    keyboardLayoutHotkey: ctrlShift",
        ] {
            let k = parse(&format!("    {bad}\n")).unwrap();
            let err = resources(&k, &mut Resources::new()).unwrap_err();
            assert!(err.to_string().contains("settings.keyboard."), "{err}");
        }
    }
}
