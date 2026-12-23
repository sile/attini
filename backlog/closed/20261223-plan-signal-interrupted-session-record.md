# Plan: record a turn interrupted by SIGINT or SIGTERM

## Goal

A `tell` or `approve` invocation that receives SIGINT or SIGTERM stops with
an `InvocationEnd` whose reason is `interrupted_by_signal` and whose `signal`
field names the signal (`SIGINT` or `SIGTERM`), so the session log never ends
mid-turn without an end line for a signal that can be caught; `resume_prompt_for`
tells a later `approve` that the previous turn was interrupted; and the
process still dies from the signal itself (shell `$?` reports it as killed
by signal). Carries out
[20261220-rfc-signal-interrupted-session-record](../closed/20261220-rfc-signal-interrupted-session-record.md).

## Steps

- [x] `InvocationEndReason::InterruptedBySignal` (`interrupted_by_signal`) added in `src/session.rs`, with `signal: Option<String>` on `SessionRecord::InvocationEnd` written only for that reason; both parse sites (`parse_invocation_end_reason` and `parse_record`) accept the new reason and the optional field, and unit tests cover the round trip and an old `invocation_end` line without `signal`.
- [x] Signal state module (e.g. `src/signal.rs` or in `tell_cli.rs`): install `sigaction` for SIGINT and SIGTERM (not SIGQUIT) writing the signal number into an `AtomicI32`; an accessor returns the pending signal and a reset clears it; tests can set the atomic directly.
- [x] `tell_cli::run` installs the handler before the `InvocationStart`, and on `Driven::Interrupted(signal)` writes `MetricsSnapshot`, then `InvocationEnd { reason: InterruptedBySignal, signal: Some(name) }`, restores `SIG_DFL` for both signals, prints one stderr line, and re-raises via `kill(getpid(), signal)`. A signal before `InvocationStart` leaves no record and dies by default disposition.
- [x] `Driven::Interrupted(i32)` added and handled in `drive`: checks at the top of the turn loop, in `curl::call` (stream read stops, curl is killed, no `Assistant` record is written for the partial response), and in `run_command_sync`/`child_output::wait_with_timeout` (same SIGTERM -> 1s -> SIGKILL path as a timeout, the tool result is recorded for the child's collected output, then `Driven::Interrupted`).
- [x] `resume_prompt_for` gains the `InterruptedBySignal` message from the RFC, and a test asserts it.
- [x] Tests: unit tests for the atomic-check path in `drive`, the `wait_with_timeout` interrupted branch, and the curl stream cut-off; an integration test that starts `attini tell` against a stalled mock model, sends SIGINT, and asserts `conversation.jsonl` holds `invocation_end` with `interrupted_by_signal`/`SIGINT` and the process exit status is signaled (`ExitStatus::signal() == Some(2)`), plus the tool-child variant.
- [x] `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`, `cargo doc --no-deps` clean; README/docs mention the signal end reason where `InvocationEnd` reasons are listed.
- [x] Close the RFC in a follow-up commit on `main` with its `## Outcome` naming the implementing commit.

## Notes

Decided while settling the RFC's open questions:

- SIGQUIT is out of scope: it keeps its default core-dumping behaviour.
- The child of a `command` call is in its own process group, so a terminal
  SIGINT reaches the parent only; the parent detects the flag, kills the
  child group with the existing timeout path (SIGTERM, then SIGKILL after
  one second), records the tool result, then returns `Driven::Interrupted`.
- A signal during the model stream cuts the stream, kills curl, and records
  no `Assistant` for the partial reply.
- No display changes (`attini status`/`last` keep their output); only
  `resume_prompt_for` gains a case.
- `attini status`, `attini last` and other short-lived reads install no
  handler.

Where the work may stall: the integration test needs a way to hold a
`tell` invocation in the model call or a long tool call long enough to send
the signal (a mock `DEEPSEEK_BASE_URL` server or a sleeping `command` tool
call). The `curl` third-party process is not under our control; killing it
with `Child::kill` and reaping it is the path.

The curl cut-off is the step to cut or simplify if the plan grows too big.

## Outcome

Done in commit `e64c3f9` (PR #6, "tell: record a turn interrupted by SIGINT
or SIGTERM"), merged as `062d8cf`; the RFC
[20261220-rfc-signal-interrupted-session-record](../closed/20261220-rfc-signal-interrupted-session-record.md)
is closed in `c892ab4`.

All eight steps were carried out. Two things differed from the plan's
wording: `wait_with_timeout` takes the signal check as an injected source
(`wait_with_timeout_checked`), because a test driving the global atomic in
parallel with other tests was flaky; and the curl stream read treats a read
error after a signal (`EINTR`) as an interruption as well as the atomic
check at the top of the read loop, which the first integration test found
was needed. `child_output.rs`'s interrupted tests set `setpgid` in the child
so the `killpg` path works.
