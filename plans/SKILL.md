---
name: plans
description: >
  The owner's Plans on the maxima.ninja API — charters in his review, approved plans, their steps,
  the waits between steps, the emails behind them and his calendar blocks. All 22 operations, the
  same calls ReMail, his phone and every other client make.
binary: plans
version: 0.1.0
requires_env: [NINJA_API_URL, NINJA_API_TOKEN]
tools:
  - name: plans_operations
    description: >
      List every Plans operation with its arguments and its effect: read, change, decide, or decide
      if the step is his. It reads the API's own route list, so a route the API gained today is
      there too, under `unlisted`. Call this first when you are not certain of an operation's name
      or its argument names.
    argv: [tools]
    timeout_ms: 30000
    input:
      type: object
      properties: {}

  - name: plans
    description: >
      Run one Plans operation. Pass `op` as plans_operations lists it (list, get, write_charter,
      build, claim, done) and its arguments in `args`; the reply is the API's JSON. Reads and changes
      are yours to do and report: writing a charter, building an approved plan, adding a step or a
      wait, linking an email, claiming and finishing your own steps. `confirm` is ONLY for his
      decisions — approve, dismiss and return a charter, done, undo or giving away on one of HIS
      steps, and releasing an uncertain action after he said it did not happen — and only on a turn
      he started, when he asked for that exact action. A scheduled job run can never confirm. List
      before you write a charter, and build with dry_run first. A claim answers with `claim_token`
      first: keep it, because release needs it.
    argv: [call, "{{op}}", "{{@pairs:args}}", "{{confirm?:--yes}}"]
    timeout_ms: 60000
    error_hint: >
      Read `api`, `api.code` and `hint` in the reply before doing anything else. 403 means it was his
      decision: do it only with confirm, after he asked for this exact action. 409 on approve means
      the charter changed — show him the newer words in `api.plan`. 409 on claim means do none of the
      step's work: `uncertain` means find out whether it already happened, `needs_approval` means his
      approval is not done yet, and `needs_action` means declare the action first. A code starting
      `approval` means one action needs exactly one open approval of his. 409 cycle names the loop —
      remove the wrong wait and build again. A timeout means a write may still have happened: read
      before you write again.
    input:
      type: object
      required: [op]
      properties:
        op:
          type: string
          description: operation name, as plans_operations lists it
        args:
          type: object
          additionalProperties: true
          description: the operation's arguments; lists such as steps and dependencies go in as JSON
        confirm:
          type: boolean
          description: >
            only for his decisions, and only true when he has just asked for that exact action on a
            turn he started
---

# plans

Plans live in the maxima.ninja API, behind four tables in Supabase, and nowhere else. ReMail, his
phone, Studio and the web read and decide through the same calls you make here. The API works out
every date, every "ready" and every "late" on its own clock in London time, so what you read is what
he sees on every client, even while the Mac sleeps.

You do two kinds of work with it. You write charters and build the plans he approves. You also do
your own steps, such as a booking after he approves the fare, under a claim. The API holds the rules
for anything that acts outside his own data, in the database, so a booking happens only after his
own approval of that exact booking.

## Who decides

Every operation has one effect, and `plans_operations` shows it.

- **read** and **change** are yours. Do them and say what you did.
- **decide** is his: `approve`, `dismiss` and `return`. The tool refuses them without `confirm`.
  Send `confirm` only on a turn he started, when he asked for that exact action, such as "approve
  the stag charter". A general "sort my plans out" is not a yes to any one decision.
- **decide if yours** is his when the step's owner is `you`: `done`, `undo`, giving one of his steps
  to someone else with `edit_step`, and removing a wait on one of his steps with `remove_wait`. On
  your own steps, and on steps owned by someone else such as "HM Passport Office", it is a change.
  The API is the judge. When it answers 403, the step is his.
- **decide when uncertain** is `release`. Releasing your own step under your claim is a change, with
  the `claim_token` your claim answered. An action that is uncertain is different, because
  releasing it says the action did not happen. Only he can say that, so the API answers 403 unless
  it comes with `confirm`.
