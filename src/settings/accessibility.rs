//! `settings.accessibility`: Settings > Accessibility.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::UI::Accessibility::SKF_HOTKEYACTIVE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FKF_HOTKEYACTIVE, MKF_HOTKEYACTIVE, MKF_MOUSEKEYSON, SPI_GETCLIENTAREAANIMATION,
    SPI_GETFILTERKEYS, SPI_GETKEYBOARDCUES, SPI_GETMOUSEKEYS, SPI_GETSTICKYKEYS, SPI_GETTOGGLEKEYS,
    SPI_SETCARETWIDTH, SPI_SETCLIENTAREAANIMATION, SPI_SETFILTERKEYS, SPI_SETKEYBOARDCUES,
    SPI_SETMESSAGEDURATION, SPI_SETMOUSEKEYS, SPI_SETSTICKYKEYS, SPI_SETTOGGLEKEYS,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, TKF_HOTKEYACTIVE,
};

use super::{Resources, SpiToggle, dword, flag, in_range, spi};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Accessibility {
    /// Visual effects > "Animation effects": animate windows and controls.
    pub animation_effects: Option<bool>,
    /// Visual effects > "Always show scrollbars". `false` hides scrollbars
    /// until you move the pointer over them. Takes effect after you sign out.
    pub always_show_scrollbars: Option<bool>,
    /// Visual effects > "Dismiss notifications after this amount of time",
    /// in seconds, 5 to 300. Settings offers 5, 7, 15, 30, 60 and 300.
    pub dismiss_notifications_after: Option<u32>,
    /// Text cursor > "Text cursor thickness", 1 to 20 pixels.
    pub text_cursor_thickness: Option<u32>,
    /// Text size, in percent: 100 to 225. Takes effect after you sign out.
    pub text_size: Option<u32>,
    /// Keyboard > Sticky keys > "Keyboard shortcut for Sticky keys": pressing
    /// Shift five times offers to turn on Sticky keys.
    pub sticky_keys_shortcut: Option<bool>,
    /// Keyboard > Filter keys > "Keyboard shortcut for Filter keys": holding
    /// the right Shift key for eight seconds offers to turn on Filter keys.
    pub filter_keys_shortcut: Option<bool>,
    /// Keyboard > Toggle keys > "Keyboard shortcut for Toggle keys": holding
    /// Num Lock for five seconds turns on Toggle keys.
    pub toggle_keys_shortcut: Option<bool>,
    /// Keyboard > "Underline access keys" in menus and dialogs, even when
    /// Alt is not pressed.
    pub underline_access_keys: Option<bool>,
    /// Mouse > "Mouse keys": move the pointer with the numeric keypad.
    pub mouse_keys: Option<bool>,
    /// Mouse > Mouse keys > "Keyboard shortcut for Mouse keys"
    /// (left Alt + left Shift + Num Lock).
    pub mouse_keys_shortcut: Option<bool>,
    /// Audio > "Mono audio": combine left and right channels into one.
    pub mono_audio: Option<bool>,
}

pub fn resources(accessibility: &Accessibility, out: &mut Resources) -> Result<()> {
    const ACCESSIBILITY: &str = r"HKCU\Control Panel\Accessibility";

    if let Some(on) = accessibility.animation_effects {
        out.push(Box::new(SpiToggle::new(
            "ClientAreaAnimation",
            SPI_GETCLIENTAREAANIMATION,
            SPI_SETCLIENTAREAANIMATION,
            on,
        )));
    }
    if let Some(always) = accessibility.always_show_scrollbars {
        dword(
            out,
            ACCESSIBILITY,
            "DynamicScrollbars",
            flag(!always),
            &[Effect::Note(
                "The scrollbar setting takes effect after you sign out.",
            )],
        )?;
    }
    if let Some(seconds) = accessibility.dismiss_notifications_after {
        let seconds = in_range(
            "settings.accessibility.dismissNotificationsAfter",
            seconds,
            5..=300,
        )?;
        let live = Effect::SystemParameter {
            action: SPI_SETMESSAGEDURATION,
            ui_param: 0,
            pv_param: seconds as usize,
        };
        dword(out, ACCESSIBILITY, "MessageDuration", seconds, &[live])?;
    }
    if let Some(width) = accessibility.text_cursor_thickness {
        let width = in_range("settings.accessibility.textCursorThickness", width, 1..=20)?;
        let live = Effect::SystemParameter {
            action: SPI_SETCARETWIDTH,
            ui_param: 0,
            pv_param: width as usize,
        };
        dword(
            out,
            r"HKCU\Control Panel\Desktop",
            "CaretWidth",
            width,
            &[live],
        )?;
    }
    if let Some(percent) = accessibility.text_size {
        let percent = in_range("settings.accessibility.textSize", percent, 100..=225)?;
        dword(
            out,
            r"HKCU\Software\Microsoft\Accessibility",
            "TextScaleFactor",
            percent,
            &[Effect::Note("Text size takes effect after you sign out.")],
        )?;
    }
    for (value, feature, bit, bit_name) in [
        (
            accessibility.sticky_keys_shortcut,
            Feature::Sticky,
            SKF_HOTKEYACTIVE,
            "shortcut",
        ),
        (
            accessibility.filter_keys_shortcut,
            Feature::Filter,
            FKF_HOTKEYACTIVE,
            "shortcut",
        ),
        (
            accessibility.toggle_keys_shortcut,
            Feature::Toggle,
            TKF_HOTKEYACTIVE,
            "shortcut",
        ),
        (
            accessibility.mouse_keys,
            Feature::Mouse,
            MKF_MOUSEKEYSON,
            "on",
        ),
        (
            accessibility.mouse_keys_shortcut,
            Feature::Mouse,
            MKF_HOTKEYACTIVE,
            "shortcut",
        ),
    ] {
        if let Some(value) = value {
            out.push(Box::new(AccessFlag {
                feature,
                bit,
                bit_name,
                value,
            }));
        }
    }
    if let Some(on) = accessibility.mono_audio {
        dword(
            out,
            r"HKCU\Software\Microsoft\Multimedia\Audio",
            "AccessibilityMonoMixState",
            flag(on),
            &[],
        )?;
    }
    if let Some(on) = accessibility.underline_access_keys {
        out.push(Box::new(SpiToggle::new(
            "KeyboardCues",
            SPI_GETKEYBOARDCUES,
            SPI_SETKEYBOARDCUES,
            on,
        )));
    }
    Ok(())
}

