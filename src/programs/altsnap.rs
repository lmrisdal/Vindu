//! `programs.altsnap`: AltSnap, which moves and resizes windows by dragging
//! anywhere in them while holding Alt, and its settings in `AltSnap.ini`.
//!
//! The winget install keeps `AltSnap.ini` in `%APPDATA%\AltSnap`; scoop's
//! runs in portable mode, with the file next to `AltSnap.exe`. The file is
//! UTF-16 and stays so. Until AltSnap first starts there is no
//! `AltSnap.ini`, only its defaults in `AltSnap.dni`, which AltSnap copies
//! then; vindu starts from that copy too, so the file keeps its comments.
//! A running AltSnap is told to reload its settings after a change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use super::Package;
use crate::packages::{Spec, Wanted, scoop};
use crate::resource::{Context, Effect, Resource, Status};
use crate::wsl::ini;

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AltSnap {
    /// `true` installs AltSnap and manages the settings below. `false`
    /// uninstalls it and leaves `AltSnap.ini` alone.
    pub enable: bool,
    /// The package to install AltSnap from, e.g. `scoop:extras/altsnap`
    /// (needs `packages.scoop.enable: true` and the `extras` bucket in
    /// `packages.scoop.buckets`), or `none` to only manage its settings.
    /// Default: `winget:AltSnap.AltSnap`.
    pub package: Option<Package>,
    /// "Focus windows when dragging".
    pub focus_when_dragging: Option<bool>,
    /// "Mimic Aero Snap": drag a window to a side or corner of the screen
    /// to snap it there.
    pub aero_snap: Option<bool>,
    /// "Automatically snap to": what a dragged window snaps to without
    /// holding Shift.
    pub auto_snap: Option<AutoSnap>,
    /// "Resize all windows", including those without borders.
    pub resize_all: Option<bool>,
    /// "Hotkeys": the keys to hold to move and resize windows with the
    /// mouse.
    pub hotkeys: Option<Vec<Hotkey>>,
    /// "Mouse actions": what each mouse button does while a hotkey is held.
    pub mouse: Option<Mouse>,
    /// "Process blacklist": programs AltSnap leaves alone, by file name,
    /// e.g. `mstsc.exe`. `true` adds one to the list, `false` takes it off;
    /// the others on the list stay.
    #[serde(default)]
    pub process_blacklist: BTreeMap<String, bool>,
    /// "Blacklist": windows AltSnap leaves alone, as `title|class` (`*`
    /// matches any), e.g. `*|Progman`. `true` adds one to the list, `false`
    /// takes it off; the others on the list stay.
    #[serde(default)]
    pub window_blacklist: BTreeMap<String, bool>,
    /// Any other setting in `AltSnap.ini`, keyed by `<section>.<key>`, e.g.
    /// `Advanced.SnapThreshold` or `Input.MMBB`. `true` and `false` are
    /// written as `1` and `0`.
    #[serde(default)]
    pub extra_settings: BTreeMap<String, IniValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutoSnap {
    /// Only snap while holding Shift.
    Off,
    /// The screen's edges and the taskbar.
    Screen,
    /// Also the outside edges of other windows.
    OutsideWindows,
    /// Also the inside edges of other windows.
    InsideWindows,
}

/// A key that can turn on moving and resizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Hotkey {
    LeftShift,
    RightShift,
    LeftCtrl,
    RightCtrl,
    LeftAlt,
    RightAlt,
    LeftWin,
    RightWin,
}

impl Hotkey {
    /// The virtual-key code, as `AltSnap.ini` writes it.
    fn code(self) -> &'static str {
        match self {
            Hotkey::LeftShift => "A0",
            Hotkey::RightShift => "A1",
            Hotkey::LeftCtrl => "A2",
            Hotkey::RightCtrl => "A3",
            Hotkey::LeftAlt => "A4",
            Hotkey::RightAlt => "A5",
            Hotkey::LeftWin => "5B",
            Hotkey::RightWin => "5C",
        }
    }
}