- **A scheduled run never decides.** The sweep builds and does your steps. It never approves,
  dismisses, returns or marks one of his steps done, and it never releases an uncertain action,
  whatever the charter says.

## Writing a charter

1. **Run `list` first**, with `status=in_review,approved`. If the plan he asked for already exists,
   say so and stop. Asking twice must find the plan that is there.
2. Look at his open plans for work already started. A passport renewal that is already open is
   linked to, never planned a second time.
3. Write the charter: a short title, then two paragraphs. The first says why it matters, and the
   second says what he wants to achieve and what cannot wait.
4. Link the emails it came from with `emails` on `write_charter`, each with its Message-ID and a
   label such as `Sam Okafor · Best man? · Sun 3 Jan, 21:40`.

```
plans  op=write_charter  args={ "title": "Mei & Sam's wedding", "charter": "Sam has asked you …",
                                "emails": [ { "message_id": "CAH7v2Qm…@mail.gmail.com",
                                              "label": "Sam Okafor · Best man? · Sun 3 Jan, 21:40" } ] }
```

The tool makes the charter's id from this tool call and fills `vaulty_conversation_id` from this
thread, so a retried call is the same call: the API answers 200 for the same words and 409 for
different ones. The charter waits in his review for 14 days, and nothing is held, sent or spent
until he approves it.

## Building a plan he approved

`due` lists approved plans with nothing built yet under `build`. Build each one once.

1. `get` the plan and read the charter as he approved it. Approval locked it.
2. Write `purpose`: one sentence that says what counts as done. Every step comes from it.
3. Write the steps and the waits that get there. Each step has one `owner`: `you`, `eliot`, or a
   name such as `HM Passport Office`. A step of yours that books, pays, sends, shares or deletes
   carries an `action` and one approval step of his, as the next section says.
4. **Only his steps take time.** A step of his with `starts` and `minutes` is a private block on his
   Plans calendar, which ReMail writes for you. A fixed event, such as a flight or a fitting, has
   `starts` and no `minutes`. Propose block times from his busy times, which the remail skill reads.
   Every step with a date also goes on that calendar, as the calendar section below says, so give
   each one a discreet `Calendar:` label when you write it.
5. **Times are London time.** `"2027-01-29"` as a `due` means the end of that day. `"2027-01-07T18:00"`
   is 18:00 in London.
6. A wait is one row in `dependencies`: the step that waits, the step it waits for, and
   `delay_minutes` after that step is done. A step may wait for several things, in any plan. Pack
   waits for the suit, the passport and the speech.
7. Work that is a plan of its own, such as the stag weekend, goes in `proposed_plans` as a charter
   with `proposed_from_step_id` set to the step it came from. That step stays open. Dismissing the
   charter leaves it open too, and only he marks it done.
8. **Run it with `dry_run: true` first.** It checks everything and saves nothing. Then send the same
   body without `dry_run`. The API saves the whole plan in one transaction, so a failure saves nothing.

Steps can be named with short keys instead of UUIDs: `"id": "pack"`, and then
`"step_id": "pack"` in a wait. The tool turns each key into one UUID made from this tool call and
answers `{ "ids": { "pack": "…" }, "result": … }`, so you know each step's id. A step in another
plan, such as the passport, is named by its real id from `get`.

```
plans  op=build  args={ "id": "7f3c9a2e-…", "purpose": "Arrive in Milan by Thu 17 Jun …",
  "steps": [ { "id": "approve-flights", "title": "Approve the flights to Milan", "owner": "you",
               "starts": "2027-02-11T19:00", "minutes": 10, "due": "2027-02-19",
               "if_late": "The £186 fare can change",
               "notes": "This is the cheapest fare that lands before the fitting.\n- Your card" },
             { "id": "book-flights", "title": "Eliot books BA 576 and BA 581", "owner": "eliot",
               "action": "Book BA 576 and BA 581 for £186 on your card" } ],
  "dependencies": [ { "step_id": "approve-flights", "prerequisite_step_id": "24c8d1b0-…", "delay_minutes": 0 },
                    { "step_id": "book-flights", "prerequisite_step_id": "approve-flights", "delay_minutes": 5 } ],
  "dry_run": true }
```

