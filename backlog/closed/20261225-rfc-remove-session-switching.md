# RFC: remove the session tier and keep attini state directly under `.attini/`

## Summary

attini has a notion of a named session: `-s/--session NAME` (and the
`ATTINI_SESSION_NAME` environment variable) chooses which tier of the data
directory a command uses, and the shape of the directory itself carries the
name (`.attini/<NAME>/conversation.jsonl`, `.attini/<NAME>/permissions.jsonl`,
`.attini/<NAME>/scratchpad/`). This RFC removes the tier entirely: the state
lives directly under `.attini/` (`.attini/conversation.jsonl`,
`.attini/pending.json`, `.attini/LOCK`, `.attini/scratchpad/`), there is no
session name, no `-s/--session` flag, no `ATTINI_SESSION_NAME` environment
variable, and no `main` directory or placeholder in the path. A human who
wants a separate history points the working directory at another `.attini/`
or copies `.attini/` aside with ordinary shell tools.

This is a change of on-disk layout, not only of the CLI: the `/main/` segment
disappears, so there is no directory left to name a session. With one
permission file left, `--grant` stops taking a scope value and becomes a
plain flag.

## Motivation

No invocation ever chose a session other than `main`. Every command takes
`-s/--session` and falls back to `ATTINI_SESSION_NAME` and then `main`, and in
practice the flag is omitted: `attini tell "fix the test"`, `attini approve`,
`attini status`, `attini last`. One session per working directory is the
shape people use, so the flag is a contract with no caller, and the
environment variable is a second path to the same place that nobody sets.

Even fixing the name to `main` would leave a directory that exists only to
separate the state from `.attini/` for a plural that never happens: a
`main` folder whose name is meaningless because nothing compares against it.
The tier itself is the leftover. With the state directly under `.attini/`
there is one level to remember, and `.attini/` is the thing a human
recognises as "this directory's attini state".

What the choice costs is paid every time. The CLI parses `-s` in four
subcommands (`tell`, `approve`, `last`, `status`), each with the same
default and env-var fallback, and the fallback rule is documented twice in
the README (once per command, and again in the environment table). The
session directory has to be validated (`session name must not be empty`,
`must not contain path separators or control characters`) and every path in
the codebase is computed by joining a name onto `.attini/`. A session name
is also what the status line prints (`session=main`), so the term appears in
messages and docs all to say "the one session".

The two permission tiers collide once the session tier is gone (see the open
question below): the workspace file and the session file were both named
`permissions.jsonl`, separated only by the `<NAME>` directory. That
collision is a reason to decide the permission-tier question now, not a
reason to keep the directory. With one file, the `--grant VALUE` scope value
(`oneshot|session|workspace`) has nothing left to choose between, so the
flag can lose its argument.

If a second history is ever wanted, it is a directory to make -- `mkdir`
another working directory with its own `.attini/`, or `cp -r .attini
.attini-old` -- and a directory is something a human can name directly
instead of asking attini to name it through a flag or an environment
variable. The same decision was made for `attini ask` (now removed) and for
`--skill` / `--plan`: a feature with no real caller is removed rather than
kept for symmetry.

## Design

### The state lives directly under `.attini/`

`main` is gone: there is no default name, no name placeholder, no
`.attini/main/` directory. Every path that was `.attini/<NAME>/<file>` is
`.attini/<file>`:

- `session_paths(name: &str)` and `session_root()` in `src/session.rs`
  become `session_paths()` (or `session_dir() -> PathBuf` = `.attini/`), and
  the `SessionPaths` struct keeps its fields computed from that directory:
  `conversation` = `.attini/conversation.jsonl`, `pending` =
  `.attini/pending.json`, `lock` = `.attini/LOCK`, `scratchpad` =
  `.attini/scratchpad/`. The name validation (empty, separators, control
  characters) is removed because there is no name to validate.
- `Session::open(name)` becomes `Session::open()` (opens `.attini/`); the
  LOCK message stops naming a session (`session is locked (holder pid N): ...`).