/// The action for each mouse button, by its name in `AltSnap.ini`:
/// `Nothing`, `Move`, `Resize`, `Menu`, `Minimize`, `Maximize`, `Center`,
/// `AlwaysOnTop`, `Close`, `Lower`, `Borderless`, `Kill`, `Roll`,
/// `MaximizeHV`, `MinAllOther`, `SideSnap` or `AltTabList`; for the scroll
/// wheel also `AltTab`, `Volume`, `Transparency`, `Zoom` or `HScroll`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Mouse {
    /// "Left mouse button". Default: `Move`.
    pub left: Option<String>,
    /// "Middle mouse button". Default: `Menu`.
    pub middle: Option<String>,
    /// "Right mouse button". Default: `Resize`.
    pub right: Option<String>,
    /// "Mouse button 4". Default: `Nothing`.
    pub button4: Option<String>,
    /// "Mouse button 5". Default: `Nothing`.
    pub button5: Option<String>,
    /// "Scroll wheel". Default: `Nothing`.
    pub scroll: Option<String>,
}

/// A value in `AltSnap.ini`: text, a number or a boolean.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum IniValue {
    Bool(bool),
    Number(i64),
    Text(String),
}

impl IniValue {
    fn text(&self) -> String {
        match self {
            IniValue::Bool(b) => if *b { "1" } else { "0" }.into(),
            IniValue::Number(n) => n.to_string(),
            IniValue::Text(s) => s.clone(),
        }
    }
}

pub fn resources(
    altsnap: &AltSnap,
    packages: &mut Vec<Wanted>,
    out: &mut Vec<Box<dyn Resource>>,
) -> Result<()> {
    let default = Spec::Winget("AltSnap.AltSnap".into());
    let spec = super::wanted(
        "altsnap",
        default,
        altsnap.enable,
        &altsnap.package,
        packages,
    );
    if !altsnap.enable {
        return Ok(());
    }
    let scoop = match spec {
        Some(Spec::Scoop(name)) => Some(name),
        _ => None,
    };
    let mut push = |label: String, section: &str, key: &str, want: Want| {
        out.push(Box::new(Setting {
            label,
            scoop: scoop.clone(),
            section: section.into(),
            key: key.into(),
            want,
        }));
    };
    let flag = |b: Option<bool>| b.map(|b| Want::Text(if b { "1" } else { "0" }.into()));
    let options = [
        (
            "focusWhenDragging",
            "General",
            "AutoFocus",
            flag(altsnap.focus_when_dragging),
        ),
        ("aeroSnap", "General", "Aero", flag(altsnap.aero_snap)),
        (
            "autoSnap",
            "General",
            "AutoSnap",
            altsnap.auto_snap.map(|a| Want::Text((a as u8).to_string())),
        ),
        (
            "resizeAll",
            "Advanced",
            "ResizeAll",
            flag(altsnap.resize_all),
        ),
        (
            "hotkeys",
            "Input",
            "Hotkeys",
            altsnap.hotkeys.as_ref().map(|keys| {
                let mut keys = keys.clone();
                keys.sort();
                keys.dedup();
                Want::Keys(keys.iter().map(|k| k.code().to_string()).collect())
            }),
        ),
    ];
    for (option, section, key, want) in options {
        if let Some(want) = want {
            push(format!("programs.altsnap.{option}"), section, key, want);
        }
    }
    if let Some(mouse) = &altsnap.mouse {
        let buttons = [
            ("left", "LMB", &mouse.left),
            ("middle", "MMB", &mouse.middle),
            ("right", "RMB", &mouse.right),
            ("button4", "MB4", &mouse.button4),
            ("button5", "MB5", &mouse.button5),
            ("scroll", "Scroll", &mouse.scroll),
        ];
        for (option, key, action) in buttons {
            if let Some(action) = action {
                push(
                    format!("programs.altsnap.mouse.{option}"),
                    "Input",
                    key,
                    Want::Text(action.clone()),
                );
            }
        }
    }
    let lists = [
        ("processBlacklist", "Processes", &altsnap.process_blacklist),
        ("windowBlacklist", "Windows", &altsnap.window_blacklist),
    ];
    for (option, key, items) in lists {
        for (item, &present) in items {
            if item.is_empty() || item.contains(',') {
                bail!("programs.altsnap.{option}: {item:?}: expected one item, without commas");
            }
            push(
                format!("programs.altsnap.{option}[\"{item}\"]"),
                "Blacklist",
                key,
                Want::Item {
                    item: item.clone(),
                    present,
                },
            );
        }
    }
    for (name, value) in &altsnap.extra_settings {
        let Some((section, key)) = name
            .split_once('.')
            .filter(|(s, k)| !s.is_empty() && !k.is_empty() && !k.contains('.'))
        else {
            bail!(
                "programs.altsnap.extraSettings: {name}: expected <section>.<key>, e.g. Advanced.SnapThreshold"
            );
        };
        push(
            format!("programs.altsnap.extraSettings[\"{name}\"]"),
            section,
            key,
            Want::Text(value.text()),
        );
    }
    Ok(())
}

