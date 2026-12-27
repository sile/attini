# RFC: `--quote PATH` resolves `.attini/` for the human and echoes the quoted head

## Summary

`attini tell --quote PATH` stops asking the human to name the `.attini`
directory: `PATH` is the directory the attini state lives in or beside
(a repository or working directory), and attini resolves `.attini/`
itself -- `<PATH>/.attini/conversation.jsonl` when `PATH` names a
directory, with `<PATH>` taken as the `.attini` directory already when it
is named `.attini`. When a quote is read, the resolved `.attini` path and
the start of the quoted reply are printed to stderr before the model runs,
so a quote that is not the reply the human expected is visible before the
turn spends tokens on it.

`.attini` is an internal directory the human rarely has reason to type; a
value that has to contain it puts a detail of the layout into the UI for
no gain.

## Motivation

With the session tier gone (see
[20261225-rfc-remove-session-switching](../closed/20261225-rfc-remove-session-switching.md))
the state directory is `.attini/` under the working directory, so a human
quoting another repository writes what they would `cd` to:

```sh
attini tell --quote ../other-repo "continue from this"
```

Today that fails: `read_quote_reply` only looks at `<PATH>/conversation.jsonl`,
so the value has to be `../other-repo/.attini`, and a bare
`../other-repo` reports `--quote ../other-repo: no conversation.jsonl; not a
session directory`. The human has to remember and type the internal
directory name every time, and the failure is a lookup error rather than
a statement of what `PATH` should be. `.attini` is where attini keeps its
records, not something the human chose to name in a command.

Taking `<PATH>` as the directory and finding `.attini/` in it removes the
segment from the command line. The rule is one lookup: a directory is
resolved to the `.attini/` under it when that exists, and to itself when it
is already named `.attini` (a path that names the state directory still
works, because a human who knows it may type it, and because error
messages can then name the resolved path). Nothing is guessed beyond that:
a `PATH` with no `.attini/` below it and no `conversation.jsonl` in it is
still an error that names the path.

What is left to see is a typo that names another repository that does have
a `.attini/`: the read succeeds and the prompt carries a reply the human did
not mean. Printing the resolved `.attini` path and the head of each quoted
reply to stderr at the moment it is read -- before the model call, beside
the existing start-of-turn status line -- puts the quoted directory and
text in front of the human where a wrong path is obvious at a glance. stderr is the diagnostic stream the status line already
uses, so a caller reading stdout for the reply is unaffected.

## Design

### `PATH` names the directory; attini finds `.attini/`

`read_quote_reply(path)` in `src/main.rs` (called from
`read_quote_auxiliary`, before any model call and before `--stdin`) gains a
resolution step before the existing checks:

1. If `Path::new(path)` is a directory named `.attini` (the last normal
   component is `.attini`), use it as the state directory.
2. Otherwise, if `Path::new(path).join(".attini")` is a directory, use that
   as the state directory.
3. Otherwise, if `Path::new(path)` is a directory, use it as-is for the
   existing checks, so `--quote ../other-repo` with no `.attini/` below it
   reports the same "no conversation.jsonl" error as today (naming the
   path the human wrote).
4. Otherwise (not a directory) keep the existing "not a session directory"
   error.

Rules that fall out of this:

- `--quote .attini`, `--quote ../other-repo/.attini`, and
  `--quote ../other-repo/.attini/` resolve to the same directory.
- `--quote ../other-repo` (and `..`, a path with `.attini/` right under it)
  resolves to `../other-repo/.attini`.
- `--quote .` resolves to `./.attini` when it exists -- the repository's own
  state -- and to `.` when it does not (the existing error).
- The header in the prompt and in `APPEND_QUOTE_AUX` keeps `<PATH>` as the
  human wrote it, so two quoted blocks stay distinguishable by what was
  typed. The resolved state directory is not added to the prompt.
- The error prefix names the path the human wrote (`--quote {path}: ...`),
  not the resolved one, except where the resolved path tells the human
  something the typed path does not; the expected wording is the typed path.
- The other error cases (waiting for approval, no reply yet, over
  `MAX_QUOTE_BYTES`) are unchanged, and the read is still read-only with no
  LOCK.

The option's `.doc` text in `src/main.rs` and the README section change from
"`PATH` is a session directory (`.attini`)" to "`PATH` is a directory whose
`.attini/` holds the other session's state (a repository or working
directory); passing the `.attini` directory itself still works".

### Echo the quoted head to stderr

`read_quote_auxiliary` gains one side effect per quote: after the reply is
read and validated, print a block to stderr whose first line names the
resolved state directory, so a typo that resolved to another repository's
`.attini/` is visible, and whose body is the start of the quoted reply:

```text
quoted ../other-repo/.attini:
<first lines of the quoted reply>
... (N more lines, M chars)
```

