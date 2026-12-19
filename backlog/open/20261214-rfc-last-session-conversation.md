# RFC: `attini last` -- look back at a session's conversation from the shell

## Summary

The subject is *looking back at a conversation from outside* -- reading a
session's visible turns as plain text from the shell. The hand-off from one
session to a `tell` run in another repository is one use of that, the one that
motivated it, but it is not the definition; the item is the printing half,
and the receiving half (`tell --stdin`) already exists.

A new subcommand, `attini last` (session-scoped like `status` and `ask`),
prints the last assistant turn of a session -- the model's reply, without the
human's prompt, tool calls or their results -- as plain text. It is a
read-only view of records that are already on disk: a human looking at what happened,
the way `git log` is a human looking at a repository's history.

It prints the end of the session -- the assistant's reply to the last user
turn, and, when the session stopped without one, the state that stopped it
(a pending approval request) -- and nothing more:

```shell
attini last
```

So handing work to another session becomes a pipe instead of a copy-and-paste:

```shell
attini -s main last | (cd ../noflate && attini tell --stdin \
    "Here is what we settled in the other repo. Continue.")
```

Nothing about permissions changes: the conversation is printed by the human's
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

The clearest case is the session that had to stop half-way: it ended on an
approval request, the human came back later (or in another terminal), and
what it was asking for is somewhere in the record. Looking back is how the
human checks what happened before deciding whether to approve, continue, or
start over -- and seeing that it was interrupted and where, not only the last
reply, is what makes that decision possible. The natural place this happens is
the restart of the actual machine or process: the session was not stopped by
anything the human did, and when it is started back up there is no terminal
history of it left. A command that prints the end of the session is what makes
resuming after such a restart practical.

The hand-off between sessions is the occasion that makes this urgent, not the
scope. Two sessions are paired -- a library and its replacement -- and a
finding on one side is a premise on the other: "the header format must be
byte-identical under a window of 15 bits, here is why". Today it is done by
selecting text in one terminal, copying it, and pasting it into the next
`tell` prompt. That is repeated often enough to be annoying, and it is lossy
in a way that is hard to see: the pasted text is the assistant's prose with
the tool calls and results removed by the human's judgement, so what the
other session is told is a paraphrase of what was said, and nobody can tell
afterwards which lines came from the record and which were the human's
framing.

`attini tell --stdin` already exists and takes text until EOF, so the receiving
half is solved. What is missing is the printing half, and that half is not
tied to the hand-off: `attini last` is worth having whether or not anyone pipes
it somewhere. `attini ask` will summarise a session, but a summary is a model's
compression of the conversation rather than the conversation, and looking at
the record yourself should not need a model.

## Design

### The command

```shell
attini last [--session NAME]
```

It is a third session subcommand beside `status` and `ask`, reading
`.attini/<NAME>/conversation.jsonl` and writing to stdout. Its job is to be
`git log` for a session: the same read of history from the shell, nothing
written, nothing run, no model. It takes no count: the command is a view of
what was last said, and a selector would only be meaningful once someone has
already reached for it. It prints in timestamp order:

- every `assistant` record of the last turn, as its content;
- no `user` record, so no prompt and no image;
- nothing for tool calls or tool results;
- when the session stopped on a permission request, that request, as the
  state it stopped in: what is waiting for approval, and what it was asked to
  do. It is the one piece of state a reply would have carried had the model
  been allowed to say it.

The output is the assistant side only: each `assistant` record's content,
separated by a blank line. There is no `assistant:` prefix -- with only one
voice in the output there is nobody to tell it apart from. The human's own
prompt is not echoed back -- the human wrote it and knows it, and what is
being looked back at is what the model said. A user turn's images appear in
the output never: they belong to the prompt, not the reply, and only the
references (media type, size, sha256) exist in the record anyway.

```text
It is a diagram of ...
```

A stopped session has no reply to print for that turn, so the pending request
is what the last line is. It is the same state `attini status` counts, shown
in the form the human needs to act on it:

```text
waiting for approval: run `cargo test` in /work/repo
```

What the last turn is, and why only its assistant side is printed, is in
"What a turn is" below.

The output is plain text and nothing else: a machine-readable form is
something to add when a caller that wants one exists, not something to guess
at now.

Selectors were considered and left out for now, each to be added when it is
needed rather than ahead of that: a count (the last few turns), `--since
TS`, and `--json`, because the consumer today is a terminal and then `tell
--stdin`, and both take text. Leaving them out keeps the first version to the
one question it was asked and makes them plain additions to a `git log`-shaped
command that would not change the shape of this design.

### What is not printed

The command is read-only and does not touch the model.

- Tool calls and tool results are omitted. A tool result is a program's output
  -- a file, a diff, a command -- and a session in the other repository cannot
  run it again; what it needs is the conclusion the other session drew from
  it, which is the assistant's prose. Keeping `command` output out also keeps
  the printed turns from carrying a secret a command happened to print.
- Summaries are omitted. A compaction summary is the model's own text and
  already part of the history the other side is being handed; the receiving
  session can summarise for itself. A person reading the turns is in the same
  position: they want the turns, not the model's digest of its own turns.
- The human's prompts are omitted. They are the input the reply answers, not
  the reply; the human wrote them and has them, and `user` records are not
  printed at all -- nor are the images attached to one.
