# RFC: park a declined tool call for approval instead of retrying the model

## Summary

When a `tell` turn's first response calls tools without any content, the
calls are declined: none is executed, and today each is answered with a
synthetic `tools_declined` tool result and the model is called again to
get a report. This RFC replaces the retry with parking: the declined calls
are saved as pending, `pending.json` is written, and the turn ends as
`AwaitingApproval`, so the human sees the calls and approves or rejects
them with `attini approve`. The decline stays as a gate -- a content-less
first response is not *run* -- but it hands the calls to the human instead
of asking the model to try again. Consequently, a model that reports
"I need approval" after a decline no longer leaves a turn with nothing to
approve: the pending set is what the human answers.

This changes the contract `decline-tool-calls-after-a-user-prompt`
(`20261221-rfc-decline-tool-calls-after-a-user-prompt`) and
`turn-off-auto-approval-after-declines`
(`20261222-rfc-turn-off-auto-approval-after-declines`) set: the retry loop
and the `MAX_CONSECUTIVE_DECLINES` cap are removed.

## Motivation

A session in `../nokori` at version 0.0.5 shows the loop (2026-12-24):

```text
attini tell "go"
[decline] tool calls declined: the model called tools without any content
...
```

The model called `git add`, was declined, and answered in words: "the tool
was rejected; allow it in the approval dialog and I will run it." The turn
ended `completed`. The human ran `attini approve` and got "no pending.json"
-- there was nothing to approve, because the declined call was never parked.
The next `attini tell` went through the same loop. The human pressed approve
as the model suggested and the program had no approval to take.

A declined call is a call the model made and the human has not been asked
about yet. Today the decline consumes it: the call is answered with
`tools_declined`, the model is called again, and if that response has content
with no tool calls the turn ends with the call gone. The human has read an
approval prompt in the model's prose and has no approval to answer. The
model's own report -- "say what you would do next; the human will approve
it" -- is a promise the record cannot keep.

The retry is also itself the cost: each empty response is another model
call (the `[decline]` line above is one per call), and a model that keeps
answering empty loops up to `MAX_CONSECUTIVE_DECLINES` (3) before the calls
are parked only at the cap. Parking them on the first decline does the same
job with one model call and gives the human the decision at once.

## Design

### Where the decline goes

In `tell_cli::drive`, the `should_decline_tools` branch (a `tell`-sourced
first response with `tool_calls` and empty content) no longer answers each
call with `tools_declined` and `continue`s. Instead it hands the calls to
the ordinary dispatch with `automation_paused` set for the turn -- the same
flag the decline cap sets today, so every call that a rule or the built-in
allow-list would auto-approve is parked instead:

- the `Assistant` record is written as today (empty content and
  `tool_calls`);
- each call is built into a `Pending` (`build_pending`: `tool_kind`,
  `function_name`, `arguments_json`, `preview`) and pushed onto `parked`,
  no `Tool` record is written, and nothing is executed;
- `session.save_pending(&parked)` runs and the loop returns
  `Driven::AwaitingApproval`, as for any parked call.

The human then reads the pending set (the `approval required` lines with
previews and suggested rules) and runs `attini approve`, which executes the
calls and records their `Tool` results, or runs `attini reject`. The
`tools_declined` tool result, the `[decline]` stderr lines and the retry
loop are removed. `render_tools_declined_note` stays as the prompt note
that says a first response should have content.

### No report, no retry

There is no report turn: the model that called tools without content is
not called again to write one. The pending preview is what the human sees
instead of the model's prose, and `attini approve` resumes the turn with
the calls that were parked. A model that did have a reading it wanted to
state gets the chance on the resumed turn, after the calls ran.

The `MAX_CONSECUTIVE_DECLINES` counter, `should_decline_tools`'s second
argument order, `declined_count`, and the cap branch that sets
`automation_paused` are removed. `InvocationEndReason::ToolsDeclined` stays
in `session.rs` only for parsing old session logs (as it does now); new
turns never produce it.

