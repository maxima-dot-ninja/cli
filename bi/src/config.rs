use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// The three keys a run needs, and the six weights the report scores with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Ahrefs API v3. The `ahref` CLI's key works here too, so one key serves both tools.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ahrefs_api_key: String,
    /// Exa, for the Reddit complaints and the competitor search.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exa_api_key: String,
    /// Claude Haiku rates how strong each complaint is, against a fixed rubric.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub anthropic_api_key: String,
    pub weight_volume: f64,
    pub weight_kd: f64,
    pub weight_cpc: f64,
    pub weight_trend: f64,
    pub weight_serp_quality: f64,
    pub weight_pain: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ahrefs_api_key: String::new(),
            exa_api_key: String::new(),
            anthropic_api_key: String::new(),
            weight_volume: 0.3,
            weight_kd: 0.2,
            weight_cpc: 0.15,
            weight_trend: 0.15,
            weight_serp_quality: 0.1,
            weight_pain: 0.1,
        }
    }
}

/// Each key by the name vaulty files it under, so `vaulty secrets set bi <NAME> <value>` and the
/// Settings panel both reach it.
type KeyField = fn(&mut Config) -> &mut String;
type WeightField = fn(&mut Config) -> &mut f64;

const KEYS: [(&str, KeyField); 3] = [
    ("AHREFS_API_KEY", |config| &mut config.ahrefs_api_key),
    ("EXA_API_KEY", |config| &mut config.exa_api_key),
    ("ANTHROPIC_API_KEY", |config| &mut config.anthropic_api_key),
];

/// The weights can live in the vault as well, so they are managed in Settings beside the keys.
const WEIGHTS: [(&str, WeightField); 6] = [
    ("BI_WEIGHT_VOLUME", |config| &mut config.weight_volume),
    ("BI_WEIGHT_KD", |config| &mut config.weight_kd),
    ("BI_WEIGHT_CPC", |config| &mut config.weight_cpc),
    ("BI_WEIGHT_TREND", |config| &mut config.weight_trend),
    ("BI_WEIGHT_SERP_QUALITY", |config| &mut config.weight_serp_quality),
    ("BI_WEIGHT_PAIN", |config| &mut config.weight_pain),
];

/// Always `~/.config/bi/config.toml` (or `$XDG_CONFIG_HOME/bi/`), like every other tool on this
/// machine.
pub fn config_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("bi"));
        }
    }
    let home = dirs::home_dir().context("Could not find your home directory")?;
    Ok(home.join(".config").join("bi"))
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn load() -> Result<Config> {
    let path = config_path()?;
    let mut config: Config = match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("Failed to parse {}", path.display()))?,
        Err(_) => Config::default(),
    };

    // Environment wins, then ~/.vaulty/.secrets/bi.env, then the shared and other skill files.
    for (name, field) in KEYS {
        if let Some(key) = vaultykeys::get_for("bi", name) {
            if !key.trim().is_empty() {
                *field(&mut config) = key;
            }
        }
        let key = field(&mut config);
        *key = key.trim().to_string();
    }
    for (name, field) in WEIGHTS {
        let Some(text) = vaultykeys::get_for("bi", name) else { continue };
        let Ok(weight) = text.trim().parse::<f64>() else {
            bail!("{name} is `{text}`, which is not a number. Set it to a weight such as 0.2");
        };
        *field(&mut config) = weight;
    }
    Ok(config)
}

pub fn save(config: &Config) -> Result<()> {
    let path = config_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, toml::to_string_pretty(config)?)
        .with_context(|| format!("Failed to write {}", path.display()))?;
    restrict_permissions(&path);
    Ok(())
}

/// The file can hold API keys, so keep it owner-only.
#[cfg(unix)]
fn restrict_permissions(path: &PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &PathBuf) {}

/// The names of the keys that are not set. A run checks this before it spends anything.
pub fn missing(config: &Config) -> Vec<&'static str> {
    let mut config = config.clone();
    KEYS.iter().filter(|(_, field)| field(&mut config).is_empty()).map(|(name, _)| *name).collect()
}

pub fn missing_help(missing: &[&str]) -> String {
    let path = config_path().map(|p| p.display().to_string()).unwrap_or_default();
    let lines: Vec<String> =
        missing.iter().map(|name| format!("  vaulty secrets set bi {name} <value>")).collect();
    format!(
        "bi is missing {}.\n\n\
         Store each one in the vault, where Settings shows it:\n{}\n\n\
         AHREFS_API_KEY is the same key the `ahref` CLI uses, and ahref.env is read when bi.env has none.\n\
         EXA_API_KEY comes from dashboard.exa.ai → API keys.\n\
         ANTHROPIC_API_KEY is usually in vaulty.env already, and bi reads it from there.\n\n\
         The keys can also go in {path}",
        missing.join(", "),
        lines.join("\n")
    )
}
