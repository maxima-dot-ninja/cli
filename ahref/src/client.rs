use crate::config::Config;
use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client as Http, Response};
use reqwest::Method;
use serde_json::Value;
use std::time::Duration;

const API: &str = "https://api.ahrefs.com/v3";
const USER_AGENT: &str = concat!("ahref/", env!("CARGO_PKG_VERSION"));

pub struct Client {
    http: Http,
    api_key: String,
}

impl Client {
    pub fn new(config: &Config) -> Result<Self> {
        if config.api_key.is_empty() {
            bail!(crate::config::missing_help());
        }
        // A big report can take Ahrefs a while to build, so the timeout is generous.
        let http = Http::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(120)).build()?;
        Ok(Self { http, api_key: config.api_key.clone() })
    }

    /// Every v3 path is one tool and one endpoint, such as `site-explorer/all-backlinks`.
    fn path(tool: &str, endpoint: &str) -> String {
        format!("{}/{}", tool.trim_matches('/'), endpoint.trim_matches('/'))
    }

    pub fn get(&self, tool: &str, endpoint: &str, query: &[(&str, String)]) -> Result<Value> {
        let path = Self::path(tool, endpoint);
        let response = self
            .http
            .get(format!("{API}/{path}"))
            .bearer_auth(&self.api_key)
            .query(query)
            .send()
            .with_context(|| format!("GET {path} failed"))?;
        Self::read(response, &path)
    }

    pub fn post(&self, tool: &str, endpoint: &str, body: &Value) -> Result<Value> {
        self.send(Method::POST, tool, endpoint, Some(body))
    }

    pub fn send(&self, method: Method, tool: &str, endpoint: &str, body: Option<&Value>) -> Result<Value> {
        let path = Self::path(tool, endpoint);
        let mut request =
            self.http.request(method.clone(), format!("{API}/{path}")).bearer_auth(&self.api_key);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().with_context(|| format!("{method} {path} failed"))?;
        Self::read(response, &path)
    }

    fn read(response: Response, path: &str) -> Result<Value> {
        let status = response.status();
        let text = response.text().unwrap_or_default();
        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_str(&text)
                .with_context(|| format!("{path} returned something that is not JSON"));
        }
        let message = reason(&text);
        match status.as_u16() {
            401 => bail!("Unauthorized — the API key is missing or wrong. Ahrefs said: {message}"),
            403 => bail!(
                "Forbidden on {path} — {message}\nThe plan may not include this endpoint, or the key has used up its units"
            ),
            404 => bail!("Not found: {path} — {message}"),
            429 => bail!("Rate limit — Ahrefs allows 60 requests per minute by default"),
            code => bail!("Ahrefs answered {code} on {path}: {message}"),
        }
    }
}

/// The spec says a failure comes as `{"error": "..."}`. On the wire an auth failure comes as
/// `["Error","Unauthorized"]` and an unknown path as plain text, so all three read as one line.
fn reason(text: &str) -> String {
    let raw = || text.chars().take(300).collect();
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(body)) => body
            .get("error")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .map_or_else(raw, str::to_string),
        Ok(Value::Array(parts)) => parts
            .iter()
            .filter_map(Value::as_str)
            .filter(|part| *part != "Error")
            .collect::<Vec<_>>()
            .join(": "),
        _ => raw(),
    }
}

#[cfg(test)]
mod tests {
    use super::reason;

    #[test]
    fn every_error_shape_reads_as_one_line() {
        assert_eq!(reason(r#"["Error","Unauthorized"]"#), "Unauthorized");
        assert_eq!(reason(r#"{"error":"Invalid date"}"#), "Invalid date");
        assert_eq!(reason("Not found"), "Not found");
    }
}
