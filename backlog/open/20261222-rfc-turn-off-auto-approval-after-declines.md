# RFC: stop automating approval for the turn when a model keeps answering a prompt with empty tool calls

## Summary

When a `tell` turn's first response is declined for calling tools without
content and the model still does not write content after the retry cap is
reached, the decline is currently the only outcome: the calls are rejected
and the turn ends with `ToolsDeclined`, the user's choice being limited to
watching the model fail. This RFC changes that. Instead of rejecting the
calls unconditionally, the cap-end response is handed to the human with
approval automation turned off for the turn: the model's calls are parked as
pending like any approval-gated call, and the human decides whether to run
them. The decline stays as the nudge for the first responses, but it no
longer decides the outcome on the human's behalf.

## Motivation

Today, a `tell` turn whose first response calls tools without content is
declined; a model that keeps doing so until `MAX_CONSECUTIVE_DECLINES` (3)
is reached stops the turn with `InvocationEndReason::ToolsDeclined` and the
calls are never run. This is a hard gate, and it is wrong in a case like
this:

```text
attini tell "backlog ha pr body nihukumenai. see: nokori explain flow"
[decline] tool calls declined: the model called tools without any content
[decline] tool calls declined: the model called tools without any content
[decline] tool calls declined: the model called tools without any content
```

That model's calls (a `nokori explain flow` run, a `gh pr create`) were shut
down even though the human was at the keyboard and could have approved them.
The decline is meant to make the model say what it understands before acting
so the human can notice a misunderstanding -- not to be a gate that no human
can open. When the decline retries run out, forcing a reject removes the
human's choice instead of handing it over: the user can neither reject the
calls (the tool did that) nor approve them.

Meanwhile, an unapproved call is already a safe thing: `attini` parks every
command and non-tracked patch call as pending and asks the human. If the
cap-end calls are parked instead of rejected, the human gets the choice the
decline was not supposed to take away.

## Design

### The declined turn at the cap

In `tell_cli::drive`, when `declined_count` reaches
`MAX_CONSECUTIVE_DECLINES` with the model still returning empty content and
tool calls, the response is no longer answered with `tools_declined` and a
`ToolsDeclined` stop. Instead, the calls go through the ordinary dispatch
with approval automation off for this turn:

- no call is auto-approved, whether by a matching `allow` rule, the
  git-tracked `patch` default, the built-in read-only allow-list, or a
  `write` rule; each call that would normally have auto-approval is parked
  as pending, as a call that matches no rule is today;
- the calls are executed only after the human approves them with
  `attini approve`, exactly as for any other pending call;
- the loop stops at the pending set (`Driven::AwaitingApproval`), as it
does whenever a call is parked, so the turn ends waiting for the human.

The turn is then resumed by the human's decision, not by the decline's:
the pending set is what the human answers, and an `approve` runs the calls
or rejects them.

### Why turn off auto-approval for the whole turn

Turning automation off for the turn is what makes the choice real: while
the first response was being declined, its content-less calls were not
running, and the point of the cap is that the model did not say what it
understood before those calls. Auto-approving a `git-tracked patch` or a
built-in read-only command in that same response would run work behind a
silent call, which is exactly what the decline was guarding against. Every
call of that response, and of the rest of the turn after it, is therefore
shown to the human; nothing is auto-approved until the turn ends.

This only changes where the automation is, not what is allowed: a call that
matches no rule is already parked, and a call that a rule would auto-approve
becomes a pending call instead. The human can still approve it (one
`approve`), or reject it. A grant (`--grant`) is not turned off: it is a
persistent rule the human wrote, not approval automation for this turn.

### What is recorded

- The declined responses keep their `Assistant` records as today.
- The cap-end response is answered by an `Assistant` record and the pending
  calls are saved in `pending.json` as usual; the `Tool` results are not
  written with `tools_declined` (nothing was declined at this point).
- `InvocationEndReason::ToolsDeclined` is no longer produced by the cap. The
  variant is kept in `session.rs` only if another path still uses it;
  otherwise it is removed from the enum, its parse sites and its tests.
- `Driven::ToolsDeclined` is removed, and with it the exit-1 path it drove.
  A cap-end turn now ends `AwaitingApproval` and exits as any pending-set
  turn does.
