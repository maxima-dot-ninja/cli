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

/// What to tell Eliot when the api refuses, by operation, status and the api's `code`. `*` is any
/// operation or any code. The closest row wins: the same code first, then the same operation.
const HINTS: &[(&str, u16, &str, &str)] = &[
    ("*", 403, "*", "This is his decision. Send it with confirm only on a turn he started, after he asked for this exact action."),
    ("release", 403, "*", "This action's last lease ran out with no done or release, so it may have happened, and releasing it says it did not. Find out first: search his mail for the confirmation, or check the booking. If it happened, mark it done. Release it with confirm only on a turn he started, after he said it did not happen."),
    ("release", 409, "*", "The step is done, or another run claimed it since it was read. Either way, leave it alone."),
    ("release", 409, "claim_token", "This lease is still live, and release needs exactly the claim_token your claim answered. On an action step nobody can release without it, not even his own sign-in, and reading the step never shows it. Send the claim_token from your claim's answer. If you no longer have it, or it was null, the claim ends only with done or when its lease runs out."),
    ("approve", 409, "*", "The charter changed after it was read, or it is no longer in review. The newer plan is in `api.plan`: show him the new words, and approve only what he approves."),
    ("dismiss", 409, "*", "The charter changed or is not in review any more. Read it again with get."),
    ("edit_charter", 409, "*", "The charter changed after you read it, or it is approved and locked. Read it again with get."),
    ("claim", 409, "*", "Another run holds this step, or it is done or not ready. Do none of the step's work."),
    ("claim", 409, "uncertain", "This action's last lease ran out with no done or release, so it may already have happened. Do none of it again. Find out: search his mail for the confirmation, or check the booking. If it happened, mark it done. If you can see it did not, or you cannot tell, ask him once."),
    ("claim", 409, "needs_approval", "His approval for this action is not done yet, or its delay has not passed. Do none of the step's work. A later run claims it once he approves."),
    ("claim", 409, "needs_action", "This step has no action, so it may not act outside. Give it one with edit_step, then add one approval step of his and link it with add_wait, delay_minutes 5. If the step only reads or changes his own data, claim it without external."),
    ("*", 409, "approval_missing", "Every step with an action waits on exactly one step of his, its approval, which names that exact action. Add that step and link it with delay_minutes 5. Nothing was claimed or saved."),
    ("*", 409, "approval_several", "This action waits on more than one step of his, and only one of them can be its approval. Keep one. On a built plan, removing a wait on his step is his decision, so ask him."),
    ("*", 409, "approval_shared", "This approval already approves another action. One approval covers exactly one action, so give this action an approval step of its own."),
    ("*", 409, "approval_done", "That step of his is already done, so it cannot approve a new action. An approval counts only when it was still open when its action was linked, so give the action a new approval step of his."),
    ("*", 409, "approval_exists", "This action already has its approval, and an action takes only one. Leave the wait you have."),
    ("*", 409, "action_locked", "This action step is claimed or done, so its action, title, notes, choices and owner cannot change now. A change would void his approval while the work is under way."),
    ("done", 409, "action_locked", "This action step is under your claim, so the api cannot write the pick into its notes. Mark it done again without choice, and say which choice you took."),
    ("*", 409, "started", "Eliot started the action this approval covers, and the claim is still live, so undo cannot stop it now. Wait for that claim to end, then see what happened."),
    ("*", 409, "cycle", "This wait would close a cycle, which the api names. Nothing was saved. Remove the wrong wait instead."),
    ("build", 409, "approval", "The database found an action step without exactly one open approval of his that approves nothing else. Nothing was saved. Run the dry run again, fix each problem it names, and build again."),
    ("build", 409, "*", "The plan is not approved, or it is already built with other steps. Nothing was saved. Read it again with get before you build."),
    ("write_charter", 409, "*", "This id was already used for a different charter. Read it with get before writing again."),
    ("add_step", 409, "*", "This id was already used for a different step. Read the plan with get before writing again."),
];

fn hint(op: &str, status: u16, code: &str) -> Option<String> {
    let closeness = |(name, at, said, _): &(&str, u16, &str, &str)| {
        let fits = *at == status && (*name == op || *name == "*") && (*said == code || *said == "*");
        fits.then_some(2 * u8::from(*said == code) + u8::from(*name == op))
    };
    let closest =
        HINTS.iter().filter_map(|row| closeness(row).map(|rank| (rank, row))).max_by_key(|(rank, _)| *rank);
    closest.map(|(_, (_, _, _, text))| text.to_string())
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
/// with it, so the next call can name those steps. A claim leads with its token.
fn finish(op: &str, answer: Answer, named: Map<String, Value>) -> Result<Value, Fail> {
    if !(200..300).contains(&answer.status) {
        let code = answer.body["code"].as_str().unwrap_or("").to_string();
        return Err(Fail::refused(answer.status, answer.body, hint(op, answer.status, &code)));
    }
    if op == "claim" {
        return Ok(claimed(answer.body));
    }
    if named.is_empty() {
        return Ok(answer.body);
    }
    Ok(json!({ "ids": named, "result": answer.body }))
}

/// The claim's token is an opaque string that only this answer ever carries, and this program keeps
/// nothing between calls. So the token goes first, with the exact arguments release takes while the
/// lease lives. A null token means the api signs none, and the claim then ends only with done or when
/// its lease runs out, so there are no release arguments to give.
fn claimed(body: Value) -> Value {
    let Some(token) = body.get("claim_token").cloned() else { return body };
    let release = (!token.is_null()).then(|| json!({ "id": body["step"]["id"], "claim_token": token }));
    json!({ "claim_token": token, "release_args": release, "result": body })
}
