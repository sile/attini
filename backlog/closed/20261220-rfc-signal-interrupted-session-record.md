# RFC: record a turn that was interrupted by SIGINT or SIGTERM, and say that it was

## Summary

`attini tell` installs a handler for SIGINT and SIGTERM. A signal that
arrives during an invocation no longer kills the process on the spot: the
`User` and `Assistant` records of the turn have already been written, and
the invocation now finishes its record with `InvocationEnd` whose reason is
a new value, `interrupted_by_signal`, instead of leaving the file with no
end line at all. The process still stops promptly, with the status a shell
reports for the signal, so `^C` behaves as it does today; what changes is
that the record has an end, and the end names the signal (`"SIGINT"` or
`"SIGTERM"`) so a later reader can see the turn was cut off rather than
finished.

## Motivation

attini installs no signal handler. A SIGINT (Ctrl-C in the terminal) or a
SIGTERM (a `kill`, a supervisor shutting the machine down, a terminal
closing) kills the process where it stands. `attini tell` has already
appended the turn's `User` and `Assistant` records as it went --
`session.append` is called per record, not at the end -- but `InvocationEnd`
is written only in `tell_cli::run` after `drive` returns, and a signal
never lets `drive` return. The file ends in the middle of a turn with no
end line.

What that costs is the human's memory of what happened. The record says the
assistant said something and then nothing; it cannot say whether the turn
finished or was cut off, and it cannot say by what. The next `attini tell`
reads the conversation the way it reads any other, so the model is given a
turn whose records stop mid-work, with no note that it was interrupted. An
agent that sees an unfinished-looking turn tends to try the same thing
again -- the same call, the same patch -- and the human, who pressed Ctrl-C
precisely to stop it, watches the work be redone on the next run. `attini
approve` uses `last_invocation_end_reason` to pick a `resume_prompt_for`
message; with no `InvocationEnd` there is no reason to pick from, so the
resume is a plain "Continue from where you left off." and nothing tells the
model that the last thing it did was interrupted.

This is not about making Ctrl-C slow or refusing it. The point of the
change is that a session which was interrupted is a state, like `max_turns`
and `awaiting_approval`, and today it is not recorded as one.

## Design

### What is recorded

`InvocationEndReason` gains one value:

```rust
InterruptedBySignal,
```

written as `interrupted_by_signal` in the JSONL. `SessionRecord::InvocationEnd`
gains an optional field naming the signal, so an interrupted end reads:

```json
{"type":"invocation_end","ts":123,"reason":"interrupted_by_signal","signal":"SIGINT"}
```

The field is `signal: Option<String>`, present only when the reason is
`InterruptedBySignal`, and is `"SIGINT"` or `"SIGTERM"`. The rest of the
file's shape is unchanged: `User`, `Assistant`, `Tool`, `ToolApproval` are
written by the turn as they are today, before the signal has any say in
the matter. What changes is that the invocation now gets to the one write it
was missing.

A signal that arrives after the turn is done and its `InvocationEnd` is
already written changes nothing: the handler sees the end has been recorded
and lets the default behaviour kill the process.

### The handler

The handler is installed once, at the start of an invocation (in
`tell_cli::run`, before `drive`), for SIGINT and SIGTERM, with `sigaction`
from `libc` -- attini already spends `unsafe` on `libc` in `child_output.rs`
and `session.rs`, and this is the same shape of use: a small `#[expect]`
block wrapping the two calls, not a new dependency. The signal handler
itself does nothing but store the signal number in an `AtomicI32`; it must
not allocate, lock, or write, because it runs on a thread that may have
been interrupted in the middle of any of those. Everything that writes to
`conversation.jsonl` happens on the main thread.

The main thread learns about the signal at the points where it already
spends its time: the model call (`curl.rs` reads the stream line by line)
and the tool call executor (`child_output.rs` polls the child). At each of
those polls the atomic is checked; when it is non-zero the current step is
allowed to finish what it is doing -- a partial line of the model's reply is
text, and dropping it would lose what the model was in the middle of saving
-- and the loop returns a new `Driven::Interrupted(signal)` instead of
proceeding to the next step.

`Driven::Interrupted(signal)` is handled like the other non-`Completed`
outcomes: `run` writes the `MetricsSnapshot` and then the `InvocationEnd`
with the reason and the signal name, resets the handler to its default
disposition, and re-raises the signal with `kill(getpid(), signal)` so the
process still dies the way a shell and its `$?` expect. Nothing new is
printed to stdout; stderr gets one line saying which signal stopped the
turn.

### What a reader sees

`attini last` and `attini status` read the recorder; they need no change of
their own. `attini last` already prints the `assistant` prose of the last
turn, and with the end line present the turn is visibly over. `attini
approve` calls `resume_prompt_for(last_invocation_end_reason)`, which gains
a case for `InterruptedBySignal`:

