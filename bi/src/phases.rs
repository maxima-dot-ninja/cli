//! The six phases. Each reads what the phases before it wrote into the run folder, writes one JSON
//! file of its own, and returns a one-line summary for the progress log.
//!
//! The calls inside a phase run in parallel, so a phase takes about as long as its slowest call.
//! Ahrefs and Exa calls are paced under their rate limits, and cache hits skip the pacing.

use crate::client::{AhrefsClient, Denied, ExaClient, Haiku, Page, Pages};
use crate::config::Config;
use crate::run::{self, round, say, Mandate};
use crate::scoring::{self, Confidence, Factors, Intensity, Keyword, Rejected, Trend};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const AHREFS_WORKERS: usize = 4;
const EXA_WORKERS: usize = 4;
const PAGE_WORKERS: usize = 16;

/// The two Ahrefs expansions: the endpoint, the name each idea's `source` records, and the `terms`
/// it asks for. related-terms defaults to `all`, which adds single words the top pages merely
/// mention, such as "original" and "work" for "change order template". `also_rank_for` keeps only
/// the keywords those pages rank for.
const EXPANSIONS: [(&str, &str, &str); 2] =
    [("matching-terms", "matching_terms", "all"), ("related-terms", "related_terms", "also_rank_for")];

/// How much of a page the gate check reads, and how much of a pricing page the price reader reads.
const GATE_BYTES: u64 = 64 * 1024;
const PRICING_BYTES: u64 = 512 * 1024;

const DEAD_STATUSES: [u16; 2] = [404, 410];
/// A HEAD answered with one of these says nothing about the page, so the page is fetched instead.
const HEAD_REFUSED: [u16; 6] = [400, 403, 405, 406, 429, 501];
/// The site turned the checker away, so the page may be fine.
const BLOCKED_STATUSES: [u16; 2] = [403, 429];
/// A path segment that means the result landed on a sign-in or sign-up wall.
const GATE_SEGMENTS: [&str; 10] =
    ["login", "log-in", "signin", "sign-in", "signup", "sign-up", "register", "join", "auth", "sso"];
/// Words on a page that put the download behind a sign-up. Specific to downloads on purpose: a
/// newsletter box in a footer says "enter your email" on half the web.
const GATE_PHRASES: [&str; 12] = [
    "sign up to download",
    "sign in to download",
    "log in to download",
    "login to download",
    "register to download",
    "create a free account to download",
    "create an account to download",
    "enter your email to download",
    "enter your email to get the template",
    "fill out the form to download",
    "subscribe to download",
    "unlock this template",
];

/// Sites that come up for "<keyword> tool" without being a product someone sells.
const NOT_PRODUCTS: [&str; 20] = [
    "reddit.com",
    "youtube.com",
    "wikipedia.org",
    "quora.com",
    "medium.com",
    "linkedin.com",
    "facebook.com",
    "instagram.com",
    "pinterest.com",
    "tiktok.com",
    "x.com",
    "twitter.com",
    "g2.com",
    "capterra.com",
    "getapp.com",
    "softwareadvice.com",
    "trustradius.com",
    "producthunt.com",
    "forbes.com",
    "techradar.com",
];
const PRODUCTS_PER_KEYWORD: usize = 5;
const PRICING_PATHS: [&str; 2] = ["/pricing", "/plans"];

const MAX_QUOTES: usize = 30;
const MIN_QUOTE_CHARS: usize = 40;

/// The fixed rubric Haiku rates every complaint against. Changing a word here changes the cache
/// key, so every quote is rated again under the new rubric.
const RUBRIC: &str = "You rate complaints people wrote online, for market research. \
For every quote, decide two things.\n\n\
relevant: true only when the writer complains about, or struggles with, the task or product the \
keyword names. A question with no problem in it, an advert, or a quote about something else is false.\n\n\
intensity:\n\
- high: the problem costs the writer something real (money, clients, hours, legal risk), or they say \
they would pay for, switch to or build a fix, or they are plainly angry.\n\
- medium: a clear complaint or frustration, with no cost and no strong feeling stated.\n\
- low: a mild annoyance, a wish, or a neutral mention.\n\n\
Rate every quote by its index, and skip none.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerpEntry {
    pub keyword: String,
    pub results: Vec<SerpResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerpResult {
    pub position: u32,
    pub url: String,
    pub title: String,
    pub is_pdf: bool,
    pub is_dead: bool,
    pub has_gate: bool,
    pub dr: Option<f64>,
    pub status: Option<u16>,
    /// Why the result is weak, or why the check is unsure. Empty for a clean page.
    pub note: String,
    pub confidence: Confidence,
}

impl SerpResult {
    pub fn is_good(&self) -> bool {
        !self.is_dead && !self.is_pdf && !self.has_gate
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PainEntry {
    pub keyword: String,
    pub quotes: Vec<Quote>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub text: String,
    pub source_url: String,
    pub intensity: Intensity,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimingEntry {
    pub keyword: String,
    pub trend: Trend,
    pub history: Vec<Month>,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Month {
    pub month: String,
    pub volume: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompetitorEntry {
    pub keyword: String,
    pub products: Vec<Product>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Product {
    pub name: String,
    pub url: String,
    pub title: String,
    /// The price range read from the pricing page, such as "$9 – $79".
    pub price: Option<String>,
    pub prices: Vec<f64>,
    pub pricing_url: Option<String>,
    pub traffic: Option<u64>,
    pub dr: Option<f64>,
    pub confidence: ProductConfidence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductConfidence {
    pub price: Confidence,
    pub traffic: Confidence,
    pub dr: Confidence,
}

/// `work` over every item on `workers` threads, with the answers in the items' order.
fn par_map<T: Sync, R: Send>(items: &[T], workers: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, items.len().max(1)) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else { break };
                let answer = work(item);
                *slots[index].lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(answer);
            });
        }
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner()).expect("every item ran")
        })
        .collect()
}

/// The mandate and the keywords the paid phases research.
fn load_candidates(run_dir: &Path) -> Result<(Mandate, Vec<Keyword>)> {
    let mandate = run::mandate(run_dir)?;
    let seed: Vec<Keyword> = run::read_json(run_dir, "seed.json")?;
    let (kept, _) = scoring::candidates(&seed, &mandate);
    Ok((mandate, kept))
}

// ——— Phase 1: seed ———

