# RFC: `attini log` -- look back at a session's conversation from the shell

## Summary

The subject is *looking back at a conversation from outside* -- reading a
session's visible turns as plain text from the shell. The hand-off from one
session to a `tell` run in another repository is one use of that, the one that
motivated it, but it is not the definition; the item is the printing half,
and the receiving half (`tell --stdin`) already exists.

A new subcommand, `attini log` (session-scoped like `status` and `ask`),
prints the visible turns of a session -- human prompts and assistant replies,
without tool calls or their results -- as plain text. It is a read-only view
of records that are already on disk, at the same distance from the session as
`git log` is from a repository: a human looking at what happened.

So handing work to another session becomes a pipe instead of a copy-and-paste:

```shell
attini -s main log --last 3 | (cd ../noflate && attini tell --stdin \
    "Here is what we settled in the other repo. Continue.")
```

Nothing about permissions changes: the log is printed by the human's
own shell, from a session the human already owns, to a process the human
starts. The receiving `tell` runs its own permission rules, in its own
workspace, exactly as it does today. The item is about giving looking back a
command, not about relaxing a boundary.

## Motivation

The reason this item exists is *looking back*. A session's history sits in
`.attini/<NAME>/conversation.jsonl` and there is no command that shows it.
`attini status` is counts and lock state; `attini ask` is a model's summary.
To see what was actually said, you open the JSONL and decode it by hand -- and
the record carries tool calls, tool results, approvals, token counts and
compaction summaries mixed in with the turns, so the conversation is not even
the obvious part of the file.

The hand-off between sessions is the occasion that makes this urgent, not the
scope. Two sessions are paired -- a library and its replacement -- and a
finding on one side is a premise on the other: "the header format must be
byte-identical under a window of 15 bits, here is why". Today it is done by
selecting text in one terminal, copying it, and pasting it into the next
`tell` prompt. That is repeated often enough to be annoying, and it is lossy
in a way that is hard to see: the pasted text is the assistant's prose with
the tool calls and results removed by the human's judgement, so what the
other session is told is a paraphrase of what was said, and nobody can tell
afterwards which lines came from the log and which were the human's framing.

`attini tell --stdin` already exists and takes text until EOF, so the receiving
half is solved. What is missing is the printing half, and that half is not
tied to the hand-off: `attini log` is worth having whether or not anyone pipes
it somewhere. `attini ask` will summarise a session, but a summary is a model's
compression of the conversation rather than the conversation, and looking at
the record yourself should not need a model.

## Design

### The command

```shell
attini log [--session NAME] [--last N]
```

It is a third session subcommand beside `status` and `ask`, reading
`.attini/<NAME>/conversation.jsonl` and writing to stdout. Its job is to be
`git log` for a session: the same read of history from the shell, nothing
written, nothing run, no model. It prints in timestamp order:

- every `user` record, as its `text` (and, when it carries images, a line
  naming them by media type and sha256, never the bytes);
- every `assistant` record, as its content;
- nothing for tool calls or tool results.

Each turn is prefixed with who spoke (`user:` / `assistant:`) and separated by
a blank line, so the receiving model can tell the two apart without the
message being restructured into a format it has to be taught.

`--last N` keeps the most recent `N` user turns plus the assistant turns that
followed them. Without it, the whole session is printed. The output is plain
text and nothing else: a machine-readable form is something to add when a
caller that wants one exists, not something to guess at now.

Two options were considered and left out for now, each to be added when it is
needed rather than ahead of that: `--since TS`, because `--last N` covers the
common case, and `--json`, because the consumer today is a terminal and
then `tell --stdin`, and both take text. Both are ordinary additions to a
`git log`-shaped command and neither would change the shape of this design.

### What is not printed

The command is read-only and does not touch the model.

- Tool calls and tool results are omitted. A tool result is a program's output
  -- a file, a diff, a command -- and a session in the other repository cannot
  run it again; what it needs is the conclusion the other session drew from
  it, which is the assistant's prose. Keeping `command` output out also keeps a
  log from carrying a secret a command happened to print.
- Summaries are omitted. A compaction summary is the model's own text and
  already part of the history the other side is being handed; the receiving
  session can summarise for itself. A person reading the log is in the same
  position: they want the turns, not the model's digest of its own turns.
- Pending approvals and invocation boundaries are omitted. They are state, not
  conversation, and they are not part of looking back; the ones that matter
  to the session in hand are what `attini status` prints.

### What the receiving end does

The output is fed to `attini tell --stdin`, which already puts standard input
into the prompt alongside the question. Nothing in `tell` changes. The
receiving session runs its own `permissions.jsonl`, its own read and write
rules, its own approval flow, in its own workspace, and the log is just
words in a prompt -- it grants the incoming session nothing, the same way a
pasted paragraph never did.

### The permission question

This is the part that makes the item worth an RFC rather than a bug, and it is
about the hand-off, not about `log` on its own: printing your own session's
turns to your own terminal asks nobody anything.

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
what the sending one did.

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

Nothing at all, and keep `cat conversation.jsonl`: rejected. The file is
JSONL with records for tool calls, results, approvals, token usage and
summaries; the conversation is a subset of it, and reading it by hand is the
thing this item exists to stop.

A `tell --last` that attaches the previous turn's text: closer to the
copy-paste it replaces, but it only ever carries one turn, hides the choice of
what was carried, and does not help when the hand-off is the last five minutes
of work. `attini log --last N` is the general version of the same idea, and
the human can still choose to pipe one turn.

Letting `read` open `conversation.jsonl` and letting the model pick which
lines to relay: the model would then decide what is worth looking at, and the
session record becomes a path the model can be asked to read. That is the
permission model change this RFC is against: the conversation should be seen
because the human asked for it, not because a model chose to look at the log.

Writing the log to a file and having the other side `read` it: it needs
a place to write and a cleanup, and the pipe is the same bytes with neither.

## Open questions

What is a turn, for `--last` to count? A `user` record, and any `assistant`
records between it and the next `user` record belong to that turn. This is the
only boundary a reader can count without knowing how the model sliced the
conversation. Assistant records before the first `user` record belong to no
turn; they are kept when the whole session is printed and dropped by
`--last`, because they answer nothing the reader asked.

How much can be printed before the receiving request is too large? That is
the receiving side's problem, and `--last` is the knob: `log` has no
cap of its own, because a cap here would silently drop the oldest turn when
the newer ones are the ones the human chose.

Should the command be called `tail` rather than `log`? The slug
(`20261214-rfc-log-session-conversation`) names the subject, not the command,
so the name is still open. `log` reads as a write, not a read -- but `git log`
is the read of a log, and that is the register the command is in. `tail` is
what the human reaches for on a JSONL file, but `tail` usually means a
byte/line window, and this prints "the last N turns", not lines. Decision
pending.

Should `--last N` be the only form, or should a bare `--tail` (no N) exist?
The RFC currently says `--last N` only.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
