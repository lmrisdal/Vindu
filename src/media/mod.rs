//! `vindu media`: Windows install media that installs and sets up a PC
//! without anyone at the keyboard.
//!
//! From an official Windows ISO, it writes a new ISO with:
//! - `autounattend.xml` from the `install` section (`unattend.rs`), so
//!   Setup asks nothing;
//! - vindu and the config folder in `sources\$OEM$\$1\vindu`, which Setup
//!   copies to `C:\vindu`. The answer file runs it twice: in Setup's
//!   specialize pass for what doesn't need an account (`specialize.rs`), and
//!   at the first sign-in, which installs it and applies the rest
//!   (`setup.rs`).

pub mod install;
mod iso;
pub mod setup;
pub mod specialize;
pub(crate) mod unattend;
mod wim;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result, bail};

pub use install::Install;

use crate::config::Config;
use install::{Disk, Edition};

pub struct Options {
    pub config: PathBuf,
    pub iso: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub dry_run: bool,
    /// Default: the edition's generic key.
    pub product_key: Option<String>,
}

pub fn run(options: &Options) -> Result<ExitCode> {
    let config = Config::load(&options.config)?;
    let Some(install) = &config.install else {
        bail!(
            "{} has no `install` section, which says how Windows is installed",
            options.config.display()
        );
    };
    install.validate()?;
    if let Some(key) = &options.product_key {
        install::check_product_key(key)?;
    }
    let product_key = options.product_key.as_deref();
    let computer_name = config
        .settings
        .system
        .as_ref()
        .and_then(|s| s.computer_name.as_deref());
    if let Some(name) = computer_name {
        crate::settings::system::check_computer_name(name)?;
    }

    if options.dry_run {
        let answers = answers(
            install,
            None,
            product_key,
            computer_name,
            String::new(),
            &config_name(&options.config),
        )?;
        print!("{}", unattend::write(&answers));
        if install.user.password.is_none() {
            eprintln!("\nThe password is asked for when the media is made.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let iso = options
        .iso
        .as_ref()
        .context("--iso is needed (or --dry-run)")?;
    let output = options.output.as_ref().context("--output is needed")?;
    if output.exists() {
        bail!("{} already exists", output.display());
    }
    if !crate::elevate::is_elevated() {
        bail!("making install media needs administrator rights (to attach the ISO)");
    }
    let password = match &install.user.password {
        Some(password) => password.clone(),
        None => ask_password(&install.user.name)?,
    };

    // The ISO's files (about 10 GB) are copied next to the Windows ISO while
    // the media is made.
    let work = std::path::absolute(iso)?
        .parent()
        .context("the Windows ISO has no parent folder")?
        .join("vindu-media");
    let media = work.join("media");
    if work.exists() {
        std::fs::remove_dir_all(&work)
            .with_context(|| format!("could not clear {}", work.display()))?;
    }
    std::fs::create_dir_all(&work)?;

    // Whatever happens, the work folder (several GB) doesn't stay behind.
    let result = (|| -> Result<unattend::Answers> {
        println!("Copying the files of {} (several GB)...", iso.display());
        {
            let attached = iso::attach(iso)?;
            let bytes = iso::copy_tree(&attached.root, &media)?;
            println!("Copied {:.1} GB.", bytes as f64 / 1e9);
        }

        let sources = media.join("sources");
        let wim = ["install.wim", "install.esd"]
            .iter()
            .map(|name| sources.join(name))
            .find(|path| path.exists())
            .context("the ISO has no sources\\install.wim or install.esd; is it a Windows ISO?")?;
        let images = wim::images(&wim)?;
        let edition = install.edition.unwrap_or(Edition::Pro);
        let image = images
            .iter()
            .find(|i| i.edition_id.eq_ignore_ascii_case(edition.id()))
            .with_context(|| {
                let names: Vec<&str> = images.iter().map(|i| i.name.as_str()).collect();
                format!(
                    "the ISO has no {} edition; it has: {}",
                    edition.name(),
                    names.join(", ")
                )
            })?
            .clone();
        println!("Installing {} (image {}).", image.name, image.index);

        let answers = answers(
            install,
            Some(&image),
            product_key,
            computer_name,
            password,
            &config_name(&options.config),
        )?;
        let xml = unattend::write(&answers);
        std::fs::write(media.join("autounattend.xml"), xml)?;
        // Keeps a firmware key for another edition from steering Setup.
        std::fs::write(
            sources.join("ei.cfg"),
            format!("[EditionID]\r\n{}\r\n[Channel]\r\nRetail\r\n", edition.id()),
        )?;

        // vindu and the config, copied to C:\vindu by Setup.
        let payload = sources.join(r"$OEM$\$1\vindu");
        std::fs::create_dir_all(&payload)?;
        std::fs::copy(std::env::current_exe()?, payload.join("vindu.exe"))?;
        let config_dir = std::path::absolute(&options.config)?
            .parent()
            .context("config has no folder")?
            .to_path_buf();
        copy_dir(&config_dir, &payload.join("config"))?;

        iso::write(&media, output, "VINDU")?;
        println!("Wrote {}.", output.display());
        Ok(answers)
    })();
    if let Err(err) = std::fs::remove_dir_all(&work) {
        println!("Could not delete {}: {err}", work.display());
    }
    let answers = result?;
    println!(
        "\nThe answer file holds the account password: delete or wipe the ISO and any USB stick \
         made from it once Windows is installed."
    );
    if answers.disk == Disk::Wipe {
        println!(
            "This media erases disk 0 of the PC it boots without asking. Boot it only on the PC \
             you mean to install."
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The answer file's contents: the `install` section with defaults taken
/// from the image and from this PC.
fn answers(
    install: &Install,
    image: Option<&wim::Image>,
    product_key: Option<&str>,
    computer_name: Option<&str>,
    password: String,
    config_name: &str,
) -> Result<unattend::Answers> {
    let edition = install.edition.unwrap_or(Edition::Pro);
    let language = match (&install.language, image) {
        (Some(language), Some(image)) if !language.eq_ignore_ascii_case(&image.language) => {
            bail!(
                "install.language is {language}, but the ISO is in {}; use an ISO in {language}, \
                 or leave install.language out",
                image.language
            );
        }
        (Some(language), _) => language.clone(),
        (None, Some(image)) if !image.language.is_empty() => image.language.clone(),
        (None, _) => host::ui_language(),
    };
    let locale = match &install.locale {
        Some(locale) => {
            host::check_locale(locale).with_context(|| format!("install.locale {locale}"))?;
            locale.clone()
        }
        None => host::locale(),
    };
    let keyboard = match &install.keyboard {
        Some(keyboard) => keyboard.clone(),
        None => host::keyboard(),
    };
    let time_zone = match &install.time_zone {
        Some(zone) => {
            if !host::time_zone_exists(zone) {
                bail!("install.timeZone: Windows has no time zone `{zone}` (see `tzutil /l`)");
            }
            zone.clone()
        }
        None => host::time_zone()?,
    };
    Ok(unattend::Answers {
        arch: image.map_or("amd64", |i| i.arch),
        language,
        locale,
        keyboard,
        time_zone,
        computer_name: computer_name.map(str::to_string),
        disk: install.disk.unwrap_or(Disk::Choose),
        edition,
        image_index: image.map(|i| i.index),
        product_key: product_key
            .unwrap_or_else(|| edition.generic_key())
            .to_string(),
        user: install.user.name.clone(),
        password,
        check_hardware: install.check_hardware.unwrap_or(true),
        // `vindu setup` from the copy Setup puts in C:\vindu.
        specialize: format!(
            r#""{payload}\vindu.exe" setup --specialize --config "{payload}\config\{config_name}""#,
            payload = setup::PAYLOAD,
        ),
        first_logon: format!(
            r#""{payload}\vindu.exe" setup --install --config "{payload}\config\{config_name}""#,
            payload = setup::PAYLOAD,
        ),
    })
}

fn config_name(config: &Path) -> String {
    config
        .file_name()
        .map_or_else(|| "vindu.yaml".into(), |n| n.to_string_lossy().into_owned())
}

/// Copies a config folder, leaving out hidden files and folders (`.git`).
pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("could not create {}", to.display()))?;
    for entry in
        std::fs::read_dir(from).with_context(|| format!("could not read {}", from.display()))?
    {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)
                .with_context(|| format!("could not copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Asks for the account's password twice, without showing it.
fn ask_password(user: &str) -> Result<String> {
    loop {
        let first = host::read_hidden(&format!("Password for {user} (empty for none): "))?;
        let second = host::read_hidden("Again: ")?;
        if first == second {
            return Ok(first);
        }
        println!("The two didn't match; try again.");
    }
}

/// Defaults read from the PC `vindu media` runs on.
mod host {
    use anyhow::{Result, bail};
    use windows_sys::Win32::Globalization::{
        GetUserDefaultLocaleName, GetUserDefaultUILanguage, IsValidLocaleName, LCIDToLocaleName,
    };
    use windows_sys::Win32::System::Console::{
        ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW;

    const NAME_LEN: usize = 85;

    fn text(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    pub fn locale() -> String {
        let mut buf = [0u16; NAME_LEN];
        // SAFETY: the buffer is as long as the length passed.
        unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        let name = text(&buf);
        if name.is_empty() {
            "en-US".into()
        } else {
            name
        }
    }

    pub fn ui_language() -> String {
        let mut buf = [0u16; NAME_LEN];
        // SAFETY: the buffer is as long as the length passed.
        unsafe {
            LCIDToLocaleName(
                u32::from(GetUserDefaultUILanguage()),
                buf.as_mut_ptr(),
                buf.len() as i32,
                0,
            )
        };
        let name = text(&buf);
        if name.is_empty() {
            "en-US".into()
        } else {
            name
        }
    }

    pub fn check_locale(name: &str) -> Result<()> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name.
        if unsafe { IsValidLocaleName(wide.as_ptr()) } == 0 {
            bail!("not a language tag Windows knows, such as en-US");
        }
        Ok(())
    }

    /// The active keyboard layout, as `<language id>:<layout id>`.
    pub fn keyboard() -> String {
        let mut buf = [0u16; 9];
        // SAFETY: KL_NAMELENGTH (9) characters.
        unsafe { GetKeyboardLayoutNameW(buf.as_mut_ptr()) };
        let layout = text(&buf);
        if layout.len() != 8 {
            return "0409:00000409".into();
        }
        format!("{}:{layout}", &layout[4..])
    }

    const ZONES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";

    pub fn time_zone() -> Result<String> {
        Ok(windows_registry::LOCAL_MACHINE
            .open(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation")?
            .get_string("TimeZoneKeyName")?)
    }

    pub fn time_zone_exists(name: &str) -> bool {
        windows_registry::LOCAL_MACHINE
            .open(format!(r"{ZONES}\{name}"))
            .is_ok()
    }

    /// Reads a line from the console without echoing it.
    pub fn read_hidden(prompt: &str) -> Result<String> {
        use std::io::Write;
        print!("{prompt}");
        std::io::stdout().flush()?;
        // SAFETY: the console input handle; its mode is put back.
        let (handle, mode) = unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0;
            GetConsoleMode(handle, &mut mode);
            SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT);
            (handle, mode)
        };
        let mut line = String::new();
        let result = std::io::stdin().read_line(&mut line);
        // SAFETY: as above.
        unsafe { SetConsoleMode(handle, mode) };
        println!();
        result?;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }
}