- `resume_prompt_for` already falls back to `RESUME_PROMPT` for a reason it
  does not know, so an `approve` on this turn continues as for any
  `AwaitingApproval`.

### What changes for the model

The `tools_declined` tool result and `render_tools_declined_note` stay as
they are: they are the feedback that asks the model to write what it
understands before its calls. The change is only what happens when the
model never complies; the feedback is not weakened.

### Where the code goes

- `tell_cli::drive` (`src/tell_cli.rs`): at the decline cap, instead of
  returning `ToolsDeclined`, set a per-turn flag that disables auto-approval
  and fall through to the ordinary dispatch of the response's calls.
- The flag is consulted where automation decides: `dispatch_patch_unapproved`
  (`auto_approve`), `dispatch_command` (the `AutoApprove` rule branch and
  the built-in read-only branch), and `run_read_only`'s needs-approval
  branch, so every one of them parks instead.
- `ToolCallGate` and the turn caps are unchanged; the calls still count
  toward the turn and rate caps when they run.

## Alternatives

**Keep declining until the cap and stop (`ToolsDeclined`)** -- the current
behavior. It is the safe outcome, but it removes the human's choice: the
human cannot approve the calls and has to start a new `tell` turn. For a
model that answers a prompt with empty tool calls but did understand it,
the turn's work is lost.

**Reject the cap-end calls and let a later `approve` resume** -- the model is
given a `tools_declined` result for the calls and the turn ends; a later
`approve` re-runs the conversation, but the calls are then re-issued by the
model, not run, and the human still never sees them for approval. It keeps
the decline's guard but not the human's choice.

**Auto-approve as usual after the cap** -- the calls run with automation as
in an ordinary turn, so a silent call behind a `git-tracked patch` or a
built-in read-only command runs without the human noticing, which is what
the decline was guarding against. Turning automation off for the turn is
the point: the human decides, so it must be shown.

**Apply only to the decline cap, but not to the rest of the turn** --
approval automation turned off only for the cap-end response. A silent
call that the human approves is followed by the rest of the turn's calls
under automation again; the same silent calls can then run. Turning it off
for the turn keeps the human in the loop until the turn ends.

## Open questions

Should approval automation stay off for the rest of the turn after the
human approves the cap-end calls? The design above says yes: the human's
approval is the decision, but the model has just demonstrated that it calls
tools without saying what it understands, and the next response of the turn
is the same model. It could be turned back on after the first approval; that
is the safer default but it returns the turn to the behavior that caused the
problem.

Should the human see the declined calls at the cap as pending, or should
the model get one more message (for example "declined three times; the
calls are now pending, waiting for the human") before parking them? The
design parks them as they are, which is what `attini` does for any
approval-gated call. A message costs one more model call and may not
change the model's behavior.

Should `ToolsDeclined` stay as an `InvocationEndReason` for a session
recorded before this change? Yes: an old `conversation.jsonl` can still be
parsed by a reader that knows the string, and the parse site keeps accepting
it; new turns no longer produce it.

Should this apply to every turn, or only to a `tell`-sourced turn? Only to
`tell`-sourced turns: an `approve` continuation never declined, so it can
never reach the cap.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty.

The sections above are written before the item moves: by the time `nokori
close` moves this file, they are written and their comments are gone.

Those sections may be rewritten as long as the item is open, as often as the
understanding changes. What they may not become is a description of work
already done.

Say whether the RFC was accepted or rejected, and why. When it is accepted,
name the change that implements it, or the item that does, if the work happens
somewhere else.

To refer to another item, link it:
[20261114-bug-empty-input](../closed/20261114-bug-empty-input.md). Link only an item
that is already closed: never link one that is still open, not even as
background. The rule is about this section and not the file: a closed item
may not cite an open one, while an open item may cite either, so a section
above this one may link an open item. Run `nokori explain references` for the
paths and the rule.

An accepted RFC can still be overturned later. Say so in the later item and
cite this one; do not edit this file afterwards to follow it.

Once this section is written, treat the file as closed: do not
edit any part of it again, and append nothing later. If something turns up
later, leave the file as it is and open a new item that cites this one and
acts on it.

Delete this comment in the same edit that writes the section, and commit both
together with the move. -->