pub fn run_seed(run_dir: &Path, config: &Config) -> Result<String> {
    let mandate = run::mandate(run_dir)?;
    let ahrefs = AhrefsClient::new(config)?;
    let jobs: Vec<((&str, &str, &str), &str)> = mandate
        .seed_keywords
        .iter()
        .flat_map(|seed| EXPANSIONS.iter().map(move |expansion| (*expansion, seed.as_str())))
        .collect();
    say(
        "seed",
        format!(
            "expanding {} seed keywords with matching_terms and related_terms",
            mandate.seed_keywords.len()
        ),
    );

    let answers = par_map(&jobs, AHREFS_WORKERS, |((endpoint, source, terms), seed)| {
        let rows = expand(&ahrefs, (endpoint, source, terms), seed, &mandate)?;
        say("seed", format!("\"{seed}\" · {source} → {} ideas", rows.len()));
        Ok::<_, anyhow::Error>(rows)
    });

    let mut seen = HashSet::new();
    let mut all: Vec<Keyword> = Vec::new();
    for rows in answers {
        for row in rows? {
            if seen.insert(row.keyword.clone()) {
                all.push(row);
            }
        }
    }
    all.sort_by(|a, b| b.volume.cmp(&a.volume).then_with(|| a.keyword.cmp(&b.keyword)));
    let total = all.len();
    let min_volume = mandate.must_have.min_volume;
    let (kept, dropped): (Vec<Keyword>, Vec<Keyword>) =
        all.into_iter().partition(|row| row.volume >= min_volume);

    // The near misses, biggest first, so the report can say what fell just short.
    let near_misses: Vec<Rejected> = dropped
        .iter()
        .take(50)
        .map(|row| {
            scoring::rejection(row, format!("volume {} is below the minimum of {min_volume}", row.volume))
        })
        .collect();
    run::write_json(run_dir, "seed.json", &kept)?;
    run::write_json(run_dir, "seed_rejected.json", &near_misses)?;

    let (candidates, _) = scoring::candidates(&kept, &mandate);
    Ok(format!(
        "{total} unique ideas, {} with volume ≥ {min_volume}, {} go on to research",
        kept.len(),
        candidates.len()
    ))
}

fn expand(
    ahrefs: &AhrefsClient,
    (endpoint, source, terms): (&str, &str, &str),
    seed: &str,
    mandate: &Mandate,
) -> Result<Vec<Keyword>> {
    let query = [
        ("keywords", seed.to_string()),
        ("country", mandate.country.clone()),
        ("select", "keyword,volume,difficulty,cpc".to_string()),
        ("terms", terms.to_string()),
        ("limit", mandate.expand_limit.to_string()),
        ("order_by", "volume:desc".to_string()),
    ];
    let answer = ahrefs.get("keywords-explorer", endpoint, &query)?;
    let rows =
        answer["keywords"].as_array().with_context(|| format!("Ahrefs sent no keywords from {endpoint}"))?;
    Ok(rows.iter().filter_map(|row| keyword_row(row, source, seed)).collect())
}

fn keyword_row(row: &Value, source: &str, seed: &str) -> Option<Keyword> {
    let keyword = row["keyword"].as_str()?.trim().to_lowercase();
    if keyword.is_empty() {
        return None;
    }
    Some(Keyword {
        keyword,
        volume: whole(&row["volume"]).unwrap_or(0),
        kd: whole(&row["difficulty"]).map(|kd| kd as u32),
        cpc: whole(&row["cpc"]),
        source: source.to_string(),
        seed: seed.to_string(),
    })
}

/// A count Ahrefs may send as an integer or a float.
fn whole(value: &Value) -> Option<u64> {
    value.as_f64().map(|number| number.max(0.0).round() as u64)
}

// ——— Phase 2: serp ———

struct Ranked {
    position: u32,
    url: String,
    title: String,
    dr: Option<f64>,
}

/// What the HEAD (and, where needed, a short GET) found about one URL.
#[derive(Clone)]
struct Check {
    status: Option<u16>,
    is_pdf: bool,
    is_dead: bool,
    has_gate: bool,
    note: String,
    confidence: Confidence,
}

