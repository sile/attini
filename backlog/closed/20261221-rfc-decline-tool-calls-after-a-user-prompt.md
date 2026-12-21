# RFC: decline a first response that calls tools without saying anything, so the model reports and waits for the human

## Summary

A turn that starts with a `User` record (a fresh `attini tell`) is started
by the human, not continued by the model. When the model's first response
of such a turn carries `tool_calls` and no content -- it calls a tool
without saying what it understood or what it is about to do -- the calls
are declined: none is executed, no approval is pending, and each is
answered with a synthetic `tool` result saying the tool was not run
because the human started this turn with a prompt, and asking the model to
report where the work stands and ask the human what to do. The model is
then called once more and reports: it answers the question, says what it
understands and what it would do, and asks the human what to do. The turn
ends as `Completed` when the report has no tool calls.

A first response that has content is *not* declined: the content is the
model's reading of what the human said, and a human who reads it can
notice a misunderstanding before the calls run. One sentence is enough
-- any words are a large improvement over silence, and the rule does not
demand a detailed plan. The rule is time *what* without *why*, not
*calling a tool at all*.

The human then decides. Nothing about the transcript is special: the `User`
record has no flag, no end reason is added, and the `tool` result is the
only mark.

## Motivation

The human's job in a session is to be told and to decide. The model's job
is to work, and left alone it works: a `tell` prompt is one message among
many, and the model answers it by continuing the task rather than by
reporting on it. When the human typed a question or an instruction in the
middle of the work and waited for an answer, the model does not answer: it
calls a tool. With a tool that is approved automatically (`read`,
`list`, `search`, an auto-approved patch) the call runs before the human
has read the reply, and the turn goes on with work the human did not ask
to start. With a tool that needs approval, the turn stops at an approval
prompt in the middle of the human's question, so the question is left
unanswered and the report never comes.

This was reported from a session (2026-12-21). The human had just been
shown an approval prompt and typed a question:

```text
(main) [10]> attini tell "mada tyousa phase? mosi syuusei phase  nara branch wo kitte"
[tell] model=deepseek-flash session=main ctx=63673
[repair] cancelled unanswered tool_call call_00_jEGamQOL5NJBCM5lUkIT1694 (left unapproved)
[repair] inserted 1 synthetic tool result(s) for unanswered tool_call(s)

[command] approval required
command preview: bash -c 'git checkout -b fix/eof-session-reap'
suggested rule (fold into the next approve):
  attini approve --grant session      # allow bash -c (session-local)
```

The model called `bash -c 'git checkout -b fix/eof-session-reap'` before
answering, and the turn stopped with the question unanswered and a new
approval prompt in its place. (`[repair]` lines appear because the human
had answered the previous prompt with `tell` rather than `approve`; a
`tell` with no previous pending produces the same shape -- a `tool_call`
and an approval prompt, no reply.)

The same applies to a plain work order (`attini tell "fix the bug in
src/foo.rs"`). A model that has not shown its reading of the order -- what
it understood and what it means to do -- and calls a tool first leaves the
human no chance to notice a misunderstanding until the tool calls (and
their changes) are already in front of them. The first response has to say
something.

`attini tell --ask`
(`20261221-rfc-report-back-and-ask-before-tool-calls`)
is not this. That flag is a deliberate choice by the human to get an
answer-only turn with no tools at all. This RFC is about the human not
having to put a flag on a prompt to be answered: the turn is still one
where the model *may* work, once the human says so, and until then the
model reports and asks.

## Design

### Which turns are declined

One rule: a first response with `tool_calls` and empty content, in a turn
that this invocation started with a fresh human prompt (`attini tell`, the
`Continuation::Prompt` arm of `drive`), is declined. A first response with
content is not declined -- its calls run as today, even if the content is
one sentence. Nothing is screened per tool and no kind is special-cased.

- `attini tell "..."`, with or without `--stdin` or `--image`, is
  declined when its first response has no content.
- `attini approve` is unchanged, in all its cases: pending approve executes
  the parked call, and a pending-free approve resumes with its reason-aware
  message, as today. It is not declined.

The source of the continuation has to be carried into `drive`, because a
pending-free `attini approve` is normalised into `Continuation::Prompt`
(`resume_prompt_for` text) before the loop sees it. `Continuation::Prompt`
gains an origin (tell vs approve) or a separate `Continuation::ApproveResumed`
so that the normalised approve stays an `approve`, not a declined turn.

`TellConfig` gains no field and the CLI no flag: the decline is a property
of how the turn began, not an option.

### What happens to the calls

