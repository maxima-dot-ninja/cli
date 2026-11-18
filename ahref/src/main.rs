mod client;
mod config;
mod view;
mod wizard;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use client::Client;
use config::Config;
use console::style;
use reqwest::Method;
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::time::{SystemTime, UNIX_EPOCH};
use view::Column;

#[derive(Parser)]
#[command(name = "ahref")]
#[command(about = "Ahrefs from the terminal — backlinks, keywords, site audit, competitive analysis", long_about = None)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Print raw JSON instead of a table
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Show where config lives and whether a key is set
    Config,
    /// Take an API key, check it against the API, and save it
    Setup,
    /// One site's rating, backlinks, keywords, top pages and traffic
    SiteExplorer {
        #[command(subcommand)]
        command: SiteExplorerCommand,
    },
    /// Volume, difficulty and ideas for a keyword
    KeywordsExplorer {
        #[command(subcommand)]
        command: KeywordsCommand,
    },
    /// Up to 100 domains or URLs side by side: ahref batch-analysis a.com b.com c.com/page
    BatchAnalysis {
        #[arg(required = true)]
        targets: Vec<String>,
    },
    /// Site Audit projects and their issues
    SiteAudit {
        #[command(subcommand)]
        command: SiteAuditCommand,
    },
    /// Keywords competitors rank for and you do not
    CompetitiveAnalysis {
        #[command(subcommand)]
        command: CompCommand,
    },
    /// The plan, the units used and left, and when the key expires
    SubscriptionInfo,
    /// Call any endpoint directly: ahref call GET site-explorer refdomains '{"target":"ahrefs.com","select":"domain,domain_rating"}'
    Call {
        /// GET, POST, PUT, PATCH or DELETE
        method: String,
        /// The tool, such as site-explorer or rank-tracker
        tool: String,
        /// The endpoint within it, such as refdomains
        endpoint: String,
        /// A JSON object: the query parameters for a GET, the body for anything else
        body: Option<String>,
        /// Skip the confirmation on anything that changes data
        #[arg(long)]
        yes: bool,
    },
}

/// How Ahrefs scopes a target. A bare domain means subdomains and a URL with a path means exact,
/// unless `--mode` says otherwise.
const MODES: [&str; 4] = ["exact", "prefix", "domain", "subdomains"];

#[derive(Subcommand)]
enum SiteExplorerCommand {
    /// Domain Rating and Ahrefs Rank
    DomainRating { target: String },
    /// Backlinks, strongest referring site first
    Backlinks {
        target: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// An Ahrefs filter as JSON, such as '{"field":"is_dofollow","is":["eq",true]}'
        #[arg(long = "where")]
        where_filter: Option<String>,
        #[arg(long, value_parser = MODES)]
        mode: Option<String>,
        /// live, all_time, or since:YYYY-MM-DD. Anything but live adds lost links.
        #[arg(long, default_value = "live")]
        history: String,
    },
    /// The keywords a site ranks for, most traffic first
    OrganicKeywords {
        target: String,
        /// A two-letter country code. Every country when left out.
        #[arg(long)]
        country: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long, value_parser = MODES)]
        mode: Option<String>,
    },
    /// A site's pages, most organic traffic first
    TopPages {
        target: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        #[arg(long, value_parser = MODES)]
        mode: Option<String>,
    },
    /// Organic and paid traffic, keyword counts and traffic value
    Metrics {
        target: String,
        #[arg(long, value_parser = MODES)]
        mode: Option<String>,
    },
}

