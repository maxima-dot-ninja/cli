//! The paid APIs, each behind the cache, and a plain fetcher for checking pages.
//!
//! bi only ever reads, so every successful answer is cached by its exact request. A cache hit
//! never touches the network, never waits for the rate limiter, and costs nothing.

use crate::cache;
use crate::config::{missing_help, Config};
use anyhow::{bail, Context, Result};
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use reqwest::Method;
use serde_json::{json, Value};
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const AHREFS: &str = "https://api.ahrefs.com/v3";
const EXA: &str = "https://api.exa.ai";
const ANTHROPIC: &str = "https://api.anthropic.com/v1/messages";
const USER_AGENT: &str = concat!("bi/", env!("CARGO_PKG_VERSION"));

/// The model that rates complaints. The rubric is fixed and the answer is cached, so the same
/// quotes get the same ratings on every run.
pub const HAIKU: &str = "claude-haiku-4-5";

/// Spaces real calls out so a parallel phase stays under an API's rate limit.
struct Pace {
    gap: Duration,
    next: Mutex<Instant>,
}

impl Pace {
    fn new(gap_ms: u64) -> Self {
        Self { gap: Duration::from_millis(gap_ms), next: Mutex::new(Instant::now()) }
    }

    fn wait(&self) {
        let wait = {
            let mut next = self.next.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let now = Instant::now();
            let start = (*next).max(now);
            *next = start + self.gap;
            start - now
        };
        std::thread::sleep(wait);
    }
}

/// A 429 is waited out and retried twice, so one busy minute does not end a long run.
fn send_paced(build: impl Fn() -> RequestBuilder, pace: &Pace) -> reqwest::Result<Response> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        pace.wait();
        let response = build().send()?;
        if response.status().as_u16() != 429 || attempt == 3 {
            return Ok(response);
        }
        std::thread::sleep(Duration::from_secs(15 * attempt));
    }
}

pub struct AhrefsClient {
    http: Http,
    api_key: String,
    pace: Pace,
}

impl AhrefsClient {
    pub fn new(config: &Config) -> Result<Self> {
        if config.ahrefs_api_key.is_empty() {
            bail!(missing_help(&["AHREFS_API_KEY"]));
        }
        // A big report can take Ahrefs a while to build, so the timeout is generous.
        let http = Http::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(120)).build()?;
        // Ahrefs allows 60 requests a minute by default.
        Ok(Self { http, api_key: config.ahrefs_api_key.clone(), pace: Pace::new(1_050) })
    }

    /// Every v3 path is one tool and one endpoint, such as `site-explorer/all-backlinks`.
    fn path(tool: &str, endpoint: &str) -> String {
        format!("{}/{}", tool.trim_matches('/'), endpoint.trim_matches('/'))
    }

    pub fn get(&self, tool: &str, endpoint: &str, query: &[(&str, String)]) -> Result<Value> {
        let path = Self::path(tool, endpoint);
        let url = format!("{AHREFS}/{path}");
        cache::through(&cache::key("GET", &url, query, None), || {
            let response =
                send_paced(|| self.http.get(&url).bearer_auth(&self.api_key).query(query), &self.pace)
                    .with_context(|| format!("GET {path} failed"))?;
            read_ahrefs(response, &path)
        })
    }

    pub fn post(&self, tool: &str, endpoint: &str, body: &Value) -> Result<Value> {
        self.send(Method::POST, tool, endpoint, Some(body))
    }

    pub fn send(&self, method: Method, tool: &str, endpoint: &str, body: Option<&Value>) -> Result<Value> {
        let path = Self::path(tool, endpoint);
        let url = format!("{AHREFS}/{path}");
        cache::through(&cache::key(method.as_str(), &url, &[], body), || {
            let build = || {
                let request = self.http.request(method.clone(), &url).bearer_auth(&self.api_key);
                match body {
                    Some(body) => request.json(body),
                    None => request,
                }
            };
            let response =
                send_paced(build, &self.pace).with_context(|| format!("{method} {path} failed"))?;
            read_ahrefs(response, &path)
        })
    }
}

