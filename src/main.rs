#[cfg(not(windows))]
compile_error!("vindu only builds for Windows; the default target is set in .cargo/config.toml");

mod config;
mod effects;
mod modules;
mod registry;
mod resource;
mod settings;
mod winget;
mod wsl;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use crate::config::Config;
use crate::effects::Restarts;
use crate::resource::{Context, Effect, Status};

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
        Cmd::Plan(common) => execute(&common, None),
        Cmd::Apply {
            common,
            restart_explorer,
            restart_wsl,
        } => execute(
            &common,
            Some(Restarts {
                explorer: restart_explorer,
                wsl: restart_wsl,
            }),
        ),
    }
}

/// `apply` is `Some` with what may be restarted; `None` means plan only.
fn execute(common: &Common, apply: Option<Restarts>) -> Result<ExitCode> {
    let config = Config::load(&common.config)?;
    let resources = modules::resources(&config)?;
    let mut ctx = Context::default();
    ctx.restart_wsl = apply.as_ref().is_some_and(|r| r.wsl);
    let mut effects: Vec<Effect> = Vec::new();
    let (mut ok, mut changed, mut failed) = (0, 0, 0);

    for resource in &resources {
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

        match from {
            Some(from) => println!("  ~ {label}: {from} -> {to}"),
            None => println!("  + {label}: {to}"),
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
