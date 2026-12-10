#[cfg(not(windows))]
compile_error!("vindu only builds for Windows; the default target is set in .cargo/config.toml");

mod config;
mod effects;
mod elevate;
mod modules;
mod registry;
mod resource;
mod services;
mod settings;
mod tweaks;
mod winget;
mod wsl;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use crate::config::Config;
use crate::effects::Restarts;
use crate::resource::{Context, Effect, Resource, Status};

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
        /// Restart Explorer at the end if an Explorer setting changed.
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
    /// Print the JSON schema for the config file (for editor autocomplete).
    Schema,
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
        Cmd::Schema => {
            println!("{}", config::json_schema());
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Plan(common) => {
            let resources = modules::resources(&Config::load(&common.config)?)?;
            execute(&common, &resources, None)
        }
        Cmd::Apply {
            common,
            restart_explorer,
            restart_wsl,
            no_elevate,
            elevated_from,
        } => {
            let own_window = elevated_from.is_some_and(|pid| !elevate::attach_console(pid));
            let resources = modules::resources(&Config::load(&common.config)?)?;
            let restarts = Restarts {
                explorer: restart_explorer,
                wsl: restart_wsl,
            };
            if elevated_from.is_none()
                && !no_elevate
                && let Some(code) = elevate_if_needed(&common, &restarts, &resources)?
            {
                return Ok(code);
            }
            let result = execute(&common, &resources, Some(restarts));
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

/// `apply` is `Some` with what may be restarted; `None` means plan only.
fn execute(
    common: &Common,
    resources: &[Box<dyn Resource>],
    apply: Option<Restarts>,
) -> Result<ExitCode> {
    let mut ctx = Context::default();
    ctx.restart_wsl = apply.as_ref().is_some_and(|r| r.wsl);
    let mut effects: Vec<Effect> = Vec::new();
    let (mut ok, mut changed, mut failed) = (0, 0, 0);

    for resource in resources {
        let label = resource.label();
        let (from, to) = match resource.check(&mut ctx) {
            Ok(Status::Ok) => {
                ok += 1;
                if common.verbose {
                    println!("  = {label}");
                }
                continue;
            }
            Ok(Status::Change { from, to }) => (from, to),
            Err(err) => {
                failed += 1;
                println!("  ! {label}: {err:#}");
                continue;
            }
        };

        let admin = if apply.is_none() && resource.needs_admin() {
            " (needs admin)"
        } else {
            ""
        };
        match from {
            Some(from) => println!("  ~ {label}: {from} -> {to}{admin}"),
            None => println!("  + {label}: {to}{admin}"),
        }
        if apply.is_none() {
            changed += 1;
            continue;
        }
        match resource.apply(&mut ctx) {
            Ok(()) => {
                changed += 1;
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
    Ok(if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