- `permissions::load(session_name)` becomes `permissions::load()`; the
  session-tier file is `.attini/permissions.jsonl`. The workspace tier is
  also `.attini/permissions.jsonl`, so with the tier removed the two are the
  same file. This RFC settles that as: keep the one file
  `.attini/permissions.jsonl` and drop the session tier --
  `LoadedRules.session` is removed, `load()` reads the single file once, and
  `GrantScope` is reduced to the one target (see the next section). A rule
  that was in `.attini/main/permissions.jsonl` is a file the human can move
  into `.attini/permissions.jsonl`; the two tiers had the same JSONL format
  and the same evaluation, last-match-wins, so concatenation is the
  migration.
- `ToolExecutor::new(..., session_name)` drops the name; its scratchpad
  rule is `.attini/scratchpad/`.
- `TellConfig.session_name` is removed; `render_tell_status_line` drops the
  `session=main` token (see the open question below).

### `--grant` becomes a flag with no argument

Today: `attini approve --grant oneshot|session|workspace` -- `oneshot` allows
the single pending call for this run, `session` appends to
`.attini/<NAME>/permissions.jsonl`, `workspace` appends to
`.attini/permissions.jsonl`. With one file, "session" and "workspace" are the
same file, so the value no longer selects anything:

- `--grant` (a boolean flag, no value) is "approve this call and append its
  rule to `.attini/permissions.jsonl`" -- the old `workspace` behaviour.
  "This run only" stays the default when `--grant` is absent (the old
  `oneshot`), so there is still a choice between approving once and
  approving and remembering.
- The `--grant VALUE` value is removed from `approve`: passing a value
  (`--grant workspace`, `--grant session`) is a usage error as any other
  unexpected argument. `GrantRequest`/`GrantScope` collapse to a boolean
  (`remember: bool`) or a single `GrantScope::File`.
- The flag name may be renamed later: `--grant` reads as "grant the
  permission" and does not say the rule is remembered. A rename (to
  `--remember`, `--remember-rule`, `--allow` or similar) is cheap once the
  value is gone and the behaviour is one target, so the flag name is in the
  open questions below; the behaviour does not depend on it.
- Help text, the README's `approve` usage lines, the `--grant
  oneshot|session|workspace` descriptions (in `main.rs` and
  `docs/design/permissions-file.md`), and the `session` row of the grant
  table in the README all lose the value.

### No flag, no environment variable

`-s/--session` is removed from `tell`, `approve`, `last`, and `status`; an
unknown flag is a usage error as any other. `ATTINI_SESSION_NAME` and
the `SESSION_ENV` constant are removed from `src/main.rs`. The README loses
the `-s NAME` from every usage line, the precedence paragraph, and the
environment-table row, and its `attini last -s main` examples become
`attini last`.

### What is not changed

- The record format and the `conversation.jsonl` schema. Only the location
  changes; nothing a log records changes.
- `attini last` and `attini status` still read `.attini/` read-only; a
  missing `.attini/` directory is still an error ("not found").
- `attini tell --quote PATH` still takes a directory path, not a name. The
  quoted directory is now a `.attini/` (or a copy of one), and its own name
  is irrelevant.
- `attini_version` and every record kind stay as they are.
- The JSONL permissions schema is unchanged and the one file is still
  `.attini/permissions.jsonl`; only the number of layers goes from two to
  one.

### What this looks like from the outside

```sh
attini tell "fix the test"        # .attini/
attini approve                     # the one pending set, this run only
attini approve --grant             # ... and remember the rule in .attini/permissions.jsonl
attini status                      # lock, summary, pending, metrics
attini last                        # the last reply, read-only
cat .attini/conversation.jsonl     # the raw record log
tail -f .attini/conversation.jsonl
rm -rf .attini/                    # delete the state (also clears its scratchpad)