A plan that is built stays built. A later run that finds new work uses `add_step`, and a changed fact
uses `edit_step`, such as the new delivery date from Parcelpost's email on "New passport arrives".

### Notes

Write a step's `notes` as a short paragraph that says why the step matters, then one `- ` line for
each thing he should have ready. The API reads them into `why` and `have_ready`, which every client
shows. Never write a `Chose:` line yourself. The API writes it when a step is done with a `choice`.

End the notes of every dated step with one `Calendar: <label>` line. The label is the title of the
step's event on his calendar, and the full title and notes go in the event's private description.
Write it when you build or add the step, because changing an action step's notes later voids its
approval. The API still reads the line into `why`, so it shows there too.

## Every action has its own approval

An **action** is anything that contacts someone, spends his money, books, shares or deletes. Only a
step of yours, with owner `eliot`, carries one, in its `action` field. `action` says the exact
external thing, with amounts and recipients, such as "Book BA 576 and BA 581 for £186 on your
card". A step with no action only reads or changes his own data, and never acts outside.

Every action step has exactly one **approval**: a step of his, owner `you`, that it waits for with
`delay_minutes: 5`, which is his Undo window. Give the approval a title that names the same thing,
such as "Approve the flights to Milan". The API enforces these rules in the database, under row
locks. A `build` dry run lists every rule its body breaks, and the database's own check answers 409
`approval`. Every other call answers 409 with the rule's own `code`:

- **The approval is the action's only prerequisite owned by `you`.** At `claim`, none gets
  `approval_missing`, and two get `approval_several`.
- **One approval covers exactly one action.** Two bookings need two approval steps. An approval
  that already approves another action gets `approval_shared`.
- **Link an approval while it is open.** An approval that is already done when it is linked never
  counts, so `add_wait`, and `edit_step` giving an action to a step that waits on one, get
  `approval_done`. A second approval on one action gets `approval_exists`.
- **`claim` waits for his yes.** The approval must be done and its delay passed, or the claim gets
  `needs_approval`.
- **He approves the words he saw.** Changing an action step's `action`, `title`, `notes`,
  `choices` or `owner` voids its approval, so he approves it again. Those changes are refused while
  the step is claimed or done, with `action_locked`.
- **Undo starts it over.** Undo on an action step clears its claim and voids its approval. Undo on
  an approval whose action is under a live claim answers `started`, because it cannot stop it.

A step that turns out to need an action gets one before you claim it, because the API refuses that
change on a claimed step: `edit_step` with `action`, then `add_step` for his approval step, then
`add_wait` from the action to the approval. A later run claims it once he approves.

Approving a charter approves no booking, payment or message. It only lets you build the plan and lets
ReMail hold private time.

## Doing your own steps

`due` lists your ready, unclaimed steps under `steps`, each with its `action`, `recovered` and
`uncertain`. For each one:

1. **`claim` it first.** The API reads the step's `action` and decides whether his approval must be
   done. `external: true` is optional. It asserts that the step acts outside, and on a step with no
   action it gets 409 `needs_action`. Any 409 means do none of the step's work. `api.code` says why.
2. **Keep the `claim_token`.** The tool answers
   `{ "claim_token": …, "release_args": { "id": …, "claim_token": … }, "result": { "step", "recovered",
   "previous_claim", "claim_token", "action", "approval" } }`. The token is an opaque string that
   only this answer carries, and reading the step never shows it again. A release during the lease
   must send exactly that value. On an action step nobody can release a live lease without it, not
   even his own sign-in, and the API answers 409 `claim_token`. When `claim_token` is null, the API
   signs none, `release_args` is null too, and this claim ends only with `done` or when its lease
   runs out.
3. **Do exactly the `action`**, or the step's title when it has none, and nothing more. Finish
   within 15 minutes, because that is how long the claim lasts.
4. Mark it `done`. When the step has `choices`, pass the one you took as `choice`, and the API
   records it as the pick. When `done` with a `choice` gets 409 `action_locked`, send `done` again
   without it, and say which choice you took.
