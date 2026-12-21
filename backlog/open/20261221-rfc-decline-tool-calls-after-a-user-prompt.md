# RFC: decline the tool calls of a turn that began with a human prompt, so the model reports and waits for the human

## Summary

A turn that starts with a `User` record (a fresh `attini tell`, or an
`attini approve` that has no pending call to run) is started by the human,
not continued by the model. The model's `tool_calls` in the first response
of such a turn are declined: none is executed, no approval is pending, and
each is answered with a synthetic `tool` result saying the tool was not run
because the human started this turn with a prompt, and asking the model to
report where the work stands and ask the human what to do. The rest of the
turn is the model's reply to that result -- the human's question answered,
with the decline in the transcript -- and the turn ends as `Completed`. The
human then decides: their next `tell` is another prompt and is declined the
same way, and the tool calls that do run are the ones that come with a
pending call to approve.

The transcript is an ordinary one: the `User` record has no flag for it, no
end reason is added, and the `tool` result is the only mark.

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

`attini tell --ask`
([20261221-rfc-report-back-and-ask-before-tool-calls](20261221-rfc-report-back-and-ask-before-tool-calls.md))
is not this. That flag is a deliberate choice by the human to get an
answer-only turn with no tools at all. This RFC is about the human not
having to put a flag on a prompt to be answered: the turn is still one
where the model *may* work, once the human says so, and until then the
model reports and asks.

## Design

### Which turns are declined

One rule: a turn in which this invocation appended a `SessionRecord::User`
(the `Continuation::Prompt` arm of `drive`) does not execute any tool call
of that turn. Nothing is screened per tool and no kind is special-cased: it
is the turn that is declined.

- `attini tell "..."`, with or without `--stdin` or `--image`, arrives as
  `Continuation::Prompt` and is declined.
- A pending-free `attini approve` normalises into `Continuation::Prompt`
  (`resume_prompt_for` text, or `RESUME_NUDGE_PROMPT` when the model
  answers with nothing) and is declined the same way -- the human has not
  approved anything, they have only said "go on".
- A pending `attini approve` (a `pending.json` exists) is not a prompt: the
  human is approving the parked call. It runs, and the turn runs with its
  tools as today.
- `Continuation::Retry` of a transport failure appends no `User` record,
  so nothing is declined and the previous request is re-issued unchanged.

`TellConfig` gains no field and the CLI no flag: the decline is a property
of how the turn begins, not an option.

### What happens to the calls

The response is recorded as an `Assistant` record and its content is
printed as today. The calls are not executed, no `Pending` is built, and
none of the approval prompts or suggested rules is printed. Each call, in
call order, is answered with a `tool` result through the same `append_tool`
the executor uses:

```json
{"error":"tools_declined","message":"the human started this turn with a prompt, not an approval, so the tool was not run. Report where the work stands and ask the human what to do, then wait for the reply."}
```

The `ToolCallGate` (`turn_tool_call_limit`, `tool_call_rate`,
`session_tool_call_max`) is not consulted, because nothing is run. The
message gives the model no work to do, so the loop ends the turn there
rather than calling the model again: one response, one set of declined
calls, `Completed`. That is the report-and-ask turn promised above: the
human is not left watching the model call tools again to be declined again.

Unlike the `--ask` turn, the tool definitions stay in the request: the
model is told not to call tools, not prevented from calling them, and a
turn with no tool definitions cannot make the call that the transcript
needs to show as declined.

### The prompt note

One sentence is appended to the system message, `TOOLS_DECLINED_PROMPT`:
after a prompt from the human, tool calls are not run until the human
approves; the first response reports where the work stands and asks what
to do, and a tool call is answered with a decline. The `tool` result above
is the hard part; the sentence is what lets a model obey without calling a
tool first to find out.

### Recorded and reported

The decline is recorded by the `tool` results, and only by them: the model
sees them as part of the conversation the same way it sees any tool result.

- The `User` record is the ordinary `SessionRecord::User`; it is not
  distinguishable from one that was not declined.
- `InvocationEndReason` is `Completed`; no value is added.
- `resume_prompt_for` and `normalise_pending_free_approve` are unchanged.
  An `attini approve` after a declined turn is a pending-free approve
  (the human said "go on" only), so it is declined again -- the reply to
  the model's question that allows tools is the one that comes with a
  pending call to approve, or with `tell` after the model has reported.

Nothing shows on the human's screen about why a call did not run; the
`tool` result is in the transcript, and `attini status` does not change.

## Alternatives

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
fixed. The rule is about the turn, not a list of safe kinds.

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

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