pub fn run_serp(run_dir: &Path, config: &Config) -> Result<String> {
    let (mandate, candidates) = load_candidates(run_dir)?;
    let ahrefs = AhrefsClient::new(config)?;
    let pages = Pages::new()?;
    say("serp", format!("reading page 1 of Google for {} keywords", candidates.len()));

    let serps = par_map(&candidates, AHREFS_WORKERS, |keyword| {
        let ranked = top_ten(&ahrefs, &keyword.keyword, &mandate.country)?;
        say("serp", format!("\"{}\" · {} organic results", keyword.keyword, ranked.len()));
        Ok::<_, anyhow::Error>(ranked)
    });
    let serps: Vec<Vec<Ranked>> = serps.into_iter().collect::<Result<_>>()?;

    let urls: Vec<String> = serps
        .iter()
        .flatten()
        .map(|ranked| ranked.url.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    say("serp", format!("checking {} pages for dead links, PDFs and sign-up gates", urls.len()));
    let checks = par_map(&urls, PAGE_WORKERS, |url| check(&pages, url));
    let by_url: HashMap<&str, &Check> = urls.iter().map(String::as_str).zip(checks.iter()).collect();

    let mut entries = Vec::new();
    for (keyword, ranked) in candidates.iter().zip(serps) {
        let results: Vec<SerpResult> = ranked
            .into_iter()
            .map(|ranked| {
                let check = by_url.get(ranked.url.as_str()).map(|check| (*check).clone());
                result_of(ranked, check)
            })
            .collect();
        let entry = SerpEntry { keyword: keyword.keyword.clone(), results };
        let (good, dead, pdf, gated) = counts(&entry);
        say(
            "serp",
            format!(
                "\"{}\" · {good} of {} good — {dead} dead, {pdf} PDF, {gated} gated",
                entry.keyword,
                entry.results.len()
            ),
        );
        entries.push(entry);
    }
    run::write_json(run_dir, "serp.json", &entries)?;
    let weak: usize = entries.iter().map(|entry| entry.results.iter().filter(|r| !r.is_good()).count()).sum();
    Ok(format!("{} pages checked across {} keywords, {weak} results weak", urls.len(), entries.len()))
}

fn top_ten(ahrefs: &AhrefsClient, keyword: &str, country: &str) -> Result<Vec<Ranked>> {
    let query = [
        ("keyword", keyword.to_string()),
        ("country", country.to_string()),
        ("select", "position,url,title,domain_rating,type".to_string()),
        ("top_positions", "10".to_string()),
    ];
    let answer = ahrefs.get("serp-overview", "serp-overview", &query)?;
    let rows = answer["positions"].as_array().context("Ahrefs sent no positions for the SERP")?;
    let mut ranked: Vec<Ranked> = rows
        .iter()
        .filter(|row| row["type"].as_array().is_some_and(|types| types.iter().any(|kind| kind == "organic")))
        .filter_map(|row| {
            Some(Ranked {
                position: row["position"].as_u64()? as u32,
                url: row["url"].as_str()?.to_string(),
                title: row["title"].as_str().unwrap_or_default().to_string(),
                dr: row["domain_rating"].as_f64(),
            })
        })
        .collect();
    ranked.sort_by_key(|row| row.position);
    let mut seen = HashSet::new();
    ranked.retain(|row| seen.insert(row.url.clone()));
    ranked.truncate(10);
    Ok(ranked)
}

fn result_of(ranked: Ranked, check: Option<Check>) -> SerpResult {
    let check = check.unwrap_or(Check {
        status: None,
        is_pdf: false,
        is_dead: false,
        has_gate: false,
        note: "not checked".to_string(),
        confidence: Confidence::Low,
    });
    SerpResult {
        position: ranked.position,
        url: ranked.url,
        title: ranked.title,
        is_pdf: check.is_pdf,
        is_dead: check.is_dead,
        has_gate: check.has_gate,
        dr: ranked.dr,
        status: check.status,
        note: check.note,
        confidence: check.confidence,
    }
}

fn counts(entry: &SerpEntry) -> (usize, usize, usize, usize) {
    let count = |test: fn(&SerpResult) -> bool| entry.results.iter().filter(|result| test(result)).count();
    (count(SerpResult::is_good), count(|r| r.is_dead), count(|r| r.is_pdf), count(|r| r.has_gate))
}

/// A HEAD first, as it is the cheapest way to see a dead link, a PDF or a redirect to a sign-in
/// page. A live HTML page then gets one short GET, because an email gate inside the page does not
/// show in the headers. A HEAD the site refuses is replaced by that GET too.
fn check(pages: &Pages, url: &str) -> Check {
    let head = pages.head(url);
    let refused = head.error.is_some() || head.status.is_some_and(|status| HEAD_REFUSED.contains(&status));
    let live_html = head.status.is_some_and(|status| status < 400) && head.content_type.contains("html");
    let page = match refused || live_html {
        true => pages.get(url, GATE_BYTES),
        false => head,
    };
    judge(url, &page)
}

fn judge(url: &str, page: &Page) -> Check {
    let Some(status) = page.status else {
        return Check {
            status: None,
            is_pdf: false,
            is_dead: true,
            has_gate: false,
            note: format!("no answer: {}", page.error.as_deref().unwrap_or("unknown error")),
            confidence: Confidence::Low,
        };
    };
    let final_path = path_of(&page.final_url);
    let is_pdf = page.content_type.contains("application/pdf")
        || path_of(url).ends_with(".pdf")
        || final_path.ends_with(".pdf");
    let is_dead = DEAD_STATUSES.contains(&status) || status >= 500;
    let gate_wall = status == 401 || final_path.split('/').any(|segment| GATE_SEGMENTS.contains(&segment));
    let body = page.body.to_lowercase();
    let gate_phrase = GATE_PHRASES.iter().find(|phrase| body.contains(*phrase));
    let blocked = BLOCKED_STATUSES.contains(&status);

    let mut notes = Vec::new();
    if is_dead {
        notes.push(format!("answered {status}"));
    }
    if is_pdf {
        notes.push("a PDF".to_string());
    }
    if gate_wall {
        notes.push(format!("lands on a sign-in wall ({})", page.final_url));
    }
    if let Some(phrase) = gate_phrase {
        notes.push(format!("the page says \"{phrase}\""));
    }
    if blocked {
        notes.push(format!("the site refused the check ({status}), so the page may be fine"));
    }
    let confidence = check_confidence(blocked, gate_phrase.is_some() && !gate_wall);
    Check {
        status: Some(status),
        is_pdf,
        is_dead,
        has_gate: gate_wall || gate_phrase.is_some(),
        note: notes.join("; "),
        confidence,
    }
}

/// A refused check proves nothing, and a gate found only by a phrase is a judgment, not a fact.
fn check_confidence(blocked: bool, phrase_only: bool) -> Confidence {
    if blocked {
        return Confidence::Low;
    }
    if phrase_only {
        return Confidence::Medium;
    }
    Confidence::Verified
}

/// The path of a URL, lowercased, without its query or fragment.
fn path_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    path.split(['?', '#']).next().unwrap_or_default().to_lowercase()
}

// ——— Phase 3: pain ———

pub fn run_pain(run_dir: &Path, config: &Config) -> Result<String> {
    let (mandate, candidates) = load_candidates(run_dir)?;
    let exa = ExaClient::new(config)?;
    let haiku = Haiku::new(config)?;
    say("pain", format!("searching Reddit for complaints about {} keywords", candidates.len()));

    let entries = par_map(&candidates, EXA_WORKERS, |keyword| {
        let entry = pain_for(&exa, &haiku, &keyword.keyword, &mandate)?;
        let high = entry.quotes.iter().filter(|quote| quote.intensity == Intensity::High).count();
        say("pain", format!("\"{}\" · {} quotes, {high} high", entry.keyword, entry.quotes.len()));
        Ok::<_, anyhow::Error>(entry)
    });
    let entries: Vec<PainEntry> = entries.into_iter().collect::<Result<_>>()?;
    run::write_json(run_dir, "pain.json", &entries)?;
    let quotes: usize = entries.iter().map(|entry| entry.quotes.len()).sum();
    let high: usize = entries
        .iter()
        .flat_map(|entry| &entry.quotes)
        .filter(|quote| quote.intensity == Intensity::High)
        .count();
    Ok(format!("{quotes} relevant quotes, {high} of them high intensity"))
}

fn pain_for(exa: &ExaClient, haiku: &Haiku, keyword: &str, mandate: &Mandate) -> Result<PainEntry> {
    let found =
        exa.search(&format!("\"{keyword} complaints\" OR \"{keyword} frustrated\""), 10, &["reddit.com"])?;
    let urls: Vec<String> = found["results"]
        .as_array()
        .map(|results| {
            results.iter().filter_map(|result| result["url"].as_str().map(str::to_string)).collect()
        })
        .unwrap_or_default();
    let empty = PainEntry { keyword: keyword.to_string(), quotes: Vec::new() };
    if urls.is_empty() {
        return Ok(empty);
    }

    let contents = exa.contents(&urls, &format!("people complaining or frustrated about {keyword}"))?;
    let mut seen = HashSet::new();
    let mut raw: Vec<(String, String)> = Vec::new();
    for result in contents["results"].as_array().into_iter().flatten() {
        let source = result["url"].as_str().unwrap_or_default().to_string();
        for highlight in result["highlights"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let text = highlight.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.chars().count() >= MIN_QUOTE_CHARS && seen.insert(text.clone()) {
                raw.push((text, source.clone()));
            }
        }
    }
    raw.truncate(MAX_QUOTES);
    if raw.is_empty() {
        return Ok(empty);
    }

    let listed: Vec<String> =
        raw.iter().enumerate().map(|(index, (text, _))| format!("[{index}] {text}")).collect();
    let prompt = format!(
        "Keyword: {keyword}\nAudience: {}\n\nQuotes:\n{}",
        if mandate.audience.is_empty() { "not given" } else { &mandate.audience },
        listed.join("\n")
    );
    let rated = haiku.judge(RUBRIC, &prompt, rate_tool())?;
    let mut ratings: HashMap<usize, (bool, Intensity)> = HashMap::new();
    for rating in rated["ratings"].as_array().into_iter().flatten() {
        let Some(index) = rating["index"].as_u64() else { continue };
        let Ok(intensity) = serde_json::from_value::<Intensity>(rating["intensity"].clone()) else {
            continue;
        };
        ratings.insert(index as usize, (rating["relevant"].as_bool().unwrap_or(false), intensity));
    }
    let mut quotes: Vec<Quote> = raw
        .into_iter()
        .enumerate()
        .filter_map(|(index, (text, source_url))| {
            let (relevant, intensity) = ratings.get(&index)?;
            relevant.then_some(Quote {
                text,
                source_url,
                intensity: *intensity,
                confidence: Confidence::Medium,
            })
        })
        .collect();
    quotes.sort_by_key(|quote| quote.intensity);
    Ok(PainEntry { keyword: keyword.to_string(), quotes })
}