# a second history, by hand:
mkdir ../other && cd ../other && attini tell "..."   # its own .attini/
cp -r .attini .attini-old                          # fork the history
```

`.attini/` already exists and is ignored by git in this repo (the state
directory itself); a repo that tracked `.attini/<NAME>/` needs the entry
`.attini/` widened, which is an ordinary `.gitignore` edit.

`docs/design/intentionally-not-supported.md` gains an item saying a
session name is not supported, so that the next reader does not add
`-s NAME` back on the way to a second history.

## Alternatives

**Keep `-s NAME` and everything it reaches.** The flag is the only way to
keep two histories in one working directory, but that is also true of two
directories, and no test, no script, and no documented workflow in this
repository uses a name other than `main`. Keeping it means keeping the
validation, the env-var fallback, the docs, and a name threaded through the
prompt and the permission tiers for a case nobody has asked for.

**Pin the name to `main` (`.attini/main/`, no flag).** This fixes the
choice but keeps the tier: a `main` directory whose name is a constant,
with the validation and placeholder removed but the extra path level and
the word `session` still in the source, the prompts, and the docs. Removing
the tier gives the shorter path `.attini/conversation.jsonl` and leaves no
name that looks like it can vary.

**Keep `--grant VALUE` and make `session` mean the same file as `workspace`.**
Two values that append to the same file is a choice with no difference
behind it; keeping the value forces the reader to learn that `session` and
`workspace` are synonyms before removing the word from their head. A flag
with no argument says the one thing it does.

**Make the directory an environment variable (`ATTINI_DIR=/path`).**
A second knob, this time for the path rather than the name, and one that
reintroduces the need to validate a value. A directory can simply be
`cd`-ed into or copied; making the path a variable is a configuration
mechanism for a thing a shell already does.

**Leave session switching and add a second data directory per repository.**
Adding a tier above `.attini/` multiplies the tiers again without removing
the one that is unused; the flat, one-`.attini` layout is the simpler thing
to get to.

## Open questions

- **Does the status line keep `session=main`?** Today it prints
  `model=deepseek-flash session=main ctx=...`; with no session tier at all
  the token has nothing left to name. The expected answer is to drop the
  `session=` token in this change; a script reading `ctx=` is unaffected.
- **Should the `--grant` flag be renamed now that it takes no value?**
  The expected answer is to keep the name for now and decide on a rename in
  a separate change; `--grant` still says what the flag does, and the open
  question is only the word. If it is renamed, it is one flag in
  `approve` and the README, and the behaviour is unchanged.
- **Does the `--grant` flag stay on `approve` only?** The expected answer is
  yes: `tell` and `approve` both resume a stopped session, but the remember
  choice has always been an `approve` flag (the approval dialog decides it
  interactively), so it stays where it is.
- **Do `attini last` and `attini status` still accept a directory path so a
  copied `.attini/` can be inspected?** The expected answer is no: a copy
  is inspected with `attini last` from its own working directory, or with
  `cat`; adding a path argument is the same kind of knob this RFC removes.

## Outcome

Implemented in commit `42cdb52` (PR #8, merged as `4b58f61`).

The session tier is gone: `session_paths()` takes no name and returns
`.attini/`, `Session::open()` and `permissions::load()` take no argument,
name validation is removed, and `-s/--session` plus `ATTINI_SESSION_NAME`
are removed from every subcommand. `--grant` is a value-less flag on
`approve` that appends the rule to `.attini/permissions.jsonl`;
`GrantRequest`/`GrantScope` are gone in favour of
`TellConfig.remember_grant: bool`. `ToolExecutor::new` drops the session
name and its scratchpad root is `.attini/scratchpad/`.

Open questions settled as recommended: the status line no longer prints
`session=main`, `--grant` keeps its name (a rename is a separate change),
`--grant` stays on `approve` only, and `last`/`status` do not take a path
argument.

Deviations: none to the design. The two-tier permission tests were
collapsed into one file (the "other session" guard cases in
`tests/test_patch.rs` and `tests/prop_patch_write_guards.rs` have no
counterpart once there is a single session). `last` with a missing
`.attini/conversation.jsonl` prints `.attini/conversation.jsonl not
found` instead of naming a session. `docs/design/approve-command.md`,
`patch-grant-scope.md`, and `read-approval.md` keep their historical
`--grant session|workspace` text as design records of the time they were
written.

