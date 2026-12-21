# RFC: `attini tell --ask` runs a turn that cannot call tools, so the model answers or asks

## Summary

`attini tell --ask` (short `-a`) makes one turn with no tool calls
allowed. The request sent to the model carries no tool definitions at all,
so the model cannot call a tool, and the turn is a single response: the
assistant's reply, or a question to the human. The reply is what the human
reads; its end is recorded as `answer_only` rather than `completed`, so a
reader can see the turn did nothing to the workspace. The flag is off by
default, so `attini tell` without it behaves exactly as it does today.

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

`InvocationEndReason` gains one value:

```rust
AnswerOnly,
```

written as `answer_only`. The turn ends with it whether the reply is prose,
empty, or (ignored) a tool call; the reason says the turn was a no-tool
turn, not whether the model answered well. It is distinct from `Completed`
so `attini status` and the RFC on recording a signal-interrupted turn can
tell a turn that ran no tools apart from one that could have; no reader
changes its behaviour on it today.

`TellOutcome` gains no new case: the turn exits with `EXIT_OK` as a
completed turn does, since nothing failed.

`resume_prompt_for` gets no case for `AnswerOnly`: `attini approve` on such
a session falls into the plain `RESUME_PROMPT` ("Continue from where you
left off") as it does for `Completed`. That is the right thing here -- an
answered question followed by `approve` is the human saying "now act on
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

**A separate subcommand, `attini ask`.** `attini ask` already exists and
means something else: a summariser-model read-only question about the
session's state. `--ask` is a turn in the conversation with the model that
is acting, so it belongs on `tell`, which is the command that starts a turn.

**A prompt instruction that says "do not call tools" with the tools still
defined.** Cheapest to implement, but the tools are still in the request,
so the model can call one and the cost is a turn of unwanted calls or a
retry. Not sending the definitions is the one form of "no tools" the model
cannot ignore, and the reply still has to be handled if a model emits a
`tool_call` anyway.

## Open questions

Should a reply that ends with a question (prose, no tool call) be recorded
differently, or printed differently, so the human can see the model is
waiting? There is no mechanism here to distinguish a reply that asks from
one that states; the question is whether the turn should carry a flag, or
be left as ordinary prose that happens to end in `?`.

Is `--ask` useful enough on its own, or does it need a follow-up that
continues the turn once the human has answered? The next `attini tell` is
that follow-up as today; the question is whether the `User` from `--ask`
and the `User` from the next `tell` should be distinguishable in the
transcript beyond the `AnswerOnly` end reason between them.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
