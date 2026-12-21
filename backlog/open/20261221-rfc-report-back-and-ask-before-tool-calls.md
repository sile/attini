# RFC: make the model report and wait before running tools, unless a turn opts out with `--no-guard`

## Summary

Every invocation that runs tools -- `attini tell`, and the resumed
execution inside `attini approve` -- carries a guard by default. After the
model's first response of a turn, the guard looks at the `tool_calls` it
contains. If there are any and the response is not a question to the
human, those calls are not executed: each is answered with a synthetic
`tool` result saying it was withheld, a `ToolApproval` rejecting it is
recorded, and the response is followed by a user message that restates the
plan and asks for a short status report and a `blocking_question` if one
action can only be chosen by the human. The model's next response is a reply
with no tool calls and the turn ends, or a question, and the loop stops.
Besides acting as the report and question, that reply decides the rest of
the turn: `proceed: true` lets the remaining `max_turns` run as they do
today, and `proceed: false` stops the invocation so the human can reply with
a new `attini tell`. `attini tell --no-guard` and `attini approve --no-guard`
turn the guard off for that invocation.

## Motivation

`attini tell` today runs a tool call the moment the model emits it. The
human learns what the model did to the workspace by reading its tool
output after the fact, and a question the model has is answered after it has
already acted on its guess. A turn that is given as one sentence ("make
the tests pass") becomes a long chain of calls with no checkpoint: the
first thing the human sees is often a finished patch, or a half-finished
one after Ctrl-C. What is wanted instead is that the model says, before
touching anything, what it understands the request to be, what it is about
to do, and what it is unsure of -- and stops for the human's answer when
something is genuinely the human's to decide.

What makes stopping a real choice is that `attini tell` exits when the turn
ends, so the human replies with a new `attini tell`. A turn that keeps going
to completion unless it is told to stop would not be a checkpoint: the model
would be free to ignore its own report. The guard therefore has the reply
after the withheld calls decide whether the rest of the turn proceeds; the
report is a gate rather than a remark, and saying so is part of the prompt.

It is an RFC rather than a change of the prompt alone because the contract
changes: which tool calls execute, how a stopped turn is recorded so the
next `attini tell` is not a retry of it, and a new flag on two commands.

## Design

### The guard is part of `TellConfig`

`TellConfig` gains

```rust
pub report_before_tools: bool,
```

`true` from `attini tell` and `attini approve` unless `--no-guard` is given,
and `true` from the library's default for any other caller of
`tell_cli::run`. The flag is stored in the `InvocationStart` record so a
later reader can see whether an invocation was guarded; the record is
extended with `guarded: Option<bool>`, absent for every record written
before the field existed.

A `tell` with no tool calls in its first response is unaffected: the model
replied, the turn is `Completed`. An `approve` with a pending call is a
human's explicit yes to that call, and executing the pending set (the
`Continuation::Approve` branch of `drive`) happens before the guard's check:
the guard withholds the tool calls of a *model response* and never the
calls of an approval.

### What happens after the first response

`drive`, when `cfg.report_before_tools` is true, holds the first response of
the loop aside before its tool calls are dispatched. Let `response` be that
`Assistant` record, with content `c` and tool calls `t`:

- `t` is empty: unchanged. A text-only reply or an empty one is completed,
nudged, or reported as nothing to continue, exactly as today.
- `t` is non-empty and `ends_with_question(&c)` is true: unchanged. The
model's reply ends with a question, so the calls are dispatched as today:
the question is its report and the human's answer has already arrived in
the prompt that started this turn, so there is nothing to withhold the
calls for.
- otherwise: the response is recorded, then for each call in `t` a
`ToolApproval` with `decision: Reject` and `auto_decided_by: Some(AutoDecidedBy
{ scope: "guard", .. })` and a `Tool` whose content is
`tool_error_json("withheld_by_guard", ...)` are recorded in call order. No
tool function is executed in this round. Those records go through the same
`repair_orphaned_tool_calls` path as any other synthetic result, so the
"assistant(tool_calls) -> tool" invariant holds on disk and in the request.
The counters count the withheld calls under a new
`tool_calls_by_kind.guard_withheld` field rather than as tool errors.