#[derive(Subcommand)]
enum KeywordsCommand {
    /// Volume, difficulty, CPC and traffic potential. Several keywords go comma-separated.
    Overview {
        keyword: String,
        #[arg(long, default_value = "us")]
        country: String,
    },
    /// Keywords that contain the words of this one, biggest first
    MatchingTerms {
        keyword: String,
        #[arg(long, default_value = "us")]
        country: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Keywords the top pages for this one also rank for, biggest first
    RelatedTerms {
        keyword: String,
        #[arg(long, default_value = "us")]
        country: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
}

#[derive(Subcommand)]
enum SiteAuditCommand {
    /// Every project with its health score and its last crawl
    Projects,
    /// One project's issues from its last crawl
    Issues { project_id: String },
}

#[derive(Subcommand)]
enum CompCommand {
    /// Your site first, then up to 20 competitors: ahref competitive-analysis content-gap me.com a.com b.com
    ContentGap {
        #[arg(required = true, num_args = 2..)]
        targets: Vec<String>,
        #[arg(long, default_value = "us")]
        country: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
}

/// A Site Explorer list: its endpoint, the key its rows come under, and the order they come in.
struct Report {
    endpoint: &'static str,
    key: &'static str,
    order_by: &'static str,
    columns: &'static [Column<'static>],
}

const BACKLINKS: Report = Report {
    endpoint: "all-backlinks",
    key: "backlinks",
    order_by: "domain_rating_source:desc",
    columns: &[
        ("DR", "/domain_rating_source"),
        ("UR", "/url_rating_source"),
        ("FROM", "/url_from"),
        ("TO", "/url_to"),
        ("ANCHOR", "/anchor"),
        ("DOFOLLOW", "/is_dofollow"),
        ("FIRST SEEN", "/first_seen_link"),
    ],
};

const ORGANIC_KEYWORDS: Report = Report {
    endpoint: "organic-keywords",
    key: "keywords",
    order_by: "sum_traffic:desc",
    columns: &[
        ("KEYWORD", "/keyword"),
        ("POS", "/best_position"),
        ("VOLUME", "/volume"),
        ("KD", "/keyword_difficulty"),
        ("TRAFFIC", "/sum_traffic"),
        ("URL", "/best_position_url"),
    ],
};

const TOP_PAGES: Report = Report {
    endpoint: "top-pages",
    key: "pages",
    order_by: "sum_traffic:desc",
    columns: &[
        ("URL", "/url"),
        ("TRAFFIC", "/sum_traffic"),
        ("KEYWORDS", "/keywords"),
        ("TOP KEYWORD", "/top_keyword"),
        ("POS", "/top_keyword_best_position"),
        ("REF DOMAINS", "/referring_domains"),
    ],
};

const DOMAIN_RATING: &[Column] = &[("Domain rating", "/domain_rating"), ("Ahrefs rank", "/ahrefs_rank")];

const METRICS: &[Column] = &[
    ("Organic traffic", "/org_traffic"),
    ("Organic keywords", "/org_keywords"),
    ("Keywords in the top 3", "/org_keywords_1_3"),
    ("Organic value, USD cents", "/org_cost"),
    ("Paid traffic", "/paid_traffic"),
    ("Paid keywords", "/paid_keywords"),
    ("Paid pages", "/paid_pages"),
    ("Paid cost, USD cents", "/paid_cost"),
];

const KEYWORDS: &[Column] = &[
    ("KEYWORD", "/keyword"),
    ("VOLUME", "/volume"),
    ("GLOBAL", "/global_volume"),
    ("KD", "/difficulty"),
    ("CPC ¢", "/cpc"),
    ("TP", "/traffic_potential"),
    ("PARENT TOPIC", "/parent_topic"),
];

const BATCH: &[Column] = &[
    ("URL", "/url"),
    ("DR", "/domain_rating"),
    ("UR", "/url_rating"),
    ("BACKLINKS", "/backlinks"),
    ("REF DOMAINS", "/refdomains"),
    ("KEYWORDS", "/org_keywords"),
    ("TRAFFIC", "/org_traffic"),
];

const PROJECTS: &[Column] = &[
    ("ID", "/project_id"),
    ("NAME", "/project_name"),
    ("URL", "/target_url"),
    ("HEALTH", "/health_score"),
    ("ERRORS", "/urls_with_errors"),
    ("WARNINGS", "/urls_with_warnings"),
    ("NOTICES", "/urls_with_notices"),
    ("STATUS", "/status"),
    ("CRAWLED", "/date"),
];

const ISSUES: &[Column] = &[
    ("ISSUE", "/name"),
    ("IMPORTANCE", "/importance"),
    ("CATEGORY", "/category"),
    ("URLS", "/crawled"),
    ("ADDED", "/added"),
    ("FIXED", "/removed"),
    ("ID", "/issue_id"),
];

/// The content gap's fixed columns. One position column per competitor follows them.
const CONTENT_GAP: &[Column] = &[
    ("KEYWORD", "/keyword"),
    ("VOLUME", "/volume"),
    ("KD", "/keyword_difficulty"),
    ("COMPETITORS", "/competitors_count"),
];

const LIMITS: &[Column] = &[
    ("Plan", "/subscription"),
    ("Workspace units used", "/units_usage_workspace"),
    ("Workspace unit limit", "/units_limit_workspace"),
    ("This key's units used", "/units_usage_api_key"),
    ("This key's unit limit", "/units_limit_api_key"),
    ("Usage resets", "/usage_reset_date"),
    ("Key expires", "/api_key_expiration_date"),
];

/// The tools whose POST changes something: management edits projects and keyword lists, and
/// social-media publishes posts. Every other POST in v3 is a read with its parameters in the body.
const WRITING_TOOLS: [&str; 2] = ["management", "social-media"];

fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = config::load()?;
    let as_json = cli.json;

    let Some(command) = cli.command else { return wizard::run(&config) };
    match command {
        Command::Config => show_config(&config),
        Command::Setup => wizard::setup(&config).map(|_| ()),
        Command::SiteExplorer { command: SiteExplorerCommand::DomainRating { target } } => {
            domain_rating(&Client::new(&config)?, &target, as_json)
        }
        Command::SiteExplorer {
            command: SiteExplorerCommand::Backlinks { target, limit, where_filter, mode, history },
        } => backlinks(
            &Client::new(&config)?,
            &target,
            mode.as_deref(),
            limit,
            &history,
            where_filter.as_deref(),
            as_json,
        ),
        Command::SiteExplorer {
            command: SiteExplorerCommand::OrganicKeywords { target, country, limit, mode },
        } => organic_keywords(
            &Client::new(&config)?,
            &target,
            mode.as_deref(),
            country.as_deref(),
            limit,
            as_json,
        ),
        Command::SiteExplorer { command: SiteExplorerCommand::TopPages { target, limit, mode } } => {
            top_pages(&Client::new(&config)?, &target, mode.as_deref(), limit, as_json)
        }
        Command::SiteExplorer { command: SiteExplorerCommand::Metrics { target, mode } } => {
            metrics(&Client::new(&config)?, &target, mode.as_deref(), as_json)
        }
        Command::KeywordsExplorer { command: KeywordsCommand::Overview { keyword, country } } => {
            keywords(&Client::new(&config)?, "overview", &keyword, &country, None, as_json)
        }
        Command::KeywordsExplorer { command: KeywordsCommand::MatchingTerms { keyword, country, limit } } => {
            keywords(&Client::new(&config)?, "matching-terms", &keyword, &country, Some(limit), as_json)
        }
        Command::KeywordsExplorer { command: KeywordsCommand::RelatedTerms { keyword, country, limit } } => {
            keywords(&Client::new(&config)?, "related-terms", &keyword, &country, Some(limit), as_json)
        }
        Command::BatchAnalysis { targets } => batch_analysis(&Client::new(&config)?, &targets, as_json),
        Command::SiteAudit { command: SiteAuditCommand::Projects } => {
            site_audit_projects(&Client::new(&config)?, as_json)
        }
        Command::SiteAudit { command: SiteAuditCommand::Issues { project_id } } => {
            site_audit_issues(&Client::new(&config)?, &project_id, as_json)
        }
        Command::CompetitiveAnalysis { command: CompCommand::ContentGap { targets, country, limit } } => {
            content_gap(&Client::new(&config)?, &targets, &country, limit, as_json)
        }
        Command::SubscriptionInfo => subscription_info(&Client::new(&config)?, as_json),
        Command::Call { method, tool, endpoint, body, yes } => {
            call(&Client::new(&config)?, &method, &tool, &endpoint, body, yes)
        }
    }
}

pub fn show_config(config: &Config) -> Result<()> {
    println!();
    println!("  Config file : {}", config::config_path()?.display());
    println!(
        "  API key     : {}",
        if config.api_key.is_empty() {
            style("not set").red().to_string()
        } else {
            format!("set ({} chars)", config.api_key.len())
        }
    );
    println!(
        "  Workspace   : {}",
        if config.workspace.is_empty() { style("none").dim().to_string() } else { config.workspace.clone() }
    );
    println!();
    if config.api_key.is_empty() {
        println!("{}\n", config::missing_help());
    }
    Ok(())
}

pub fn domain_rating(client: &Client, target: &str, as_json: bool) -> Result<()> {
    let query = [("target", target.to_string()), ("date", today())];
    let answer = client.get("site-explorer", "domain-rating", &query)?;
    view::fields(part(&answer, "domain_rating")?, DOMAIN_RATING, as_json)
}

pub fn metrics(client: &Client, target: &str, mode: Option<&str>, as_json: bool) -> Result<()> {
    let query = [("target", target.to_string()), ("mode", mode_or(mode, target)), ("date", today())];
    let answer = client.get("site-explorer", "metrics", &query)?;
    view::fields(part(&answer, "metrics")?, METRICS, as_json)
}

pub fn backlinks(
    client: &Client,
    target: &str,
    mode: Option<&str>,
    limit: u32,
    history: &str,
    filter: Option<&str>,
    as_json: bool,
) -> Result<()> {
    let mut extra = vec![("history", history.to_string())];
    extra.extend(filter.map(|filter| ("where", filter.to_string())));
    site_list(client, &BACKLINKS, target, mode, limit, extra, as_json)
}

pub fn organic_keywords(
    client: &Client,
    target: &str,
    mode: Option<&str>,
    country: Option<&str>,
    limit: u32,
    as_json: bool,
) -> Result<()> {
    let mut extra = vec![("date", today())];
    extra.extend(country.map(|country| ("country", country.to_lowercase())));
    site_list(client, &ORGANIC_KEYWORDS, target, mode, limit, extra, as_json)
}

pub fn top_pages(client: &Client, target: &str, mode: Option<&str>, limit: u32, as_json: bool) -> Result<()> {
    site_list(client, &TOP_PAGES, target, mode, limit, vec![("date", today())], as_json)
}

fn site_list(
    client: &Client,
    report: &Report,
    target: &str,
    mode: Option<&str>,
    limit: u32,
    extra: Vec<(&str, String)>,
    as_json: bool,
) -> Result<()> {
    let mut query = vec![
        ("target", target.to_string()),
        ("mode", mode_or(mode, target)),
        ("select", select(report.columns)),
        ("order_by", report.order_by.to_string()),
        ("limit", limit.to_string()),
    ];
    query.extend(extra);
    let answer = client.get("site-explorer", report.endpoint, &query)?;
    view::table(list(&answer, report.key)?, report.columns, as_json)
}

/// The three Keywords Explorer lists share one shape, so one function asks for any of them. The
/// overview answers for exactly the keywords it is given, so only the other two take a limit.
pub fn keywords(
    client: &Client,
    endpoint: &str,
    keyword: &str,
    country: &str,
    limit: Option<u32>,
    as_json: bool,
) -> Result<()> {
    let mut query = vec![
        ("keywords", keyword.to_string()),
        ("country", country.to_lowercase()),
        ("select", select(KEYWORDS)),
    ];
    if let Some(limit) = limit {
        query.extend([("limit", limit.to_string()), ("order_by", "volume:desc".to_string())]);
    }
    let answer = client.get("keywords-explorer", endpoint, &query)?;
    view::table(list(&answer, "keywords")?, KEYWORDS, as_json)
}

pub fn batch_analysis(client: &Client, targets: &[String], as_json: bool) -> Result<()> {
    let targets = targets_of(targets);
    if targets.is_empty() || targets.len() > 100 {
        bail!("Batch Analysis takes 1 to 100 targets, and {} came", targets.len());
    }
    let body = json!({
        "select": select_list(BATCH),
        "targets": targets.iter().map(|target| scoped(target)).collect::<Vec<_>>(),
    });
    let answer = client.post("batch-analysis", "batch-analysis", &body)?;
    view::table(list(&answer, "targets")?, BATCH, as_json)
}

pub fn site_audit_projects(client: &Client, as_json: bool) -> Result<()> {
    view::table(&audit_projects(client)?, PROJECTS, as_json)
}

pub fn audit_projects(client: &Client) -> Result<Vec<Value>> {
    let answer = client.get("site-audit", "projects", &[])?;
    Ok(list(&answer, "healthscores")?.to_vec())
}

pub fn site_audit_issues(client: &Client, project_id: &str, as_json: bool) -> Result<()> {
    let answer = client.get("site-audit", "issues", &[("project_id", project_id.to_string())])?;
    view::table(list(&answer, "issues")?, ISSUES, as_json)
}

/// The keywords at least one competitor ranks for and the first target does not. Each competitor
/// gets a column with its best position.
pub fn content_gap(
    client: &Client,
    targets: &[String],
    country: &str,
    limit: u32,
    as_json: bool,
) -> Result<()> {
    let targets = targets_of(targets);
    let Some((target, competitors)) = targets.split_first() else {
        bail!("Content gap takes your site first, then 1 to 20 competitors");
    };
    if competitors.is_empty() || competitors.len() > 20 {
        bail!("Content gap takes your site first, then 1 to 20 competitors, and {} came", competitors.len());
    }
    let positions: Vec<(String, String)> = competitors
        .iter()
        .enumerate()
        .map(|(i, competitor)| (competitor.clone(), format!("/competitor_{}/position", i + 1)))
        .collect();
    let columns: Vec<Column> = CONTENT_GAP
        .iter()
        .copied()
        .chain(positions.iter().map(|(head, at)| (head.as_str(), at.as_str())))
        .collect();
    let body = json!({
        "select": select_list(&columns),
        "target": scoped(target),
        "competitors": competitors.iter().map(|competitor| scoped(competitor)).collect::<Vec<_>>(),
        "country": country.to_lowercase(),
        "date": today(),
        "limit": limit,
        "order_by": ["volume:desc"],
        "where": { "and": [
            { "field": "target.position", "is": "is_null" },
            { "field": "competitors_count", "is": ["gte", 1] },
        ]},
    });
    let answer = client.post("competitive-analysis", "content-gap", &body)?;
    view::table(list(&answer, "keywords")?, &columns, as_json)
}

pub fn subscription_info(client: &Client, as_json: bool) -> Result<()> {
    let answer = client.get("subscription-info", "limits-and-usage", &[])?;
    view::fields(part(&answer, "limits_and_usage")?, LIMITS, as_json)
}

/// Any endpoint, with the answer printed as JSON. A GET takes its parameters as one JSON object,
/// so every endpoint is reachable the same way.
pub fn call(
    client: &Client,
    method: &str,
    tool: &str,
    endpoint: &str,
    body: Option<String>,
    yes: bool,
) -> Result<()> {
    let method = Method::from_bytes(method.to_uppercase().as_bytes())
        .context("Method should be GET, POST, PUT, PATCH or DELETE")?;
    let body: Option<Value> =
        body.map(|text| serde_json::from_str(&text).context("The body is not valid JSON")).transpose()?;
    if method == Method::GET {
        return view::json_value(&client.get(tool, endpoint, &query_of(body.as_ref())?)?);
    }
    if writes(&method, tool) && !yes && !confirm(&method, tool, endpoint, body.as_ref())? {
        return Ok(());
    }
    view::json_value(&client.send(method, tool, endpoint, body.as_ref())?)
}

fn writes(method: &Method, tool: &str) -> bool {
    *method != Method::POST || WRITING_TOOLS.contains(&tool)
}

/// A write changes the Ahrefs account or publishes a post, so it is shown and asked about first.
/// With nobody at the keyboard there is no one to ask, and it stops rather than guess.
fn confirm(method: &Method, tool: &str, endpoint: &str, body: Option<&Value>) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!(
            "{method} {tool}/{endpoint} changes something in Ahrefs, and there is nobody at this keyboard to confirm it.\n\
             Re-run it with --yes once the owner has said yes to this exact call."
        );
    }
    println!();
    println!(
        "  {} {} {tool}/{endpoint}",
        style("About to send").yellow().bold(),
        style(method.as_str()).bold()
    );
    if let Some(body) = body {
        println!("{}", serde_json::to_string_pretty(body)?);
    }
    Ok(dialoguer::Confirm::new().with_prompt("Go ahead?").default(false).interact()?)
}

