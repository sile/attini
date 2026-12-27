attini
======

[![attini](https://img.shields.io/crates/v/attini.svg)](https://crates.io/crates/attini)
[![Actions Status](https://github.com/sile/attini/workflows/CI/badge.svg)](https://github.com/sile/attini/actions)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**WIP**

A CLI coding agent that aims to be as autonomous as it can be, without ever
leaving your control.

attini works in your workspace: it reads and searches files, edits them,
and runs commands. Reversible changes are applied on its own; anything
consequential is shown as a preview and waits for your approval.

Features
--------

- Semi-autonomous: safe, reversible edits are applied directly, and every
  consequential action (a new file, a change outside git, a command not
  allowed by your rules) stops for approval
- Explicit: context enters only when you put it in the prompt or `--stdin`;
  there is no hidden memory, skill discovery, or `AGENTS.md` scan
- Observable: the state is plain files under `.attini/`, and `attini last` /
  `attini status` show what the agent did and what it is waiting for
- Resumable: a stopped session (waiting for approval, out of turns,
  interrupted) is continued with `attini approve`
- Approval rules live in a hand-editable `.attini/permissions.jsonl`

Installation
------------

```shell
cargo install attini
```

Set `DEEPSEEK_API_KEY` before use. `DEEPSEEK_BASE_URL` points attini at an
OpenAI-compatible endpoint instead of DeepSeek.

Basic usage
-----------

```shell
# Ask the agent to do something in the current directory.
attini tell "Fix the failing test in src/lib.rs"

# A consequential action stops for approval; see what it wants to do,
# then approve (or deny by running tell with a new prompt).
attini last
attini approve
```

If the command needs an allow rule (for example `cargo test`),
`attini approve` runs it once. `attini approve --grant` also writes the rule
to `.attini/permissions.jsonl` so the same kind of command is not asked
again.

Commands
--------

- `attini tell [OPTIONS] "<PROMPT>"` -- run one turn against the session in
  the current directory. `--stdin` appends standard input to the prompt,
  `--quote PATH` appends another directory's last reply, and `--image PATH`
  attaches an image.
- `attini approve [--grant]` -- resume a stopped session: approve the
  pending action and continue, or continue a turn that stopped at its turn
  limit.
- `attini last` -- print the model's reply to the last prompt, or the
  approval it is waiting on.
- `attini status [--json]` -- print the session state.

`attini tell --help` lists the remaining options.

Documentation
-------------

Design notes are under [`docs/design/`](docs/design/).
