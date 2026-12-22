# RFC: `attini tell --ask` runs a turn that cannot call tools, so the model answers or asks

## Summary

`attini tell --ask` (short `-a`) makes one turn with no tool calls
allowed. The request sent to the model carries no tool definitions at all,
so the model cannot call a tool, and the turn is a single response: the
assistant's reply, or a question to the human. The reply is what the human
reads; nothing is recorded differently, because a turn that ran no tools
and made one response differs from an ordinary turn only in its request.
The flag is off by default, so `attini tell` without it behaves exactly as
it does today.

## Motivation

A `tell` today asks the model to answer *and* to go on to act. A response
that is a question ("should I use A or B?") ends up in the same turn as a
tool call, and the tool call runs before the human has seen the question:
`attini tell` does not stop for an answer, so the model either acts on a
guess or its question arrives beside work already done. A human who wants
to ask the model a question, or to hear a plan before any of it is
attempted, has no way to say so: the one built-in way to stop tools is to
take them all away, and there is no such switch.

`attini tell --ask` is that switch, and its shape is deliberately the
simplest one that can be checked: a turn with no tools, one model response,
no loop. It is needed to ask a question in a form the model cannot answer by
acting, and the human can reply with a normal `tell` once it has been
answered.

## Design

### The flag

`attini tell --ask` / `-a`:

```text
-a, --ask  Answer-only turn: run no tool definitions, so the model can only
           reply (or ask). Its answer is the whole turn; nothing is executed.
```

`TellConfig` gains `answer_only: bool`. The flag is off unless given, and
there is no environment variable: it changes one turn's request, which is a
property of the command line that starts the turn, not of the shell it runs
in. `attini approve` does not have the flag: `approve` is the command whose
job is to run something (a pending call, a resume), and a turn that runs
nothing is a `tell`. No change for a `tell` that is not given the flag,
including one that has a prompt, `--stdin`, or `--image`.

### What the turn does

`drive`, when `cfg.answer_only` is true:

1. `build_tool_defs()` is not called and `ChatRequest` is built without
   `.with_tools(...)`, so the request has no `tools` field. A model that
   ignores the API and emits a `tool_call` anyway is handled by the rule
   below rather than by trusting the model to obey.
2. The turn's prompt is appended as a `User` record as it would be for any
   `tell` (a fresh prompt; `--stdin` and `--image` are applied the same
   way). The pre-prompt compaction pass is unchanged.
3. One model call is made, with the pre-existing messages plus that
   `User` record. No loop: the response, whatever it is, is the end of the
   turn. `max_turns`, `turn_tool_call_limit`, `tool_call_rate` and
   `session_tool_call_max` are not consulted because no tool is admitted.
4. The response is recorded as an `Assistant` record exactly as today, its
   prose is written to stdout, and its `usage` is recorded. If the model
   returned `tool_calls` despite having no tool definitions, they are
   recorded as part of the `Assistant` record as they are today and every
   one of them is answered with `tool_error_json("tools_not_allowed", ...)`
   and a `ToolApproval` of `Reject`, through the same
   `repair_orphaned_tool_calls` path as any other synthetic result. No tool
   function is executed in this turn.

### What is recorded and reported

Nothing is added to the records. The `User` record of an `--ask` turn is
the same `SessionRecord::User` as any other, and no flag on it says the
turn was a question: the model sees the conversation the same way whether
the previous prompt was an `--ask` or a `tell`, and the next `tell` is the
answer to whichever it was.

No end reason is added for the turn either: a one-response, no-tool turn
ends as `Completed` like any other turn that produced an answer. A reason
of its own could record that the last turn was run with no tools, but
nothing would act on the difference (the RFC on recording a
signal-interrupted turn adds end reasons where a later reader has to tell
what happened, and an `--ask` turn has nothing to tell -- it did not fail,
was not cut off, and the human who ran it knows), and a value added to
`InvocationEndReason` costs every reader's match for that nothing. The
`InvocationStart` breadcrumb on stderr and the transcript do not change.