- Invocation boundaries (`InvocationStart` / `InvocationEnd`) are omitted.
  They are bookkeeping, not conversation, and what they say about the session
  is what `attini status` prints. A pending approval is the exception: it is
  printed, because a session stopped on one has no reply to show and that is
  exactly the state the human needs to see when looking back.

### What the receiving end does

The output is fed to `attini tell --stdin`, which already puts standard input
into the prompt alongside the question. Nothing in `tell` changes. The
receiving session runs its own `permissions.jsonl`, its own read and write
rules, its own approval flow, in its own workspace, and the printed turns are
just words in a prompt -- they grant the incoming session nothing, the same
way a pasted paragraph never did.

### The permission question

This is the part that makes the item worth an RFC rather than a bug, and it is
about the hand-off, not about `last` on its own: printing your own session's
turns to your own terminal asks nobody anything.

A session's `conversation.jsonl` records what the model asked and what it was
allowed to do, including the paths it read and wrote and the commands it ran.
Printing the turns could therefore expose the boundary it was granted in
one repository to a session that is not under that boundary. Three things keep
that from being a permission-model change:

1. **The print is the human's own.** `last` runs in the terminal of the
   person who owns the session directory; it is an unsandboxed read of data
   the person can already `cat`. It asks nothing of permissions because it
   crosses no boundary that permissions guard -- those guard the *model*, not
   the operator's own view of their data.
2. **The receive grants nothing.** The printed turns arrive as prompt text.
   The other session's rules decide what it may do with whatever the text
   says; an unfamiliar path in the text is still a path its own rules refuse.
3. **Nothing is sent over a wire.** The path is a local pipe. The printed
   turns become input to a process the human started, with the same trust the
   prompt typed beside it has.

So the design keeps the permission model where it is: no `session` rule, no
`last` permission kind, and no check that the receiving workspace permits
what the sending one did.

That leaves the narrower question the alternative section argues: should
`last` refuse to print a session whose grants the human did not just
reaffirm? The answer here is no, for the reason in 1: the tool prints what its
invoker can already read. A permission system that stops a person from reading
their own record is not protecting the model, it is protecting the person from
themselves at the cost of the feature, and the feature is a convenience for
the person.

### Where it lives

`src/session_cmd.rs`, beside `run_status` and `run_ask`, reading through the
same session loader. The output format is a constant there; the sans-I/O core
is untouched, because printing a conversation is all I/O. The command is in
`main.rs` among the session subcommands and follows their argument shape
(`--session` in `status` and `ask`, and nothing else here).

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
what was carried. `attini last` is that idea moved out of `tell`, where the
human can see the text before piping it on.

Letting `read` open `conversation.jsonl` and letting the model pick which
lines to relay: the model would then decide what is worth looking at, and the
session record becomes a path the model can be asked to read. That is the
permission model change this RFC is against: the reply should be seen
because the human asked for it, not because a model chose to look at the file.

Writing the conversation to a file and having the other side `read` it: it
needs a place to write and a cleanup, and the pipe is the same bytes with
neither.

## What a turn is

A session's useful part is usually its end, and the common question is "what
did it just say", so a bare `attini last` prints the assistant records that
follow the last `user` record -- the reply, with nothing of the prompt. A
whole-session dump is the outlier, and asking for more is a later selector
(see "The command").

A turn starts at a `user` record and owns the `assistant` records up to the
next `user` record. That is the only boundary a reader can know without
knowing how the model sliced the conversation, and the last turn is the last
`user` record with what followed it. `assistant` records before the first
`user` record answer nothing the reader asked and are not part of any turn.

## Open questions

How much can be printed before the receiving request is too large? That is
the receiving side's problem, and a count is the knob once it exists: `last`
has no cap of its own, because a cap here would silently drop the oldest turn
when the newer ones are the ones the human chose.

Which name? The subject is now the end of a session, including the session a
machine restart left stopped half-way -- the case that makes the command
worth having. It only *reads*, it is about the *end* of the session, and it
must not promise the model's answer (so not `ask`).

- **`last`** (chosen) -- says "what was said last". A stopped session has no
  last reply, only a pending request, so the word is a little narrow; the
  output still shows what it was asking, and `last` is short and says the
  thing the command is asked for.
- **`show`** -- covered the stopped case (nothing about the last reply) and
  was the closest alternative, but it is generic where `last` says the end.
- **`resume`** -- describes the occasion (coming back to a stopped session)
  but not the command; reading `resume` where a verb that continues the
  session is expected misleads. Rejected.
- **`log`** -- `git log` is the read of history from the shell, the register
  this command is in; but a bare `log` normally means the whole history, not
  the end.
- **`tail`** -- what the human reaches for on a JSONL file, but `tail` is a
  byte/line window and this is the last turn.

Nothing in the command shape (session-scoped, prints text, no model) depends
on the name; the name is closed at `last`.

No selector is taken at all in the first version: a count, `--since` and
`--json` are left out for now, as above. An option can be added afterwards if
it turns out to be wanted; the command name and shape do not depend on one.

## Outcome

<!-- NOKORI_TODO: the one section written later, when `nokori close` moves
this file. It stays empty while the RFC is open, this comment and all, and
the comment is deleted in the same edit that writes the section -- which is
the close, since `close` refuses a file whose outcome is still empty. -->
