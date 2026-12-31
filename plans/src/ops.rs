//! The 22 Plans operations, as data. Every one is the same HTTP call to a different route, so adding an
//! operation is a row here, not a new branch anywhere else. Paths are relative to the api's base,
//! which already ends in `/v1`.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl Method {
    pub fn word(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

/// What an operation does to his plans. Only he decides: a `Decide` call is refused here without
/// `--yes`. A `DecideIfYours` call is his decision only when the step is his, and a `DecideIfUncertain`
/// call only when the step is an action whose last lease ran out unsettled. The api checks both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    Read,
    Change,
    Decide,
    DecideIfYours,
    DecideIfUncertain,
}

impl Effect {
    pub fn word(self) -> &'static str {
        match self {
            Effect::Read => "read",
            Effect::Change => "change",
            Effect::Decide => "decide",
            Effect::DecideIfYours => "decide if yours",
            Effect::DecideIfUncertain => "decide when uncertain",
        }
    }

    pub fn is_decision(self) -> bool {
        matches!(self, Effect::Decide | Effect::DecideIfYours | Effect::DecideIfUncertain)
    }
}

pub struct Op {
    pub name: &'static str,
    pub group: &'static str,
    pub method: Method,
    /// `{name}` fills from an argument of the same name, as one encoded path segment.
    pub path: &'static str,
    pub effect: Effect,
    /// Safe to send a second time after the first got no answer: a read, or a write the api answers
    /// as a replay. A claim is never retried, because a lost answer may still hold the lease.
    pub retry: bool,
    pub args: &'static str,
    pub does: &'static str,
}

/// One row of the table. Eight fields, because a row is the whole operation in one line.
#[allow(clippy::too_many_arguments)]
const fn op(
    name: &'static str,
    group: &'static str,
    method: Method,
    path: &'static str,
    effect: Effect,
    retry: bool,
    args: &'static str,
    does: &'static str,
) -> Op {
    Op { name, group, method, path, effect, retry, args, does }
}

use Effect::{Change, Decide, DecideIfUncertain, DecideIfYours, Read};
use Method::{Delete, Get, Patch, Post};

