//! A run's folder, its status, and the order its phases go in.
//!
//! `~/.vaulty/bi/runs/<run-id>/` holds `mandate.json`, `status.json` and one JSON file per phase.
//! A phase counts as done only once its file is written and `status.json` says so, and both are
//! written by rename, so a run killed at any moment leaves a folder the next start can resume.

use crate::config::{self, Config};
use crate::phases;
use anyhow::{bail, Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const PHASES: [&str; 6] = ["seed", "serp", "pain", "timing", "competitors", "report"];

type Phase = fn(&Path, &Config) -> Result<String>;

/// Each phase and the function that runs it, in the order they run.
const RUNNERS: [(&str, Phase); 6] = [
    ("seed", phases::run_seed),
    ("serp", phases::run_serp),
    ("pain", phases::run_pain),
    ("timing", phases::run_timing),
    ("competitors", phases::run_competitors),
    ("report", phases::run_report),
];

/// What to research and the limits an idea must meet. Unknown fields are refused, so a typo such
/// as `min_volme` fails loudly instead of quietly falling back to a default.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mandate {
    /// A label for `bi list`. The first seed keyword stands in when it is empty.
    #[serde(default)]
    pub name: String,
    pub seed_keywords: Vec<String>,
    #[serde(default)]
    pub audience: String,
    #[serde(default = "default_country")]
    pub country: String,
    #[serde(default)]
    pub must_have: MustHave,
    /// How many keywords, biggest first, go on to the paid phases after the limits are applied.
    #[serde(default = "default_max_keywords")]
    pub max_keywords: usize,
    /// How many ideas each Ahrefs expansion asks for. Ahrefs bills per row, so this sets the cost.
    #[serde(default = "default_expand_limit")]
    pub expand_limit: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MustHave {
    #[serde(default = "default_max_kd")]
    pub max_kd: u32,
    #[serde(default = "default_min_volume")]
    pub min_volume: u64,
}

impl Default for MustHave {
    fn default() -> Self {
        Self { max_kd: default_max_kd(), min_volume: default_min_volume() }
    }
}

fn default_country() -> String {
    "us".to_string()
}
fn default_max_keywords() -> usize {
    30
}
fn default_expand_limit() -> u32 {
    50
}
fn default_max_kd() -> u32 {
    20
}
fn default_min_volume() -> u64 {
    200
}

impl Mandate {
    /// A JSON object, or the path of a file that holds one.
    pub fn parse(text: &str) -> Result<Self> {
        let path = Path::new(text.trim());
        let body = match path.is_file() {
            true => fs::read_to_string(path).with_context(|| format!("Could not read {}", path.display()))?,
            false => text.to_string(),
        };
        let mut mandate: Mandate = serde_json::from_str(&body).context(
            "The mandate is not valid. It is a JSON object such as \
             {\"seed_keywords\":[\"scope of work template\"],\"audience\":\"freelancers\",\
             \"must_have\":{\"max_kd\":20,\"min_volume\":200}}",
        )?;
        let mut seen = Vec::new();
        for keyword in &mandate.seed_keywords {
            let keyword = keyword.trim().to_lowercase();
            if !keyword.is_empty() && !seen.contains(&keyword) {
                seen.push(keyword);
            }
        }
        if seen.is_empty() {
            bail!("The mandate has no seed_keywords. Give it at least one.");
        }
        mandate.seed_keywords = seen;
        mandate.country = mandate.country.trim().to_lowercase();
        if mandate.country.len() != 2 {
            bail!("country is `{}`. It must be a two-letter code such as us or gb", mandate.country);
        }
        if mandate.max_keywords == 0 {
            bail!("max_keywords is 0, which would research nothing. Leave it out for the default of 30.");
        }
        Ok(mandate)
    }

    pub fn label(&self) -> String {
        match self.name.trim().is_empty() {
            true => self.seed_keywords.first().cloned().unwrap_or_default(),
            false => self.name.trim().to_string(),
        }
    }

    /// The same mandate always hashes the same, whatever order its JSON came in.
    fn hash(&self) -> String {
        let canonical = serde_json::to_value(self).map(|value| value.to_string()).unwrap_or_default();
        Sha256::digest(canonical.as_bytes()).iter().take(8).map(|byte| format!("{byte:02x}")).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub run_id: String,
    pub mandate_hash: String,
    /// The phase running now, or the one a failed run stopped in, or `done`.
    pub phase: String,
    pub phases: Vec<String>,
    pub completed: Vec<String>,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub failed: Option<Failure>,
    /// How long each finished phase took, and what it read from the cache and what it bought.
    #[serde(default)]
    pub timings: BTreeMap<String, Timing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub phase: String,
    pub error: String,
    pub at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timing {
    pub seconds: f64,
    pub cache_hits: usize,
    pub paid_calls: usize,
}

/// `~/.vaulty/bi`, or `$BI_HOME` when a test points it elsewhere.
pub fn home() -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("BI_HOME") {
        if !explicit.trim().is_empty() {
            return Ok(PathBuf::from(explicit));
        }
    }
    let home = dirs::home_dir().context("Could not find your home directory")?;
    Ok(home.join(".vaulty").join("bi"))
}

fn runs_dir() -> Result<PathBuf> {
    Ok(home()?.join("runs"))
}

/// One line of progress on stderr. Vaulty shows each line in the thread as a step the moment it is
/// written, and a terminal shows it as it goes.
pub fn say(phase: &str, message: impl Display) {
    log(format!("{phase} · {message}"));
}

/// A progress line that can never stop the run: if whoever reads stderr has gone away, the line is
/// dropped and the work goes on.
fn log(line: impl Display) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn phase_number(phase: &str) -> usize {
    PHASES.iter().position(|name| *name == phase).map_or(0, |index| index + 1)
}

/// Starts the mandate's run, or resumes its unfinished one, and runs every phase left.
/// Returns the summary to print and whether every phase finished.
pub fn start(mandate_text: &str, config: &Config) -> Result<(Value, bool)> {
    let mandate = Mandate::parse(mandate_text)?;
    let missing = config::missing(config);
    if !missing.is_empty() {
        bail!(config::missing_help(&missing));
    }
    let hash = mandate.hash();
    let lock = Lock::take(&hash)?;

    let (dir, mut status) = match unfinished(&hash)? {
        Some(found) => found,
        None => create(&mandate, &hash)?,
    };
    lock.claim(&status.run_id)?;

    let left: Vec<&(&str, Phase)> =
        RUNNERS.iter().filter(|(name, _)| !status.completed.iter().any(|done| done == name)).collect();
    let resumed = !status.completed.is_empty();
    log(format!(
        "{} run {} for \"{}\" · {}",
        if resumed { "Resuming" } else { "Starting" },
        short(&status.run_id),
        mandate.label(),
        PHASES.join(" → ")
    ));
    // A run killed after its last phase but before it was marked done has nothing left to run, and
    // only needs marking.
    let next = left.first().map_or("the finish", |(name, _)| *name);
    if resumed {
        log(format!("Already done: {}. Starting at {next}.", status.completed.join(", ")));
    }

    let began = Instant::now();
    for (name, runner) in left {
        status.phase = name.to_string();
        status.failed = None;
        save_status(&dir, &mut status)?;
        log(format!("▶ Phase {}/6 · {name}", phase_number(name)));
        crate::cache::take_counts();
        let clock = Instant::now();
        match runner(&dir, config) {
            Ok(summary) => {
                let (cache_hits, paid_calls) = crate::cache::take_counts();
                let seconds = round(clock.elapsed().as_secs_f64(), 1);
                status.completed.push(name.to_string());
                status.timings.insert(name.to_string(), Timing { seconds, cache_hits, paid_calls });
                save_status(&dir, &mut status)?;
                log(format!(
                    "✓ Phase {}/6 · {name} done in {seconds}s — {summary} · {cache_hits} from cache, {paid_calls} paid",
                    phase_number(name)
                ));
            }
            Err(error) => {
                let error = format!("{error:#}");
                status.failed = Some(Failure { phase: name.to_string(), error: error.clone(), at: now() });
                save_status(&dir, &mut status)?;
                log(format!("✗ Phase {}/6 · {name} failed — {}", phase_number(name), first_line(&error)));
                return Ok((summary(&dir, &status, &mandate)?, false));
            }
        }
    }

    status.phase = "done".to_string();
    status.finished_at = Some(now());
    save_status(&dir, &mut status)?;
    log(format!(
        "✓ All 6 phases done in {}s — {}",
        round(began.elapsed().as_secs_f64(), 1),
        dir.join("report.md").display()
    ));
    Ok((summary(&dir, &status, &mandate)?, true))
}

/// The newest run of this mandate that has not finished.
fn unfinished(hash: &str) -> Result<Option<(PathBuf, Status)>> {
    let mut runs: Vec<(PathBuf, Status)> = all_runs()?
        .into_iter()
        .filter(|(_, status)| status.mandate_hash == hash && status.phase != "done")
        .collect();
    runs.sort_by(|a, b| b.1.started_at.cmp(&a.1.started_at));
    Ok(runs.into_iter().next())
}

fn create(mandate: &Mandate, hash: &str) -> Result<(PathBuf, Status)> {
    let run_id = uuid::Uuid::new_v4().to_string();
    let dir = runs_dir()?.join(&run_id);
    fs::create_dir_all(&dir).with_context(|| format!("Could not create {}", dir.display()))?;
    write_json(&dir, "mandate.json", mandate)?;
    let mut status = Status {
        run_id,
        mandate_hash: hash.to_string(),
        phase: PHASES[0].to_string(),
        phases: PHASES.iter().map(|phase| phase.to_string()).collect(),
        completed: Vec::new(),
        started_at: now(),
        updated_at: now(),
        finished_at: None,
        failed: None,
        timings: BTreeMap::new(),
    };
    save_status(&dir, &mut status)?;
    Ok((dir, status))
}

fn save_status(dir: &Path, status: &mut Status) -> Result<()> {
    status.updated_at = now();
    write_json(dir, "status.json", status)
}

/// What `bi start` prints at the end: where the run is, how far it got, and the top of the report.
fn summary(dir: &Path, status: &Status, mandate: &Mandate) -> Result<Value> {
    let mut out = json!({
        "run_id": status.run_id,
        "mandate": mandate.label(),
        "folder": dir.display().to_string(),
        "phase": status.phase,
        "completed": status.completed,
        "progress": format!("{}/{}", status.completed.len(), PHASES.len()),
    });
    if let Some(failed) = &status.failed {
        out["failed"] = json!({ "phase": failed.phase, "error": failed.error });
        out["next"] = json!("Fix the cause, then start the same mandate again. It resumes at the failed phase, and every answer already bought comes from the cache.");
        return Ok(out);
    }
    if let Ok(report) = read_json::<Value>(dir, "report.json") {
        out["top"] = top(&report, 5);
        out["counts"] = json!({
            "ranked_opportunities": len(&report, "ranked_opportunities"),
            "pain_quotes": len(&report, "pain_quotes"),
            "competitors": len(&report, "competitors"),
            "serp_quality": len(&report, "serp_quality"),
            "rejected_ideas": len(&report, "rejected_ideas"),
        });
        out["claims_to_check"] = json!(len(&report, "claims_to_check"));
        out["report_md"] = json!(dir.join("report.md").display().to_string());
        out["report_json"] = json!(dir.join("report.json").display().to_string());
    }
    Ok(out)
}

fn top(report: &Value, count: usize) -> Value {
    let rows = report["ranked_opportunities"].as_array().cloned().unwrap_or_default();
    let rows: Vec<Value> = rows
        .iter()
        .take(count)
        .map(|row| {
            json!({
                "rank": row["rank"],
                "keyword": row["keyword"],
                "score": row["score"],
                "volume": row["raw"]["volume"],
                "kd": row["raw"]["kd"],
                "trend": row["raw"]["trend"],
            })
        })
        .collect();
    json!(rows)
}

fn len(report: &Value, key: &str) -> usize {
    report[key].as_array().map_or(0, Vec::len)
}

/// Every run, newest first, for `bi list`.
pub fn list() -> Result<Value> {
    let mut runs = all_runs()?;
    runs.sort_by(|a, b| b.1.started_at.cmp(&a.1.started_at));
    let rows: Vec<Value> = runs
        .iter()
        .map(|(dir, status)| {
            let mandate = read_json::<Mandate>(dir, "mandate.json").ok();
            json!({
                "run_id": status.run_id,
                "mandate": mandate.as_ref().map(Mandate::label),
                "phase": status.phase,
                "progress": format!("{}/{}", status.completed.len(), PHASES.len()),
                "running": Lock::holder(&status.mandate_hash).as_deref() == Some(status.run_id.as_str()),
                "failed": status.failed.as_ref().map(|failed| failed.phase.clone()),
                "started_at": status.started_at,
            })
        })
        .collect();
    Ok(json!({ "runs": rows, "folder": runs_dir()?.display().to_string() }))
}

/// Where one run is: the phase it is on, what is done, and whether a process is working on it.
pub fn status(run_id: &str) -> Result<Value> {
    let (dir, status) = find(run_id)?;
    let running = Lock::holder(&status.mandate_hash).as_deref() == Some(status.run_id.as_str());
    let mut out = serde_json::to_value(&status)?;
    out["progress"] = json!(format!("{}/{}", status.completed.len(), PHASES.len()));
    out["running"] = json!(running);
    out["folder"] = json!(dir.display().to_string());
    Ok(out)
}

/// The run folder in brief: the mandate, the files each phase wrote, and the top of the report.
pub fn show(run_id: &str) -> Result<Value> {
    let (dir, status) = find(run_id)?;
    let mandate: Mandate = read_json(&dir, "mandate.json")?;
    let mut files: Vec<Value> = Vec::new();
    for entry in fs::read_dir(&dir)?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".tmp") {
            continue;
        }
        let bytes = entry.metadata().map(|meta| meta.len()).unwrap_or_default();
        files.push(json!({ "file": name, "bytes": bytes }));
    }
    files.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    let mut out = json!({
        "run_id": status.run_id,
        "folder": dir.display().to_string(),
        "mandate": mandate,
        "phase": status.phase,
        "progress": format!("{}/{}", status.completed.len(), PHASES.len()),
        "failed": status.failed,
        "files": files,
    });
    if let Ok(report) = read_json::<Value>(&dir, "report.json") {
        out["top"] = top(&report, 10);
        out["claims_to_check"] = report["claims_to_check"].clone();
        out["report_md"] = json!(dir.join("report.md").display().to_string());
    }
    Ok(out)
}