`TellOutcome` gains no new case: the turn exits with `EXIT_OK` as a
completed turn does, since nothing failed.

`resume_prompt_for` gets no case: `attini approve` on a session whose last
turn was `--ask` falls into the plain `RESUME_PROMPT` ("Continue from where
you left off") as it does for `Completed`. That is the right thing here --
an answered question followed by `approve` is the human saying "now act on
it".

### The model's prompt

When the turn carries no tools, the system prompt gains one sentence in
place of the paragraph that describes the tools: this turn has no tools, so
answer the question in words, and if something is genuinely the human's to
decide, ask. The turn's request is otherwise the conversation as it
stands, so the model sees what the session has done so far and its own
previous replies.

The sentence is a constant, `ANSWER_ONLY_PROMPT`, appended only for an
`--ask` turn. The exact wording is for the implementation; the design is
that the model is told the absence of tools is deliberate, not a failure of
its instructions to use them.

## Alternatives

**Decline a first response that calls tools without content**
([20261221-rfc-decline-tool-calls-after-a-user-prompt](../closed/20261221-rfc-decline-tool-calls-after-a-user-prompt.md)).
That RFC is the default-on complement: on every `tell` turn a first response
with nothing said before its calls is declined, so the model has to say
what it understood before acting. It needs no flag and covers the question
the human did not expect to have to flag; `--ask` remains the case where
the human wants the turn to have no tools at all.

**A `tell` flag that stops after the first response even when tools are
available (withhold `tool_calls`, report and ask, a `proceed` gate).** The
richer design: the model reports a plan, asks a `blocking_question` with
options, and a `proceed: true/false` reply decides whether the rest of the
turn runs. It reads more like a conversation, but the decision on a reply
is a judgement -- which cell of prose is a question, whether a `proceed`
call beside a question wins, what a reply with neither call means -- and
the rules have to be written down and cannot be checked by the model that
is being held. A turn with no tools, one response, and no reply to parse
has no such cells. The richer guard can be proposed again on top of this if
it is still wanted after `--ask` has been used.

**Always require a report before tools / no flag.** Then every turn pays
for a report and maybe a question, and there is no one-shot way to act.
With `--ask` the default stays "act", which is what today's scripts and
prompts already expect.

**A separate subcommand, `attini ask`.** `attini ask` meant something else
(a summariser-model read-only question about the session's state) and has
since been removed, see
[20261222-rfc-remove-ask-command](../closed/20261222-rfc-remove-ask-command.md).
`--ask` is a turn in the conversation with the model that is acting, so it
belongs on `tell`, which is the command that starts a turn.

**A prompt instruction that says "do not call tools" with the tools still
defined.** Cheapest to implement, but the tools are still in the request,
so the model can call one and the cost is a turn of unwanted calls or a
retry. Not sending the definitions is the one form of "no tools" the model
cannot ignore, and the reply still has to be handled if a model emits a
`tool_call` anyway.

## Open questions

Should a reply that ends with a question, in prose and with no tool call,
be treated specially -- recorded or printed as a question rather than as a
reply? Decided: no. A reply is a reply, whether or not it ends in `?`;
there is nothing to parse, and the `--ask` flag is what says the human wants
an answer rather than an action.

Should the `User` record of an `--ask` turn be distinguishable, in the
transcript, from the `User` record of a `tell` that came before or after
it? Decided: no. The record is the same `SessionRecord::User`; the turn is
what the records between `InvocationStart` and `InvocationEnd` are, and
nothing acts on the difference. Whether the turn should end with an
`answer_only` reason was weighed and decided against for the same reason
(see Design).

## Outcome

Rejected. The flag is not expected to be used much, and needing to spell out
a fine-grained flag every time is poor usability: a turn that behaves
differently only because the human remembered `--ask` asks more of the human
than it gives. The decline on the first response already covers the
unexpected-question case without a flag, and a question in the reply is left
to the model's own choice of words.
