//! `settings.personalization`: Personalization > Colors, Background and Lock
//! screen. Start and taskbar have their own areas.

use anyhow::{Context as _, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Resources, dword, flag, policy, string};
use crate::resource::{Context, Effect, Resource, Status};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Personalization {
    /// Colors > "Choose your default Windows mode": the color of Start, the
    /// taskbar and other parts of Windows.
    pub windows_mode: Option<Mode>,
    /// Colors > "Choose your default app mode": the color apps use.
    pub app_mode: Option<Mode>,
    /// Colors > "Transparency effects": translucent windows and surfaces.
    pub transparency_effects: Option<bool>,
    /// Colors > "Accent color": `automatic` picks it from the wallpaper, or a
    /// color like `"#0078D4"`. The lighter and darker shades Windows derives
    /// from it are approximated.
    #[schemars(regex(pattern = r"^(automatic|#[0-9A-Fa-f]{6})$"))]
    pub accent_color: Option<String>,
    /// Colors > "Show accent color on Start and taskbar". Only has an effect
    /// with `windowsMode: dark`.
    pub show_accent_color_on_start_and_taskbar: Option<bool>,
    /// Colors > "Show accent color on title bars and window borders".
    pub show_accent_color_on_title_bars: Option<bool>,
    /// Background: the desktop picture, as a full Windows path (e.g.
    /// `C:\Users\me\Pictures\wall.jpg`) or an `https://` URL. A URL is
    /// downloaded once to `%LOCALAPPDATA%\vindu\wallpapers`; changing the URL
    /// downloads the new picture.
    pub wallpaper: Option<String>,
    /// Background > "Choose a fit for your desktop image".
    pub wallpaper_fit: Option<WallpaperFit>,
    /// Lock screen > "Get fun facts, tips, tricks, and more on your lock
    /// screen".
    pub show_lock_screen_tips: Option<bool>,
    /// Windows Spotlight as a background choice. `false` sets a user policy
    /// that removes it. Needs admin.
    pub enable_desktop_spotlight: Option<bool>,
    /// The lock screen before the sign-in screen. `false` sets a policy that
    /// Windows honors on the Enterprise and Education editions.
    /// Machine-wide: needs admin.
    pub enable_lock_screen: Option<bool>,
    /// The blurred (acrylic) background of the sign-in screen. Machine-wide:
    /// needs admin.
    pub blur_sign_in_background: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WallpaperFit {
    Fill,
    Fit,
    Stretch,
    Tile,
    Center,
    Span,
}

const PERSONALIZE: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
const DESKTOP: &str = r"Control Panel\Desktop";
const CONTENT: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";

pub fn resources(p: &Personalization, out: &mut Resources) -> Result<()> {
    if let Some(on) = p.enable_desktop_spotlight {
        policy(
            out,
            on,
            r"HKCU\Software\Policies\Microsoft\Windows\CloudContent",
            "DisableSpotlightCollectionOnDesktop",
            1,
            &[],
        )?;
    }
    if let Some(on) = p.enable_lock_screen {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Personalization",
            "NoLockScreen",
            1,
            &[],
        )?;
    }
    if let Some(on) = p.blur_sign_in_background {
        policy(
            out,
            on,
            r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System",
            "DisableAcrylicBackgroundOnLogon",
            1,
            &[],
        )?;
    }

    let colors = [Effect::SettingChange("ImmersiveColorSet")];
    let light = |mode| flag(mode == Mode::Light);

    if let Some(mode) = p.windows_mode {
        dword(
            out,
            PERSONALIZE,
            "SystemUsesLightTheme",
            light(mode),
            &colors,
        )?;
    }
    if let Some(mode) = p.app_mode {
        dword(out, PERSONALIZE, "AppsUseLightTheme", light(mode), &colors)?;
    }
    if let Some(on) = p.transparency_effects {
        dword(out, PERSONALIZE, "EnableTransparency", flag(on), &colors)?;
    }
    if let Some(show) = p.show_accent_color_on_start_and_taskbar {
        dword(out, PERSONALIZE, "ColorPrevalence", flag(show), &colors)?;
    }
    if let Some(show) = p.show_accent_color_on_title_bars {
        let key = format!(r"HKCU\{DWM}");
        dword(out, &key, "ColorPrevalence", flag(show), &colors)?;
    }

    let wallpaper = match &p.wallpaper {
        Some(source) => Some(Wallpaper::new(source)?),
        None => None,
    };
    // Re-setting the wallpaper is what makes Windows re-read its fit and
    // recompute an automatic accent color.
    let set_wallpaper = match &wallpaper {
        Some(w) => Effect::SetWallpaper(w.path.clone()),
        None => Effect::Run {
            name: "reapply the wallpaper",
            run: reapply_wallpaper,
        },
    };

    if let Some(accent) = &p.accent_color {
        let desktop = format!(r"HKCU\{DESKTOP}");
        if accent == "automatic" {
            let effects = [colors[0].clone(), set_wallpaper.clone()];
            dword(out, &desktop, "AutoColorization", 1, &effects)?;
        } else {
            let rgb = parse_color(accent)?;
            dword(out, &desktop, "AutoColorization", 0, &colors)?;
            out.push(Box::new(AccentColor { rgb }));
        }
    }

    if let Some(w) = wallpaper {
        out.push(Box::new(w));
    }
    if let Some(fit) = p.wallpaper_fit {
        let (style, tile) = match fit {
            WallpaperFit::Fill => ("10", "0"),
            WallpaperFit::Fit => ("6", "0"),
            WallpaperFit::Stretch => ("2", "0"),
            WallpaperFit::Tile => ("0", "1"),
            WallpaperFit::Center => ("0", "0"),
            WallpaperFit::Span => ("22", "0"),
        };
        let key = format!(r"HKCU\{DESKTOP}");
        let effects = std::slice::from_ref(&set_wallpaper);
        string(out, &key, "WallpaperStyle", style, effects)?;
        string(out, &key, "TileWallpaper", tile, effects)?;
    }

    if let Some(show) = p.show_lock_screen_tips {
        for name in [
            "RotatingLockScreenOverlayEnabled",
            "SubscribedContent-338387Enabled",
        ] {
            dword(out, CONTENT, name, flag(show), &[])?;
        }
    }
    Ok(())
}

