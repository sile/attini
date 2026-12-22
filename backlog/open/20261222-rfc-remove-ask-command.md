# RFC: remove the `attini ask` subcommand

## Summary

The `attini ask` subcommand is removed. With `attini last` added, the
human's previous context can be read back as the model's own last reply,
so a question that needs the conversation is asked with `attini tell`,
which keeps the asking in the same conversation the model is working in.
`ask` runs a separate read-only summariser model over a rendered transcript
and caches its Q&A in `ask.json`; it is a second, weaker way to ask a
question, and its position is now awkward. Removing it leaves one way to
ask the model anything: `tell`.

## Motivation

`attini ask` is a summariser: it renders the conversation as prose, sends it
to a (usually different) model with no tools, and caches the last two
answers in `.attini/<NAME>/ask.json` so a follow-up can build on them. It is
read-only and never writes to `conversation.jsonl`.

That made sense before `attini last` existed, when the model's own last reply
was not easily available: a human who wanted to hear about the session's
state had to ask a separate observer. `attini last` now prints the end of the
session -- the model's reply to the last prompt, or the pending approval --
read back from the same log, so the context a question needs is in hand.
A human who wants to question the model about that context can say it with
`attini tell`, and the answer arrives in the same conversation, recorded
where the work is, with the model that is doing the work.

So `ask` is a second way to ask the model something, and it is the weaker
one: it summarises instead of answering from the actual conversation, it
uses a different model by default, it does not record its answers in the
conversation, and it carries its own cached state (`ask.json`) with a
fingerprint that resets it. Its standing next to `tell` is unclear: a harder
question is a `tell`, and `ask` is what remains for one that is not. Keeping
a command whose role is "the other, smaller way to ask" is not worth the
second code path; removing it is simpler.

Its one distinct strength -- asking about a session without writing to it --
comes with a limit that makes it awkward for watching a session. `attini
tell` takes the session `LOCK`, so it cannot be used while a session is
running; `ask` is read-only and can be asked mid-turn. But the follow-up Q&A
cache that was meant to make `ask` good for that is keyed to the observed
records: a session that is still working changes its transcript on nearly
every attempt, so the fingerprint flips, the cache resets, and a follow-up
question cannot build on the previous answer. In the situation where
monitoring matters most, the cache is the part that does not help.

What is left for `ask` is the read-only guarantee itself (asking without
adding a turn to the log), which the conversation's own `tell --ask` turn
covers more simply: same conversation, same model, recorded in the log
where the work is.

## Design

### What is removed

- The `attini ask` subcommand: `try_run_ask` in `src/main.rs` and
  `run_ask` in `src/session_cmd.rs`.
- The read-only summariser behind it: `run_ask_summary` and `ASK_SYSTEM_PROMPT`
  in `src/tell_cli.rs`, `render_records_prose` if `ask` is its only caller.
- The cached Q&A state: `AskEntry`, `AskState`, `load_ask_state`,
  `save_ask_state`, `conversation_fingerprint` in `src/session.rs`, the
  `ask` path on `SessionPaths`, and the `ask.json` file it names.
- The CLI help entries and README mentions (`attini ask`, `ask.json`, and the
  "current ask" section).

### What stays

- `attini last`: the model's last reply, read from `conversation.jsonl`.
- `attini tell`: the one way to ask the model a question; a prompt that
  needs the session's state uses `attini last` to read it first, if the
  human has not read it already.
- `attini tell --ask` (proposed in
  [20261221-rfc-report-back-and-ask-before-tool-calls](20261221-rfc-report-back-and-ask-before-tool-calls.md))
  is unrelated to this command and is not affected: it is a flag on the
  conversation's own `tell`, not the summariser.

No compatibility promise in this repository (pre-1.0) is broken between
`ask` and its replacement: there is none. Existing `ask.json` files left in a
session directory are ignored; nothing reads them. The path field on
`SessionPaths` and the file are the concern of the implementation, and an
orphaned `ask.json` does no harm.

## Alternatives

**Keep `ask` as it is.** It works, and a read-only observer is not harmful.
But its place next to `tell` is what is being questioned: two commands that
ask the model something, one summarising and one acting, with no clear
answer for which one a given question belongs in. Keeping it keeps that
ambiguity and the second code path.

**Fold `ask` into `tell` as a flag.** That is what
`20261221-rfc-report-back-and-ask-before-tool-calls` already proposes, as
`tell --ask`: one response, no tools, in the same conversation. It does not
summarise from a rendered transcript, and it records its turn in the
conversation; it is the path `tell` takes when the human wants an answer
rather than an action. A summariser flag would be a different thing again
and is not needed: the conversation's own model answering from the
conversation is the better observer.

**Keep `ask` for read-only questions where the conversation must not
change.** `tell` records the turn; a human who wants to ask without writing
to the log loses that ability. But asking the model about the session is an
act in the session, and the log is where the model's work is recorded -- a
question is part of the conversation, not an exception to it. Recording the
turn is the normal case for `tell`, and the read-only promise of `ask` was
its concession to being outside the conversation, which is the very shape
being removed.

## Open questions

Should `conversation_fingerprint` stay? It is used by `ask` to key its cache;
if `ask` is the only caller, it goes with it. A search for other callers at
the time of the change settles it.

Should existing `ask.json` files be deleted or left in place? Left in place
is harmless, and nothing reads them; deleting is a cleanup the change does
not need. The default is to leave them, and say in the README that the file
is no longer used.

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