/// A GET's parameters from one JSON object. A list of strings joins with commas, as `select`
/// wants, and a filter object goes as JSON, as `where` wants.
fn query_of(body: Option<&Value>) -> Result<Vec<(&str, String)>> {
    let Some(body) = body else { return Ok(Vec::new()) };
    let Value::Object(params) = body else {
        bail!("A GET takes its parameters as one JSON object, such as {{\"target\":\"ahrefs.com\"}}");
    };
    Ok(params.iter().map(|(name, value)| (name.as_str(), param(value))).collect())
}

fn param(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) if items.iter().all(Value::is_string) => {
            items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")
        }
        other => other.to_string(),
    }
}

/// The object or list Ahrefs wraps every answer in, such as `metrics` or `backlinks`.
fn part<'a>(answer: &'a Value, key: &str) -> Result<&'a Value> {
    answer.get(key).with_context(|| format!("Ahrefs sent no `{key}` in its answer"))
}

fn list<'a>(answer: &'a Value, key: &str) -> Result<&'a [Value]> {
    part(answer, key)?
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("Ahrefs sent `{key}`, but not as a list"))
}

/// The fields to ask for are the ones the columns read, so a report pays only for what it prints.
fn select_list<'a>(columns: &[Column<'a>]) -> Vec<&'a str> {
    let mut fields: Vec<&str> = Vec::new();
    for (_, at) in columns {
        let field = at.trim_start_matches('/').split('/').next().unwrap_or_default();
        if !fields.contains(&field) {
            fields.push(field);
        }
    }
    fields
}

