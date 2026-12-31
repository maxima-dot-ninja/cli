//! The api, as plans sees it: where it is, the token it is called with, and one request. Every call
//! goes through `send`, so the token, the timeout, the one retry and the way a refusal reads live here.

use crate::{Fail, FAILED, SETUP, TIMEOUT};
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::Url;
use serde_json::{json, Value};
use std::time::Duration;

const TOOL: &str = "plans";
const TOKEN: &str = "NINJA_API_TOKEN";
/// The daemon's own address for the api, which already ends in `/v1`.
const URL_KEY: &str = "NINJA_API_URL";
const DEFAULT_URL: &str = "https://api.maxima.ninja/v1";

/// A build saves a whole plan in one transaction, so it gets longer than a read.
pub const WAIT: Duration = Duration::from_secs(30);

pub fn base() -> String {
    vaultykeys::get_for(TOOL, URL_KEY).unwrap_or_else(|| DEFAULT_URL.to_string())
}

pub fn token() -> Result<String, Fail> {
    vaultykeys::get_for(TOOL, TOKEN).ok_or_else(|| {
        let file = vaultykeys::secrets_dir().join(format!("{}.env", vaultykeys::SHARED));
        Fail::new(SETUP, format!("missing {TOKEN} — it goes in {}", file.display()))
    })
}

/// `<api>/<segments…>`, each segment encoded on its own, so a Message-ID with a slash stays one segment.
pub fn url(segments: &[String]) -> Result<Url, Fail> {
    let base = base();
    let mut url = Url::parse(&base)
        .map_err(|e| Fail::new(SETUP, format!("the api url {base:?} does not parse: {e}")))?;
    url.path_segments_mut()
        .map_err(|_| Fail::new(SETUP, format!("the api url {base:?} cannot take a path")))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

pub fn client(wait: Duration) -> Result<Client, Fail> {
    Client::builder().timeout(wait).build().map_err(|e| Fail::new(FAILED, format!("no http client: {e}")))
}

/// What the api answered: its status and its JSON, or its text when it sent no JSON.
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

/// One request, sent again once when it got no answer at all and `retry` says that is safe.
pub fn send(build: impl Fn() -> RequestBuilder, retry: bool) -> Result<Answer, Fail> {
    let first = build().send();
    let response = match (first, retry) {
        (Ok(response), _) => response,
        (Err(error), true) if error.is_connect() || error.is_timeout() => {
            std::thread::sleep(Duration::from_secs(2));
            build().send().map_err(unreached)?
        }
        (Err(error), _) => return Err(unreached(error)),
    };
    let status = response.status().as_u16();
    let text = response.text().map_err(unreached)?;
    let body = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "message": text.trim() }));
    Ok(Answer { status, body })
}

/// No answer: out of time, or never connected. A write that timed out may still have happened, which
/// is why only a write the api answers as a replay is ever sent twice.
fn unreached(error: reqwest::Error) -> Fail {
    if error.is_timeout() {
        return Fail::new(
            TIMEOUT,
            "the api did not answer in time; a write may still have happened, so read before you write again",
        );
    }
    Fail::new(FAILED, format!("the api could not be reached: {error}"))
}