/// Parses `#RRGGBB`.
fn parse_color(text: &str) -> Result<[u8; 3]> {
    let hex = text.strip_prefix('#').unwrap_or("");
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!(
            "settings.personalization.accentColor: expected \"automatic\" or a color like \"#0078D4\", got \"{text}\""
        );
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    Ok([byte(0), byte(2), byte(4)])
}

/// Where a wallpaper from `url` is kept: `%LOCALAPPDATA%\vindu\wallpapers`,
/// named after the URL's hash so a new URL gets a new file, with the URL's
/// picture extension (`.jpg` if it has none).
fn wallpaper_file(url: &str) -> Result<String> {
    let dir = std::env::var("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    let hash = crate::http::sha256(url.as_bytes())?;
    Ok(format!(
        r"{dir}\vindu\wallpapers\{}.{}",
        &hash[..16],
        url_extension(url)
    ))
}

/// The picture extension of the last segment of `url`'s path, lowercased, or
/// `jpg`.
fn url_extension(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or("");
    let known = [
        "jpg", "jpeg", "jfif", "png", "bmp", "gif", "tif", "tiff", "webp", "heic",
    ];
    match name.rsplit_once('.') {
        Some((_, ext)) if known.contains(&ext.to_ascii_lowercase().as_str()) => {
            ext.to_ascii_lowercase()
        }
        _ => "jpg".to_string(),
    }
}

/// Checks the wallpaper path is a full Windows path and uses backslashes.
fn wallpaper_path(path: &str) -> Result<String> {
    let path = path.replace('/', "\\");
    let bytes = path.as_bytes();
    let drive =
        bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !drive && !path.starts_with(r"\\") {
        bail!(
            "settings.personalization.wallpaper: \"{path}\" is not a full Windows path (like C:\\Users\\me\\Pictures\\wall.jpg)"
        );
    }
    Ok(path)
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// `0xAABBGGRR`, the layout of `AccentColor` and the `*ColorMenu` values.
fn abgr(rgb: [u8; 3]) -> u32 {
    0xFF00_0000 | (rgb[2] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[0] as u32
}

/// `0xAARRGGBB` with the alpha Windows uses for `ColorizationColor`.
fn colorization(rgb: [u8; 3]) -> u32 {
    0xC400_0000 | (rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32
}

/// The seven accent shades, lightest first, with `rgb` in the middle. Windows
/// derives these with its own (undocumented) algorithm; this approximates it
/// by moving the HSL lightness the way it does for the default blue.
fn shades(rgb: [u8; 3]) -> [[u8; 3]; 7] {
    let (h, s, l) = rgb_to_hsl(rgb);
    let lighter = |k: f64| hsl_to_rgb(h, s, l + (1.0 - l) * k);
    let darker = |k: f64| hsl_to_rgb(h, s, l * k);
    [
        lighter(0.66),
        lighter(0.40),
        lighter(0.12),
        rgb,
        darker(0.90),
        darker(0.69),
        darker(0.49),
    ]
}

fn rgb_to_hsl([r, g, b]: [u8; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [to(r), to(g), to(b)]
}

/// The accent color: written to DWM (title bars) and Explorer (Start, taskbar,
/// apps) the way the Settings app does.
struct AccentColor {
    rgb: [u8; 3],
}

impl AccentColor {
    fn current(&self) -> Option<u32> {
        let dwm = windows_registry::CURRENT_USER.open(DWM).ok()?;
        dwm.get_u32("AccentColor").ok()
    }

    fn matches(&self) -> bool {
        let read = |path: &str, name: &str| {
            windows_registry::CURRENT_USER
                .open(path)
                .and_then(|k| k.get_u32(name))
                .ok()
        };
        let palette = windows_registry::CURRENT_USER
            .open(ACCENT)
            .and_then(|k| k.get_bytes("AccentPalette"))
            .ok();
        read(DWM, "AccentColor") == Some(abgr(self.rgb))
            && read(DWM, "ColorizationColor") == Some(colorization(self.rgb))
            && read(ACCENT, "AccentColorMenu") == Some(abgr(self.rgb))
            && palette.is_some_and(|p| p.len() == 32 && p[12..15] == self.rgb)
    }
}

impl Resource for AccentColor {
    fn label(&self) -> String {
        "accent color".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        if self.matches() {
            return Ok(Status::Ok);
        }
        Ok(Status::Change {
            from: self.current().map(|c| {
                // AccentColor is 0xAABBGGRR.
                let [r, g, b, _] = c.to_le_bytes();
                hex([r, g, b])
            }),
            to: hex(self.rgb),
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        let dwm = windows_registry::CURRENT_USER
            .create(DWM)
            .with_context(|| format!(r"could not open HKCU\{DWM}"))?;
        dwm.set_u32("AccentColor", abgr(self.rgb))?;
        dwm.set_u32("ColorizationColor", colorization(self.rgb))?;
        dwm.set_u32("ColorizationAfterglow", colorization(self.rgb))?;

        let accent = windows_registry::CURRENT_USER
            .create(ACCENT)
            .with_context(|| format!(r"could not open HKCU\{ACCENT}"))?;
        let shades = shades(self.rgb);
        // Eight RGBA entries: the seven shades, then a fixed color Windows
        // keeps there (orange by default); keep whatever is already there.
        let old = accent.get_bytes("AccentPalette").unwrap_or_default();
        let mut palette = Vec::with_capacity(32);
        for [r, g, b] in shades {
            palette.extend_from_slice(&[r, g, b, 0]);
        }
        match old.get(28..32) {
            Some(last) => palette.extend_from_slice(last),
            None => palette.extend_from_slice(&[0xF7, 0x63, 0x0C, 0]),
        }
        accent.set_bytes("AccentPalette", windows_registry::Type::Bytes, &palette)?;
        accent.set_u32("AccentColorMenu", abgr(self.rgb))?;
        accent.set_u32("StartColorMenu", abgr(shades[4]))?;
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        vec![
            Effect::SettingChange("ImmersiveColorSet"),
            Effect::RestartExplorer,
        ]
    }
}

/// The desktop wallpaper. Compared ignoring case, since Windows may store the
/// path lowercased. One from a URL is downloaded on apply when its file is
/// missing.
struct Wallpaper {
    path: String,
    url: Option<String>,
}

impl Wallpaper {
    fn new(source: &str) -> Result<Wallpaper> {
        if source.starts_with("https://") {
            return Ok(Wallpaper {
                path: wallpaper_file(source)?,
                url: Some(source.to_string()),
            });
        }
        if source.starts_with("http://") {
            bail!(
                "settings.personalization.wallpaper: only https URLs are supported, got \"{source}\""
            );
        }
        Ok(Wallpaper {
            path: wallpaper_path(source)?,
            url: None,
        })
    }

    fn download(&self, url: &str) -> Result<()> {
        let response = crate::http::get(url, &[])?;
        if !(200..300).contains(&response.status) {
            bail!("could not download {url}: HTTP {}", response.status);
        }
        if response.body.is_empty() {
            bail!("could not download {url}: empty response");
        }
        let path = std::path::Path::new(&self.path);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        // Written beside it and renamed, so a failed download leaves no file
        // that looks complete.
        let partial = path.with_extension("part");
        std::fs::write(&partial, &response.body)
            .with_context(|| format!("could not write {}", partial.display()))?;
        std::fs::rename(&partial, path)
            .with_context(|| format!("could not write {}", self.path))?;
        Ok(())
    }
}

impl Resource for Wallpaper {
    fn label(&self) -> String {
        "wallpaper".to_string()
    }

    fn check(&self, _ctx: &mut Context) -> Result<Status> {
        let current = current_wallpaper().filter(|c| !c.is_empty());
        if !std::path::Path::new(&self.path).is_file() {
            let Some(url) = &self.url else {
                bail!("wallpaper file {} not found", self.path);
            };
            return Ok(Status::Change {
                from: current,
                to: url.clone(),
            });
        }
        Ok(match current {
            Some(c) if c.eq_ignore_ascii_case(&self.path) => Status::Ok,
            current => Status::Change {
                from: current,
                to: self.path.clone(),
            },
        })
    }

    fn apply(&self, _ctx: &mut Context) -> Result<()> {
        if let Some(url) = &self.url
            && !std::path::Path::new(&self.path).is_file()
        {
            self.download(url)?;
        }
        let key = windows_registry::CURRENT_USER
            .create(DESKTOP)
            .with_context(|| format!(r"could not open HKCU\{DESKTOP}"))?;
        key.set_string("WallPaper", &self.path)?;
        Ok(())
    }

    fn effects(&self) -> Vec<Effect> {
        vec![Effect::SetWallpaper(self.path.clone())]
    }
}

fn current_wallpaper() -> Option<String> {
    windows_registry::CURRENT_USER
        .open(DESKTOP)
        .and_then(|k| k.get_string("WallPaper"))
        .ok()
}

/// Sets the current wallpaper again so Windows picks up a new fit or an
/// automatic accent color.
fn reapply_wallpaper() -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
    };
    let Some(path) = current_wallpaper().filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    let mut path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: SPI_SETDESKWALLPAPER takes a NUL-terminated UTF-16 path.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            path.as_mut_ptr().cast(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok == 0 {
        bail!("SystemParametersInfo(SPI_SETDESKWALLPAPER) failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn area(yaml: &str) -> Result<Personalization> {
        let text = format!("settings:\n  personalization:\n{yaml}");
        Ok(Config::parse(&text)?.settings.personalization.unwrap())
    }

    #[test]
    fn parses_personalization() {
        let p = area(
            "    windowsMode: dark\n    appMode: light\n    transparencyEffects: false\n    \
             accentColor: \"#0078d4\"\n    showAccentColorOnStartAndTaskbar: true\n    \
             showAccentColorOnTitleBars: true\n    wallpaper: C:/Windows/Web/Wallpaper/Windows/img0.jpg\n    \
             wallpaperFit: fill\n    showLockScreenTips: false\n",
        )
        .unwrap();
        assert_eq!(p.windows_mode, Some(Mode::Dark));
        assert_eq!(p.app_mode, Some(Mode::Light));
        assert_eq!(p.wallpaper_fit, Some(WallpaperFit::Fill));
        let mut out = Vec::new();
        resources(&p, &mut out).unwrap();
        // 5 colors + 2 accent + wallpaper + 2 fit + 2 lock screen.
        assert_eq!(out.len(), 12);

        let auto = area("    accentColor: automatic\n").unwrap();
        resources(&auto, &mut Vec::new()).unwrap();
    }

    #[test]
    fn rejects_bad_values() {
        assert!(area("    windowsMode: custom\n").is_err());
        assert!(area("    wallpaperFit: zoom\n").is_err());
        let bad_color = area("    accentColor: blue\n").unwrap();
        assert!(resources(&bad_color, &mut Vec::new()).is_err());
        let relative = area("    wallpaper: wall.jpg\n").unwrap();
        assert!(resources(&relative, &mut Vec::new()).is_err());
        let http = area("    wallpaper: http://example.com/wall.jpg\n").unwrap();
        assert!(resources(&http, &mut Vec::new()).is_err());
    }

    #[test]
    fn wallpaper_from_url() {
        let w = Wallpaper::new("https://example.com/pics/Wall.PNG?size=4k").unwrap();
        assert!(w.path.ends_with(".png"), "{}", w.path);
        assert!(w.path.contains(r"\vindu\wallpapers\"), "{}", w.path);
        let other = Wallpaper::new("https://example.com/pics/other.png").unwrap();
        assert_ne!(w.path, other.path);
        assert_eq!(url_extension("https://example.com/photo/123"), "jpg");
        assert_eq!(url_extension("https://example.com/a.b/wall.jpeg"), "jpeg");
    }

    #[test]
    fn accent_color_layouts() {
        let rgb = parse_color("#0078D4").unwrap();
        assert_eq!(abgr(rgb), 0xFFD4_7800);
        assert_eq!(colorization(rgb), 0xC400_78D4);
        let shades = shades(rgb);
        assert_eq!(shades[3], rgb);
        // Close to what Windows itself derives for the default blue.
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 0x30);
        assert!(near(shades[0], [0x99, 0xEB, 0xFF]), "{:X?}", shades[0]);
        assert!(near(shades[4], [0x00, 0x67, 0xC0]), "{:X?}", shades[4]);
        assert!(near(shades[6], [0x00, 0x1A, 0x68]), "{:X?}", shades[6]);
    }
}