pub const OPS: &[Op] = &[
    op("list", "Reads", Get, "/plans", Read, true, "status (in_review,approved,dismissed), state (in_review|expired|dismissed|building|active|complete), changed_since (ISO time), message_id", "Lists plans with their worked-out state and next action. changed_since returns only what changed, and message_id finds the plans behind one email."),
    op("get", "Reads", Get, "/plans/{id}", Read, true, "id", "One plan with its charter, steps, waits, emails, child charters and every worked-out value."),
    op("next", "Reads", Get, "/plans/next", Read, true, "", "His next action in each plan, the shared step each one waits on, and each plan's steps for the timeline."),
    op("due", "Reads", Get, "/plans/due", Read, true, "", "Whether Eliot has work: approved plans to build and his ready, unclaimed steps, each with its action, recovered and uncertain. Both empty means nothing to do."),
    op("calendar", "Reads", Get, "/plans/calendar", Read, true, "all (true for every block, not only the pending ones)", "His blocks whose Google copy is missing or older than their last move. ReMail writes them."),
    op("write_charter", "Charter lifecycle", Post, "/plans", Change, true, "id (made from the tool call when left out), title, charter, vaulty_conversation_id (filled from the thread when left out), proposed_from_step_id, emails [{message_id, label}]", "Puts a new charter into his review for 14 days. A retried call with the same id is a replay."),
    op("edit_charter", "Charter lifecycle", Patch, "/plans/{id}", Change, false, "id, updated (the value you read), title, charter", "Changes the title or charter while it is in review. review_started stays put."),
    op("approve", "Charter lifecycle", Post, "/plans/{id}/approve", Decide, true, "id, updated (the value he read)", "Locks the charter and approves the plan. A stale updated gets 409 with the newer charter."),
    op("dismiss", "Charter lifecycle", Post, "/plans/{id}/dismiss", Decide, true, "id, updated", "Ends review with no plan. A step the charter was proposed from stays open."),
    op("return", "Charter lifecycle", Post, "/plans/{id}/return", Decide, true, "id", "Puts an expired or dismissed charter back in review for 14 days from now."),
    op("build", "Builds", Post, "/plans/{id}/build", Change, true, "id, purpose, steps [{id, title, owner, starts, minutes, due, if_late, choices, notes (end a dated step's with a discreet `Calendar: <label>` line), action (eliot steps only)}], dependencies [{step_id, prerequisite_step_id, delay_minutes}], emails [{step_id, message_id, label}], proposed_plans [{id, title, charter, proposed_from_step_id}], dry_run", "Saves an approved plan's purpose, steps, waits, emails and proposed charters in one transaction. Every step with an action waits on exactly one open step of his, its approval, which approves nothing else. dry_run checks and saves nothing."),
    op("add_step", "Steps", Post, "/plans/{plan_id}/steps", Change, true, "plan_id, id (the new step's, made from the tool call when left out), title, owner, starts, minutes, due, if_late, choices, notes (end a dated step's with a discreet `Calendar: <label>` line), action (eliot steps only: the exact send, share, spend, booking or deletion, with amounts and recipients)", "Adds one step to a built plan. An action step then needs one open approval step of his, linked with add_wait."),
    op("edit_step", "Steps", Patch, "/steps/{id}", DecideIfYours, false, "id, title, owner, starts, minutes, due, if_late, choices, notes, action (eliot steps only), updated (the plan's, optional)", "Changes a step. A new time sets moved, so ReMail writes its calendar event again. An ISO time with an offset is exact. Changing an action step's action, title, notes or choices voids its approval, and is refused while it is claimed or done. Giving away one of his steps is his decision."),
    op("done", "Completion", Post, "/steps/{id}/done", DecideIfYours, true, "id, choice (one of the step's choices, recorded as the pick)", "Marks a step done. His own steps are his decision. Done on a done step changes nothing."),
    op("undo", "Completion", Post, "/steps/{id}/undo", DecideIfYours, true, "id", "Opens a done step again. His own steps are his decision. Undo on an action step clears its claim and voids its approval, and undo on an approval whose action is under a live claim is refused."),
    op("add_wait", "Waits", Post, "/steps/{id}/waits", Change, true, "id, prerequisite_step_id, delay_minutes", "Makes one step wait for another, in any plan. A wait that closes a cycle gets 409 and saves nothing. An action step takes one approval of his, and only while that approval is open."),
    op("remove_wait", "Waits", Delete, "/steps/{id}/waits/{prerequisite_id}", DecideIfYours, false, "id, prerequisite_id", "Removes one wait. Taking away a wait on one of his steps is his decision."),
    op("link_email", "Emails", Post, "/plans/{id}/emails", Change, true, "id, message_id (the Message-ID header), step_id, label", "Records an email behind a charter or a step, with the label every client shows."),
    op("unlink_email", "Emails", Delete, "/plans/{id}/emails/{message_id}", Change, false, "id, message_id, step_id", "Removes an email linked by mistake. The email itself is untouched."),
    op("calendar_seen", "Scheduling and calendar", Post, "/plans/calendar/seen", Change, true, "step_id, starts, minutes, deleted, google_updated", "ReMail reports what Google holds for one block, or brings in a move made in Google Calendar."),
    op("claim", "Eliot's work", Post, "/steps/{id}/claim", Change, false, "id, external (optional: true asserts the step acts outside, and a step with no action then gets 409)", "Takes a ready Eliot step on a 15-minute lease. The api decides from the step's action whether its approval must be done. A second claim inside the lease gets 409, and so does an action whose last lease ran out unsettled. The answer leads with claim_token, which release needs."),
    op("release", "Eliot's work", Post, "/steps/{id}/release", DecideIfUncertain, true, "id, claim_token (exactly the value claim answered, needed while the lease lives; reading the step never shows it)", "Gives a claimed step back when its work did not happen, so the next sweep can retry it. Releasing an uncertain action says it did not happen, so that is his decision."),
];

pub fn find(name: &str) -> Option<&'static Op> {
    OPS.iter().find(|op| op.name == name)
}

/// The route as the api writes it: `{id}` becomes `:id`.
pub fn route(path: &str) -> String {
    path.split('/')
        .map(|part| {
            part.strip_prefix('{')
                .and_then(|p| p.strip_suffix('}'))
                .map(|p| format!(":{p}"))
                .unwrap_or(part.to_string())
        })
        .collect::<Vec<_>>()
        .join("/")
}