fn select(columns: &[Column]) -> String {
    select_list(columns).join(",")
}

/// Targets as typed, comma-separated, or as one JSON list, which is how vaulty passes an array.
fn targets_of(args: &[String]) -> Vec<String> {
    args.iter()
        .flat_map(|arg| {
            serde_json::from_str::<Vec<String>>(arg)
                .unwrap_or_else(|_| arg.split(',').map(str::to_string).collect())
        })
        .map(|target| target.trim().to_string())
        .filter(|target| !target.is_empty())
        .collect()
}

/// How Ahrefs should read a target: a bare domain covers its subdomains, and anything with a path
/// is that one URL. Ahrefs itself would read every target as subdomains.
fn mode_of(target: &str) -> &'static str {
    let rest = target.split_once("://").map_or(target, |(_, rest)| rest);
    match rest.trim_end_matches('/').contains('/') {
        true => "exact",
        false => "subdomains",
    }
}

fn mode_or(mode: Option<&str>, target: &str) -> String {
    mode.unwrap_or(mode_of(target)).to_string()
}

/// A target as the POST endpoints take it.
fn scoped(target: &str) -> Value {
    json!({ "url": target, "mode": mode_of(target), "protocol": "both" })
}

/// Today in UTC, as YYYY-MM-DD. Every dated report needs a date, and today's gives the newest data.
fn today() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
    date_of((seconds / 86_400) as i64)
}