fn rate_tool() -> Value {
    json!({
        "name": "rate_quotes",
        "description": "Record a rating for every quote, by its index.",
        "strict": true,
        "input_schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["ratings"],
            "properties": {
                "ratings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["index", "relevant", "intensity"],
                        "properties": {
                            "index": { "type": "integer" },
                            "relevant": { "type": "boolean" },
                            "intensity": { "type": "string", "enum": ["high", "medium", "low"] },
                        },
                    },
                },
            },
        },
    })
}

// ——— Phase 4: timing ———

pub fn run_timing(run_dir: &Path, config: &Config) -> Result<String> {
    let (mandate, candidates) = load_candidates(run_dir)?;
    let ahrefs = AhrefsClient::new(config)?;
    // Whole months, so the request stays the same, and cached, for the rest of the month.
    let (from, to) = (run::month_start(24), run::month_start(0));
    say("timing", format!("reading monthly volume from {from} to {to} for {} keywords", candidates.len()));

    let entries = par_map(&candidates, AHREFS_WORKERS, |keyword| {
        let query = [
            ("keyword", keyword.keyword.clone()),
            ("country", mandate.country.clone()),
            ("date_from", from.clone()),
            ("date_to", to.clone()),
        ];
        let answer = ahrefs.get("keywords-explorer", "volume-history", &query)?;
        let mut history: Vec<Month> = answer["metrics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|point| {
                let month = point["date"].as_str()?.chars().take(7).collect();
                Some(Month { month, volume: whole(&point["volume"]).unwrap_or(0) })
            })
            .collect();
        history.sort_by(|a, b| a.month.cmp(&b.month));
        let volumes: Vec<u64> = history.iter().map(|month| month.volume).collect();
        let (trend, confidence) = scoring::trend(&volumes);
        say("timing", format!("\"{}\" · {} over {} months", keyword.keyword, label(trend), history.len()));
        Ok::<_, anyhow::Error>(TimingEntry { keyword: keyword.keyword.clone(), trend, history, confidence })
    });
    let entries: Vec<TimingEntry> = entries.into_iter().collect::<Result<_>>()?;
    run::write_json(run_dir, "timing.json", &entries)?;
    let growing = entries.iter().filter(|entry| entry.trend == Trend::Growing).count();
    let falling = entries.iter().filter(|entry| entry.trend == Trend::Falling).count();
    Ok(format!("{growing} growing, {} flat, {falling} falling", entries.len() - growing - falling))
}

fn label(trend: Trend) -> &'static str {
    match trend {
        Trend::Growing => "growing",
        Trend::Flat => "flat",
        Trend::Falling => "falling",
    }
}

// ——— Phase 5: competitors ———

#[derive(Clone)]
struct Found {
    domain: String,
    url: String,
    title: String,
}

/// Domain Rating and organic traffic by domain.
type Metrics = HashMap<String, (Option<f64>, Option<u64>)>;

#[derive(Default)]
struct Pricing {
    url: Option<String>,
    prices: Vec<f64>,
}

pub fn run_competitors(run_dir: &Path, config: &Config) -> Result<String> {
    let (_, candidates) = load_candidates(run_dir)?;
    let exa = ExaClient::new(config)?;
    let ahrefs = AhrefsClient::new(config)?;
    let pages = Pages::new()?;
    say("competitors", format!("searching for products that sell into {} keywords", candidates.len()));

    let found = par_map(&candidates, EXA_WORKERS, |keyword| {
        let answer = exa.search(&format!("\"{0} tool\" OR \"{0} software\"", keyword.keyword), 10, &[])?;
        let products = products_in(&answer);
        say("competitors", format!("\"{}\" · {} products", keyword.keyword, products.len()));
        Ok::<_, anyhow::Error>(products)
    });
    let found: Vec<Vec<Found>> = found.into_iter().collect::<Result<_>>()?;

    let domains: Vec<String> = found
        .iter()
        .flatten()
        .map(|product| product.domain.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    say("competitors", format!("reading {} pricing pages, and traffic and DR from Ahrefs", domains.len()));
    // The pricing pages and the one Ahrefs batch call do not depend on each other, so they overlap.
    let (pricing, metrics) = std::thread::scope(|scope| {
        let metrics = scope.spawn(|| metrics_of(&ahrefs, &domains));
        let pricing = par_map(&domains, PAGE_WORKERS, |domain| pricing_of(&pages, domain));
        (pricing, metrics.join().expect("the batch thread does not panic"))
    });
    let metrics = metrics?;
    let pricing: HashMap<&str, Pricing> = domains.iter().map(String::as_str).zip(pricing).collect();

    let mut entries = Vec::new();
    for (keyword, products) in candidates.iter().zip(found) {
        let products: Vec<Product> =
            products.into_iter().map(|product| product_of(product, &pricing, &metrics)).collect();
        entries.push(CompetitorEntry { keyword: keyword.keyword.clone(), products });
    }
    run::write_json(run_dir, "competitors.json", &entries)?;
    let priced = domains
        .iter()
        .filter(|domain| pricing.get(domain.as_str()).is_some_and(|p| !p.prices.is_empty()))
        .count();
    Ok(format!("{} products, {priced} with prices on their pricing page", domains.len()))
}

fn products_in(answer: &Value) -> Vec<Found> {
    let mut seen = HashSet::new();
    answer["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|result| {
            let url = result["url"].as_str()?.to_string();
            let domain = domain_of(&url);
            let skip = domain.is_empty()
                || NOT_PRODUCTS.iter().any(|site| domain == *site || domain.ends_with(&format!(".{site}")));
            if skip || !seen.insert(domain.clone()) {
                return None;
            }
            Some(Found {
                domain,
                url,
                title: result["title"].as_str().unwrap_or_default().trim().to_string(),
            })
        })
        .take(PRODUCTS_PER_KEYWORD)
        .collect()
}

fn domain_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default().to_lowercase();
    host.strip_prefix("www.").unwrap_or(&host).to_string()
}

