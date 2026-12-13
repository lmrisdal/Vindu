//! `vindu setup`: finishing a PC installed from `vindu media` media, without
//! anyone at the keyboard.
//!
//! First, during Windows Setup's specialize pass, `vindu setup --specialize`
//! applies what doesn't need an account (see `media::specialize`). Then the
//! answer file signs in automatically and runs `vindu setup --install`
//! once. That copies vindu and the config into the profile and registers a
//! scheduled task that runs `vindu setup` at every sign-in, as the user,
//! with administrator rights and without a UAC prompt. Each run waits for
//! the network and winget, then applies the config until nothing is left
//! to change, restarting Windows when a change needs it (automatic sign-in
//! picks up again after the restart). When done it removes the task, turns
//! automatic sign-in off and deletes the password Windows kept for it.

use std::io::{BufRead, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::BSTR;

use crate::com::Com;
use crate::media::unattend::esc;

/// Where the answer file's `$OEM$` folder puts vindu and the config on the
/// new PC.
pub const PAYLOAD: &str = r"C:\vindu";
/// The task's folder and name in Task Scheduler.
const TASK_FOLDER: &str = r"\vindu";
const TASK_NAME: &str = "setup";
/// Sign-ins with a run of `vindu setup` before it gives up.
const MAX_RUNS: u32 = 5;
/// Applies per sign-in before it gives up for that sign-in.
const PASSES: u32 = 3;
const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";

/// `%LOCALAPPDATA%\vindu\setup.json`: what `vindu setup` is doing.
#[derive(Serialize, Deserialize)]
struct Progress {
    /// The config, in the user's profile.
    config: PathBuf,
    /// How many sign-ins ran setup so far.
    runs: u32,
}

/// The log of `vindu setup --specialize`, next to the config.
fn specialize_log() -> PathBuf {
    Path::new(PAYLOAD).join("specialize.log")
}

/// From the answer file, in Setup's specialize pass: applies the part of
/// the config that can be applied before any account exists. Never fails
/// Setup: what goes wrong is logged and applied again at the first sign-in.
pub fn specialize(config: &Path) -> Result<ExitCode> {
    let mut log = std::fs::File::create(specialize_log()).ok();
    let mut say = |text: &str| {
        println!("{text}");
        if let Some(log) = log.as_mut() {
            let _ = writeln!(log, "{text}");
        }
    };
    say("vindu setup --specialize: applying what doesn't need an account.");
    let result = (|| -> Result<super::specialize::Outcome> {
        let state = crate::state::State::load(config)?;
        let resources = crate::modules::resources(&crate::config::Config::load(config)?, &state)?;
        super::specialize::run(&resources, &mut say)
    })();
    match result {
        Ok(outcome) => say(&format!(
            "{} changed, {} already ok, {} failed; the rest at the first sign-in.",
            outcome.changed, outcome.ok, outcome.failed
        )),
        Err(err) => say(&format!(
            "error: {err:#}\nEverything is applied at the first sign-in instead."
        )),
    }
    Ok(ExitCode::SUCCESS)
}

/// From the answer file, at the first sign-in: installs vindu and the
/// config into the profile, then starts setup in its scheduled task.
pub fn install(config: &Path) -> Result<ExitCode> {
    let local = local_app_data()?;
    let profile = PathBuf::from(std::env::var_os("USERPROFILE").context("USERPROFILE is not set")?);

    // vindu itself, where the installer puts it, and on the PATH.
    let programs = local.join(r"Programs\vindu");
    std::fs::create_dir_all(&programs)?;
    let exe = programs.join("vindu.exe");
    std::fs::copy(std::env::current_exe()?, &exe)
        .with_context(|| format!("could not copy vindu to {}", exe.display()))?;
    add_to_path(&programs)?;

    // The config folder, as it was next to the config file.
    let source = config.parent().context("config has no folder")?;
    let name = config.file_name().context("config has no file name")?;
    let target = profile.join("vindu");
    super::copy_dir(source, &target)?;
    let progress = Progress {
        config: target.join(name),
        runs: 0,
    };
    save(&progress)?;
    // The specialize log starts the setup log, as C:\vindu goes away.
    if let Ok(text) = std::fs::read_to_string(specialize_log()) {
        let _ = std::fs::write(local.join(r"vindu\setup.log"), text + "\n");
    }

    let _com = Com::init()?;
    register_task(&exe)?;
    run_task()?;
    Ok(ExitCode::SUCCESS)
}

/// From the scheduled task, at each sign-in.
pub fn run() -> Result<ExitCode> {
    let log_path = local_app_data()?.join(r"vindu\setup.log");
    let log = Arc::new(Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("could not open {}", log_path.display()))?,
    ));
    let say = |text: &str| {
        println!("{text}");
        let _ = writeln!(log.lock().unwrap(), "{text}");
    };

    let Some(mut progress) = load()? else {
        // Nothing to do: setup finished, or was never started here.
        let _com = Com::init()?;
        let _ = delete_task();
        return Ok(ExitCode::SUCCESS);
    };
    progress.runs += 1;
    save(&progress)?;
    say(&format!(
        "vindu is setting up this PC (sign-in {} of at most {MAX_RUNS}).\n\
         Leave this window open; it closes by itself when done.\n",
        progress.runs
    ));
    if progress.runs > MAX_RUNS {
        say("Setup ran at the last sign-ins without finishing, so it stops here.");
        return finish(false, &log_path);
    }

    wait_for_network(&say);
    wait_for_winget(&say);

    for pass in 1..=PASSES {
        say(&format!("\n== vindu apply, pass {pass} ==\n"));
        let summary = apply(&progress.config, &log)?;
        let pending = restart_pending();
        match summary {
            Some(Summary {
                changed: 0,
                failed: 0,
            }) => return finish(true, &log_path),
            _ if pending => {
                say("\nWindows needs a restart to finish some changes; restarting in 15 seconds.");
                say("vindu carries on after the restart.");
                restart()?;
                return Ok(ExitCode::SUCCESS);
            }
            _ => {}
        }
    }
    if progress.runs < MAX_RUNS {
        say("\nSome changes didn't finish; trying again after a restart in 15 seconds.");
        restart()?;
        return Ok(ExitCode::SUCCESS);
    }
    finish(false, &log_path)
}

