//! Every Plans operation on the maxima.ninja api, one HTTP call per command. Eliot reaches it through
//! the `plans` learned skill, and it works the same in a terminal. It keeps no state and decides
//! nothing on its own: the api checks every rule. Success is the api's JSON on stdout. Failure is one
//! `{"ok":false,…}` object on stderr, with the api's own answer in it and an exit code for its kind.

mod api;
mod args;
mod call;
mod catalogue;
mod ids;
mod ops;

use serde_json::{json, Value};

const USAGE: &str = "\
plans — every Plans operation on the maxima.ninja api

  plans tools                          every operation, its arguments and its effect
  plans call OP [key=value …|JSON] [--yes]
                                       run one operation and print the api's answer
  plans call route method=M path=/plans/… [key=value …] [--yes]
                                       a Plans route this build does not list yet
  plans doctor                         which api it calls, and whether the token is set

Only he decides. approve, dismiss and return, done, undo and giving away on one of his own steps,
and release on an action whose last lease ran out unsettled, need --yes, which sends as_owner. Pass
it only when he asked for that exact action on a turn he started. A Vaulty job run never sends it.

A claim answers with claim_token first. release needs exactly that value while the lease lives, and
reading the step never shows it again. A null claim_token means the claim ends only with done or
when its lease runs out.

Exit codes:
  1  the api refused, answered something unreadable, or could not be reached
  2  nothing was sent: the command line is wrong, the token is missing, or the decision is his
  3  the api did not answer in time; a write may still have happened

Configuration:
  NINJA_API_URL    the api, ending in /v1; else https://api.maxima.ninja/v1
  NINJA_API_TOKEN  the machine token, in ~/.vaulty/.secrets/vaulty.env
";

pub const FAILED: i32 = 1;
pub const SETUP: i32 = 2;
pub const TIMEOUT: i32 = 3;

pub struct Fail {
    code: i32,
    pub error: String,
    refusal: Option<Box<Refusal>>,
}

/// What the api said when it refused: its status, its whole answer, and what Eliot should do next.
struct Refusal {
    status: u16,
    api: Value,
    hint: Option<String>,
}

impl Fail {
    pub fn new(code: i32, error: impl Into<String>) -> Self {
        Fail { code, error: error.into(), refusal: None }
    }

    pub fn refused(status: u16, api: Value, hint: Option<String>) -> Self {
        let said = api["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("the api answered {status}"));
        Fail { code: FAILED, error: said, refusal: Some(Box::new(Refusal { status, api, hint })) }
    }

    fn exit(self) -> ! {
        let mut out = json!({ "ok": false, "error": self.error });
        if let Some(refusal) = self.refusal {
            out["status"] = json!(refusal.status);
            out["api"] = refusal.api;
            out["hint"] = json!(refusal.hint);
        }
        eprintln!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        std::process::exit(self.code)
    }
}

fn doctor() -> Result<Value, Fail> {
    let token = api::token().map(|_| "present").unwrap_or("missing");
    Ok(json!({ "ok": true, "api_url": api::base(), "token": token, "job_run": call::job_run() }))
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let yes = argv.iter().any(|word| word == "--yes");
    let words: Vec<String> = argv.iter().filter(|word| *word != "--yes").cloned().collect();
    let command = words.first().map(String::as_str).unwrap_or("");
    let ran = match command {
        "tools" => Ok(catalogue::list()),
        "call" => call::run(&words[1..], yes),
        "doctor" => doctor(),
        "--version" | "-V" | "version" => {
            println!("plans {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {
            print!("{USAGE}");
            return;
        }
    };
    match ran {
        Ok(value) => println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default()),
        Err(fail) => fail.exit(),
    }
}