Then one user record is appended. Its text is a constant,
`GUARD_REPORT_PROMPT`, that states, in this order: that the
previous response's tool calls were withheld and not executed; what is
asked for now -- a short report of (1) the known facts, (2) the
expectations and the plan, (3) any conditions or things that are unclear;
that a question that cannot be answered from the workspace and for which
there are alternatives goes in the `blocking_question` tool call (its
question text addressed to the human, its options in order of preference,
and the recommended one named); that `proceed: true` means "I have no
blocking question and may execute the calls I just proposed without
further checking", and any other answer, a proposal for one, or a reply to
the human's question must not set it; and that the response is the only
place the report and the decision are read from.

### The reply, and what it decides

The reply is the model's next response, with the tool definitions it is
given reduced to exactly two:

```text
blocking_question(question: string, options: string[], recommended: string)
proceed(proceed: boolean)
```

`blocking_question` takes no answer back: the human's answer arrives as
the next `attini tell`. The call is therefore answered with a synthetic
`ToolApproval` with `decision: Approve` and `auto_decided_by: Some(AutoDecidedBy
{ scope: "guard", .. })` and a `Tool` result of
`tool_error_json("awaiting_human", ...)`: the decision was not the human's,
but the call was admitted for what it is for -- it was recorded and is
shown to the human; what it does not do is continue the loop. `proceed` is
handled the same way in either direction, with
`tool_error_json("proceed_recorded", ...)` as its result; no tool function
runs for either.

How the reply is read, from its tool calls only (the prose is the report,
not the decision):

| reply | end reason | `TellOutcome` |
|---|---|---|
| `proceed(proceed: true)` and no `blocking_question` | `GuardProceeded` | continue the loop, `max_turns` counting as before |
| `proceed(proceed: false)`, or neither call | `GuardStopped` | exit 1, with a hint naming `attini tell` |
| `blocking_question(...)`, with or without `proceed: true` | `GuardQuestion` | exit 1, the question printed in full |

A `proceed: true` call alongside a `blocking_question` is read as a
question: a question cannot be answered by something that runs without an
answer, and the two cannot be "both" in one reply. A reply with neither
call is a report and nothing more; it is `GuardStopped`, because a report
that does not say whether the plan may run is not a yes.

Neither call executes anything: the reply's tool calls are all withheld
the same way as the first round's, and each gets a synthetic result saying
what it was for (`awaiting_human` for a question, `proceed_recorded` for a
proceed answer). The rest of the turn, after `GuardProceeded`, runs with the
normal tool definitions and no guard; it does not report again before each
call.

`ends_with_question` is `trim_end().ends_with('?') || trim_end().ends_with('？')`
applied to the response's `content`. It is a substring check over prose,
not a classification: a reply such as "Shall I run the tests? No, I will
just do it." counts as a question. The rule is written into the guard's
reason for being; a reply that is a question but runs tools anyway is
handled as today, which is what the exemption is for.

### `blocking_question` and the console

`blocking_question` and `proceed` are built-in tools alongside
`read`/`patch`/`command`. They are offered only when the guard is on and
only for the reply after a withheld round: with the guard off they are not
in the tool definitions at all, so a model cannot call them and be given an
`unknown_tool` error, and on the ordinary rounds before a withheld round
they are not offered, so the first response cannot ask. Changing the tool
definitions between rounds is unlike today's loop, which builds
`build_tool_defs()` once per invocation; the reply's list is built once for
it and the ordinary list restored after `GuardProceeded`.

A `blocking_question` reply prints, after the prose:

```text
attini: the model is waiting for an answer [session NAME]:
  <question>
  1. <option>        <- recommended
  2. <option>
attini: answer with `attini tell -s NAME '<answer>'`
```

stdout carries the model's prose as it does for any reply; the block is
stderr, next to the other `attini:` diagnostics, so a caller scraping stdout
is not given text that is not the assistant's. `attini last` prints the
assistant prose of the last turn and the pending block, using the same
renderer as the live run.

### What a reader sees

`InvocationEndReason` gains:

```rust
GuardStopped,
GuardQuestion,
```

written as `guard_stopped` and `guard_question`. `GuardProceeded` is not
written to the session: the invocation continues and ends with one of the
existing reasons. A stopped or questioned turn therefore has an
`InvocationEnd` saying so instead of `completed`.