/// Domain Rating and organic traffic for every product. Batch Analysis answers 100 domains a call.
/// A plan without it, such as Lite, gets the same two numbers from Site Explorer instead.
fn metrics_of(ahrefs: &AhrefsClient, domains: &[String]) -> Result<Metrics> {
    match batch(ahrefs, domains) {
        Err(error) if error.downcast_ref::<Denied>().is_some() => {
            say(
                "competitors",
                format!(
                    "this Ahrefs plan has no Batch Analysis, so DR and traffic come from Site Explorer: \
                     2 calls for each of {} domains",
                    domains.len()
                ),
            );
            site_explorer(ahrefs, domains)
        }
        other => other,
    }
}

/// Rows are matched to domains by their URL, so the order Ahrefs answers in does not matter.
fn batch(ahrefs: &AhrefsClient, domains: &[String]) -> Result<Metrics> {
    let mut metrics = HashMap::new();
    for chunk in domains.chunks(100) {
        let body = json!({
            "select": ["url", "domain_rating", "org_traffic"],
            "targets": chunk.iter().map(|domain| json!({ "url": domain, "mode": "subdomains", "protocol": "both" })).collect::<Vec<_>>(),
        });
        let answer = ahrefs.post("batch-analysis", "batch-analysis", &body)?;
        for row in answer["targets"].as_array().into_iter().flatten() {
            let domain = domain_of(row["url"].as_str().unwrap_or_default());
            if chunk.contains(&domain) {
                metrics.insert(domain, (row["domain_rating"].as_f64(), whole(&row["org_traffic"])));
            }
        }
    }
    Ok(metrics)
}

/// Two Site Explorer calls a domain. The date is the first of the month, so the answers stay
/// cached all month. One domain that fails is left blank and tagged Low. Only when every domain
/// fails does the phase fail, because then the cause is the key or the plan, not the domain.
fn site_explorer(ahrefs: &AhrefsClient, domains: &[String]) -> Result<Metrics> {
    let date = run::month_start(0);
    let answers = par_map(domains, AHREFS_WORKERS, |domain| {
        let rating = ahrefs.get(
            "site-explorer",
            "domain-rating",
            &[("target", domain.clone()), ("date", date.clone())],
        )?;
        let metrics = ahrefs.get(
            "site-explorer",
            "metrics",
            &[("target", domain.clone()), ("mode", "subdomains".to_string()), ("date", date.clone())],
        )?;
        Ok::<_, anyhow::Error>((
            rating["domain_rating"]["domain_rating"].as_f64(),
            whole(&metrics["metrics"]["org_traffic"]),
        ))
    });
    let mut metrics = HashMap::new();
    let mut first_error = None;
    for (domain, answer) in domains.iter().zip(answers) {
        match answer {
            Ok(numbers) => {
                metrics.insert(domain.clone(), numbers);
            }
            Err(error) => {
                let reason = format!("{error:#}");
                say(
                    "competitors",
                    format!("{domain} · no DR or traffic: {}", reason.lines().next().unwrap_or_default()),
                );
                first_error.get_or_insert(error);
            }
        }
    }
    match (metrics.is_empty(), first_error) {
        (true, Some(error)) => Err(error),
        _ => Ok(metrics),
    }
}

/// The first pricing page that answers, and the dollar prices written on it. A pricing path that
/// redirects to a page that is not about prices or plans counts as no pricing page.
fn pricing_of(pages: &Pages, domain: &str) -> Pricing {
    for path in PRICING_PATHS {
        let page = pages.get(&format!("https://{domain}{path}"), PRICING_BYTES);
        let answered = page.status.is_some_and(|status| (200..300).contains(&status));
        let landed = path_of(&page.final_url);
        if !answered || !(landed.contains("pric") || landed.contains("plan")) {
            continue;
        }
        return Pricing { url: Some(page.final_url.clone()), prices: prices_in(&visible_text(&page.body)) };
    }
    Pricing::default()
}

fn product_of(found: Found, pricing: &HashMap<&str, Pricing>, metrics: &Metrics) -> Product {
    let priced = pricing.get(found.domain.as_str());
    let prices = priced.map(|p| p.prices.clone()).unwrap_or_default();
    let (dr, traffic) = metrics.get(&found.domain).copied().unwrap_or((None, None));
    let sure = |known: bool| if known { Confidence::High } else { Confidence::Low };
    Product {
        name: found.domain,
        url: found.url,
        title: found.title,
        price: price_range(&prices),
        pricing_url: priced.and_then(|p| p.url.clone()),
        traffic,
        dr,
        confidence: ProductConfidence {
            price: if prices.is_empty() { Confidence::Low } else { Confidence::Verified },
            traffic: sure(traffic.is_some()),
            dr: sure(dr.is_some()),
        },
        prices,
    }
}

/// The page's text without its scripts, styles and tags, so prices in code are not read as prices.
fn visible_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut text = String::with_capacity(html.len() / 2);
    let mut at = 0;
    while at < html.len() {
        let skip_block = ["<script", "<style"].iter().find(|open| lower[at..].starts_with(*open));
        if let Some(open) = skip_block {
            let close = format!("</{}>", &open[1..]);
            at = lower[at..].find(&close).map_or(html.len(), |end| at + end + close.len());
            continue;
        }
        if lower[at..].starts_with('<') {
            at = lower[at..].find('>').map_or(html.len(), |end| at + end + 1);
            text.push(' ');
            continue;
        }
        let next = lower[at..].find('<').map_or(html.len(), |end| at + end);
        text.push_str(&html[at..next]);
        at = next;
    }
    text
}

/// Every distinct dollar amount from $1 to $10,000 in the text, smallest first.
fn prices_in(text: &str) -> Vec<f64> {
    let mut prices: Vec<f64> = Vec::new();
    for (at, _) in text.match_indices('$') {
        let digits: String = text[at + 1..]
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
            .collect();
        let digits = digits.trim_end_matches(['.', ',']).replace(',', "");
        let Ok(price) = digits.parse::<f64>() else { continue };
        let price = round(price, 2);
        if (1.0..=10_000.0).contains(&price) && !prices.contains(&price) {
            prices.push(price);
        }
    }
    prices.sort_by(f64::total_cmp);
    prices.truncate(12);
    prices
}

fn price_range(prices: &[f64]) -> Option<String> {
    let (first, last) = (prices.first()?, prices.last()?);
    match prices.len() {
        1 => Some(money(*first)),
        _ => Some(format!("{} – {}", money(*first), money(*last))),
    }
}

fn money(price: f64) -> String {
    match price.fract() == 0.0 {
        true => format!("${price:.0}"),
        false => format!("${price:.2}"),
    }
}

// ——— Phase 6: report ———

