# RFC: let one session carry its conversation into a `tell` run elsewhere

## Summary

A new subcommand, `attini log` (session-scoped like `status` and `ask`),
prints the visible turns of a session -- human prompts and assistant replies,
without tool calls or their results -- as plain text. That text is what a
`tell --stdin` run in another repository consumes, so handing work between two
sessions becomes a pipe instead of a copy-and-paste:

```shell
attini -s main log --last 3 | (cd ../noflate && attini tell --stdin \
    "Here is what we settled in the other repo. Continue.")
```

Nothing about permissions changes: the log is printed by the human's
own shell, from a session the human already owns, to a process the human
starts. The receiving `tell` runs its own permission rules, in its own
workspace, exactly as it does today. The item is about giving the hand-off a
fitting form, not about relaxing a boundary.

## Motivation

The two sessions are paired -- a library and its replacement -- and work moves
between them. A finding on one side is a premise on the other: "the header
format must be byte-identical under a window of 15 bits, here is why", and the
other session needs to know it before it can decide anything.

Today that hand-off is a human selecting text in one terminal, copying it, and
pasting it into the next `tell` prompt. It is repeated often enough to be
annoying, and it is lossy in a way that is hard to see: the pasted text is the
assistant's prose with the tool calls and results removed by the human's
judgement, so what the other session is told is a paraphrase of what was said,
and nobody can tell afterwards which lines came from the log and which
were the human's framing.

`attini tell --stdin` already exists and takes text until EOF, so the receiving
half is solved. What is missing is the printing half: there is no way to get a
session's conversation out as text without opening `conversation.jsonl` and
decoding it by hand. `attini ask` will summarise a session, but a summary is a
model's compression of the conversation rather than the conversation, which is
exactly the thing the hand-off wants to keep.

## Design

### The command

```shell
attini log [--session NAME] [--last N]
```

It is a third session subcommand beside `status` and `ask`, reading
`.attini/<NAME>/conversation.jsonl` and writing to stdout. It prints in
timestamp order:

- every `user` record, as its `text` (and, when it carries images, a line
  naming them by media type and sha256, never the bytes);
- every `assistant` record, as its content;
- nothing for tool calls or tool results.

Each turn is prefixed with who spoke (`user:` / `assistant:`) and separated by
a blank line, so the receiving model can tell the two apart without the
message being restructured into a format it has to be taught.

`--last N` keeps the most recent `N` user turns plus the assistant turns that
followed them. Without it, the whole session is printed. The output is plain
text and nothing else: the command exists to feed a pipe, and a
machine-readable form is something to add when a caller that wants one exists,
not something to guess at now.

Two options were considered and left out for now, each to be added when it is
needed rather than ahead of that: `--since TS`, because `--last N` covers the
hand-off that motivated the item, and `--json`, because the only consumer
today is `tell --stdin` and it takes text.

### What is not printed

The command is read-only and does not touch the model.

- Tool calls and tool results are omitted. A tool result is a program's output
  -- a file, a diff, a command -- and a session in the other repository cannot
  run it again; what it needs is the conclusion the other session drew from
  it, which is the assistant's prose. Keeping `command` output out also keeps a
  log from carrying a secret a command happened to print.
- Summaries are omitted. A compaction summary is the model's own text and
  already part of the history the other side is being handed; the receiving
  session can summarise for itself.
- Pending approvals and invocation boundaries are omitted. They are state, not
  conversation, and crossing them into another session is what this RFC is
  deliberately not doing.

### What the receiving end does

The output is fed to `attini tell --stdin`, which already puts standard input
into the prompt alongside the question. Nothing in `tell` changes. The
receiving session runs its own `permissions.jsonl`, its own read and write
rules, its own approval flow, in its own workspace, and the log is just
words in a prompt -- it grants the incoming session nothing, the same way a
pasted paragraph never did.

### The permission question

This is the part that makes the item worth an RFC rather than a bug.

A session's `conversation.jsonl` records what the model asked and what it was
allowed to do, including the paths it read and wrote and the commands it ran.
Printing the log could therefore expose the boundary it was granted in
one repository to a session that is not under that boundary. Three things keep
that from being a permission-model change:

1. **The print is the human's own.** `log` runs in the terminal of the
   person who owns the session directory; it is an unsandboxed read of data
   the person can already `cat`. It asks nothing of permissions because it
   crosses no boundary that permissions guard -- those guard the *model*, not
   the operator's own view of their data.
2. **The receive grants nothing.** The log arrives as prompt text. The
   other session's rules decide what it may do with whatever the text says;
   an unfamiliar path in the log is still a path its own rules refuse.
3. **Nothing is sent over a wire.** The path is a local pipe. The log
   becomes input to a process the human started, with the same trust the
   prompt typed beside it has.

So the design keeps the permission model where it is: no `session` rule, no
`log` permission kind, and no check that the receiving workspace permits
what the sending one did. That intent is the explicit non-goal below.

That leaves the narrower question the alternative section argues: should
`log` refuse to print a session whose grants the human did not just
reaffirm? The answer here is no, for the reason in 1: the tool prints what its
invoker can already read. A permission system that stops a person from reading
their own record is not protecting the model, it is protecting the person from
themselves at the cost of the feature, and the feature is a convenience for
the person.

### Where it lives

`src/session_cmd.rs`, beside `run_status` and `run_ask`, reading through the
same session loader. The output format is a constant there; the sans-I/O core
is untouched, because printing a log is all I/O. The command is in `main.rs`
among the session subcommands and follows their argument shape (`--session`,
`--json` in `status` and `ask` today).

## Alternatives

An option on `tell`, `--from-session OTHER`, that pulls the other session's
turns into this prompt: it skips the pipe but makes `tell` read a second
session directory, which means `tell` would have to know which rules of the
other session apply to what it reads and how to represent the boundary in its
own prompt -- the permission question the section above just answered by
keeping the two apart. The one-process form is the one that needs no such
question.

A `tell --last` that attaches the previous turn's text: closer to the
copy-paste it replaces, but it only ever carries one turn, hides the choice of
what was carried, and does not help when the hand-off is the last five minutes
of work. `attini log --last N` is the general version of the same idea, and
the human can still choose to pipe one turn.

Letting `read` open `conversation.jsonl` and letting the model pick which
lines to relay: the model would then decide what crosses the boundary, and
the session record becomes a path the model can be asked to read. That is the
permission model change this RFC is against: the conversation should cross
because the human asked for it, not because a model chose to look at the log.

Writing the log to a file and having the other side `read` it: it needs
a place to write and a cleanup, and the pipe is the same bytes with neither.

## Open questions

Should the output include the human prompts, the assistant replies, or both?
Both. A hand-off that carries only replies loses the question that made the
reply mean something, and a hand-off that carries only prompts loses the
answer.

What is the unit of `--last N`? User turns, with the assistant turns after the
last kept user turn included. A user turn is what a human typed, and it is
the only boundary a reader can count without knowing how the model sliced the
conversation.

How much can be printed before the receiving request is too large? That is
the receiving side's problem, and `--last` is the knob: `log` has no
cap of its own, because a cap here would silently drop the oldest turn when
the newer ones are the ones the human chose.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