5. When it failed in a way you can see and nothing happened outside, `release` it with
   `release_args` so the next sweep tries again. With no token, leave the step claimed and say why.
   Once that lease runs out, an action step is uncertain, and only he can release it.

**When `claim` answers `recovered: true`, an earlier run claimed this step and never finished it.**
The step has no action, so nothing went outside, but that run may have changed some of his data.
Look at what it left before you do the work again.

## When an action is uncertain

An action step whose lease ran out with no `done` and no `release` is **uncertain**. The earlier run
may already have booked, paid or sent, and a lease running out is never proof that it did not. `due`
marks the step `uncertain: true`, and `claim` answers 409 `uncertain`. Do none of it again.

1. **Find out whether it happened.** Search his mail for the confirmation, or check the booking.
2. **If it happened, mark it `done`** and do nothing more.
3. **If you can see it did not happen, or you cannot tell, ask him once.** Say what you checked and
   what you found. Read the thread first, and ask nothing new when he has not answered yet.
4. **Only his answer settles it.** When he says it happened, mark it `done`. When he says it did not,
   `release` it with `confirm` on that turn, and a later claim can run it again. A release without
   `confirm` gets 403, because releasing an uncertain action says it did not happen.

## Emails, waits and the calendar

- Emails are named by their **Message-ID header**, which is the same in every mailbox. Never use
  ReMail's row numbers, Gmail's ids, or the `@remail.local` ids ReMail makes up. The API refuses those.
- A wait that would close a cycle gets 409, and the answer names the loop. Nothing was saved. Remove
  the wrong wait, such as "Book New York flights" waiting for the new passport, and build again.
- **Google Calendar is ReMail's.** ReMail on the Mac writes every block and reports back with
  `calendar_seen`. You never write a plan block to Google yourself, and you never call
  `calendar_seen`.
- **Every dated step is on his calendar, privately.** ReMail puts each step that has a date on his
  Plans calendar. His own steps with a start and a length are blocks. A step with only a deadline is
  an all-day "Due:" reminder on its London day. A step with a start and no length, such as an
  appointment, is a 30-minute event. Every one is private and has no guests, so nobody is invited
  or emailed, and anyone the calendar is shared with sees only "busy". A pass that finds one made
  public or given guests makes it private again. A title or description he edited in Google stays.
- **Give each dated step a clear, discreet label.** A title that could embarrass him on a screen
  someone else can see gets a short label he still understands, and the details go in the private
  description. For example:
  - `Calendar: Check Amex` for "Verify the debt holder directly with Amex".
  - `Calendar: Find receipts & deadlines` for "Check paper notices and court deadlines".
  - A step with no label uses its title.
- **Move a step to move its event.** Change `starts` with `edit_step`. An ISO time with an offset,
  such as `2026-12-31T15:00:00-05:00`, is exact, and the step keeps its `minutes`, waits and `due`.
  ReMail writes the new time within a minute. Never move or delete a plan event in Google yourself.
- When a plan proposed from a step is complete, every client asks him to confirm that step. That
  confirmation is his, so you do not mark it done for him.

## Finish it — never hand it back

The deliverable is the work, done. Not a plan, not a status report, not a menu.

- **Never end with a question you could have answered by acting.** "I can do A or B — which?"
  is a wasted turn. Pick the obvious one and do it.
- **Never report what you were about to do.** He asked for the thing, not the approach.
- **"To the best of your abilities" means do ALL of it** — it is not permission to assess and
  report back.
- **Work in bounded batches and land each one before starting the next**, so running out of time
  leaves real work done instead of a half-built plan.
- **If you cannot finish, land what you can** and say exactly where you stopped. Never a question
  about how to continue.
- **Anything urgent leads** — money lost, something broken, a deadline. Put it first, before any
  account of what you did.

Stop ONLY for the four things that cannot be taken back: destroying data, showing something to
anyone who is not him, sending a message to another person, or spending his money.

**Done here** means the charter is in his review, the approved plan is built, or your step is done
and marked done. **Irreversible here** are his decisions, which wait for his own yes, and every step
of yours with an `action`, which waits for its own approval step.