/// The folder AltSnap is installed in: scoop's, or `%APPDATA%\AltSnap`.
fn install_dir(scoop: Option<&str>) -> Result<PathBuf> {
    match scoop {
        Some(name) => scoop::app_dir(name),
        None => Ok(
            PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is not set")?)
                .join("AltSnap"),
        ),
    }
}

/// How a text file is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf16,
    Utf8,
}

/// A file's text and encoding, or `None` if it doesn't exist or is empty.
fn read(path: &Path) -> Result<Option<(String, Encoding)>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).with_context(|| format!("could not read {}", path.display())),
    };
    decode(&bytes).with_context(|| format!("could not read {}", path.display()))
}

fn decode(bytes: &[u8]) -> Result<Option<(String, Encoding)>> {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 != 0 {
            bail!("not valid UTF-16");
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        (String::from_utf16(&units)?, Encoding::Utf16)
    } else {
        let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        (String::from_utf8(rest.to_vec())?, Encoding::Utf8)
    };
    Ok((!text.trim().is_empty()).then_some((text, encoding)))
}

fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf16 => {
            let mut bytes = vec![0xFF, 0xFE];
            for unit in text.encode_utf16() {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            bytes
        }
    }
}

/// `AltSnap.ini`'s path and text: the file itself, or, before AltSnap has
/// made it, the defaults it would copy.
fn load(scoop: Option<&str>) -> Result<(PathBuf, String, Encoding)> {
    let dir = install_dir(scoop)?;
    let path = dir.join("AltSnap.ini");
    let (text, encoding) = match read(&path)? {
        Some(found) => found,
        None => read(&dir.join("AltSnap.dni"))?.unwrap_or_else(|| (String::new(), Encoding::Utf16)),
    };
    Ok((path, text, encoding))
}

/// What a setting should hold.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Want {
    /// Exactly this value.
    Text(String),
    /// These space-separated hex key codes, in any order.
    Keys(Vec<String>),
    /// This item in (or out of) a comma-separated list.
    Item { item: String, present: bool },
}

