# RFC: remove session switching and always use `.attini/main/`

## Summary

attini has a notion of a named session: `-s/--session NAME` (and the
`ATTINI_SESSION_NAME` environment variable) chooses which tier of the data
directory a command uses, and the shape of the directory itself carries the
name (`.attini/<NAME>/conversation.jsonl`, `.attini/<NAME>/permissions.jsonl`,
`.attini/<NAME>/scratchpad/`). This RFC removes the choice: attini always uses
the `.attini/main/` tier, the session tier is not named, and there is no flag,
environment variable, or per-session vocabulary left. A human who wants a
separate history still gets one: point the working directory at another
`.attini/main/` directory, or copy `.attini/main/` beside it, with ordinary
shell tools.

The decision is about the CLI contract, not the on-disk layout: the files stay
where they are, under `.attini/main/`, so the change is that the name is no
longer something an invocation can choose.

## Motivation

No invocation ever chose a session other than `main`. Every command takes
`-s/--session` and falls back to `ATTINI_SESSION_NAME` and then `main`, and in
practice the flag is omitted: `attini tell "fix the test"`, `attini approve`,
`attini status`, `attini last`. One session per working directory is the
shape people use, so the flag is a contract with no caller, and the
environment variable is a second path to the same place that nobody sets.

What the choice costs is paid every time. The CLI parses `-s` in four
subcommands (`tell`, `approve`, `last`, `status`), each with the same
default and env-var fallback, and the fallback rule is documented twice in
the README (once per command, and again in the environment table). The
session directory has to be validated (`session name must not be empty`,
`must not contain path separators or control characters`) and every path in
the codebase is computed by joining a name onto `.attini/`. A session name
is also what the `--grant session` scope names and what the status line
prints (`session=main`), so the term appears in the prompt text, the patch
tool's scratchpad rule, and the permission tiers, all to say "the one
session".

The result is a distinction the user has to hold in mind while nothing
behind it varies. If a second history is ever wanted, it is a directory to
make -- `mkdir` it to start one, `cp -r .attini/main .attini/work` to fork
one -- and a directory is something a human can name directly instead of
asking attini to name it through a flag or an environment variable. The
same decision was made for `attini ask` (now removed, with no way to ask the
model about a session besides `attini last`) and for `--skill` / `--plan`:
a feature with no real caller is removed rather than kept for symmetry.

## Design

### The session tier is `.attini/main/`, and it is not named

`main` is no longer a default that a name can replace; it is the path of
the session tier. Every place that computed a path from a session name
computes it against `.attini/main/` directly:

- `session_paths(name: &str)` and `session_root()` in `src/session.rs`
  become `session_dir() -> PathBuf` = `.attini/main/`, and the
  `SessionPaths` struct keeps its fields computed from that directory.
  The name validation (empty, separators, control characters) is removed
  because there is no name to validate.
- `Session::open(name)` becomes `Session::open()` (opens the
  `.attini/main/` directory); the LOCK message stops naming a session
  (`session is locked (holder pid N): ...`).
- `permissions::load(session_name)` becomes `permissions::load()` and
  `GrantScope::Session` loses its `&str` payload; `.attini/main/`
  `permissions.jsonl` is the session tier, `.attini/permissions.jsonl` the
  workspace tier as before. The tier labels in messages are unchanged.
- `ToolExecutor::new(..., session_name)` drops the name; its scratchpad
  rule is `.attini/main/scratchpad/`.
- `TellConfig.session_name` is removed; `render_tell_status_line` prints
  `session=main` or drops the token -- see the open question below.

### No flag, no environment variable

`-s/--session` is removed from `tell`, `approve`, `last`, and `status`; an
unknown flag is a usage error as any other. `ATTINI_SESSION_NAME` and
the `SESSION_ENV` constant are removed from `src/main.rs`. The README loses
the `-s NAME` from every usage line, the precedence paragraph, and the
environment-table row, and its `attini last -s main` examples become
`attini last`.

`--grant session|workspace` keeps the scope names: "session" there means
"the session tier's `permissions.jsonl`", which still exists (it is now
`.attini/main/permissions.jsonl`), so the word survives only as the name of
a permission tier and a scope value, not as something an invocation picks.

### What is not changed

- The on-disk layout: `.attini/main/` still holds `LOCK`,
  `conversation.jsonl`, `pending.json`, `permissions.jsonl`, and
  `scratchpad/`, and `.attini/permissions.jsonl` is still the workspace tier.
- The record format and the `conversation.jsonl` schema. Only the location
  is fixed; nothing a log records changes.
- `attini last` and `attini status` still read `.attini/main/` read-only;
  a missing `main` directory is still an error ("not found").
- `attini tell --quote PATH` still takes a directory path, not a name. The
  quoted directory is now always a `.attini/main/` (or a copy of one), and
  its own name is irrelevant.
- The `--grant session` promotion in a test that asserts the session
  `permissions.jsonl` is written keeps its meaning at the new path.

### What this looks like from the outside

```sh
attini tell "fix the test"        # .attini/main/
attini approve                     # the one pending set
attini status                      # lock, summary, pending, metrics
attini last                        # the last reply, read-only

# a second history, by hand:
mkdir -p ../other && cd ../other && attini tell "..."   # its own .attini/main/
cp -r .attini/main .attini/old                     # fork the history
```

`docs/design/intentionally-not-supported.md` gains an item saying a
session-name flag is not supported, so that the next reader does not add
`-s NAME` back on the way to a second history.

## Alternatives

**Keep `-s NAME` and everything it reaches.** The flag is the only way to
keep two histories in one working directory, but that is also true of two
directories, and no test, no script, and no documented workflow in this
repository uses a name other than `main`. Keeping it means keeping the
validation, the env-var fallback, the docs, and a name threaded through the
prompt and the permission tiers for a case nobody has asked for.

**Keep the name but fix it to `main` (a constant, no flag).** This is
what the design does in effect, but keeping the `session` word and the
`NAME` placeholder in the source makes it look like a value that still
varies, so the next reader has to find out that it cannot. Removing names
rather than pinning them says the truth once.

**Make the directory an environment variable (`ATTINI_SESSION_DIR=/path`).**
A second knob, this time for the path rather than the name, and one that
reintroduces the need to validate a value and to explain how it interacts
with the workspace-relative tiers. A directory can simply be `cd`-ed into
or copied; making the path a variable is a configuration mechanism for a
thing a shell already does.

**Leave session switching and add a second data directory per repository.**
Adding a tier above `.attini/` multiplies the tiers again without removing
the one that is unused; the flat, one-`main` layout is the simpler thing to
get to.

## Open questions

- **Does the status line keep `session=main`?** Today it prints
  `model=deepseek-flash session=main ctx=...`; with no name to choose the
  token is a constant. The expected answer is to keep the form for one
  release so scripts that read the line do not break, and remove the
  token in a later change that cites this RFC; a script reading `ctx=` is
  unaffected either way.
- **Should `--grant session` be renamed to `--grant main` or `--grant local`?**
  The expected answer is no: `session` is the permission tier's name
  (`.attini/main/permissions.jsonl`), which survives, and renaming it
  would change the CLI for a word whose meaning is unchanged.
- **Do `attini last` and `attini status` still accept a directory path so a
  copied `.attini/main/` can be inspected?** The expected answer is no: a
  copy is inspected with `attini last` from its own working directory, or
  with `cat`; adding a path argument is the same kind of knob this RFC
  removes.

## Outcome

