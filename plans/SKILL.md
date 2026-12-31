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
      decisions — approve, dismiss and return a charter, and done, undo or giving away on one of HIS
      steps — and only on a turn he started, when he asked for that exact action. A scheduled job
      run can never confirm. List before you write a charter, and build with dry_run first.
    argv: [call, "{{op}}", "{{@pairs:args}}", "{{confirm?:--yes}}"]
    timeout_ms: 60000
    error_hint: >
      Read `api` and `hint` in the reply before doing anything else. 403 means it was his decision:
      do it only with confirm, after he asked for this exact action. 409 on approve means the charter
      changed — show him the newer words in `api.plan`. 409 on claim means another run holds the step
      or it is not ready — do none of its work. 409 cycle names the loop — remove the wrong wait and
      build again. A timeout means a write may still have happened: read before you write again.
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
your own steps, such as a booking after he approves the fare, under a claim.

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
- **A scheduled run never decides.** The sweep builds and does your steps. It never approves,
  dismisses, returns or marks one of his steps done, whatever the charter says.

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
   name such as `HM Passport Office`.
4. **Only his steps take time.** A step of his with `starts` and `minutes` is a private block on his
   Plans calendar, which ReMail writes for you. A fixed event, such as a flight or a fitting, has
   `starts` and no `minutes`. Propose block times from his busy times, which the remail skill reads.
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
               "if_late": "The £186 fare can change" },
             { "id": "book-flights", "title": "Eliot books BA 576 and BA 581", "owner": "eliot" } ],
  "dependencies": [ { "step_id": "approve-flights", "prerequisite_step_id": "24c8d1b0-…", "delay_minutes": 0 },
                    { "step_id": "book-flights", "prerequisite_step_id": "approve-flights", "delay_minutes": 5 } ],
  "dry_run": true }
```

A plan that is built stays built. A later run that finds new work uses `add_step`, and a changed fact
uses `edit_step`, such as the new delivery date from Parcelpost's email on "New passport arrives".

## Anything that cannot be taken back gets its own approval

Anything that contacts someone, spends his money, shares something or deletes something becomes a
step of HIS, with its own button, such as "Approve the flights to Milan". The step of yours that
carries it out waits on that approval step with `delay_minutes: 5`, which is his Undo window.

- **One approval covers exactly one action.** Two bookings need two approval steps.
- Approving a charter approves no booking, payment or message. It only lets you build the plan and
  lets ReMail hold private time.

## Doing your own steps

`due` lists your ready, unclaimed steps under `steps`. For each one:

1. **`claim` it first.** Pass `external: true` when the step does something that cannot be taken
   back, and the API then refuses the claim unless his approval step before it is done. A 409 means
   another run holds it, or it is done or not ready. Then do none of its work.
2. Do the work.
3. Mark it `done`.
4. When it failed in a way you can see and nothing happened outside, `release` it so the next sweep
   tries again.

**When `claim` answers `recovered: true`, an earlier run claimed this step and never finished it.**
That run may already have booked, paid or sent. A lease running out is never proof the work is safe
to do again. Check the outcome first: search his mail for the confirmation, or read the booking. If
it happened, mark the step done and do nothing more. Do it again only when you have seen that it
did not happen.

## Emails, waits and the calendar

- Emails are named by their **Message-ID header**, which is the same in every mailbox. Never use
  ReMail's row numbers, Gmail's ids, or the `@remail.local` ids ReMail makes up. The API refuses those.
- A wait that would close a cycle gets 409, and the answer names the loop. Nothing was saved. Remove
  the wrong wait, such as "Book New York flights" waiting for the new passport, and build again.
- **Google Calendar is ReMail's.** ReMail on the Mac writes every block and reports back with
  `calendar_seen`. You never write a plan block to Google yourself, and you never call
  `calendar_seen`.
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
of yours that books, pays, sends, shares or deletes, which waits for its own approval step.
