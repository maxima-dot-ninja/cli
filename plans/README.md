# plans

`plans` runs every Plans operation on the maxima.ninja API, one HTTP call per command. Eliot reaches it
through the `plans` learned skill, and it works the same in a terminal. It keeps no state and decides
nothing by itself, because the API checks every rule.

Plans live in the API behind four Supabase tables. ReMail, the phone, Studio and the web call the same
22 routes, so a charter approved anywhere is the same approval everywhere. The design is the
`remail-planning-system` deck in the vault's maxima-ninja artefacts.

## Install

```sh
plans/install
```

The script builds `plans` for release and installs it as `~/.cargo/bin/plans`. It puts `SKILL.md` in
the vault's `skills/plans/`, where Vaulty reads it live, and files the skill under "Run my day" in
`skills/groups.json` when it is in no group yet. It then checks that Vaulty mounts the skill, and it
puts the previous skill back when Vaulty does not. You can run it again after any change, and two runs
never overlap. It needs Rust 1.87 or newer.

The skill reads `NINJA_API_URL` and `NINJA_API_TOKEN` from `~/.vaulty/.secrets/vaulty.env`, which
Vaulty already holds. `NINJA_API_URL` ends in `/v1`, and it defaults to `https://api.maxima.ninja/v1`.

## Use

```sh
plans tools                                   # every operation, its arguments and its effect
plans call list status=in_review              # one operation, with key=value arguments
plans call get id=7f3c9a2e-41d8-4b6e-9c05-2a7e1f63d0b4
plans call build '{"id":"…","purpose":"…","steps":[…],"dry_run":true}'
plans call approve id=… updated=… --yes       # his decision, so it needs --yes
plans call claim id=…                         # answers with claim_token first
plans call release id=… claim_token=…         # gives the step back while the lease lives
plans call route method=GET path=/plans/new   # a Plans route this build does not list yet
plans doctor                                  # which API it calls, and whether the token is set
```

`plans tools` reads the API's own route list at `GET /v1/docs/postman` and matches it to the built-in
table. A Plans route the API gained after this build shows up under `unlisted`, and `plans call route`
reaches it. When the API cannot be reached, `plans tools` prints the built-in table and says so.

## Who decides

Each operation is a read, a change, a decision, a decision when the step is his, or a decision when
the step is an uncertain action.

- `approve`, `dismiss` and `return` are his decisions. They are refused without `--yes`.
- `done`, `undo`, `edit_step` and `remove_wait` are his decisions only on his own steps. Without
  `--yes` they go out as Eliot, and the API answers 403 when the step is his.
- `release` is his decision only on an uncertain action: an action step whose lease ran out with no
  done or release. Releasing it says the action did not happen, so without `--yes` the API answers
  403. `plans` cannot tell an uncertain step from the command line, so the API's 403 is the check.
- `--yes` sends `as_owner`, which the API reads as his own yes. Pass it only when he asked for that
  exact action on a turn he started.
- A Vaulty job run sets `VAULTY_JOB_ID`, and `plans` refuses `--yes` whenever it is set. A
  scheduled sweep never decides for him.

## Retries and ids

A read, and a write the API answers as a replay, is sent once more when the first try got no answer.
A claim is never sent twice, because a lost answer may still hold the lease. A timeout says that a
write may still have happened, so read before writing again.

The API turns a retry into a replay by the caller's own id. `write_charter` and `add_step` make their
id from `VAULTY_TOOL_CALL_ID` when none is given, so a retried tool call carries the same id. In a
build, steps and proposed charters can be named with short keys such as `"pack"`. Each key becomes
one UUID made from the tool call, every reference to that key in the same body gets the same UUID,
and the answer lists them under `ids`. `write_charter` also fills `vaulty_conversation_id` from
`VAULTY_CONVERSATION_ID`, so the charter links back to the thread it was written in.

## Actions and approvals

A step of Eliot's that books, pays, sends, shares or deletes carries an `action`, the exact external
thing with amounts and recipients. Its approval is its one prerequisite owned by `you`, and the API
enforces that in the database. `claim` needs no `external`, because the API decides from `action`.
`external: true` is an assertion, and on a step with no action the API answers 409 `needs_action`.

`claim_token` is an opaque string that only the claim's answer carries. `plans` keeps nothing, so it
prints the token first, with the exact `release_args`. During a live lease, `release` must send that
value, and on an action step nobody can release without it. A null token means the claim ends only
with `done` or when its lease runs out.

## The calendar

ReMail on the Mac is the only writer of plan events to Google Calendar. It puts every step that has a
date on his Plans calendar: his own timed steps as blocks, a deadline as an all-day "Due:" reminder,
and a start with no length as a 30-minute event. Each event is private and has no guests. A step's
notes can end with a `Calendar: <label>` line, such as `Calendar: Check Amex`, and the label is the
event's title, with the full title and notes in its private description. `plans` writes no events.
A changed `starts` moves the event on ReMail's next pass.

## Output

Success prints the API's JSON on stdout. A claim's answer is wrapped as
`{ "claim_token", "release_args", "result" }`, and a build that named steps with keys as
`{ "ids", "result" }`. Failure prints one `{"ok":false,…}` object on stderr, with the API's whole
answer under `api` and a `hint` for what to do next. The hint is chosen by the operation, the status
and the API's `code`.

| Exit code | Meaning |
|---|---|
| 1 | The API refused, answered something unreadable, or could not be reached. |
| 2 | Nothing was sent: the command line is wrong, the token is missing, or the decision is his. |
| 3 | The API did not answer in time, and a write may still have happened. |