`resume_prompt_for` gains one case, for `GuardStopped`. `attini approve` on
such a session does not fall through to the plain `RESUME_PROMPT` ("Continue
from where you left off") because that would send the withheld calls back to
the model as a resume of work it was told to hold:

```rust
Some(InvocationEndReason::GuardStopped) =>
    "Your last response was held by the guard: the tool calls you proposed \
     were not executed. It is not yet clear whether the human wants them run; \
     do not resume them unless the human's previous answer asks to. Continue \
     what the human asked, or ask if you need to.",
```

`GuardQuestion` resumes with the plain `RESUME_PROMPT`: the model is
waiting for an answer, and `approve` with no answer is the human saying
"go on". A fresh `attini tell` is unaffected by either: it appends the
human's prompt as a new `User` record, so the model reads the answer first
and replies to it, and the guard then runs on that reply's calls as it does
for any first response -- withheld for a report unless the reply ends with a
question.

### `--no-guard`

`attini tell --no-guard PROMPT` and `attini approve --no-guard` set
`report_before_tools: false`. Each command's `--help` has a line:

```text
--no-guard  Do not hold the model's tool calls for a report and a
            proceed/stop reply. The turn runs its calls directly.
```

No environment variable. A turn that runs without the guard is a property
of that turn's command and a mistake only in that invocation, so the way to
state it is on the line that starts it, where it is read, rather than in the
environment that outlives the terminal. The default does not depend on
whether stdout is a terminal: a piped `tell` gets the same guard as one at a
prompt.

### The guard's prompt

The system prompt gets one paragraph when the guard is on. It says: when
proposing tool calls for the first time in a turn, do not call them
immediately -- state what you know, what you plan to do and what is
unclear -- and if something cannot be settled from the workspace and the
human's instruction, call `blocking_question`; otherwise call
`proceed(proceed: true)` to carry out the calls, or `proceed(false)` to
leave them for the human.

The paragraph is a constant; the two tools' descriptions are what carry the
shape. The exact wording is a detail for the implementation and is
expected to change; the design is the order (report, question, proceed)
and the mechanism (`proceed`'s argument is the gate).

## Alternatives

**Run the guard every time, with no `--no-guard`.** Then no flag has to be
remembered and no existing invocation behaves differently from the new
default, but there is no way to say "just run it": a one-shot `tell` at a
prompt, a script that knows the answer, or a human who has already looked
at the plan pays a round trip and perhaps a question every time. The
proposal prefers a guard that is on by default with an escape typed on
purpose, over an unconditional one; the cost is one more flag in the help
of two commands, and the escape is not part of the contract the guard is
about.

**Hold only the side-effecting calls (`patch`, `command`) and let reads
run.** Less friction, since a read leaves the workspace as it was. But the
report is then written after the model has already seen the files, and
"what it expected to find" no longer carries any information: the model
reports what it read rather than what it thought. It also splits one
question -- may this plan run -- into two checkpoints, or one checkpoint at
a place chosen by the model.

**Stop after the report and let the next `attini tell` be the yes.** No
reply that can continue the loop; simpler, and nothing that can be read as
permission to act. But every `tell` would then be two commands and one
human step for work that needed no decision, and the most common case of
"no question, go ahead" would need the human to copy the plan back.

**Answer the question inside the same turn through a tool result.** The
human could answer `blocking_question` and the loop would continue in the
same process. `attini tell` prints no prompt for input, and adding one would
put an interactive prompt into a program built to be run from scripts and
another agent; the answer arrives as the next `attini tell` instead, which
keeps the model's question and the human's answer as two ordinary records.

**Only strengthen the prompt, no code.** One paragraph asking the model to
report and ask before acting. It costs nothing and cannot break a turn; it
also cannot be checked, and when it is not followed there is no record that
it was asked to. A guard that withholds the calls has a record, a reason for
the stop, and a prompt that can be rewritten without changing it.

## Open questions

Should the reply's decision be a `proceed` tool or a fixed marker line, such
as `PROCEED` on a line of its own in the prose? A tool call is parsed the
way every other decision in the session is recorded (a `tool_calls` entry)
and cannot be forged by a paragraph that happens to mention a word; a
marker is one less tool definition for the model to learn. The tool is the
design; the question is whether a real model follows the "parse only the
tool calls" rule reliably enough, and whether a model that is not given a
choice of tools reliably picks `proceed(true)` over merely replying.

What `ends_with_question` should do about a reply that is a question in one
sentence and a plan in the next, either ending with `?` or not? The
substring check is fixed and visible; whether it should be a regular
expression over the last sentence only, or the model's own `blocking_question`
call, is what a run with real prompts will tell.

Is one withheld round the right number? An amendment after a
`GuardProceeded` is possible, but a reply to a human's answer that also
contains tool calls would have been withheld once and executed without
checking if the model simply said `proceed: true`. Repeating the guard after
a reply to a question is the design's open edge; whether it is needed
before the first real run, or becomes clear after it, is not settled here.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