fn read_ahrefs(response: Response, path: &str) -> Result<Value> {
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
        403 => Err(Denied(format!(
            "Forbidden on {path} — {message}\nThe plan may not include this endpoint, or the key has used up its units"
        ))
        .into()),
        404 => bail!("Not found: {path} — {message}"),
        429 => bail!("Rate limit — Ahrefs allows 60 requests per minute by default"),
        code => bail!("Ahrefs answered {code} on {path}: {message}"),
    }
}

/// Ahrefs answered 403: the plan lacks the tool, or the key has used up its units. A phase can
/// tell this apart from other failures and take another way to the same numbers.
#[derive(Debug)]
pub struct Denied(pub String);

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Denied {}

pub struct ExaClient {
    http: Http,
    api_key: String,
    pace: Pace,
}

impl ExaClient {
    pub fn new(config: &Config) -> Result<Self> {
        if config.exa_api_key.is_empty() {
            bail!(missing_help(&["EXA_API_KEY"]));
        }
        let http = Http::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(90)).build()?;
        // Exa allows about 5 searches a second.
        Ok(Self { http, api_key: config.exa_api_key.clone(), pace: Pace::new(250) })
    }

    /// Search by meaning. `include_domains` empty means the whole web.
    pub fn search(&self, query: &str, num_results: u32, include_domains: &[&str]) -> Result<Value> {
        let mut body = json!({ "query": query, "numResults": num_results });
        if !include_domains.is_empty() {
            body["includeDomains"] = json!(include_domains);
        }
        self.post("search", &body)
    }

    /// The passages of each page that best match `highlight_query`, word for word from the page.
    pub fn contents(&self, urls: &[String], highlight_query: &str) -> Result<Value> {
        let body = json!({
            "urls": urls,
            "highlights": { "query": highlight_query, "maxCharacters": 1200 },
        });
        self.post("contents", &body)
    }

    fn post(&self, endpoint: &str, body: &Value) -> Result<Value> {
        let url = format!("{EXA}/{endpoint}");
        cache::through(&cache::key("POST", &url, &[], Some(body)), || {
            let build = || {
                self.http.post(&url).bearer_auth(&self.api_key).header("x-api-key", &self.api_key).json(body)
            };
            let response =
                send_paced(build, &self.pace).with_context(|| format!("POST /{endpoint} failed"))?;
            read_exa(response, endpoint)
        })
    }
}

fn read_exa(response: Response, endpoint: &str) -> Result<Value> {
    let status = response.status();
    let text = response.text().unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str(&text)
            .with_context(|| format!("/{endpoint} returned something that is not JSON"));
    }
    let message = reason(&text);
    match status.as_u16() {
        401 => bail!("Unauthorized — EXA_API_KEY is missing or wrong. Exa said: {message}"),
        402 => bail!("Exa is out of credits or over its spending budget — {message}"),
        403 => bail!("Forbidden on /{endpoint} — {message}"),
        429 => bail!("Rate limit on /{endpoint} — Exa allows about 5 searches a second"),
        code => bail!("Exa answered {code} on /{endpoint}: {message}"),
    }
}

pub struct Haiku {
    http: Http,
    api_key: String,
    pace: Pace,
}