/// Removes a run's folder for good. A run that a live process is working on is refused.
pub fn delete(run_id: &str) -> Result<Value> {
    let (dir, status) = find(run_id)?;
    if Lock::holder(&status.mandate_hash).as_deref() == Some(status.run_id.as_str()) {
        bail!("Run {} is running right now. Let it finish, or stop it, before deleting it.", status.run_id);
    }
    fs::remove_dir_all(&dir).with_context(|| format!("Could not remove {}", dir.display()))?;
    Ok(json!({ "deleted": status.run_id, "folder": dir.display().to_string() }))
}

fn all_runs() -> Result<Vec<(PathBuf, Status)>> {
    let Ok(entries) = fs::read_dir(runs_dir()?) else { return Ok(Vec::new()) };
    Ok(entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter_map(|dir| read_json::<Status>(&dir, "status.json").ok().map(|status| (dir, status)))
        .collect())
}

/// A run by its id, or by the first few characters of it when only one run starts with them.
pub fn find(run_id: &str) -> Result<(PathBuf, Status)> {
    let wanted = run_id.trim();
    if wanted.is_empty() {
        bail!("Give a run id. `bi list` shows them.");
    }
    let matches: Vec<(PathBuf, Status)> =
        all_runs()?.into_iter().filter(|(_, status)| status.run_id.starts_with(wanted)).collect();
    match matches.len() {
        0 => bail!("No run starts with `{wanted}`. `bi list` shows every run."),
        1 => Ok(matches.into_iter().next().expect("one match")),
        count => bail!("{count} runs start with `{wanted}`. Give more of the id."),
    }
}

