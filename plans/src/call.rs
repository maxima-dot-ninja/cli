//! `plans call`: one operation, checked here for his decisions, then sent as one request.

use crate::api::{self, Answer};
use crate::args;
use crate::ids::Ids;
use crate::ops::{self, Effect, Method};
use crate::{Fail, SETUP};
use serde_json::{json, Map, Value};

/// Vaulty sets this on the tool calls of a scheduled job's turn. A job run is never a turn he started,
/// so it never decides for him, whatever it was told.
const JOB_RUN: &str = "VAULTY_JOB_ID";

pub fn job_run() -> bool {
    std::env::var(JOB_RUN).is_ok_and(|id| !id.trim().is_empty())
}

/// What to tell Eliot when the api refuses, by operation and status. `*` is any operation.
const HINTS: &[(&str, u16, &str)] = &[
    ("*", 403, "This is his decision. Send it with confirm only on a turn he started, after he asked for this exact action."),
    ("approve", 409, "The charter changed after it was read, or it is no longer in review. The newer plan is in `api.plan`: show him the new words, and approve only what he approves."),
    ("dismiss", 409, "The charter changed or is not in review any more. Read it again with get."),
    ("edit_charter", 409, "The charter changed after you read it, or it is approved and locked. Read it again with get."),
    ("claim", 409, "Another run holds this step, or it is done or not ready. Do none of the step's work."),
    ("add_wait", 409, "This wait would close a cycle, which the api names. Nothing was saved. Remove the wrong wait instead."),
    ("build", 409, "The plan is not approved, is already built with other steps, or its waits make a cycle. Nothing was saved. Fix what the api names and build again."),
    ("write_charter", 409, "This id was already used for a different charter. Read it with get before writing again."),
    ("add_step", 409, "This id was already used for a different step. Read the plan with get before writing again."),
];

fn hint(op: &str, status: u16) -> Option<String> {
    let exact = HINTS.iter().find(|(name, code, _)| *name == op && *code == status);
    let any = HINTS.iter().find(|(name, code, _)| *name == "*" && *code == status);
    exact.or(any).map(|(_, _, text)| text.to_string())
}

pub fn run(words: &[String], yes: bool) -> Result<Value, Fail> {
    let name = words.first().map(String::as_str).unwrap_or("");
    if name.is_empty() {
        return Err(Fail::new(SETUP, "which operation? `plans tools` lists them"));
    }
    if yes && job_run() {
        return Err(Fail::new(SETUP, "this call is part of a scheduled job's run (VAULTY_JOB_ID is set), and only a turn he started can carry his decision, so --yes is refused"));
    }
    if name == "route" {
        return route(&words[1..], yes);
    }
    let Some(op) = ops::find(name) else {
        return Err(Fail::new(SETUP, format!("no operation called `{name}` — `plans tools` lists them")));
    };
    if op.effect == Effect::Decide && !yes {
        return Err(Fail::new(SETUP, format!("{name} is his decision. Run it with confirm only when he asked for this exact action on a turn he started.")));
    }
    let mut args = args::parse(&words[1..])?;
    let mut ids = Ids::new(&args);
    ids.resolve(op.name, &mut args);
    let (segments, rest) = args::fill(op, &args)?;
    let answer = send(op.method, &segments, rest, yes && op.effect.is_decision(), op.retry)?;
    finish(op.name, answer, ids.named)
}

/// A route this build does not list. Anything but a read needs --yes, because nothing here knows
/// whether it decides for him.
fn route(words: &[String], yes: bool) -> Result<Value, Fail> {
    let mut args = args::parse(words)?;
    let method = args.remove("method").map(args::text).unwrap_or_else(|| "GET".into()).to_uppercase();
    let path = args.remove("path").map(args::text).unwrap_or_default();
    let path = path.strip_prefix("/v1").unwrap_or(&path).to_string();
    let methods =
        [("GET", Method::Get), ("POST", Method::Post), ("PATCH", Method::Patch), ("DELETE", Method::Delete)];
    let Some((_, method)) = methods.iter().find(|(word, _)| *word == method) else {
        return Err(Fail::new(SETUP, format!("method {method} is not one the api uses")));
    };
    let segments: Vec<String> = path.split('/').filter(|part| !part.is_empty()).map(str::to_string).collect();
    if !segments.first().is_some_and(|first| first == "plans" || first == "steps") {
        return Err(Fail::new(SETUP, "route reaches Plans routes only: path starts with /plans or /steps"));
    }
    if *method != Method::Get && !yes {
        return Err(Fail::new(SETUP, "this route is not in the built-in list, so a write through it needs his yes for this exact action"));
    }
    let answer = send(*method, &segments, args, yes, *method == Method::Get)?;
    finish("route", answer, Map::new())
}

fn send(
    method: Method,
    segments: &[String],
    mut rest: Map<String, Value>,
    as_owner: bool,
    retry: bool,
) -> Result<Answer, Fail> {
    let token = api::token()?;
    let mut url = api::url(segments)?;
    let client = api::client(api::WAIT)?;
    let body = args::carries_body(method);
    if as_owner {
        rest.insert("as_owner".into(), Value::Bool(true));
    }
    // A query is only written when there is one, so a bare read keeps a bare url.
    if !body && !rest.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in rest.iter() {
            query.append_pair(key, &args::text(value.clone()));
        }
    }
    let payload = Value::Object(rest);
    let build = || {
        let request = match method {
            Method::Get => client.get(url.clone()),
            Method::Post => client.post(url.clone()),
            Method::Patch => client.patch(url.clone()),
            Method::Delete => client.delete(url.clone()),
        };
        let request = request.bearer_auth(&token);
        match body {
            true => request.json(&payload),
            false => request,
        }
    };
    api::send(build, retry)
}

/// The api's answer as it sent it. When a build named its steps with keys, the ids they became come
/// with it, so the next call can name those steps.
fn finish(op: &str, answer: Answer, named: Map<String, Value>) -> Result<Value, Fail> {
    if !(200..300).contains(&answer.status) {
        return Err(Fail::refused(answer.status, answer.body, hint(op, answer.status)));
    }
    if named.is_empty() {
        return Ok(answer.body);
    }
    Ok(json!({ "ids": named, "result": answer.body }))
}