/// Removes everything setup left behind; on failure keeps the log on the
/// desktop.
fn finish(ok: bool, log_path: &Path) -> Result<ExitCode> {
    let _com = Com::init()?;
    let mut problems = Vec::new();
    if let Err(err) = delete_task() {
        problems.push(format!("could not remove the scheduled task: {err:#}"));
    }
    if let Err(err) = stop_automatic_sign_in() {
        problems.push(format!("could not turn off automatic sign-in: {err:#}"));
    }
    if Path::new(PAYLOAD).exists()
        && let Err(err) = std::fs::remove_dir_all(PAYLOAD)
    {
        problems.push(format!("could not delete {PAYLOAD}: {err}"));
    }
    let _ = std::fs::remove_file(progress_path()?);

    println!();
    if ok {
        println!(
            "This PC is set up. vindu is installed; run `vindu plan` any time to compare it with the config."
        );
    } else {
        let desktop = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
            .join(r"Desktop\vindu setup log.txt");
        let _ = std::fs::copy(log_path, &desktop);
        println!(
            "Setup stopped with changes left over. The log is on the desktop ({}); \
             run `vindu apply` to try again.",
            desktop.display()
        );
    }
    for problem in &problems {
        println!("  ! {problem}");
    }
    println!("\nPress Enter to close this window.");
    let _ = std::io::stdin().read_line(&mut String::new());
    Ok(if ok && problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The summary line `apply` ends with.
#[derive(Debug, PartialEq, Eq)]
struct Summary {
    changed: u32,
    failed: u32,
}

fn parse_summary(line: &str) -> Option<Summary> {
    // `3 changed, 120 already ok, 0 failed`
    let mut numbers = line.split(", ").map(|part| {
        let (n, rest) = part.trim().split_once(' ')?;
        Some((n.parse::<u32>().ok()?, rest))
    });
    let (changed, "changed") = numbers.next()?? else {
        return None;
    };
    let (_, "already ok") = numbers.next()?? else {
        return None;
    };
    let (failed, "failed") = numbers.next()?? else {
        return None;
    };
    Some(Summary { changed, failed })
}

/// Runs `vindu apply` with its output shown and logged. `None` if it ended
/// without its summary.
fn apply(config: &Path, log: &Arc<Mutex<std::fs::File>>) -> Result<Option<Summary>> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["apply", "--restart-explorer", "--no-elevate", "--config"])
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start vindu apply")?;
    let summary = Arc::new(Mutex::new(None));
    let tee = |stream: Box<dyn Read + Send>| {
        let (log, summary) = (log.clone(), summary.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                println!("{line}");
                let _ = writeln!(log.lock().unwrap(), "{line}");
                if let Some(found) = parse_summary(&line) {
                    *summary.lock().unwrap() = Some(found);
                }
            }
        })
    };
    let out = tee(Box::new(child.stdout.take().unwrap()));
    let err = tee(Box::new(child.stderr.take().unwrap()));
    child.wait()?;
    let _ = out.join();
    let _ = err.join();
    Ok(summary.lock().unwrap().take())
}