pub fn ids() -> Result<Vec<(String, String)>> {
    let mut runs = all_runs()?;
    runs.sort_by(|a, b| b.1.started_at.cmp(&a.1.started_at));
    Ok(runs
        .into_iter()
        .map(|(dir, status)| {
            let label = read_json::<Mandate>(&dir, "mandate.json").map(|m| m.label()).unwrap_or_default();
            let line =
                format!("{}  {label}  ({}, {})", short(&status.run_id), status.phase, status.started_at);
            (status.run_id, line)
        })
        .collect())
}

pub fn mandate(dir: &Path) -> Result<Mandate> {
    read_json(dir, "mandate.json")
}

pub fn read_json<T: DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
    let path = dir.join(name);
    let text = fs::read_to_string(&path).with_context(|| format!("Could not read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is not what bi expects", path.display()))
}

/// Written to a temporary file and renamed into place, so a reader never sees half a file.
pub fn write_json<T: Serialize + ?Sized>(dir: &Path, name: &str, value: &T) -> Result<()> {
    let path = dir.join(name);
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&temporary, &path).with_context(|| format!("Could not write {}", path.display()))
}

pub fn write_text(dir: &Path, name: &str, text: &str) -> Result<()> {
    let path = dir.join(name);
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &path).with_context(|| format!("Could not write {}", path.display()))
}