pub fn run_report(run_dir: &Path, config: &Config) -> Result<String> {
    let mandate = run::mandate(run_dir)?;
    let seed: Vec<Keyword> = run::read_json(run_dir, "seed.json")?;
    let near_misses: Vec<Rejected> = run::read_json(run_dir, "seed_rejected.json")?;
    let serp: Vec<SerpEntry> = run::read_json(run_dir, "serp.json")?;
    let pain: Vec<PainEntry> = run::read_json(run_dir, "pain.json")?;
    let timing: Vec<TimingEntry> = run::read_json(run_dir, "timing.json")?;
    let competitors: Vec<CompetitorEntry> = run::read_json(run_dir, "competitors.json")?;

    let (candidates, mut rejected) = scoring::candidates(&seed, &mandate);
    rejected.extend(near_misses);
    let serp: HashMap<&str, &SerpEntry> = serp.iter().map(|entry| (entry.keyword.as_str(), entry)).collect();
    let pain_by: HashMap<&str, &PainEntry> =
        pain.iter().map(|entry| (entry.keyword.as_str(), entry)).collect();
    let timing: HashMap<&str, &TimingEntry> =
        timing.iter().map(|entry| (entry.keyword.as_str(), entry)).collect();

    let high_quotes = |keyword: &str| {
        pain_by
            .get(keyword)
            .map_or(0, |entry| entry.quotes.iter().filter(|q| q.intensity == Intensity::High).count())
    };
    let max_volume = candidates.iter().map(|keyword| keyword.volume).max().unwrap_or(0);
    let max_high = candidates.iter().map(|keyword| high_quotes(&keyword.keyword)).max().unwrap_or(0);

    let mut ranked: Vec<Value> = Vec::new();
    for keyword in &candidates {
        let name = keyword.keyword.as_str();
        let entry = serp.get(name);
        let good = entry.map_or(0, |entry| entry.results.iter().filter(|r| r.is_good()).count());
        let (trend, trend_confidence) =
            timing.get(name).map_or((Trend::Flat, Confidence::Low), |entry| (entry.trend, entry.confidence));
        let quotes = pain_by.get(name).map_or(0, |entry| entry.quotes.len());
        let high = high_quotes(name);
        let factors = Factors {
            volume: scoring::norm_volume(keyword.volume, max_volume),
            kd: scoring::norm_kd(keyword.kd.unwrap_or(u32::MAX)),
            cpc: scoring::norm_cpc(keyword.cpc.unwrap_or(0)),
            trend: scoring::norm_trend(trend),
            serp_quality: scoring::norm_serp(good),
            pain: scoring::norm_pain(high, max_high),
        };
        let confidence = json!({
            "volume": Confidence::High,
            "kd": Confidence::High,
            "cpc": if keyword.cpc.is_some() { Confidence::High } else { Confidence::Low },
            "trend": trend_confidence,
            "serp_quality": serp_confidence(entry.copied()),
            "pain": if quotes == 0 { Confidence::Low } else { Confidence::Medium },
        });
        ranked.push(json!({
            "keyword": name,
            "score": factors.score(config),
            "factors": factors.rounded(),
            "raw": {
                "volume": keyword.volume,
                "kd": keyword.kd,
                "cpc_cents": keyword.cpc,
                "trend": trend,
                "good_results": good,
                "checked_results": entry.map_or(0, |entry| entry.results.len()),
                "quotes": quotes,
                "high_pain_quotes": high,
            },
            "confidence": confidence,
            "seed": keyword.seed,
            "source": keyword.source,
        }));
    }
    ranked.sort_by(|a, b| {
        let score = |row: &Value| row["score"].as_f64().unwrap_or(0.0);
        score(b)
            .total_cmp(&score(a))
            .then_with(|| b["raw"]["volume"].as_u64().cmp(&a["raw"]["volume"].as_u64()))
    });
    for (index, row) in ranked.iter_mut().enumerate() {
        row["rank"] = json!(index + 1);
    }

    let order: Vec<&str> = ranked.iter().filter_map(|row| row["keyword"].as_str()).collect();
    let pain_quotes: Vec<Value> = order
        .iter()
        .filter_map(|keyword| pain_by.get(keyword))
        .flat_map(|entry| entry.quotes.iter().map(|quote| json!({ "keyword": entry.keyword, "text": quote.text, "source_url": quote.source_url, "intensity": quote.intensity, "confidence": quote.confidence })))
        .collect();
    let competitor_rows: Vec<Value> = competitors
        .iter()
        .flat_map(|entry| {
            entry.products.iter().map(|product| {
                json!({ "keyword": entry.keyword, "name": product.name, "url": product.url, "price": product.price, "pricing_url": product.pricing_url, "traffic": product.traffic, "dr": product.dr, "confidence": product.confidence })
            })
        })
        .collect();
    let serp_rows: Vec<Value> =
        order.iter().filter_map(|keyword| serp.get(keyword)).map(|entry| serp_row(entry)).collect();
    let claims = claims_to_check(&ranked, 10);

    let report = json!({
        "run_id": run_dir.file_name().map(|name| name.to_string_lossy().to_string()),
        "mandate": mandate,
        "generated_at": run::now(),
        "weights": {
            "volume": config.weight_volume,
            "kd": config.weight_kd,
            "cpc": config.weight_cpc,
            "trend": config.weight_trend,
            "serp_quality": config.weight_serp_quality,
            "pain": config.weight_pain,
        },
        "claims_to_check": claims,
        "ranked_opportunities": ranked,
        "pain_quotes": pain_quotes,
        "competitors": competitor_rows,
        "serp_quality": serp_rows,
        "rejected_ideas": rejected,
    });
    run::write_json(run_dir, "report.json", &report)?;
    run::write_text(run_dir, "report.md", &markdown(&report, &mandate))?;
    Ok(format!(
        "{} ranked, {} rejected, {} claims to check",
        ranked.len(),
        rejected.len(),
        report["claims_to_check"].as_array().map_or(0, Vec::len)
    ))
}

/// Verified when every page on page 1 answered, Medium when a gate was only a phrase match or a
/// site or two refused the check, Low when there were no results or most checks could not run.
fn serp_confidence(entry: Option<&SerpEntry>) -> Confidence {
    let Some(entry) = entry.filter(|entry| !entry.results.is_empty()) else { return Confidence::Low };
    let unsure = entry.results.iter().filter(|result| result.confidence == Confidence::Low).count();
    let phrase_only = entry.results.iter().any(|result| result.confidence == Confidence::Medium);
    if unsure > 2 {
        return Confidence::Low;
    }
    if unsure > 0 || phrase_only {
        return Confidence::Medium;
    }
    Confidence::Verified
}

fn serp_row(entry: &SerpEntry) -> Value {
    let (good, dead, pdf, gated) = counts(entry);
    let weak: Vec<Value> = entry
        .results
        .iter()
        .filter(|result| !result.is_good() || result.confidence == Confidence::Low)
        .map(|result| json!({ "position": result.position, "url": result.url, "why": result.note }))
        .collect();
    json!({
        "keyword": entry.keyword,
        "good_results": good,
        "dead": dead,
        "pdf": pdf,
        "gated": gated,
        "checked": entry.results.len(),
        "weak": weak,
        "confidence": serp_confidence(Some(entry)),
    })
}

