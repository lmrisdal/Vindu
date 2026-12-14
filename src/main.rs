#[cfg(not(windows))]
compile_error!("vindu only builds for Windows; the default target is set in .cargo/config.toml");

mod com;
mod config;
mod effects;
mod elevate;
mod export;
mod features;
mod files;
mod formats;
mod group_policy;
mod http;
mod media;
mod modules;
mod packages;
mod programs;
mod progress;
mod registry;
mod resource;
mod scheduled_tasks;
mod sections;
mod services;
mod settings;
mod state;
mod tweaks;
mod wsl;
mod xbox_mode;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, Result};
use clap::{Args, Parser, Subcommand};

use crate::config::Config;
use crate::effects::Restarts;
use crate::resource::{Context, Effect, Resource, Status, Tracked};
use crate::state::State;

/// Declarative setup for a Windows desktop.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show what `apply` would change, without changing anything.
    Plan(Common),
    /// Change the machine to match the config.
    Apply {
        #[command(flatten)]
        common: Common,
        /// Restart Explorer at the end, without asking, if an Explorer setting
        /// changed. Otherwise vindu asks at the end.
        #[arg(long)]
        restart_explorer: bool,
        /// Shut down WSL at the end if a WSL setting changed, so it takes
        /// effect. This closes every open WSL shell, including the one
        /// vindu may have been started from.
        #[arg(long)]
        restart_wsl: bool,
        /// Don't ask to run as administrator, even if some changes need it
        /// (they will fail instead).
        #[arg(long)]
        no_elevate: bool,
        /// Set by vindu when it starts itself as administrator: the process
        /// whose console to write to.
        #[arg(long, hide = true)]
        elevated_from: Option<u32>,
    },
    /// Forget that vindu installed a program, so dropping them from the
    /// config leaves them installed.
    Forget {
        /// Packages as `plan` shows them, e.g. `winget:Git.Git`, or just the
        /// id if only one package manager has it.
        #[arg(required = true)]
        packages: Vec<String>,
        /// Config file the packages were installed for.
        #[arg(short, long, env = "VINDU_CONFIG", default_value = "vindu.yaml")]
        config: PathBuf,
    },
    /// Write a config that matches the current machine.
    Export {
        /// Section to export, e.g. `settings.explorer`. Everything if left
        /// out.
        section: Option<String>,
        /// File to write instead of printing. Must not exist yet.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Also write settings and tweaks that are at their Windows default.
        #[arg(long)]
        include_defaults: bool,
    },
    /// Create Windows install media that installs Windows and applies the
    /// config at the first sign-in. Needs administrator rights.
    Media {
        /// Config file to use.
        #[arg(short, long, env = "VINDU_CONFIG", default_value = "vindu.yaml")]
        config: PathBuf,
        /// An official Windows 11 ISO, from Microsoft's download page.
        #[arg(long, required_unless_present = "dry_run")]
        iso: Option<PathBuf>,
        /// The ISO to write. Must not exist yet.
        #[arg(short, long, required_unless_present = "dry_run")]
        output: Option<PathBuf>,
        /// Only print the answer file (autounattend.xml).
        #[arg(long)]
        dry_run: bool,
        /// The Windows product key, XXXXX-XXXXX-XXXXX-XXXXX-XXXXX. Default:
        /// the edition's generic key, which installs Windows without
        /// activating it; a PC with a digital licence activates once online.
        #[arg(long)]
        product_key: Option<String>,
        /// Set by vindu when it starts itself as administrator.
        #[arg(long, hide = true)]
        elevated_from: Option<u32>,
    },
    /// Finish setting up a PC installed from `vindu media` media. Run by
    /// Windows at sign-in, not by hand.
    #[command(hide = true)]
    Setup {
        /// Install vindu and the config from the media, then start setup.
        #[arg(long, conflicts_with = "specialize")]
        install: bool,
        /// Apply what doesn't need an account, in Windows Setup's specialize pass.
        #[arg(long)]
        specialize: bool,
        /// The config on the media, with --install or --specialize.
        #[arg(short, long)]
        config: Option<PathBuf>,
    },
    /// Print the JSON schema for the config file (for editor autocomplete).
    Schema {
        /// Also describe the programs of the modules this config imports.
        #[arg(short, long)]
        config: Option<PathBuf>,
    },
}