```rust
Some(InvocationEndReason::InterruptedBySignal) =>
    "The previous turn was interrupted by a signal before it finished. \
     Continue the work you were doing, but check what was already done \
     before repeating it.",
```

That extra sentence is the point of recording the signal: the model is
told where the last run stopped, not left to infer it from a turn that
looks like it simply ended.

### Scope

Only `attini tell` and `attini approve` (which share `tell_cli::run`) take
the handler. `attini status`, `attini last` and the rest do not
install it: they are short-lived reads, and a SIGINT during one of them
leaves nothing half-written to record.

## Alternatives

**Catch the signal and exit normally with a fixed status.** The obvious
first design: a handler that sets the flag, the loop notices, and `main`
returns `ExitCode::from(130)`. It writes the same record, but it changes
what a caller sees: a shell that ran `attini tell; next-step` would run
`next-step` after the Ctrl-C, where today it does not. Scripts and
supervisors key on the process having been killed by the signal, not on a
particular integer. The record is what the change is for, and it does not
need the process to survive the signal to write it.

**Write a separate `interrupted` record instead of a new `InvocationEnd`.**
A record the reader has to look for separately leaves two places that say
how an invocation ended, and every reader (`last_invocation_end_reason`,
the compaction code, `attini status`) would have to be taught to look in
both. `InvocationEnd` already carries "how did this run stop", with five
reasons; a sixth and a field for the signal is the smaller change and
keeps one reader.

**Rely on the OS to flush and just append from the signal handler.** The
handler could write the `InvocationEnd` line directly with `write(2)` on a
raw fd. `write` is async-signal-safe, so this would work, but it means
building the JSON line and the timestamp inside the handler with no
allocation, no formatting, and no `now_unix_millis` (which is not a
signal-safe call as written). The flag-plus-main-thread design does the same
write from the place that already knows how to write records, and the
handler stays a store to an atomic.

**Do nothing; the model will notice the incomplete turn.** The record
without an end line is already visible to the next invocation, and one
could argue the model works out that it was interrupted. It does not: an
assistant turn that has content and stops is indistinguishable from a
completed one at the record level, and `resume_prompt_for` has no reason to
pick from. The human pressed Ctrl-C for a reason, and the next run should
be told what that was, not left to re-derive it.

## Open questions

Should the handler cover SIGQUIT too, or SIGTERM only? Today SIGQUIT
kills the process and drops a core; a handler for it would change that
behaviour for a signal nobody sends to a terminal job by accident. Start
with SIGINT and SIGTERM, the two a terminal and a supervisor send, and add
others if they turn out to matter.

What should happen when the signal arrives while a tool child is running?
The child is in its own process group (`child_output.rs` sets one up for the
timeout watchdog). The handler waits for the child's current poll to notice
the flag, which can take one poll interval; the alternative is to `killpg`
the child group immediately and record the interruption without its output.
The design above keeps the child's output, which is what the record is for;
whether the one-poll-interval delay is acceptable at Ctrl-C time is what
testing will show.

## Outcome

Accepted. Implemented in commit `e64c3f9` (PR #6, "tell: record a turn
interrupted by SIGINT or SIGTERM"), carried out by plan
`20261223-plan-signal-interrupted-session-record`.

`InvocationEndReason::InterruptedBySignal` (`interrupted_by_signal`) and the
optional `signal` field are in `src/session.rs`. `src/signal.rs` installs
`sigaction` handlers for SIGINT and SIGTERM writing to an `AtomicI32`.
`tell_cli::run` installs them at the start of an invocation; on
`Driven::Interrupted(signal)` it writes `MetricsSnapshot` then
`InvocationEnd`, prints one stderr line, restores `SIG_DFL` and re-raises
with `kill(getpid(), signal)`, so the process still dies by the signal.
`resume_prompt_for` gained the `InterruptedBySignal` message.

The open questions were settled as follows. SIGQUIT is out of scope: only
SIGINT and SIGTERM are caught. A signal during a model stream cuts the
stream, kills curl, and writes no `Assistant` record, rather than finishing
the partial reply. A signal during a tool child kills the child's group with
the existing timeout path (`SIGTERM`, then `SIGKILL` after one second),
records the tool result with `termination_reason: "interrupted"`, then
returns `Driven::Interrupted`, rather than killing the group and dropping
the output. The polling points are the `drive` loop head, the curl stream
read (which also treats `EINTR` as an interruption), and the child wait.
`attini status` and `attini last` display unchanged; `signal` is omitted
from JSON when absent, and both parse sites accept an old `invocation_end`
line without it. One `command-timeout.md` note and one README bullet were
added for the `interrupted` termination reason and the signal end.