fn wait_for_network(say: &dyn Fn(&str)) {
    const URLS: [&str; 2] = [
        "https://www.msftconnecttest.com/connecttest.txt",
        "https://www.microsoft.com/",
    ];
    let start = Instant::now();
    let mut told = false;
    while start.elapsed() < Duration::from_secs(600) {
        if URLS.iter().any(|url| crate::http::get(url, &[]).is_ok()) {
            return;
        }
        if !told {
            say("Waiting for the network...");
            told = true;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    say("No network after 10 minutes; going on without it.");
}

/// winget comes with App Installer, which Windows registers for a new user
/// a few minutes after the first sign-in. Registers it now if it isn't yet.
fn wait_for_winget(say: &dyn Fn(&str)) {
    let works = || {
        Command::new("winget")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if works() {
        return;
    }
    say("Waiting for winget...");
    let _ = register_app_installer();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(300) {
        if works() {
            return;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    say("winget isn't available after 5 minutes; packages from winget will fail this time.");
}

fn register_app_installer() -> Result<()> {
    use windows::Foundation::Collections::IIterable;
    use windows::Management::Deployment::{DeploymentOptions, PackageManager, PackageVolume};
    use windows::core::HSTRING;
    let manager = PackageManager::new()?;
    manager
        .RegisterPackageByFamilyNameAndOptionalPackagesAsync(
            &HSTRING::from("Microsoft.DesktopAppInstaller_8wekyb3d8bbwe"),
            None::<&IIterable<HSTRING>>,
            DeploymentOptions::None,
            None::<&PackageVolume>,
            None::<&IIterable<HSTRING>>,
        )?
        .join()?;
    Ok(())
}

/// Whether Windows waits for a restart to finish installing something.
fn restart_pending() -> bool {
    const KEYS: [&str; 2] = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
    ];
    KEYS.iter()
        .any(|key| windows_registry::LOCAL_MACHINE.open(key).is_ok())
}

fn restart() -> Result<()> {
    use windows_sys::Win32::System::Shutdown::{
        InitiateShutdownW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OPERATINGSYSTEM,
        SHTDN_REASON_MINOR_RECONFIG, SHUTDOWN_FORCE_OTHERS, SHUTDOWN_RESTART,
    };
    super::specialize::enable_privilege("SeShutdownPrivilege")?;
    let message: Vec<u16> = "vindu restarts Windows to finish setting up this PC."
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: a NUL-terminated message; the local machine.
    let err = unsafe {
        InitiateShutdownW(
            std::ptr::null(),
            message.as_ptr(),
            15,
            SHUTDOWN_RESTART | SHUTDOWN_FORCE_OTHERS,
            SHTDN_REASON_MAJOR_OPERATINGSYSTEM
                | SHTDN_REASON_MINOR_RECONFIG
                | SHTDN_REASON_FLAG_PLANNED,
        )
    };
    if err != 0 {
        bail!(
            "could not restart Windows: {}",
            std::io::Error::from_raw_os_error(err as i32)
        );
    }
    Ok(())
}

/// Turns off automatic sign-in and deletes the password Windows stored for
/// it, in plain text, in the registry.
fn stop_automatic_sign_in() -> Result<()> {
    let key = windows_registry::LOCAL_MACHINE
        .create(WINLOGON)
        .context("could not open the sign-in settings")?;
    key.set_string("AutoAdminLogon", "0")?;
    for name in ["DefaultPassword", "AutoLogonCount"] {
        let _ = key.remove_value(name);
    }
    Ok(())
}

/// Adds `dir` to the user's PATH, as the installer does.
fn add_to_path(dir: &Path) -> Result<()> {
    let key = windows_registry::CURRENT_USER.create("Environment")?;
    let current = key.get_string("Path").unwrap_or_default();
    let dir = dir.display().to_string();
    if current
        .split(';')
        .any(|entry| entry.trim_end_matches('\\').eq_ignore_ascii_case(&dir))
    {
        return Ok(());
    }
    let value = if current.is_empty() {
        dir
    } else {
        format!("{};{dir}", current.trim_end_matches(';'))
    };
    key.set_expand_string("Path", value)?;
    crate::effects::run(
        &crate::resource::Effect::SettingChange("Environment"),
        &crate::effects::Restarts {
            explorer: false,
            wsl: false,
            ask: false,
        },
    )
}

fn task_service() -> Result<ITaskService> {
    // SAFETY: COM calls with live arguments; empty VARIANTs mean this PC
    // and the current user.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_ALL)
            .context("could not start Task Scheduler")?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service)
    }
}

/// The scheduled task that runs `vindu setup` at each sign-in of this user.
fn register_task(exe: &Path) -> Result<()> {
    let user = format!(
        r"{}\{}",
        std::env::var("USERDOMAIN").unwrap_or_else(|_| ".".into()),
        std::env::var("USERNAME").context("USERNAME is not set")?
    );
    let xml = task_xml(&user, &exe.display().to_string());
    // SAFETY: COM calls with live arguments.
    unsafe {
        let service = task_service()?;
        let root = service.GetFolder(&BSTR::from(r"\"))?;
        let folder = match service.GetFolder(&BSTR::from(TASK_FOLDER)) {
            Ok(folder) => folder,
            Err(_) => root.CreateFolder(&BSTR::from(TASK_FOLDER), &VARIANT::default())?,
        };
        folder
            .RegisterTask(
                &BSTR::from(TASK_NAME),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::default(),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::default(),
            )
            .context("could not register the setup task")?;
    }
    Ok(())
}

fn task_xml(user: &str, exe: &str) -> String {
    let user = esc(user);
    let exe = esc(exe);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Finishes setting up this PC with vindu after Windows was installed. Removes itself when done.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>setup</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn run_task() -> Result<()> {
    // SAFETY: COM calls with live arguments.
    unsafe {
        let task = task_service()?
            .GetFolder(&BSTR::from(TASK_FOLDER))?
            .GetTask(&BSTR::from(TASK_NAME))?;
        task.Run(&VARIANT::default())
            .context("could not start the setup task")?;
    }
    Ok(())
}

fn delete_task() -> Result<()> {
    // SAFETY: COM calls with live arguments.
    unsafe {
        let service = task_service()?;
        let Ok(folder) = service.GetFolder(&BSTR::from(TASK_FOLDER)) else {
            return Ok(());
        };
        let _ = folder.DeleteTask(&BSTR::from(TASK_NAME), 0);
        let _ = service
            .GetFolder(&BSTR::from(r"\"))?
            .DeleteFolder(&BSTR::from(TASK_FOLDER), 0);
    }
    Ok(())
}

fn local_app_data() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?,
    ))
}

fn progress_path() -> Result<PathBuf> {
    Ok(local_app_data()?.join(r"vindu\setup.json"))
}

fn load() -> Result<Option<Progress>> {
    let path = progress_path()?;
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("invalid {}", path.display()))?,
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("could not read {}", path.display())),
    }
}

fn save(progress: &Progress) -> Result<()> {
    let path = progress_path()?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, serde_json::to_string_pretty(progress)?)
        .with_context(|| format!("could not write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_apply_summary() {
        assert_eq!(
            parse_summary("3 changed, 120 already ok, 1 failed"),
            Some(Summary {
                changed: 3,
                failed: 1
            })
        );
        assert_eq!(parse_summary("0 to change, 5 already ok, 0 failed"), None);
        assert_eq!(
            parse_summary("  + settings.explorer.showHidden: true"),
            None
        );
    }

    #[test]
    fn writes_the_task() {
        let xml = task_xml(
            r"PC\alex",
            r"C:\Users\alex\AppData\Local\Programs\vindu\vindu.exe",
        );
        assert!(xml.contains(r"<UserId>PC\alex</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Arguments>setup</Arguments>"));
    }
}