/// Days since 1970-01-01 as a calendar date, by Howard Hinnant's `civil_from_days`.
fn date_of(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_counts_become_calendar_dates() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(19_782), "2024-02-29");
        assert_eq!(date_of(20_775), "2026-11-18");
    }

    #[test]
    fn a_bare_domain_covers_its_subdomains_and_a_path_is_one_url() {
        assert_eq!(mode_of("ahrefs.com"), "subdomains");
        assert_eq!(mode_of("https://ahrefs.com/"), "subdomains");
        assert_eq!(mode_of("ahrefs.com/blog/post"), "exact");
        assert_eq!(mode_of("https://ahrefs.com/blog/"), "exact");
    }

    #[test]
    fn targets_come_typed_comma_separated_or_as_one_json_list() {
        let typed = targets_of(&["a.com".into(), "b.com, c.com".into()]);
        assert_eq!(typed, ["a.com", "b.com", "c.com"]);
        let listed = targets_of(&[r#"["a.com","b.com/page"]"#.into()]);
        assert_eq!(listed, ["a.com", "b.com/page"]);
    }

    #[test]
    fn select_asks_for_each_field_the_columns_read_once() {
        let columns: &[Column] =
            &[("A", "/keyword"), ("B", "/competitor_1/position"), ("C", "/competitor_1/url")];
        assert_eq!(select(columns), "keyword,competitor_1");
    }

    #[test]
    fn a_get_body_becomes_query_parameters() {
        let body =
            json!({ "target": "ahrefs.com", "limit": 10, "select": ["a", "b"], "where": { "field": "x" } });
        let query = query_of(Some(&body)).unwrap();
        let find = |name: &str| query.iter().find(|(key, _)| *key == name).map(|(_, value)| value.clone());
        assert_eq!(find("target").as_deref(), Some("ahrefs.com"));
        assert_eq!(find("limit").as_deref(), Some("10"));
        assert_eq!(find("select").as_deref(), Some("a,b"));
        assert_eq!(find("where").as_deref(), Some(r#"{"field":"x"}"#));
    }

    #[test]
    fn only_account_changes_and_posts_need_a_yes() {
        assert!(!writes(&Method::POST, "batch-analysis"));
        assert!(!writes(&Method::POST, "site-explorer"));
        assert!(writes(&Method::POST, "management"));
        assert!(writes(&Method::POST, "social-media"));
        assert!(writes(&Method::DELETE, "management"));
        assert!(writes(&Method::PATCH, "social-media"));
    }
}