/// One live process per mandate. The lock file holds the process id and the run it works on, so a
/// second start of the same mandate says which run is busy, and a lock left by a killed process is
/// taken over rather than blocking forever.
struct Lock {
    path: PathBuf,
}

impl Lock {
    fn path(hash: &str) -> Result<PathBuf> {
        Ok(home()?.join("locks").join(format!("{hash}.lock")))
    }

    fn take(hash: &str) -> Result<Self> {
        let path = Self::path(hash)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        for _ in 0..2 {
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    let lock = Self { path };
                    lock.write("")?;
                    return Ok(lock);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let (pid, run_id) = Self::read(&path);
                    if pid.is_some_and(alive) {
                        bail!(
                            "This mandate is already running as run {run_id} (process {}). \
                             `bi status {}` shows which phase it is on.",
                            pid.unwrap_or_default(),
                            short(&run_id)
                        );
                    }
                    // The process that held it is gone, so the lock is stale.
                    let _ = fs::remove_file(&path);
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("Could not create {}", path.display()))
                }
            }
        }
        bail!("Could not take the lock at {}", path.display())
    }

    fn claim(&self, run_id: &str) -> Result<()> {
        self.write(run_id)
    }

    fn write(&self, run_id: &str) -> Result<()> {
        fs::write(&self.path, format!("{} {run_id}", std::process::id()))
            .with_context(|| format!("Could not write {}", self.path.display()))
    }

    fn read(path: &Path) -> (Option<u32>, String) {
        let text = fs::read_to_string(path).unwrap_or_default();
        let mut parts = text.split_whitespace();
        let pid = parts.next().and_then(|pid| pid.parse().ok());
        (pid, parts.next().unwrap_or_default().to_string())
    }

    /// The run a live process holds this mandate's lock for, if any.
    fn holder(hash: &str) -> Option<String> {
        let (pid, run_id) = Self::read(&Self::path(hash).ok()?);
        pid.is_some_and(alive).then_some(run_id)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn short(run_id: &str) -> String {
    run_id.chars().take(8).collect()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

pub fn round(value: f64, places: i32) -> f64 {
    let factor = 10f64.powi(places);
    (value * factor).round() / factor
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// Now in UTC, as 2026-11-19T14:02:11Z.
pub fn now() -> String {
    let seconds = unix_now();
    let (year, month, day) = civil((seconds / 86_400) as i64);
    let time = seconds % 86_400;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", time / 3_600, time % 3_600 / 60, time % 60)
}

/// The first day of the month `back` months before this one, as YYYY-MM-01. Month-aligned dates
/// keep a history request the same all month, so the cache answers it all month.
pub fn month_start(back: i64) -> String {
    let (year, month, _) = civil((unix_now() / 86_400) as i64);
    let index = year * 12 + (month - 1) - back;
    format!("{:04}-{:02}-01", index.div_euclid(12), index.rem_euclid(12) + 1)
}

/// Days since 1970-01-01 as (year, month, day), by Howard Hinnant's `civil_from_days`.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_counts_become_calendar_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_782), (2024, 2, 29));
        assert_eq!(civil(20_775), (2026, 11, 18));
    }

    #[test]
    fn a_mandate_takes_typed_limits_and_refuses_free_text() {
        let mandate = Mandate::parse(
            r#"{"seed_keywords":[" SOW Template ","sow template","change order"],"must_have":{"max_kd":15}}"#,
        )
        .unwrap();
        assert_eq!(mandate.seed_keywords, ["sow template", "change order"]);
        assert_eq!(mandate.must_have.max_kd, 15);
        assert_eq!(mandate.must_have.min_volume, 200);
        assert!(Mandate::parse(r#"{"seed_keywords":["a"],"must_have":"Low KD (< 20)"}"#).is_err());
        assert!(Mandate::parse(r#"{"seed_keywords":["a"],"min_volme":10}"#).is_err());
    }

    #[test]
    fn the_same_mandate_hashes_the_same_in_any_key_order() {
        let one = Mandate::parse(r#"{"seed_keywords":["a"],"audience":"x"}"#).unwrap();
        let two = Mandate::parse(r#"{"audience":"x","seed_keywords":["a"]}"#).unwrap();
        assert_eq!(one.hash(), two.hash());
    }
}