### What the decline does not change

- A first response with content is still *not* declined; its calls run or
  park as today.
- The `ToolCallGate` caps still apply to the parked calls when they are
  approved and executed.
- `attini approve` on a pending set behaves as today: it executes the
  parked calls in order and clears `pending.json`.
- The `DeclineTools` flag on `TellConfig` and the CLI stay; the note is
  still added to the request of a `tell` turn.

### Recorded and reported

The declined response is answered by `pending.json`, and the `invocation_end`
reason is `awaiting_approval` (exit 10), exactly as a turn that parked a
command on a rule miss. The `tool` result is not written with `tools_declined`
because nothing was declined at the point of parking -- the human is asked.
`attini status` shows the pending calls through the existing pending summary.

## Alternatives

**Keep the retry and write `pending.json` only after the report ends.** The
model gets a chance to write its reading and the calls are still parked.
But the retry is the loop this RFC is removing: when the model answers in
prose ("allow it in the dialog") without calling tools it ends `completed`
with no pending set and the human still cannot approve, and the extra model
call is paid on every decline.

**Keep the retry, and make the report's end also park the calls.** This
preserves the report turn and turns a `completed` turn into
`AwaitingApproval` when a decline occurred earlier. It needs a rule that
says what to park after the model has stopped -- the calls declined before
are no longer in the last response -- and the model's report may have
changed its mind about them. The pending set written at the decline is one
answer and is written where the calls are still in hand.

**Keep the decline as a reject and let a later `approve` resume without
pending.** This is today's behaviour: the human has nothing to answer, and
the model has no tool result to continue from.

**Automatically approve a declined call if it matches a rule.** That is
exactly what the decline was guarding against: a silent call that a rule
would allow runs behind the human's back. `automation_paused` for the turn
keeps the human in the loop.

## Open questions

None. The three questions that were open while the RFC was written are
settled as follows, and the design above states them as the decision.

- **Automation off for the rest of the turn after an approval?** Yes.
  `automation_paused` stays set for the turn: the model has just called a
  tool without saying what it understood, so the next calls are shown
  rather than auto-approved until the turn ends.
- **A `ToolsDeclined` end reason instead of `AwaitingApproval`?** No.
  `AwaitingApproval` is what `attini approve` already reads to pick its
  continuation, and `ToolsDeclined` is a historical reason kept only for
  parsing; using it would make `attini status` and `resume_prompt_for`
  handle a second "waiting for approval" value. The pending set ends as
  `AwaitingApproval`.
- **Declined read-only calls (`search`, `list`, `read`) parked, or run?**
  Parked. The decline is about whether the model said anything, not about
  the kind of tool, so every call of the declined response is parked.

## Outcome

Implemented in commit `9ad59af` (PR #7) on branch
`declined-calls-parked-for-approval`, merged as `c64775f`.

- The `should_decline_tools` branch in `tell_cli::drive` sets
  `automation_paused` for the turn and falls through to the ordinary
  dispatch: each call becomes a `Pending`, `save_pending` writes
  `pending.json`, and the turn returns `Driven::AwaitingApproval` (exit 10)
  with the end reason `awaiting_approval`.
- Removed the retry loop, the `tools_declined` tool result,
  `MAX_CONSECUTIVE_DECLINES`, `declined_count`, `decline_pending_after`,
  `tools_declined_result`, and the `[decline]` stderr lines.
  `InvocationEndReason::ToolsDeclined` stays for parsing old session logs.
- `render_tools_declined_note` stays, with its wording updated to say the
  declined calls are handed to the human for approval.
- `tests/test_declined_calls_parked.rs` covers the flow: a content-less
  `command` call is parked (exit 10, `pending.json` written, no
  `tools_declined` result), and `attini approve` runs the parked command and
  clears `pending.json`.

No deviations from the design above: the three settled questions are as
written (automation stays off for the turn, the end reason is
`AwaitingApproval`, and read-only calls are parked too).