/// The accessibility features whose settings are a struct of `u32`s with
/// `cbSize` first and `dwFlags` second.
#[derive(Debug, Clone, Copy)]
enum Feature {
    Sticky,
    Filter,
    Toggle,
    Mouse,
}

impl Feature {
    /// Name, get action, set action, and struct size in `u32`s.
    fn info(self) -> (&'static str, u32, u32, usize) {
        match self {
            Feature::Sticky => ("StickyKeys", SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS, 2),
            Feature::Filter => ("FilterKeys", SPI_GETFILTERKEYS, SPI_SETFILTERKEYS, 6),
            Feature::Toggle => ("ToggleKeys", SPI_GETTOGGLEKEYS, SPI_SETTOGGLEKEYS, 2),
            Feature::Mouse => ("MouseKeys", SPI_GETMOUSEKEYS, SPI_SETMOUSEKEYS, 7),
        }
    }

    /// The feature's settings struct, as `u32`s (`[1]` is `dwFlags`).
    fn read(self) -> Result<[u32; 7]> {
        let (_, get, _, words) = self.info();
        let mut buf = [0u32; 7];
        buf[0] = (words * size_of::<u32>()) as u32;
        spi(get, buf[0], buf.as_mut_ptr().cast(), 0)?;
        Ok(buf)
    }
}

/// One flag of Sticky/Filter/Toggle/Mouse keys. Changing it keeps the
/// feature's other settings and saves it to the user profile, where Windows
/// keeps it as the `Flags` string under `HKCU\Control Panel\Accessibility`.
struct AccessFlag {
    feature: Feature,
    bit: u32,
    bit_name: &'static str,
    value: bool,
}

impl Resource for AccessFlag {
    fn label(&self) -> String {
        format!(
            "system parameter {} {}",
            self.feature.info().0,
            self.bit_name
        )
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = self.feature.read()?[1] & self.bit != 0;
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
        let (_, _, set, _) = self.feature.info();
        let mut buf = self.feature.read()?;
        if self.value {
            buf[1] |= self.bit;
        } else {
            buf[1] &= !self.bit;
        }
        spi(
            set,
            buf[0],
            buf.as_mut_ptr().cast(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Accessibility> {
        let cfg = Config::parse(&format!("settings:\n  accessibility:\n{yaml}"))?;
        Ok(cfg.settings.accessibility.unwrap())
    }

    #[test]
    fn parses_all_options() {
        let a = parse(
            "    animationEffects: false\n    alwaysShowScrollbars: true\n    \
             dismissNotificationsAfter: 15\n    textCursorThickness: 2\n    textSize: 125\n    \
             stickyKeysShortcut: false\n    filterKeysShortcut: false\n    \
             toggleKeysShortcut: false\n    underlineAccessKeys: true\n    \
             mouseKeys: false\n    mouseKeysShortcut: false\n    monoAudio: true\n",
        )
        .unwrap();
        assert_eq!(a.animation_effects, Some(false));
        assert_eq!(a.dismiss_notifications_after, Some(15));
        assert_eq!(a.text_size, Some(125));
        assert_eq!(a.mouse_keys_shortcut, Some(false));
        assert_eq!(a.mono_audio, Some(true));
        let mut out = Resources::new();
        resources(&a, &mut out).unwrap();
        assert_eq!(out.len(), 12);
    }

    #[test]
    fn rejects_out_of_range() {
        let a = parse("    textSize: 250\n").unwrap();
        let err = resources(&a, &mut Resources::new()).unwrap_err();
        assert!(err.to_string().contains("settings.accessibility.textSize"));
        let a = parse("    dismissNotificationsAfter: 2\n").unwrap();
        assert!(resources(&a, &mut Resources::new()).is_err());
        assert!(parse("    stickyKeys: false\n").is_err());
    }
}