/// Every Medium or Low claim behind the top opportunities, with why it is not certain.
fn claims_to_check(ranked: &[Value], top: usize) -> Vec<Value> {
    let mut claims = Vec::new();
    for row in ranked.iter().take(top) {
        let raw = &row["raw"];
        for factor in ["volume", "kd", "cpc", "trend", "serp_quality", "pain"] {
            let Ok(confidence) = serde_json::from_value::<Confidence>(row["confidence"][factor].clone())
            else {
                continue;
            };
            if !confidence.needs_checking() {
                continue;
            }
            let why = match (factor, confidence) {
                ("trend", Confidence::Low) => {
                    "fewer than 13 months of volume history, so the trend defaults to flat".to_string()
                }
                ("trend", _) => "less than 24 months of volume history".to_string(),
                ("serp_quality", Confidence::Low) => {
                    "page 1 had no results, or most pages refused the check".to_string()
                }
                ("serp_quality", _) => {
                    "a site refused the check, or a gate was found only by a phrase on the page".to_string()
                }
                ("pain", Confidence::Low) => "Exa found no relevant Reddit complaints".to_string(),
                ("pain", _) => format!(
                    "Haiku rated {} of {} quotes high against the fixed rubric",
                    raw["high_pain_quotes"], raw["quotes"]
                ),
                ("cpc", _) => "Ahrefs has no CPC for it, so it scores 0".to_string(),
                _ => "the data was incomplete".to_string(),
            };
            claims.push(
                json!({ "keyword": row["keyword"], "claim": factor, "confidence": confidence, "why": why }),
            );
        }
    }
    claims
}