The response is recorded as an `Assistant` record exactly as today (with
its empty content and its `tool_calls`). The calls are not executed, no
`Pending` is built, and none of the approval prompts or suggested rules
is printed. Each call, in call order, is answered with a `tool` result
through the same `append_tool` the executor uses:

```json
{"error":"tools_declined","message":"the human started this turn with a prompt, not an approval, so the tool was not run. Report where the work stands, answer the human's question, and say what you would do next; the human will approve it."}
```

The `ToolCallGate` (`turn_tool_call_limit`, `tool_call_rate`,
`session_tool_call_max`) is not consulted, because nothing is run.

### The report turn

After the declined calls are answered, the loop calls the model again --
this is the report the human asked for. On that call:

- If the model returns a reply with no tool calls, the turn ends as
  `Completed` and the human reads the report (the question answered, the
  understanding of the order, and the plan).
- If the model calls tools again without content, that response is treated
  the same as the first: it is declined too, and the model is called
  again. The retry is not exempt.
- If the model calls tools *with* content (its reading of the situation),
  those calls are executed (or parked for approval) as ordinary calls:
  the content is the report the human needed, and the calls are the work
  that follows it.

The repeated-decline case needs a limit: a model that answers every
decline with another empty call must not loop forever. Consecutive empty
responses that are declined are capped, and hitting the cap ends the turn
(see the open question on the end reason).

### The prompt note

One sentence is appended to the system message, `TOOLS_DECLINED_PROMPT`:
on a turn that starts with a prompt from the human, say what you
understand and what you will do before calling a tool; a first response
that calls a tool without any content is answered with a decline. The
`tool` result above is the hard part; the sentence is what lets a model
obey without calling a tool first to find out.

The note is added by `build_initial_messages`, beside the scratchpad and
batching notes, and only for a `tell`-sourced turn (the origin carried on
the continuation, above). An `approve` never declines a call, so its
request does not carry the note.

### Recorded and reported

The decline is recorded by the `tool` results, and only by them: the model
sees them as part of the conversation the same way it sees any tool result.

- The `User` record is the ordinary `SessionRecord::User`; it is not
  distinguishable from one that was not declined.
- `InvocationEndReason` gains `ToolsDeclined` (`tools_declined`), recorded
  when the decline cap is hit; a turn whose report has no tool calls ends
  as `Completed`.
- `resume_prompt_for` and `normalise_pending_free_approve` are unchanged,
  and `attini approve` keeps its behaviour: it is not a declined turn.

Nothing shows on the human's screen about why a call did not run; the
`tool` result is in the transcript, and `attini status` does not change.

## Alternatives

**Decline every tool call of a first response, content or not.** The
original shape. Rejected: content is the model's reading of the prompt,
and if it has written one the human can already see a misunderstanding;
declining in that case delays the work without adding information.

**A flag on `tell` (`--ask`).** A deliberate answer-only turn with no tool
definitions, for a question the human wants answered in words. Here the
human did not ask for a special turn; they asked something, and the model
should not start work until they have said so. A flag only works when
somebody remembers to type it.

**Withhold the calls without telling the model in the prompt.** The model
learns the rule by failing and may call again on the next turn. The note
is one sentence repeated in every request.

**Let read-only calls through.** The human's question is about the work; a
model that answers it by calling `read` is already the behaviour being
fixed. The rule is about whether the model said anything, not a list of
safe kinds.

**Refuse the whole first response and ask the model to try again with no
tools.** Then the report is an extra model call and the first response's
content and calls are dropped from the conversation. Answering the calls
the model did make keeps it a part of the conversation.

## Open questions

Should each declined call also be recorded as a `ToolApproval` with
`Reject`? A `tool` result is what the model needs; a `ToolApproval` records
a decision by a rule or a human, and here nobody decided. The design above
writes none, so `attini status` and the approval history do not show a
declined call.

Should a declined call count toward `tool_errors` or `tool_calls_by_kind`
in the metrics snapshot? The design above counts neither: nothing was run,
and a declined call is not an error of the tool.

## Outcome

Implemented in 07b3eb2 (merged as fba25d8). `Continuation::Prompt` carries a
`PromptOrigin` (`Tell`/`Approve`), `should_decline_tools` declines only a
`Tell` turn's response with empty content, `build_initial_messages` adds the
`TOOLS_DECLINED_PROMPT` note on `Tell` turns only, and the decline cap is
`MAX_CONSECUTIVE_DECLINES` (3), which stops the turn with the new
`InvocationEndReason::ToolsDeclined`. `append_tool` writes the synthetic
`tools_declined` result and no tool runs.
