//! What `ahref` does when you run it with nothing to go on.
//!
//! Every path here is also reachable non-interactively — the wizard only picks
//! the arguments, then hands them to the same code a flag would have reached.

use crate::client::Client;
use crate::config::{self, Config};
use crate::view;
use anyhow::{bail, Result};
use console::style;
use dialoguer::{Confirm, FuzzySelect, Input, Password, Select};
use serde_json::Value;

type Action = fn(&Client, &Config) -> Result<()>;

/// What the menu offers, in the order it shows them. Lists ask for 50 rows, as the flags do.
const ACTIONS: &[(&str, Action)] = &[
    ("Domain rating", |client, _| crate::domain_rating(client, &ask("Domain or URL")?, false)),
    ("Traffic and keyword metrics", |client, _| crate::metrics(client, &ask("Domain or URL")?, None, false)),
    ("Backlinks", |client, _| {
        crate::backlinks(client, &ask("Domain or URL")?, None, 50, "live", None, false)
    }),
    ("Organic keywords", |client, _| {
        crate::organic_keywords(client, &ask("Domain or URL")?, None, None, 50, false)
    }),
    ("Top pages", |client, _| crate::top_pages(client, &ask("Domain or URL")?, None, 50, false)),
    ("Keyword overview", |client, _| {
        crate::keywords(client, "overview", &ask("Keyword")?, &country()?, None, false)
    }),
    ("Matching terms", |client, _| {
        crate::keywords(client, "matching-terms", &ask("Keyword")?, &country()?, Some(50), false)
    }),
    ("Related terms", |client, _| {
        crate::keywords(client, "related-terms", &ask("Keyword")?, &country()?, Some(50), false)
    }),
    ("Batch analysis", |client, _| {
        crate::batch_analysis(client, &[ask("Domains or URLs, separated by commas")?], false)
    }),
    ("Content gap", |client, _| {
        let targets = ask("Your site first, then competitors, separated by commas")?;
        crate::content_gap(client, &[targets], &country()?, 50, false)
    }),
    ("Site Audit projects", |client, _| crate::site_audit_projects(client, false)),
    ("Site Audit issues", |client, _| audit_issues(client)),
    ("Units used and left", |client, _| crate::subscription_info(client, false)),
    ("Call the API directly", |client, _| raw_call(client)),
    ("Config", |_, config| crate::show_config(config)),
];

/// Every v3 tool, for the raw call's picker.
const TOOLS: &[&str] = &[
    "site-explorer",
    "keywords-explorer",
    "site-audit",
    "rank-tracker",
    "batch-analysis",
    "competitive-analysis",
    "serp-overview",
    "brand-radar",
    "web-analytics",
    "gsc",
    "content-helper",
    "social-media",
    "management",
    "public",
    "subscription-info",
];

pub fn run(config: &Config) -> Result<()> {
    view::header();
    let config = match config.api_key.is_empty() {
        true => match setup(config)? {
            Some(saved) => saved,
            None => return Ok(()),
        },
        false => config.clone(),
    };
    let client = Client::new(&config)?;

    let labels: Vec<&str> = ACTIONS.iter().map(|(label, _)| *label).chain(["Quit"]).collect();
    loop {
        let pick =
            Select::new().with_prompt("What do you want to do?").items(&labels).default(0).interact()?;
        let Some((_, action)) = ACTIONS.get(pick) else { return Ok(()) };
        // One failed call, such as a report the plan does not include, should not end the menu.
        if let Err(error) = action(&client, &config) {
            println!("\n  {} {error:#}\n", style("✗").red());
        }
    }
}

fn ask(prompt: &str) -> Result<String> {
    let answer: String = Input::new().with_prompt(prompt).interact_text()?;
    Ok(answer.trim().to_string())
}

fn country() -> Result<String> {
    Ok(Input::new().with_prompt("Country").default("us".to_string()).interact_text()?)
}

fn audit_issues(client: &Client) -> Result<()> {
    let projects = crate::audit_projects(client)?;
    if projects.is_empty() {
        bail!("This workspace has no Site Audit projects");
    }
    let names: Vec<String> = projects
        .iter()
        .map(|project| {
            let name = project.get("project_name").and_then(Value::as_str).unwrap_or("unnamed");
            let url = project.get("target_url").and_then(Value::as_str).unwrap_or_default();
            format!("{name}  {url}")
        })
        .collect();
    let pick = FuzzySelect::new().with_prompt("Which project?").items(&names).default(0).interact()?;
    let id = projects[pick].get("project_id").map(|id| view::cell(id, 40)).unwrap_or_default();
    crate::site_audit_issues(client, &id, false)
}

fn raw_call(client: &Client) -> Result<()> {
    let methods = ["GET", "POST", "PUT", "PATCH", "DELETE"];
    let method = methods[Select::new().with_prompt("Method").items(&methods).default(0).interact()?];
    let tool = TOOLS[FuzzySelect::new().with_prompt("Tool").items(TOOLS).default(0).interact()?];
    let endpoint: String = Input::new().with_prompt("Endpoint, such as refdomains").interact_text()?;
    let prompt = match method {
        "GET" => "Query parameters as JSON (blank for none)",
        _ => "JSON body (blank for none)",
    };
    let body: String = Input::new().with_prompt(prompt).allow_empty(true).interact_text()?;
    crate::call(client, method, tool, endpoint.trim(), Some(body).filter(|b| !b.trim().is_empty()), false)
}

/// First run: take the key and a workspace name, prove the key works, then write them down.
pub fn setup(config: &Config) -> Result<Option<Config>> {
    println!("{}\n", config::missing_help());
    if !Confirm::new().with_prompt("Set it up now?").default(true).interact()? {
        return Ok(None);
    }
    let api_key: String = Password::new().with_prompt("Ahrefs API key").interact()?;
    let workspace = Input::new().with_prompt("Workspace name (blank for none)").allow_empty(true);
    let workspace: String = match config.workspace.is_empty() {
        true => workspace.interact_text()?,
        false => workspace.default(config.workspace.clone()).interact_text()?,
    };

    let candidate = Config { api_key: api_key.trim().to_string(), workspace: workspace.trim().to_string() };
    let client = Client::new(&candidate)?;
    // This endpoint costs no units, so checking the key is free.
    let answer = client.get("subscription-info", "limits-and-usage", &[])?;
    let limits = &answer["limits_and_usage"];
    let plan = limits.get("subscription").and_then(Value::as_str).unwrap_or("an Ahrefs plan");
    println!("\n  {} Connected on {}", style("✓").green(), style(plan).bold());
    let used = limits.get("units_usage_workspace").map(|v| view::cell(v, 20)).unwrap_or_default();
    let limit = limits.get("units_limit_workspace").map(|v| view::cell(v, 20)).unwrap_or_default();
    println!("  {} The workspace has used {used} of {limit} units", style("✓").green());

    config::save(&candidate)?;
    println!("  Saved to {}\n", config::config_path()?.display());
    Ok(Some(candidate))
}