#[derive(Args)]
struct Common {
    /// Config file to use.
    #[arg(short, long, env = "VINDU_CONFIG", default_value = "vindu.yaml")]
    config: PathBuf,
    /// Also list items that already match.
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> ExitCode {
    com::keep_alive();
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Cmd::Schema { config } => {
            let schema = match config {
                None => config::json_schema(),
                Some(path) => {
                    let modules =
                        modules::load(&Config::load(&path)?.modules, &programs::built_in())?;
                    config::json_schema_with(&modules)
                }
            };
            println!("{schema}");
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Export {
            section,
            output,
            include_defaults,
        } => {
            if let Some(path) = &output
                && path.exists()
            {
                anyhow::bail!("{} already exists", path.display());
            }
            let config = export::export(section.as_deref(), include_defaults)?;
            let yaml = export::to_yaml(&config, include_defaults)?;
            match output {
                Some(path) => {
                    std::fs::write(&path, yaml)
                        .with_context(|| format!("could not write {}", path.display()))?;
                    eprintln!("Wrote {}", path.display());
                }
                None => print!("{yaml}"),
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Media {
            config,
            iso,
            output,
            dry_run,
            product_key,
            elevated_from,
        } => {
            let options = media::Options {
                config,
                iso,
                output,
                dry_run,
                product_key,
            };
            if !dry_run && elevated_from.is_none() && !elevate::is_elevated() {
                return relaunch_media(&options);
            }
            let own_window = elevated_from.is_some_and(|pid| !elevate::attach_console(pid));
            let result = media::run(&options);
            if own_window {
                if let Err(err) = &result {
                    eprintln!("error: {err:#}");
                }
                println!("Press Enter to close this window.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            result
        }
        Cmd::Setup {
            install,
            specialize,
            config,
        } => {
            if install || specialize {
                let config = config.context("--install and --specialize need --config")?;
                if specialize {
                    media::setup::specialize(&config)
                } else {
                    media::setup::install(&config)
                }
            } else {
                media::setup::run()
            }
        }
        Cmd::Forget { packages, config } => {
            let mut state = State::load(&config)?;
            // Look them all up first, so a typo changes nothing.
            let keys = packages
                .iter()
                .map(|name| state.find(name))
                .collect::<Result<Vec<_>>>()?;
            for key in &keys {
                state.remove(key);
            }
            state.save()?;
            for key in &keys {
                println!("Forgot {key}; vindu won't uninstall it.");
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Plan(common) => {
            let mut state = State::load(&common.config)?;
            let resources = sections::resources(&Config::load(&common.config)?, &state)?;
            execute(&common, &resources, &mut state, None)
        }
        Cmd::Apply {
            common,
            restart_explorer,
            restart_wsl,
            no_elevate,
            elevated_from,
        } => {
            let own_window = elevated_from.is_some_and(|pid| !elevate::attach_console(pid));
            let mut state = State::load(&common.config)?;
            let resources = sections::resources(&Config::load(&common.config)?, &state)?;
            let restarts = Restarts {
                explorer: restart_explorer,
                wsl: restart_wsl,
                // The administrator copy doesn't ask: Explorer started from
                // it would run as administrator.
                ask: elevated_from.is_none() && std::io::stdin().is_terminal(),
            };
            if elevated_from.is_none()
                && !no_elevate
                && let Some(code) = elevate_if_needed(&common, &restarts, &resources)?
            {
                return Ok(code);
            }
            let result = execute(&common, &resources, &mut state, Some(restarts));
            if own_window {
                if let Err(err) = &result {
                    eprintln!("error: {err:#}");
                }
                println!("Press Enter to close this window.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            result
        }
    }
}

/// If a change needs administrator rights and vindu doesn't have them, runs
/// `apply` again as administrator and returns its exit code. Returns `None`
/// to go on without elevating.
fn elevate_if_needed(
    common: &Common,
    restarts: &Restarts,
    resources: &[Box<dyn Resource>],
) -> Result<Option<ExitCode>> {
    if elevate::is_elevated() {
        return Ok(None);
    }
    let mut ctx = Context::default();
    let needed: Vec<String> = resources
        .iter()
        .filter(|r| r.needs_admin())
        .filter(|r| !matches!(r.check(&mut ctx), Ok(Status::Ok)))
        .map(|r| r.label())
        .collect();
    if needed.is_empty() {
        return Ok(None);
    }
    if !elevate::can_elevate() {
        println!(
            "Note: {} need administrator rights, and this account isn't an administrator; \
             they will fail. Run vindu from an administrator account to apply them.\n",
            needed.join(", ")
        );
        return Ok(None);
    }
    println!(
        "{} need administrator rights; asking to run as administrator...",
        needed.join(", ")
    );
    // The elevated copy gets a fresh environment, so pass the config path
    // explicitly rather than relying on VINDU_CONFIG.
    let config = std::path::absolute(&common.config)?;
    let mut args = vec![
        "apply".to_string(),
        "--config".to_string(),
        config.to_string_lossy().into_owned(),
        "--elevated-from".to_string(),
        std::process::id().to_string(),
    ];
    for (on, flag) in [
        (common.verbose, "--verbose"),
        (restarts.explorer, "--restart-explorer"),
        (restarts.wsl, "--restart-wsl"),
    ] {
        if on {
            args.push(flag.to_string());
        }
    }
    match elevate::relaunch(&args) {
        Ok(Some(code)) => Ok(Some(ExitCode::from(code.min(255) as u8))),
        Ok(None) => {
            println!("Not running as administrator; those changes will fail.\n");
            Ok(None)
        }
        Err(err) => {
            println!("Could not run as administrator ({err:#}); those changes will fail.\n");
            Ok(None)
        }
    }
}

/// Runs `media` again as administrator, which mounting the Windows image
/// needs.
fn relaunch_media(options: &media::Options) -> Result<ExitCode> {
    if !elevate::can_elevate() {
        anyhow::bail!(
            "making install media needs administrator rights; run vindu from an administrator account"
        );
    }
    println!("Making install media needs administrator rights; asking to run as administrator...");
    let mut args = vec![
        "media".to_string(),
        "--config".to_string(),
        std::path::absolute(&options.config)?
            .to_string_lossy()
            .into_owned(),
        "--elevated-from".to_string(),
        std::process::id().to_string(),
    ];
    for (flag, path) in [("--iso", &options.iso), ("--output", &options.output)] {
        if let Some(path) = path {
            args.push(flag.to_string());
            args.push(std::path::absolute(path)?.to_string_lossy().into_owned());
        }
    }
    if let Some(key) = &options.product_key {
        args.push("--product-key".to_string());
        args.push(key.clone());
    }
    match elevate::relaunch(&args)? {
        Some(code) => Ok(ExitCode::from(code.min(255) as u8)),
        None => anyhow::bail!("not running as administrator; no media made"),
    }
}

/// ` -c <config>` to repeat in a suggested command, unless it's the default.
fn config_arg(common: &Common) -> String {
    let config = common.config.display().to_string();
    if config == "vindu.yaml" {
        String::new()
    } else if config.contains(' ') {
        format!(" -c \"{config}\"")
    } else {
        format!(" -c {config}")
    }
}

/// `apply` is `Some` with what may be restarted; `None` means plan only.
fn execute(
    common: &Common,
    resources: &[Box<dyn Resource>],
    state: &mut State,
    apply: Option<Restarts>,
) -> Result<ExitCode> {
    let mut ctx = Context::default();
    ctx.restart_wsl = apply.as_ref().is_some_and(|r| r.wsl);
    let mut effects: Vec<Effect> = Vec::new();
    let (mut ok, mut changed, mut failed) = (0, 0, 0);

    for resource in resources {
        let label = resource.label();
        let admin = if apply.is_none() && resource.needs_admin() {
            " (needs admin)"
        } else {
            ""
        };
        let line = match progress::spin(&format!("checking {label}"), || resource.check(&mut ctx)) {
            Ok(Status::Ok) => {
                ok += 1;
                // Already gone, e.g. uninstalled by hand.
                if apply.is_some()
                    && let Some(Tracked::Removes(key) | Tracked::Dropped(key)) = resource.tracked()
                {
                    state.remove(&key);
                }
                if common.verbose {
                    println!("  = {label}");
                }
                continue;
            }
            Ok(Status::Change {
                from: Some(from),
                to,
            }) => {
                format!("  ~ {label}: {from} -> {to}{admin}")
            }
            Ok(Status::Change { from: None, to }) => format!("  + {label}: {to}{admin}"),
            Ok(Status::Remove { what }) => format!("  - {label}: {what}{admin}"),
            Err(err) => {
                failed += 1;
                println!("  ! {label}: {err:#}");
                continue;
            }
        };

        println!("{line}");
        if apply.is_none()
            && let Some(Tracked::Dropped(key)) = resource.tracked()
        {
            println!(
                "      to keep it installed: vindu forget {key}{}",
                config_arg(common)
            );
        }
        if apply.is_none() {
            changed += 1;
            continue;
        }
        let result = if resource.shows_output() {
            resource.apply(&mut ctx)
        } else {
            progress::spin("working", || resource.apply(&mut ctx))
        };
        match result {
            Ok(()) => {
                changed += 1;
                match resource.tracked() {
                    Some(Tracked::Installs(key)) => state.add(&key),
                    Some(Tracked::Removes(key) | Tracked::Dropped(key)) => state.remove(&key),
                    None => {}
                }
                for effect in resource.effects() {
                    if !effects.contains(&effect) {
                        effects.push(effect);
                    }
                }
            }
            Err(err) => {
                failed += 1;
                println!("    failed: {err:#}");
            }
        }
    }

    if apply.is_some()
        && let Err(err) = state.save()
    {
        failed += 1;
        println!("  ! {err:#}");
    }
    if let Some(restarts) = &apply {
        for effect in &effects {
            if let Err(err) = effects::run(effect, restarts) {
                failed += 1;
                println!("  ! {err:#}");
            }
        }
    }

    let verb = if apply.is_some() {
        "changed"
    } else {
        "to change"
    };
    println!("\n{changed} {verb}, {ok} already ok, {failed} failed");
    if let Some(restarts) = &apply
        && restarts.ask
        && !restarts.explorer
        && effects.contains(&Effect::RestartExplorer)
        && let Err(err) = effects::offer_explorer_restart()
    {
        println!("  ! {err:#}");
        return Ok(ExitCode::FAILURE);
    }
    Ok(if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