impl Haiku {
    pub fn new(config: &Config) -> Result<Self> {
        if config.anthropic_api_key.is_empty() {
            bail!(missing_help(&["ANTHROPIC_API_KEY"]));
        }
        let http = Http::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(120)).build()?;
        Ok(Self { http, api_key: config.anthropic_api_key.clone(), pace: Pace::new(200) })
    }

    /// One forced call to `tool`, and its input as the answer. Only a finished call is cached: a
    /// call cut off at max_tokens fails, so the next run asks again.
    pub fn judge(&self, system: &str, prompt: &str, tool: Value) -> Result<Value> {
        let name = tool["name"].as_str().context("a tool needs a name")?.to_string();
        let body = json!({
            "model": HAIKU,
            "max_tokens": 8192,
            "temperature": 0,
            "system": system,
            "tools": [tool],
            "tool_choice": { "type": "tool", "name": name },
            "messages": [{ "role": "user", "content": prompt }],
        });
        cache::through(&cache::key("POST", ANTHROPIC, &[], Some(&body)), || {
            let build = || {
                self.http
                    .post(ANTHROPIC)
                    .header("x-api-key", &self.api_key)
                    .header("anthropic-version", "2023-06-01")
                    .json(&body)
            };
            let response = send_paced(build, &self.pace).context("POST /v1/messages failed")?;
            let status = response.status();
            let text = response.text().unwrap_or_default();
            if !status.is_success() {
                bail!("Anthropic answered {status}: {}", reason(&text));
            }
            let message: Value =
                serde_json::from_str(&text).context("Anthropic returned something that is not JSON")?;
            let stop = message["stop_reason"].as_str().unwrap_or_default();
            if stop != "tool_use" {
                bail!("Haiku stopped with `{stop}` before it finished {name}");
            }
            message["content"]
                .as_array()
                .and_then(|blocks| blocks.iter().find(|block| block["type"] == "tool_use"))
                .map(|block| block["input"].clone())
                .with_context(|| format!("Haiku did not call {name}"))
        })
    }
}

/// What one plain fetch of a page found. Free, so never cached: a link that died since the last
/// run should read as dead now.
#[derive(Debug, Default)]
pub struct Page {
    pub status: Option<u16>,
    pub final_url: String,
    pub content_type: String,
    pub body: String,
    pub error: Option<String>,
}

pub struct Pages {
    http: Http,
}

impl Pages {
    pub fn new() -> Result<Self> {
        // Many sites turn away a client that does not look like a browser, which would read as a
        // dead link. The `bi/` suffix still says who is asking.
        let agent = concat!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) ",
            "Chrome/130.0 Safari/537.36 bi/",
            env!("CARGO_PKG_VERSION")
        );
        let http = Http::builder().user_agent(agent).timeout(Duration::from_secs(12)).build()?;
        Ok(Self { http })
    }

    pub fn head(&self, url: &str) -> Page {
        self.fetch(Method::HEAD, url, 0)
    }

    /// At most `max_bytes` of the body, so a huge page costs no more than a small one.
    pub fn get(&self, url: &str, max_bytes: u64) -> Page {
        self.fetch(Method::GET, url, max_bytes)
    }

    fn fetch(&self, method: Method, url: &str, max_bytes: u64) -> Page {
        let response = match self.http.request(method, url).send() {
            Ok(response) => response,
            Err(error) => return Page { error: Some(short_error(&error)), ..Page::default() },
        };
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_lowercase();
        let mut page = Page {
            status: Some(response.status().as_u16()),
            final_url: response.url().to_string(),
            content_type,
            ..Page::default()
        };
        if max_bytes > 0 {
            let mut bytes = Vec::new();
            let _ = response.take(max_bytes).read_to_end(&mut bytes);
            page.body = String::from_utf8_lossy(&bytes).into_owned();
        }
        page
    }
}

fn short_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return "timed out".to_string();
    }
    if error.is_connect() {
        return "could not connect".to_string();
    }
    if error.is_redirect() {
        return "too many redirects".to_string();
    }
    error.to_string().chars().take(160).collect()
}

/// Ahrefs sends a failure as `{"error": "..."}`, as `["Error","Unauthorized"]`, or as plain text,
/// and Exa and Anthropic send `{"error": ...}`, so all of them read as one line.
fn reason(text: &str) -> String {
    let raw = || text.chars().take(300).collect();
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(body)) => body
            .get("error")
            .and_then(|error| error.as_str().or_else(|| error.get("message").and_then(Value::as_str)))
            .or_else(|| body.get("message").and_then(Value::as_str))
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
        assert_eq!(reason(r#"{"type":"error","error":{"message":"bad model"}}"#), "bad model");
        assert_eq!(reason("Not found"), "Not found");
    }

    #[test]
    fn a_refused_plan_is_told_apart_after_the_cache() {
        let refused = crate::cache::through("a-key-that-is-never-written", || {
            Err(super::Denied("Forbidden on batch-analysis/batch-analysis".into()).into())
        });
        assert!(refused.unwrap_err().downcast_ref::<super::Denied>().is_some());
    }
}
