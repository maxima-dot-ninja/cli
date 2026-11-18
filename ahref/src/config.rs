use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// An API v3 key from Account settings → API keys. Only a workspace owner or admin can make one.
    #[serde(default)]
    pub api_key: String,
    /// The workspace the key belongs to. Ahrefs ties every key to one workspace, so this is a label.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workspace: String,
}

/// Always `~/.config/ahref/config.toml` (or `$XDG_CONFIG_HOME/ahref/`), like every other tool on
/// this machine.
pub fn config_dir() -> Result<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg).join("ahref"));
        }
    }
    let home = dirs::home_dir().context("Could not find your home directory")?;
    Ok(home.join(".config").join("ahref"))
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

    // Environment wins, so a key exported in the shell, or the one vaulty hands a persona, overrides the file.
    if let Some(key) = vaultykeys::get_for("ahref", "AHREFS_API_KEY") {
        if !key.is_empty() {
            config.api_key = key;
        }
    }
    if let Some(workspace) = vaultykeys::get_for("ahref", "AHREFS_WORKSPACE") {
        if !workspace.is_empty() {
            config.workspace = workspace;
        }
    }
    config.api_key = config.api_key.trim().to_string();
    config.workspace = config.workspace.trim().to_string();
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

/// The file holds an API key, so keep it owner-only.
#[cfg(unix)]
fn restrict_permissions(path: &PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &PathBuf) {}

pub fn missing_help() -> String {
    let path = config_path().map(|p| p.display().to_string()).unwrap_or_default();
    format!(
        "Ahrefs is not configured.\n\n\
         Make a key in Ahrefs → Account settings → API keys. Only a workspace owner or admin can.\n\n\
         Then store it:\n  \
         vaulty secrets set ahref AHREFS_API_KEY <value>\n\n\
         AHREFS_WORKSPACE is optional. It names the workspace the key belongs to, as a label.\n\n\
         Or run `ahref setup`, which checks the key against the API and writes {path}"
    )
}