The first line shows the path of the `.attini/` that was actually read (the
human's `PATH` with `.attini` resolved, normalized; not canonicalised), so
`--quote ../other-repo` and `--quote ../other-repo/.attini` print the same
line. The header in the prompt still carries `PATH` as typed.

The body is capped at `QUOTE_PREVIEW_LINES` (10) lines or
`QUOTE_PREVIEW_CHARS` (1024) characters, whichever comes first; the tail
line counts what was not shown and is omitted when the whole reply fits.
The characters are Unicode scalar values (`text.chars().count()`), not
bytes, so a Japanese reply shows the same amount of text as an English
one. The first line and the tail line are not counted against the cap. A
reply whose first line is blank starts at its first non-blank line, and the
cap counts lines and characters of the printed body only. The tail line is
always printed when the reply is larger than the cap, even if the cut
happened to land on a line boundary, because the human should know the
quoted reply is longer than the preview.

The preview is not wrapped in the `--- ... last reply ---` markers: it is a
diagnostic, not prompt text.

Printed from `read_quote_auxiliary` before `tell_cli::run`, so it appears
before the start-of-turn status line and before `InvocationStart`; it is on
by default and is not affected by `ATTINI_STATUS_LINE` (that variable
suppresses the status line, not the quoted text the human asked for).

### What is not changed

- What is quoted: the same last reply via `session::load_last_turn_reply`,
  same markers, same order, same `MAX_QUOTE_BYTES` cap.
- The read takes no LOCK and writes nothing to the quoted directory.
- Nothing is written to `conversation.jsonl`: the preview is stderr only.
- The prompt's `--- <PATH> last reply ---` header still carries the path as
  typed.

## Alternatives

**Keep requiring the `.attini` segment in `PATH`.** What the option does
today. It is explicit about which directory is read, but the explicit part
is typing a directory name the human does not otherwise choose; a command
that says `--quote ../other-repo` is unambiguous with the rule in this RFC,
because a `.attini/` below a directory is the only place the state can be.

**Resolve only when `PATH` is not `.attini`, never accept a `.attini` path.**
Tidier to describe ("always name the repository"), but it rejects a path
the human can already read in the prompt header and in older docs, and it
makes the error for a `.attini` path a usage error instead of the read it
already is.

**Look in both `PATH` and `PATH/.attini` and prefer whichever has
`conversation.jsonl`.** Two directories that both hold one would need a rule
to pick; the rule in this RFC picks by name first and does not depend on
what happens to be inside.

**Print the preview to stdout.** `attini tell` prints the model's reply to
stdout, and scripts pipe it. A diagnostic on stdout would be mixed into the
reply; stderr is where the existing status line goes.

**Print the whole quoted reply.** A 1 MiB reply would bury the terminal and
push the prompt out of view; the head is what tells the human which reply
was read.

## Open questions

- **Should the preview be a fixed number of lines, a fixed character count,
  or both?** Expected answer: both, 10 lines and 1024 characters, whichever
  comes first; the tail line then always says how many lines and characters
  were omitted.
- **Should the header in the prompt carry the path as typed or the resolved
  `.attini` path?** Expected answer: as typed. It is what the human can
  match against their own command line, and two quoted blocks stay
  distinguishable by what was typed.
- **What should `--quote ../other-repo` say when the directory exists but
  has no `.attini/` (or no `conversation.jsonl`)?** Expected answer: keep
  the current wording, with `../other-repo/.attini` named in the message if
  that makes the layout obvious, and no silent skip.
- **Should the preview respect `ATTINI_STATUS_LINE=0`?** Expected answer: no.
  The variable suppresses the status line; a human who typed `--quote`
  asked to see what was quoted.
- **Should the preview's first line show `PATH` as typed or the resolved
  `.attini` path?** Expected answer: the resolved path, normalized and not
  canonicalised, so two spellings of one quote print the same line and the
  directory that was actually read is on screen.

## Outcome

Implemented in `9e15ed5` (PR #9, merge `b44d0fe`), no deviations from
the design. The open questions were settled as recommended: the preview
is capped at 10 lines or 1024 characters (Unicode scalar values), the
prompt header carries `PATH` as typed, the error prefix carries the typed
`PATH`, the preview ignores `ATTINI_STATUS_LINE`, and the preview header
shows the resolved `.attini` path normalized without canonicalising.

Notes from the implementation:

- `resolve_quote_dir` returns `PATH` as-is when neither rule matches, so
  the existing `--quote {path}: no conversation.jsonl; not a session
  directory` error is unchanged and still names the typed path; the
  alternative of naming the resolved path in that message was not taken.
- The preview is printed from `read_quote_auxiliary` after each reply is
  read, before the start-of-turn status line and before `InvocationStart`.
- Character counting is `text.chars().count()`; the tail line
  `... (N more lines, M chars)` is printed whenever the cap was exceeded,
  including when the cut lands on a line boundary.
- `tests/test_quote_resolution.rs` covers resolution and the stderr
  preview end to end against a local mock server; unit tests in
  `src/main.rs` cover `resolve_quote_dir`, `normalize_display_path` and
  `format_quote_preview`.

