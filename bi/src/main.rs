mod cache;
mod client;
mod config;
mod phases;
mod run;
mod scoring;

use anyhow::{bail, Result};
use clap::{CommandFactory, Parser, Subcommand};
use config::Config;
use dialoguer::{Confirm, Input, Select};
use serde_json::{json, Value};
use std::io::IsTerminal;

#[derive(Parser)]
#[command(name = "bi")]
#[command(
    about = "Business intelligence from a mandate — Ahrefs keywords, page-1 checks, Reddit pain, trends and competitors, ranked into one report",
    long_about = None
)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run every phase for a mandate. Starting the same mandate again resumes its unfinished run.
    Start {
        /// The mandate as a JSON object, or the path of a file that holds one:
        /// {"seed_keywords":["scope of work template"],"audience":"freelancers","must_have":{"max_kd":20,"min_volume":200}}
        mandate: String,
    },
    /// Every run, newest first
    List,
    /// One run's mandate, files and top opportunities
    Show { run_id: String },
    /// Which phase a run is on and which are done
    Status { run_id: String },
    /// Remove a run's folder for good
    Delete {
        run_id: String,
        /// Skip the confirmation
        #[arg(long)]
        yes: bool,
    },
    /// Where config lives, which keys are set, and the weights
    Config,
}

fn main() {
    let cli = Cli::parse();
    match dispatch(cli.command) {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            print(&json!({ "error": format!("{error:#}") }));
            std::process::exit(1);
        }
    }
}

/// Runs one command. `Ok(false)` means it printed its answer but did not finish, as a run that
/// stopped at a failed phase does.
fn dispatch(command: Option<Command>) -> Result<bool> {
    let Some(command) = command else { return wizard() };
    match command {
        Command::Start { mandate } => {
            let (summary, finished) = run::start(&mandate, &config::load()?)?;
            print(&summary);
            Ok(finished)
        }
        Command::List => done(run::list()?),
        Command::Show { run_id } => done(run::show(&run_id)?),
        Command::Status { run_id } => done(run::status(&run_id)?),
        Command::Delete { run_id, yes } => delete(&run_id, yes),
        Command::Config => done(show_config(&config::load()?)?),
    }
}

fn done(value: Value) -> Result<bool> {
    print(&value);
    Ok(true)
}

fn print(value: &Value) {
    println!("{}", serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()));
}

/// Deleting cannot be undone, so it asks first. With nobody at the keyboard there is no one to
/// ask, and it stops rather than guess.
fn delete(run_id: &str, yes: bool) -> Result<bool> {
    let (_, status) = run::find(run_id)?;
    if !yes && !std::io::stdin().is_terminal() {
        bail!(
            "Deleting run {} removes its folder for good, and there is nobody at this keyboard to confirm it.\n\
             Re-run it with --yes once the owner has said yes.",
            status.run_id
        );
    }
    let prompt = format!("Delete run {} and everything in its folder?", status.run_id);
    if !yes && !Confirm::new().with_prompt(prompt).default(false).interact()? {
        return done(json!({ "deleted": null, "kept": status.run_id }));
    }
    done(run::delete(&status.run_id)?)
}

/// Writes the default weights to the config file the first time, so there is a file to edit.
fn show_config(config: &Config) -> Result<Value> {
    let path = config::config_path()?;
    let wrote = !path.exists();
    if wrote {
        config::save(&Config::default())?;
    }
    let state = |key: &str| match key.is_empty() {
        true => "not set".to_string(),
        false => format!("set ({} chars)", key.len()),
    };
    let sum = config.weight_volume
        + config.weight_kd
        + config.weight_cpc
        + config.weight_trend
        + config.weight_serp_quality
        + config.weight_pain;
    let missing = config::missing(config);
    Ok(json!({
        "config_file": path.display().to_string(),
        "wrote_defaults": wrote,
        "keys": {
            "AHREFS_API_KEY": state(&config.ahrefs_api_key),
            "EXA_API_KEY": state(&config.exa_api_key),
            "ANTHROPIC_API_KEY": state(&config.anthropic_api_key),
        },
        "weights": {
            "weight_volume": config.weight_volume,
            "weight_kd": config.weight_kd,
            "weight_cpc": config.weight_cpc,
            "weight_trend": config.weight_trend,
            "weight_serp_quality": config.weight_serp_quality,
            "weight_pain": config.weight_pain,
            "sum": run::round(sum, 3),
        },
        "runs": run::home()?.join("runs").display().to_string(),
        "cache": cache::dir()?.display().to_string(),
        "missing": if missing.is_empty() { Value::Null } else { json!(config::missing_help(&missing)) },
    }))
}

type Action = fn() -> Result<bool>;

/// What `bi` with no arguments offers, in the order it shows them. Each one ends in the same code
/// the command would have reached.
const ACTIONS: [(&str, Action); 6] = [
    ("Start a run from a mandate file", || {
        let path: String = Input::new().with_prompt("Path to the mandate JSON").interact_text()?;
        dispatch(Some(Command::Start { mandate: path }))
    }),
    ("List runs", || dispatch(Some(Command::List))),
    ("Show a run", || dispatch(Some(Command::Show { run_id: pick()? }))),
    ("Status of a run", || dispatch(Some(Command::Status { run_id: pick()? }))),
    ("Delete a run", || dispatch(Some(Command::Delete { run_id: pick()?, yes: false }))),
    ("Config", || dispatch(Some(Command::Config))),
];

fn wizard() -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        Cli::command().print_help()?;
        return Ok(true);
    }
    let labels: Vec<&str> = ACTIONS.iter().map(|(label, _)| *label).collect();
    let choice =
        Select::new().with_prompt("bi — what do you want to do?").items(&labels).default(0).interact()?;
    (ACTIONS[choice].1)()
}

fn pick() -> Result<String> {
    let runs = run::ids()?;
    if runs.is_empty() {
        bail!("There are no runs yet. Start one with `bi start <mandate>`.");
    }
    let lines: Vec<&str> = runs.iter().map(|(_, line)| line.as_str()).collect();
    let choice = Select::new().with_prompt("Which run?").items(&lines).default(0).interact()?;
    Ok(runs[choice].0.clone())
}