impl Want {
    /// The value to write, or `None` if `current` already matches.
    fn update(&self, current: Option<&str>) -> Option<String> {
        let current = current.unwrap_or("");
        match self {
            Want::Text(value) => (current != value).then(|| value.clone()),
            Want::Keys(keys) => {
                let mut have: Vec<String> =
                    current.split_whitespace().map(str::to_uppercase).collect();
                have.sort();
                have.dedup();
                let mut want = keys.clone();
                want.sort();
                (have != want).then(|| keys.join(" "))
            }
            Want::Item { item, present } => {
                let items: Vec<&str> = current.split(',').filter(|i| !i.is_empty()).collect();
                let found = items.iter().any(|i| i.eq_ignore_ascii_case(item));
                match (found, present) {
                    (false, true) => Some(
                        items
                            .into_iter()
                            .chain([item.as_str()])
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                    (true, false) => Some(
                        items
                            .into_iter()
                            .filter(|i| !i.eq_ignore_ascii_case(item))
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                    _ => None,
                }
            }
        }
    }
}

/// One key in `AltSnap.ini`.
struct Setting {
    label: String,
    /// The scoop app, if installed with scoop.
    scoop: Option<String>,
    section: String,
    key: String,
    want: Want,
}

impl Resource for Setting {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let (_, text, _) = load(self.scoop.as_deref())?;
        let current = ini::get(&text, &self.section, &self.key);
        Ok(match (&self.want, self.want.update(current.as_deref())) {
            (_, None) => Status::Ok,
            (Want::Item { present: true, .. }, Some(_)) => Status::Change {
                from: None,
                to: "add".into(),
            },
            (Want::Item { present: false, .. }, Some(_)) => Status::Remove {
                what: "remove".into(),
            },
            (_, Some(value)) => Status::Change {
                from: current,
                to: value,
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let (path, text, encoding) = load(self.scoop.as_deref())?;
        let current = ini::get(&text, &self.section, &self.key);
        let Some(value) = self.want.update(current.as_deref()) else {
            return Ok(());
        };
        let new = ini::set(&text, &self.section, &self.key, &value);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, encode(&new, encoding))
            .with_context(|| format!("could not write {}", path.display()))
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::Run {
            name: "reload AltSnap's settings",
            run: reload,
        }]
    }
}

/// Tells a running AltSnap to reload `AltSnap.ini`; does nothing if it isn't
/// running.
fn reload() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let class: Vec<u16> = "AltSnap\0".encode_utf16().collect();
    // SAFETY: `class` is a NUL-terminated UTF-16 string that outlives the call.
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        return Ok(());
    }
    let dirs = [install_dir(None), scoop::app_dir("altsnap")];
    let Some(exe) = dirs
        .into_iter()
        .flatten()
        .map(|dir| dir.join("AltSnap.exe"))
        .find(|exe| exe.exists())
    else {
        println!("  AltSnap's settings take effect after AltSnap restarts");
        return Ok(());
    };
    let status = Command::new(&exe)
        .arg("-r")
        .status()
        .with_context(|| format!("could not run {}", exe.display()))?;
    if !status.success() {
        bail!("AltSnap -r failed ({status})");
    }
    println!("  reloaded AltSnap's settings");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config() {
        let altsnap: AltSnap = serde_norway::from_str(
            "enable: true\nautoSnap: outsideWindows\nhotkeys: [leftAlt, rightAlt]\nmouse:\n  middle: Lower\nprocessBlacklist:\n  dota2.exe: true\nextraSettings:\n  Advanced.SnapThreshold: 10\n  General.MDI: false\n",
        )
        .unwrap();
        assert_eq!(altsnap.auto_snap, Some(AutoSnap::OutsideWindows));
        assert_eq!(AutoSnap::OutsideWindows as u8, 2);
        assert_eq!(
            altsnap.extra_settings["General.MDI"].text(),
            "0".to_string()
        );
        assert!(serde_norway::from_str::<AltSnap>("enable: true\nhotkey: [leftAlt]\n").is_err());
    }

    #[test]
    fn keys_match_in_any_order() {
        let want = Want::Keys(vec!["A4".into(), "5B".into()]);
        assert_eq!(want.update(Some("5b a4")), None);
        assert_eq!(want.update(Some("A4 A5")), Some("A4 5B".into()));
        assert_eq!(want.update(None), Some("A4 5B".into()));
    }

    #[test]
    fn items_are_added_and_removed() {
        let add = Want::Item {
            item: "wow.exe".into(),
            present: true,
        };
        assert_eq!(add.update(Some("a.exe,WOW.exe")), None);
        assert_eq!(add.update(Some("a.exe")), Some("a.exe,wow.exe".into()));
        assert_eq!(add.update(Some("")), Some("wow.exe".into()));
        let drop = Want::Item {
            item: "wow.exe".into(),
            present: false,
        };
        assert_eq!(
            drop.update(Some("a.exe,Wow.exe,b.exe")),
            Some("a.exe,b.exe".into())
        );
        assert_eq!(drop.update(None), None);
    }

    #[test]
    fn keeps_utf16() {
        let text = "; c\r\n[General]\r\nAutoFocus=1\r\n";
        let bytes = encode(text, Encoding::Utf16);
        assert_eq!(&bytes[..4], &[0xFF, 0xFE, b';', 0]);
        assert_eq!(
            decode(&bytes).unwrap(),
            Some((text.to_string(), Encoding::Utf16))
        );
        assert_eq!(decode(b"").unwrap(), None);
        assert_eq!(
            decode(b"\xEF\xBB\xBF[a]\n").unwrap(),
            Some(("[a]\n".to_string(), Encoding::Utf8))
        );
    }
}