fn markdown(report: &Value, mandate: &Mandate) -> String {
    let mut out = String::new();
    let rows = |key: &str| report[key].as_array().cloned().unwrap_or_default();
    let text = |value: &Value| match value {
        Value::Null => "—".to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };

    out.push_str(&format!("# Business intelligence — {}\n\n", mandate.label()));
    out.push_str(&format!(
        "Run `{}` · {} · country `{}` · max KD {} · min volume {}",
        text(&report["run_id"]),
        text(&report["generated_at"]),
        mandate.country,
        mandate.must_have.max_kd,
        mandate.must_have.min_volume
    ));
    if !mandate.audience.is_empty() {
        out.push_str(&format!(" · audience: {}", mandate.audience));
    }
    out.push_str("\n\n");

    out.push_str("## Claims to check first\n\n");
    let claims = rows("claims_to_check");
    if claims.is_empty() {
        out.push_str("Every claim behind the top ten is Verified or High.\n");
    }
    for claim in &claims {
        out.push_str(&format!(
            "- **{}** — {} is {}: {}.\n",
            text(&claim["keyword"]),
            text(&claim["claim"]),
            text(&claim["confidence"]),
            text(&claim["why"])
        ));
    }

    out.push_str("\n## Ranked opportunities\n\n");
    out.push_str("| # | Keyword | Score | Volume | KD | CPC | Trend | Good on page 1 | High-pain quotes |\n");
    out.push_str("|---|---|---|---|---|---|---|---|---|\n");
    for row in rows("ranked_opportunities") {
        let raw = &row["raw"];
        let cpc =
            raw["cpc_cents"].as_f64().map_or("—".to_string(), |cents| format!("${:.2}", cents / 100.0));
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {cpc} | {} | {} of {} | {} |\n",
            text(&row["rank"]),
            text(&row["keyword"]),
            text(&row["score"]),
            text(&raw["volume"]),
            text(&raw["kd"]),
            text(&raw["trend"]),
            text(&raw["good_results"]),
            text(&raw["checked_results"]),
            text(&raw["high_pain_quotes"])
        ));
    }

    out.push_str("\n## What people complain about\n");
    if rows("pain_quotes").is_empty() {
        out.push_str("\nExa found no relevant complaints.\n");
    }
    let mut current = String::new();
    let mut shown = 0;
    for quote in rows("pain_quotes") {
        let keyword = text(&quote["keyword"]);
        if keyword != current {
            out.push_str(&format!("\n### {keyword}\n\n"));
            current = keyword;
            shown = 0;
        }
        if shown >= 3 {
            continue;
        }
        shown += 1;
        out.push_str(&format!(
            "> {}\n>\n> — [source]({}) · {}\n\n",
            text(&quote["text"]),
            text(&quote["source_url"]),
            text(&quote["intensity"])
        ));
    }

    out.push_str("\n## Competitors\n\n");
    if rows("competitors").is_empty() {
        out.push_str("Exa found no products.\n");
    }
    for product in rows("competitors") {
        out.push_str(&format!(
            "- **{}** for \"{}\" — price {}, DR {}, traffic {}\n",
            text(&product["name"]),
            text(&product["keyword"]),
            text(&product["price"]),
            text(&product["dr"]),
            text(&product["traffic"])
        ));
    }

    out.push_str("\n## Page 1 quality\n\n");
    for row in rows("serp_quality") {
        out.push_str(&format!(
            "- **{}** — {} of {} good: {} dead, {} PDF, {} gated ({})\n",
            text(&row["keyword"]),
            text(&row["good_results"]),
            text(&row["checked"]),
            text(&row["dead"]),
            text(&row["pdf"]),
            text(&row["gated"]),
            text(&row["confidence"])
        ));
    }

    out.push_str("\n## Rejected ideas\n\n");
    if rows("rejected_ideas").is_empty() {
        out.push_str("Every idea met the limits.\n");
    }
    for row in rows("rejected_ideas") {
        out.push_str(&format!("- **{}** — {}\n", text(&row["keyword"]), text(&row["reason"])));
    }

    out.push_str("\n## Weights\n\n");
    let weights = &report["weights"];
    out.push_str(&format!(
        "Volume {}, KD {}, CPC {}, trend {}, SERP quality {}, pain {}. Each factor is scaled to 0–1 first.\n",
        text(&weights["volume"]),
        text(&weights["kd"]),
        text(&weights["cpc"]),
        text(&weights["trend"]),
        text(&weights["serp_quality"]),
        text(&weights["pain"])
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_come_from_visible_text_only() {
        let html = r#"<style>.a{content:"$5"}</style><script>s.replace(/x/,"$1")</script>
            <div>Starter <b>$9</b>/mo</div><div>Pro $ 29.00</div><div>Team $1,299</div><p>$9</p>"#;
        assert_eq!(prices_in(&visible_text(html)), [9.0, 29.0, 1299.0]);
        assert_eq!(price_range(&[9.0, 29.0, 79.0]).as_deref(), Some("$9 – $79"));
        assert_eq!(price_range(&[12.5]).as_deref(), Some("$12.50"));
        assert_eq!(price_range(&[]), None);
    }

    #[test]
    fn urls_split_into_domains_and_paths() {
        assert_eq!(domain_of("https://www.PandaDoc.com/pricing?x=1"), "pandadoc.com");
        assert_eq!(path_of("https://a.com/Files/Form.PDF?dl=1"), "/files/form.pdf");
        assert_eq!(path_of("https://a.com"), "");
    }

    #[test]
    fn a_page_is_judged_dead_pdf_or_gated() {
        let page = |status, url: &str, kind: &str, body: &str| Page {
            status: Some(status),
            final_url: url.to_string(),
            content_type: kind.to_string(),
            body: body.to_string(),
            error: None,
        };
        assert!(judge("https://a.com/x", &page(404, "https://a.com/x", "text/html", "")).is_dead);
        assert!(judge("https://a.com/f.pdf", &page(200, "https://a.com/f.pdf", "", "")).is_pdf);
        let wall = judge("https://a.com/t", &page(200, "https://a.com/signup?next=/t", "text/html", ""));
        assert!(wall.has_gate && wall.confidence == Confidence::Verified);
        let phrase = judge(
            "https://a.com/t",
            &page(200, "https://a.com/t", "text/html", "Sign up to download the template"),
        );
        assert!(phrase.has_gate && phrase.confidence == Confidence::Medium);
        let newsletter = judge(
            "https://a.com/t",
            &page(200, "https://a.com/t", "text/html", "Enter your email to subscribe"),
        );
        assert!(newsletter.is_good_shape());
        let blocked = judge("https://a.com/t", &page(403, "https://a.com/t", "text/html", ""));
        assert!(!blocked.is_dead && blocked.confidence == Confidence::Low);
        let gone = judge("https://a.com/t", &Page { error: Some("timed out".into()), ..Page::default() });
        assert!(gone.is_dead && gone.confidence == Confidence::Low);
    }

    impl Check {
        fn is_good_shape(&self) -> bool {
            !self.is_dead && !self.is_pdf && !self.has_gate
        }
    }

    #[test]
    fn par_map_keeps_the_order_of_its_items() {
        let items: Vec<u32> = (0..50).collect();
        assert_eq!(par_map(&items, 8, |n| n * 2), items.iter().map(|n| n * 2).collect::<Vec<_>>());
        assert!(par_map(&Vec::<u32>::new(), 8, |n| *n).is_empty());
    }

    /// A run folder with every phase file written by hand, then the report phase on top of it.
    #[test]
    fn the_report_ranks_candidates_and_writes_the_five_arrays() {
        let dir = std::env::temp_dir().join(format!("bi-report-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mandate =
            Mandate::parse(r#"{"seed_keywords":["sow template"],"audience":"freelancers"}"#).unwrap();
        run::write_json(&dir, "mandate.json", &mandate).unwrap();
        let row = |keyword: &str, volume, kd, cpc| Keyword {
            keyword: keyword.into(),
            volume,
            kd,
            cpc,
            source: "matching_terms".into(),
            seed: "sow template".into(),
        };
        let seed = vec![
            row("scope of work template", 15_000, Some(3), Some(608)),
            row("change order template", 4_000, Some(1), Some(250)),
            row("project management software", 9_000, Some(70), Some(1_500)),
        ];
        run::write_json(&dir, "seed.json", &seed).unwrap();
        let near: Vec<Rejected> = vec![scoring::rejection(
            &row("sow example", 150, Some(2), None),
            "volume 150 is below the minimum of 200".into(),
        )];
        run::write_json(&dir, "seed_rejected.json", &near).unwrap();

        let result = |position, good: bool| SerpResult {
            position,
            url: format!("https://site{position}.com/t"),
            title: String::new(),
            is_pdf: !good,
            is_dead: false,
            has_gate: false,
            dr: Some(50.0),
            status: Some(200),
            note: String::new(),
            confidence: Confidence::Verified,
        };
        let serp = vec![
            SerpEntry {
                keyword: "scope of work template".into(),
                results: (1..=10).map(|p| result(p, p > 4)).collect(),
            },
            SerpEntry {
                keyword: "change order template".into(),
                results: (1..=10).map(|p| result(p, p > 1)).collect(),
            },
        ];
        run::write_json(&dir, "serp.json", &serp).unwrap();
        let quote = |intensity| Quote {
            text: "I lost a client over scope creep".into(),
            source_url: "https://reddit.com/r/x".into(),
            intensity,
            confidence: Confidence::Medium,
        };
        let pain = vec![
            PainEntry {
                keyword: "scope of work template".into(),
                quotes: vec![quote(Intensity::High), quote(Intensity::Low)],
            },
            PainEntry {
                keyword: "change order template".into(),
                quotes: vec![quote(Intensity::High), quote(Intensity::High)],
            },
        ];
        run::write_json(&dir, "pain.json", &pain).unwrap();
        let months =
            |volume| (0..24).map(|m| Month { month: format!("m{m:02}"), volume }).collect::<Vec<_>>();
        let timing = vec![
            TimingEntry {
                keyword: "scope of work template".into(),
                trend: Trend::Flat,
                history: months(100),
                confidence: Confidence::High,
            },
            TimingEntry {
                keyword: "change order template".into(),
                trend: Trend::Growing,
                history: months(100),
                confidence: Confidence::High,
            },
        ];
        run::write_json(&dir, "timing.json", &timing).unwrap();
        let competitors: Vec<CompetitorEntry> =
            vec![CompetitorEntry { keyword: "change order template".into(), products: Vec::new() }];
        run::write_json(&dir, "competitors.json", &competitors).unwrap();

        run_report(&dir, &Config::default()).unwrap();
        let report: Value = run::read_json(&dir, "report.json").unwrap();
        for key in ["ranked_opportunities", "pain_quotes", "competitors", "serp_quality", "rejected_ideas"] {
            assert!(report[key].is_array(), "{key} is missing");
        }
        let ranked = report["ranked_opportunities"].as_array().unwrap();
        assert_eq!(ranked.len(), 2);
        for row in ranked {
            let score = row["score"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&score));
            for factor in ["volume", "kd", "cpc", "trend", "serp_quality", "pain"] {
                let value = row["factors"][factor].as_f64().unwrap();
                assert!((0.0..=1.0).contains(&value), "{factor} is {value}");
            }
        }
        // Change orders: KD 1, growing, 9 good results and the most high-pain quotes beat SOW's volume.
        assert_eq!(ranked[0]["keyword"], "change order template");
        assert_eq!(ranked[0]["rank"], 1);
        let rejected: Vec<&str> = report["rejected_ideas"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["keyword"].as_str())
            .collect();
        assert_eq!(rejected, ["project management software", "sow example"]);
        let markdown = std::fs::read_to_string(dir.join("report.md")).unwrap();
        assert!(markdown.contains("## Claims to check first"));
        assert!(markdown.contains("| 1 | change order template |"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
