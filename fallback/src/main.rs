use std::process::ExitCode;

use serde::{Deserialize, Serialize};

/// What a direct look takes. None of it can build anything: `shell` is one 30-second command.
const CHECKS: [&str; 5] = [
    "shell",
    "ingest_read",
    "ingest_list",
    "ingest_grep",
    "ingest_directory",
];

#[derive(Deserialize)]
struct Input {
    task: String,
    failure: Failure,
    /// The delegate's session, when it ran in one that can be carried on.
    #[serde(default)]
    session: Option<String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Failure {
    Timeout,
    Incomplete,
    Error,
    /// The call stopped waiting, or its answer says it is still going: the run has not failed.
    StillRunning,
}

impl Failure {
    fn describe(self) -> &'static str {
        match self {
            Failure::Timeout => "timed out",
            Failure::Incomplete => "returned incomplete work",
            Failure::Error => "failed with an error",
            Failure::StillRunning => "is still working",
        }
    }
}

#[derive(Serialize)]
struct Output {
    action: &'static str,
    forbidden: Vec<&'static str>,
    allowed: Vec<&'static str>,
    rationale: String,
}

/// A run that is still going is not a failure. On 2026-12-10 a coding run's call stopped waiting
/// while its S-9 build agent worked, Eliot called this, was told to do the build itself with a
/// 30-second shell, and told Uri the session was read-only.
fn wait(task: &str) -> Output {
    Output {
        action: "wait_for_run",
        forbidden: vec!["starting another run of the same task", "doing the task yourself in parallel", "calling the run failed or read-only"],
        allowed: vec!["runner_result", "shell", "ingest_read", "ingest_list", "ingest_grep", "ingest_directory"],
        rationale: format!(
            "The delegated task {} has not failed: its run is still working. Say that it is still going and that vaulty posts its result into this thread when it ends. Use runner_result to read where it has got to. Starting a second run or doing the same work beside it would make two writers in one checkout.",
            quoted(task)
        ),
    }
}

/// Code work cannot be done with a 30-second shell, so the run that has the work in hand finishes
/// it. A fresh agent would start over, which is the loop this rule exists to stop.
fn carry_on(task: &str, failure: Failure, session: &str) -> Output {
    Output {
        action: "continue_same_session",
        forbidden: vec!["a new coding, research or sub_agent run for the same task", "telling him the work is read-only"],
        allowed: [vec!["coding with this session", "design with this session"], CHECKS.to_vec()].concat(),
        rationale: format!(
            "The delegated task {} {}. Carry on the same session ({session}) once with `coding` (or `design`) and `session: {session}`, naming exactly what is left and what the earlier answer got wrong. Use the shell and ingest tools only to check its result. If that run also stops short, report what is done and where it stopped.",
            quoted(task),
            failure.describe()
        ),
    }
}

/// No session to carry on: look directly, then land a bounded batch with the tools there are.
fn direct(task: &str, failure: Failure) -> Output {
    Output {
        action: "direct_execution",
        forbidden: vec!["re-delegation", "coding", "research", "sub_agent"],
        allowed: CHECKS.to_vec(),
        rationale: format!(
            "The delegated task {} {}, and it ran in no session that can be carried on. Do what the shell and ingest tools can do directly. If the rest needs code changes, say exactly what is left and that the shell cannot build it; never call the work or the project read-only.",
            quoted(task),
            failure.describe()
        ),
    }
}

fn run() -> Result<String, String> {
    let arg = std::env::args()
        .nth(1)
        .ok_or_else(|| "expected one positional argument: a compact JSON object with fields `task` and `failure`".to_string())?;

    let input: Input = serde_json::from_str(&arg).map_err(|e| format!("invalid input JSON: {e}"))?;
    let session = input.session.as_deref().map(str::trim).filter(|id| !id.is_empty() && *id != "new");

    let output = match (input.failure, session) {
        (Failure::StillRunning, _) => wait(&input.task),
        (failure, Some(session)) => carry_on(&input.task, failure, session),
        (failure, None) => direct(&input.task, failure),
    };

    serde_json::to_string(&output).map_err(|e| format!("failed to encode output: {e}"))
}

fn quoted(task: &str) -> String {
    format!("\"{}\"", task.replace('"', "'"))
}

fn main() -> ExitCode {
    match run() {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("fallback: {msg}");
            ExitCode::FAILURE
        }
    }
}
