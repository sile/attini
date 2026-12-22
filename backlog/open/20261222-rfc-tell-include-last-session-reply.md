# RFC: include another session's last reply in a `tell` prompt with an option

## Summary

`attini tell` gains an option that takes the path of another session's
directory and appends that session's last reply (`attini last` content) to
this turn's prompt as auxiliary content, in the same way `--stdin` appends
its text. The option is named `--quote` (see Open questions for the name
comparison) and is repeatable if more than one session should be quoted. The
human no longer has to pipe `attini last -s NAME` into `attini tell --stdin`
or `cd` between session directories to carry the context over.

## Motivation

The human often works across sessions: one session is planning in one
repository, another is implementing nearby, and the next prompt needs the
other's latest reply. Today that reply is read with `attini last -s NAME`
and carried into `attini tell` by hand, or -- when the sessions are in the
same workspace -- piped:

```sh
attini last -s planner | attini tell --stdin "continue from this"
```

That works, but it is awkward when the session lives in another directory:
`attini last` reads `.attini/` relative to the CWD, so the human has to
`cd` to that directory first, capture the output, come back, and pipe it in.
Writing that as two commands and a temporary file, or changing directories
back and forth, is a chore paid every time context is carried between
repositories.

A dedicated option turns it into one command: the path names the session
directory, the reply is read from it, and the prompt carries it. It is the
same data `attini last` prints, attached in the same way `--stdin` attaches
piped text -- just without the piping and the directory change.

## Design

### The option

`attini tell` gains `--quote PATH` with the short form `-q`, where `PATH` is
the path of a session directory -- the `.attini/<NAME>` directory itself,
not a session name. Repeatable: `--quote` may be given more than once, and
the replies are appended in the order the flags appear, like `--image`.

`-q` is free in `tell` (taken: `-s` session, `-t` temperature, `-i` image,
`-I` stdin), and it matches the option's initial rather than a second
mnemonic, as `-i`/`-I` do.

### What it does

When `--quote` is given, for each path:

1. Read the last reply from `<PATH>/conversation.jsonl` via the same
   `load_last_turn_reply` that `attini last` uses: the `assistant` records
   after the last `user` record, as plain text, no summary cutoff.
2. Append it to the prompt as auxiliary content, wrapped the way `--stdin`
   wraps its text:

```text
<PROMPT>

--- <PATH> last reply ---
<reply text>
--- end <PATH> last reply ---
```

   The header names the path so a prompt quoting two sessions keeps the
   replies distinguishable. With `--stdin` also given, its block appears too;
   the order is `--quote` blocks first, then `--stdin`.

   Decision on the path itself: the header keeps `<PATH>` as the human wrote
   it, and the path is not otherwise added to the prompt. The reply block is
   the content the human is carrying over; the path is where it came from,
   and the header already says that much (it is what makes two blocks
   distinguishable). Adding a separate line saying "quoted from <PATH>" would
   only repeat the header. If the model needs to act on the other session
   (read its files, run `attini approve -s` there), the human says so in the
   prompt, or the path is already in the header for it to read.

A `--quote` path that is missing or is not a session directory (no
`conversation.jsonl`) is an error that names the path, not a silent skip: the
human typed the path, and a typo would otherwise drop the context the prompt
was relying on. A session with no last reply yet is an error too, for the
same reason (nothing will be quoted), and so is a session that is waiting
for approval: `attini last` prints the pending requests rather than a
reply, so there is no reply to quote.

`--quote` does not acquire the quoted session's `LOCK`, and does not write to
it: it is a read, the same as `attini last`.

### Where the code goes

- `try_run_tell` in `src/main.rs` parses `--quote PATH` (repeatable) next to
  `--stdin` / `--image`.
- The quoted replies are appended to the prompt with a helper beside
  `append_stdin_aux`, before the prompt becomes `Continuation::Prompt`.
- The reading reuses `session::load_last_turn_reply` on
  `PathBuf::from(path).join("conversation.jsonl")`.

Nothing else changes: the `User` record holds the prompt with the appended
blocks, the conversation sees one normal `tell` turn, and `attini last` is
unchanged.

## Alternatives

**`attini last -s NAME | attini tell --stdin ...`.** Works within one
workspace and is what the option replaces. It fails across directories (the
`last` must be run where `.attini/` is) and needs a pipe and shell to glue
the two commands, which is the burden the option removes.

**Take a session name instead of a path.** `--quote -s planner` would be
shorter within the same `.attini/`, but the cross-directory case is why the
option exists, and a name cannot name a session in another directory. A name
within the current directory is already `attini last -s NAME | attini tell
--stdin`.

**Put the last reply in a system message instead of the prompt.** The
quoted reply is content the human is giving the model for this turn, not a
rule about how the model works; other sessions' replies are conversation
content, and a system message would persist in a place that says "always".
The `User` record (the prompt with the block appended) is the right place.

**Always append the previous session's reply automatically.** No: which
session, and whether it is wanted, is the human's choice for the turn;
automatically attaching another session's last reply would be a surprise.
The option makes the choice explicit.

## Open questions

The option name. Settled on `--quote PATH` after comparing the
candidates:

- `--quote PATH` -- quote another session's last reply. Names the action
  (quote) and the thing quoted (the reply); the fact that the value is a
  path is in the option's type, not its name. Short form `-q`, free in
  `tell`.
- `--last PATH` -- rejected: it shares a name with the `attini last`
  subcommand and invites the reading "resend the last turn" rather than
  "use the last reply of that session".
- `--include PATH` / `--include-last PATH` -- rejected: generic; the name
  does not say what is included and collides with any future include.
- `--context PATH` -- rejected: too broad; it sounds like any state.
- `--from PATH` / `--from-session PATH` -- rejected: does not say what is
  taken from it.

Should a `--quote` path with no last reply be an error or a warning? An
error: a silent drop of quoted context is the failure the option exists
to avoid.

What if the quoted session is waiting for approval? The error case is
settled: `attini last` prints the pending approval requests instead of a
reply (`LAST_WAITING_FOR_APPROVAL` lines), so a `--quote` of such a session
has no reply to quote. It is an error that names the path and says the
session is waiting for approval, matching the "no silent drop" rule above.

How large may a quoted reply be? `--stdin` caps its input at
`MAX_STDIN_BYTES` (1 MiB) and an assistant reply is unbounded (no summary
cutoff in `load_last_turn_reply`). A per-reply cap comparable to
`MAX_STDIN_BYTES`, applied to each `--quote` block and named in the error,
is the default; the exact limit is set at implementation time.

Should `--quote` accept a session name as well as a path (e.g. a name
without a path separator is read as `.attini/<NAME>`)? No: it is read as a
path, and a bare name like `main` is not a session directory. Convenient
within the workspace, but two ways to name one thing; the path-only form is
the one that covers the cross-directory case, and the in-workspace case is
`attini last -s NAME | attini tell --stdin`.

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
