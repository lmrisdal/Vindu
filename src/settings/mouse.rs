//! `settings.mouse`: Bluetooth & devices > Mouse (and Mouse Properties).

use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETMOUSESONAR, SPI_SETDOUBLECLICKTIME, SPI_SETMOUSEBUTTONSWAP, SPI_SETMOUSESONAR,
    SPI_SETMOUSESPEED, SPI_SETMOUSETRAILS, SPI_SETMOUSEWHEELROUTING, SPI_SETWHEELSCROLLCHARS,
    SPI_SETWHEELSCROLLLINES,
};

use super::{Resources, SpiToggle, dword, in_range, string};
use crate::resource::Effect;

/// `SPI_SETWHEELSCROLLLINES` value for "one screen at a time".
const WHEEL_PAGESCROLL: u32 = u32::MAX;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Mouse {
    /// "Enhance pointer precision". `false` gives raw, linear mouse movement.
    pub acceleration: Option<bool>,
    /// "Mouse pointer speed", 1 (slowest) to 20 (fastest). Windows default: 10.
    pub pointer_speed: Option<u32>,
    /// "Primary mouse button".
    pub primary_button: Option<PrimaryButton>,
    /// "Lines to scroll at a time" with the mouse wheel: 1 to 100, or
    /// `oneScreen` to scroll one screen at a time. Windows default: 3.
    pub lines_to_scroll: Option<LinesToScroll>,
    /// Characters to scroll at a time when tilting the wheel sideways,
    /// 1 to 100. Windows default: 3.
    pub characters_to_scroll: Option<u32>,
    /// "Scroll inactive windows when hovering over them".
    pub scroll_inactive_windows: Option<bool>,
    /// "Double-click speed": the most milliseconds allowed between the two
    /// clicks, 200 (fast) to 900 (slow). Windows default: 500.
    pub double_click_speed: Option<u32>,
    /// "Display pointer trails": `0` for none, or the trail length, 2 (short)
    /// to 7 (long).
    pub pointer_trails: Option<u32>,
    /// "Show location of pointer when I press the CTRL key".
    pub show_pointer_location_on_ctrl: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PrimaryButton {
    Left,
    Right,
}

/// A number of lines, or one screen at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum LinesToScroll {
    Lines(u32),
    Screen(OneScreen),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum OneScreen {
    OneScreen,
}

pub fn resources(mouse: &Mouse, out: &mut Resources) -> Result<()> {
    const KEY: &str = r"HKCU\Control Panel\Mouse";
    const DESKTOP: &str = r"HKCU\Control Panel\Desktop";
    // Pushes a value to the running session. The registry value written
    // alongside keeps it across sign-ins.
    let live = |action, ui_param: u32, pv_param: u32| {
        [Effect::SystemParameter {
            action,
            ui_param,
            pv_param: pv_param as usize,
        }]
    };

    if let Some(acceleration) = mouse.acceleration {
        // Windows defaults are speed 1 with thresholds 6/10; all zero disables it.
        let (speed, t1, t2) = if acceleration { (1, 6, 10) } else { (0, 0, 0) };
        let effect = Effect::ApplyMouse {
            speed,
            threshold1: t1,
            threshold2: t2,
        };
        for (name, value) in [
            ("MouseSpeed", speed),
            ("MouseThreshold1", t1),
            ("MouseThreshold2", t2),
        ] {
            string(
                out,
                KEY,
                name,
                &value.to_string(),
                std::slice::from_ref(&effect),
            )?;
        }
    }
    if let Some(speed) = mouse.pointer_speed {
        let speed = in_range("settings.mouse.pointerSpeed", speed, 1..=20)?;
        string(
            out,
            KEY,
            "MouseSensitivity",
            &speed.to_string(),
            &live(SPI_SETMOUSESPEED, 0, speed),
        )?;
    }
    if let Some(button) = mouse.primary_button {
        let swap = u32::from(button == PrimaryButton::Right);
        string(
            out,
            KEY,
            "SwapMouseButtons",
            &swap.to_string(),
            &live(SPI_SETMOUSEBUTTONSWAP, swap, 0),
        )?;
    }
    if let Some(lines) = mouse.lines_to_scroll {
        let (text, ui_param) = match lines {
            LinesToScroll::Lines(n) => {
                let n = in_range("settings.mouse.linesToScroll", n, 1..=100)?;
                (n.to_string(), n)
            }
            LinesToScroll::Screen(OneScreen::OneScreen) => ("-1".to_string(), WHEEL_PAGESCROLL),
        };
        string(
            out,
            DESKTOP,
            "WheelScrollLines",
            &text,
            &live(SPI_SETWHEELSCROLLLINES, ui_param, 0),
        )?;
    }
    if let Some(chars) = mouse.characters_to_scroll {
        let chars = in_range("settings.mouse.charactersToScroll", chars, 1..=100)?;
        string(
            out,
            DESKTOP,
            "WheelScrollChars",
            &chars.to_string(),
            &live(SPI_SETWHEELSCROLLCHARS, chars, 0),
        )?;
    }
    if let Some(on) = mouse.scroll_inactive_windows {
        // 2 = MOUSEWHEEL_ROUTING_MOUSE_TRACKING, 0 = MOUSEWHEEL_ROUTING_FOCUS.
        let routing = if on { 2 } else { 0 };
        dword(
            out,
            DESKTOP,
            "MouseWheelRouting",
            routing,
            &live(SPI_SETMOUSEWHEELROUTING, 0, routing),
        )?;
    }
    if let Some(ms) = mouse.double_click_speed {
        let ms = in_range("settings.mouse.doubleClickSpeed", ms, 200..=900)?;
        string(
            out,
            KEY,
            "DoubleClickSpeed",
            &ms.to_string(),
            &live(SPI_SETDOUBLECLICKTIME, ms, 0),
        )?;
    }
    if let Some(trails) = mouse.pointer_trails {
        if !(trails == 0 || (2..=7).contains(&trails)) {
            bail!("settings.mouse.pointerTrails must be 0 (off) or 2 to 7, got {trails}");
        }
        string(
            out,
            KEY,
            "MouseTrails",
            &trails.to_string(),
            &live(SPI_SETMOUSETRAILS, trails, 0),
        )?;
    }
    if let Some(on) = mouse.show_pointer_location_on_ctrl {
        out.push(Box::new(SpiToggle::new(
            "MouseSonar",
            SPI_GETMOUSESONAR,
            SPI_SETMOUSESONAR,
            on,
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(yaml: &str) -> Result<Mouse> {
        let cfg = Config::parse(&format!("settings:\n  mouse:\n{yaml}"))?;
        Ok(cfg.settings.mouse.unwrap())
    }

    #[test]
    fn parses_all_options() {
        let m = parse(
            "    acceleration: false\n    pointerSpeed: 12\n    primaryButton: right\n    \
             linesToScroll: 5\n    charactersToScroll: 4\n    scrollInactiveWindows: true\n    \
             doubleClickSpeed: 400\n    pointerTrails: 0\n    showPointerLocationOnCtrl: true\n",
        )
        .unwrap();
        assert_eq!(m.primary_button, Some(PrimaryButton::Right));
        assert_eq!(m.lines_to_scroll, Some(LinesToScroll::Lines(5)));
        let mut out = Resources::new();
        resources(&m, &mut out).unwrap();
        assert_eq!(out.len(), 11);

        let m = parse("    linesToScroll: oneScreen\n").unwrap();
        assert_eq!(
            m.lines_to_scroll,
            Some(LinesToScroll::Screen(OneScreen::OneScreen))
        );
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(parse("    primaryButton: middle\n").is_err());
        assert!(parse("    linesToScroll: page\n").is_err());
        for bad in ["pointerSpeed: 0", "pointerSpeed: 21", "pointerTrails: 1"] {
            let m = parse(&format!("    {bad}\n")).unwrap();
            let err = resources(&m, &mut Resources::new()).unwrap_err();
            assert!(err.to_string().contains("settings.mouse."), "{err}");
        }
    }
}
