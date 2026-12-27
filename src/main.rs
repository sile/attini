use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use attini::session;
use attini::session_cmd;
use attini::tell_cli::{self, Continuation, PromptOrigin, RateLimit, TellConfig};

const EXIT_USAGE: u8 = 2;
const EXIT_RUNTIME: u8 = 1;
const DEFAULT_MODEL: &str = "deepseek-flash";

/// Environment variable that supplies a default model name when
/// `--model` is omitted.
const MODEL_ENV: &str = "ATTINI_MODEL_NAME";
/// Environment variable that supplies a default completion-token cap when
/// `--max-tokens` is omitted.
const MAX_TOKENS_ENV: &str = "ATTINI_MAX_TOKENS";
/// Environment variable that supplies a default sampling temperature when
/// `--temperature` is omitted.
const TEMPERATURE_ENV: &str = "ATTINI_TEMPERATURE";
/// Environment variable that supplies a default `command` tool timeout
/// (seconds) when `--command-timeout` is omitted.
const COMMAND_TIMEOUT_ENV: &str = "ATTINI_COMMAND_TIMEOUT_SECONDS";
/// Environment variable that supplies the agent-loop turn cap when
/// `--max-turns` is omitted.
const MAX_TURNS_ENV: &str = "ATTINI_MAX_TURNS";

/// Cap on how many bytes `--stdin` may contribute to the prompt, to avoid
/// bloating the user message with an unbounded paste.
const MAX_STDIN_BYTES: usize = 1024 * 1024;

/// Cap on how many bytes one `--quote` reply (the joined assistant records
/// of the quoted session) may contribute to the prompt. Compared against the
/// reply text itself, before it is wrapped in its marker block.
const MAX_QUOTE_BYTES: usize = 1024 * 1024;

/// Preview of a quoted reply echoed to stderr before the model runs: at most
/// this many lines or [`QUOTE_PREVIEW_CHARS`] Unicode scalar values, whichever
/// comes first.
const QUOTE_PREVIEW_LINES: usize = 10;
const QUOTE_PREVIEW_CHARS: usize = 1024;

// String forms of the tool-call cap defaults, exposed here because
// noargs' `default()` needs a `&'static str`. Kept in sync with the
// numeric constants in `attini::tell_cli` by
// `default_string_constants_stay_in_sync`.
const DEFAULT_TURN_TOOL_CALL_LIMIT_STR: &str = "20";
// String form of `tell_cli::DEFAULT_MAX_TURNS`, for the same reason.
const DEFAULT_MAX_TURNS_STR: &str = "100";
// String form of `tell_cli::DEFAULT_COMMAND_TIMEOUT_SECONDS`, for the same
// reason.
const DEFAULT_COMMAND_TIMEOUT_STR: &str = "180";
const DEFAULT_TOOL_CALL_RATE_STR: &str = "60/60";
const DEFAULT_SESSION_TOOL_CALL_MAX_STR: &str = "5000";

fn main() -> ExitCode {
    match run() {
        Ok(RunOutcome::Ok) => ExitCode::SUCCESS,
        Ok(RunOutcome::Exit(code)) => code,
        Err(RunError::Usage(err)) => {
            eprintln!("{err:?}");
            ExitCode::from(EXIT_USAGE)
        }
        Err(RunError::Runtime(msg)) => {
            eprintln!("attini: {msg}");
            ExitCode::from(EXIT_RUNTIME)
        }
    }
}

enum RunOutcome {
    Ok,
    Exit(ExitCode),
}

/// Result of probing one top-level command. Lets `run()` short-circuit
/// once a command is matched, so sibling commands are not recorded as
/// subcommands in help output.
#[derive(Debug, Clone, Copy)]
enum CommandOutcome {
    /// This top-level command was not the one named on the CLI.
    NotHandled,
    /// Matched and completed; stop.
    Done,
    /// Matched and requested a process exit; stop with this code.
    Exit(ExitCode),
    /// Matched but the user asked for help; stop probing siblings so
    /// `args.finish()` renders only this command's help.
    Help,
}

enum RunError {
    Usage(noargs::Error),
    Runtime(String),
}

impl From<noargs::Error> for RunError {
    fn from(err: noargs::Error) -> Self {
        Self::Usage(err)
    }
}

/// Append standard-input auxiliary content to the prompt, wrapped in an
/// unambiguous marker block so the model can tell where the pasted data
/// begins.
fn append_stdin_aux(prompt: String, stdin_text: &str) -> String {
    format!("{prompt}\n\n--- stdin ---\n{stdin_text}\n--- end stdin ---")
}

/// Append one quoted session's last reply to the prompt, wrapped in a marker
/// block whose header carries the path as the human wrote it. The header is
/// what keeps two quoted replies distinguishable.
fn append_quote_aux(prompt: String, path: &str, reply_text: &str) -> String {
    format!("{prompt}\n\n--- {path} last reply ---\n{reply_text}\n--- end {path} last reply ---")
}

/// Read one `--quote` session's last reply: validate that `path` is a
/// session directory with a reply to quote, then return the reply text.
///
/// Errors name the path when it is not a directory, has no
/// `conversation.jsonl`, is waiting for approval (there is no reply to
/// quote; `attini last` prints the pending requests instead), has no reply
/// yet, or has a reply larger than [`MAX_QUOTE_BYTES`]. Reads the session
/// directory without taking its `LOCK` and without writing to it.
/// Resolve a `--quote PATH` value to the state directory to read: `PATH`
/// itself when it is named `.attini`, else `<PATH>/.attini` when that is a
/// directory, else `PATH` as-is (so a plain directory with no `.attini/`
/// below it reports the same "no conversation.jsonl" error as before).
fn resolve_quote_dir(path: &str) -> PathBuf {
    let dir = Path::new(path);
    if dir.file_name().is_some_and(|n| n == ".attini") {
        return dir.to_path_buf();
    }
    let nested = dir.join(".attini");
    if nested.is_dir() {
        return nested;
    }
    dir.to_path_buf()
}

/// Normalize a path for display without touching the filesystem (not
/// canonicalised): drop `.` components, resolve `..` against a preceding
/// normal component, and keep a leading `/` or `..` as written.
fn normalize_display_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out.iter().collect()
}

/// Split a text into line spans as `[start, end)` char indices, the same
/// way `str::lines` splits (a trailing newline does not make a last line,
/// and a blank line is a `start == end` span), except a blank line in the
/// middle is a span too so line counts stay matched to the input.
fn char_line_spans(chars: &[char]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0usize;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            spans.push((start, i));
            start = i + 1;
        }
    }
    if start < chars.len() {
        spans.push((start, chars.len()));
    }
    spans
}

/// Build the stderr preview of one quoted reply: a header naming the state
/// directory that was read, the start of the reply, and a tail line saying
/// what was omitted when the reply is larger than the cap.
fn format_quote_preview(dir: &Path, reply_text: &str) -> String {
    let shown_dir = normalize_display_path(dir);
    let mut out = format!("quoted {}:", shown_dir.display());
    // Count what is shown by characters (Unicode scalar values), not bytes.
    let chars: Vec<char> = reply_text.chars().collect();
    let total_chars = chars.len();
    let lines: Vec<(usize, usize)> = char_line_spans(&chars);
    let first_non_blank = lines
        .iter()
        .position(|&(start, end)| !chars[start..end].iter().all(|c| c.is_whitespace()))
        .unwrap_or(0);
    let body = &lines[first_non_blank..];
    let mut printed_lines = 0usize;
    let mut printed_chars = 0usize;
    let mut shown_end = total_chars;
    let mut cut = false;
    for &(start, end) in body {
        if printed_lines >= QUOTE_PREVIEW_LINES {
            cut = true;
            shown_end = start;
            break;
        }
        let line_chars = end - start;
        if printed_chars + line_chars > QUOTE_PREVIEW_CHARS {
            let room = QUOTE_PREVIEW_CHARS - printed_chars;
            out.push('\n');
            out.extend(&chars[start..start + room]);
            printed_lines += 1;
            cut = true;
            shown_end = start + room;
            break;
        }
        out.push('\n');
        out.extend(&chars[start..end]);
        printed_chars += line_chars;
        printed_lines += 1;
    }
    // Anything not shown is in the tail, even when the cut landed on a line
    // boundary; the count is of the characters of the reply, which counts
    // the skipped leading blank lines (`shown_end` is the index where the
    // printed part ends).
    if cut {
        let omitted_lines = body.len().saturating_sub(printed_lines);
        let omitted_chars = total_chars.saturating_sub(shown_end);
        out.push_str(&format!(
            "\n... ({omitted_lines} more lines, {omitted_chars} chars)"
        ));
    }
    out
}

/// Read one `--quote` session's last reply: validate that `path` resolves to
/// a state directory with a reply to quote, then return the reply text.
///
/// `path` is the directory the human typed: the `.attini` directory itself,
/// or a directory that has one under it. Errors name `path` when it is not a
/// directory, has no `conversation.jsonl`, is waiting for approval (there is
/// no reply to quote; `attini last` prints the pending requests instead), has
/// no reply yet, or has a reply larger than [`MAX_QUOTE_BYTES`]. Reads the
/// state directory without taking its `LOCK` and without writing to it.
fn read_quote_reply(path: &str) -> Result<String, RunError> {
    let dir = resolve_quote_dir(path);
    if !dir.is_dir() {
        return Err(RunError::Runtime(format!(
            "--quote {path}: not a session directory"
        )));
    }
    let conversation = dir.join("conversation.jsonl");
    if !conversation.is_file() {
        return Err(RunError::Runtime(format!(
            "--quote {path}: no conversation.jsonl; not a session directory"
        )));
    }
    let pending = session::read_pending_summary(&dir.join("pending.json"))
        .map_err(|e| RunError::Runtime(format!("--quote {path}: {e}")))?;
    if !pending.unwrap_or_default().is_empty() {
        return Err(RunError::Runtime(format!(
            "--quote {path}: session is waiting for approval; there is no reply to quote"
        )));
    }
    let reply = session::load_last_turn_reply(&conversation)
        .map_err(|e| RunError::Runtime(format!("--quote {path}: {e}")))?;
    if reply.is_empty() {
        return Err(RunError::Runtime(format!("--quote {path}: no reply yet")));
    }
    let text = reply.join("\n\n");
    if text.len() > MAX_QUOTE_BYTES {
        return Err(RunError::Runtime(format!(
            "--quote {path}: last reply is {len} bytes, over the {MAX_QUOTE_BYTES} byte limit; \
             quote a shorter reply",
            len = text.len()
        )));
    }
    Ok(text)
}

/// Read the `--quote` replies in the order the flags were given. Each path
/// is validated and read up front, before any model call starts and before
/// `--stdin` is read. After a reply is read, its resolved state directory and
/// the start of the reply are printed to stderr, so a wrong path is visible
/// before the model spends tokens on it.
fn read_quote_auxiliary(paths: &[String]) -> Result<Vec<(String, String)>, RunError> {
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        let reply = read_quote_reply(path)?;
        let dir = resolve_quote_dir(path);
        eprintln!("{}", format_quote_preview(&dir, &reply));
        out.push((path.clone(), reply));
    }
    Ok(out)
}

/// Read the `--stdin` auxiliary prompt content. Reads until EOF, so a
/// terminal caller is told to finish with Ctrl+D (or Ctrl+C to cancel).
/// Errors when input exceeds [`MAX_STDIN_BYTES`]. Returns `None` (and
/// warns) when input is empty.
fn read_stdin_auxiliary() -> Result<Option<String>, RunError> {
    if std::io::stdin().is_terminal() {
        eprintln!(
            "note: --stdin: reading from the terminal; type your text and press EOF (Ctrl+D) to \
             send, or Ctrl+C to cancel"
        );
    }
    let mut buf = Vec::new();
    std::io::stdin()
        .read_to_end(&mut buf)
        .map_err(|e| RunError::Runtime(format!("failed to read standard input: {e}")))?;
    if buf.len() > MAX_STDIN_BYTES {
        return Err(RunError::Runtime(format!(
            "standard input exceeded {MAX_STDIN_BYTES} bytes; paste a smaller fragment"
        )));
    }
    let s = String::from_utf8(buf)
        .map_err(|e| RunError::Runtime(format!("standard input is not UTF-8: {e}")))?;
    if s.is_empty() {
        eprintln!("warning: --stdin produced empty input; continuing without it");
        Ok(None)
    } else {
        Ok(Some(s))
    }
}

/// Report an error if any raw argument was left unconsumed after parsing.
/// This is the non-consuming equivalent of noargs' `finish()` leftover check,
/// callable from handlers that receive `&mut RawArgs` (where `finish()`, which
/// takes ownership, cannot be called).
fn check_unconsumed_args(args: &noargs::RawArgs) -> Result<(), RunError> {
    if let Some((_, raw)) = args.remaining_args().next() {
        return Err(RunError::Usage(noargs::Error::other(
            args,
            format!("unexpected argument '{raw}' found"),
        )));
    }
    Ok(())
}

fn run() -> Result<RunOutcome, RunError> {
    let mut args = noargs::raw_args();
    args.metadata_mut().app_name = env!("CARGO_PKG_NAME");
    args.metadata_mut().app_description = "DeepSeek-based coding agent prototype.";

    if noargs::VERSION_FLAG.take(&mut args).is_present() {
        println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        return Ok(RunOutcome::Ok);
    }
    noargs::HELP_FLAG.take_help(&mut args);

    match try_run_tell(&mut args)? {
        CommandOutcome::NotHandled => {}
        CommandOutcome::Done => return Ok(RunOutcome::Ok),
        CommandOutcome::Exit(exit) => return Ok(RunOutcome::Exit(exit)),
        CommandOutcome::Help => {
            if let Some(help) = args.finish()? {
                print!("{help}");
            }
            return Ok(RunOutcome::Ok);
        }
    }
    match try_run_approve(&mut args)? {
        CommandOutcome::NotHandled => {}
        CommandOutcome::Done => return Ok(RunOutcome::Ok),
        CommandOutcome::Exit(exit) => return Ok(RunOutcome::Exit(exit)),
        CommandOutcome::Help => {
            if let Some(help) = args.finish()? {
                print!("{help}");
            }
            return Ok(RunOutcome::Ok);
        }
    }
    match try_run_last(&mut args)? {
        CommandOutcome::NotHandled => {}
        CommandOutcome::Done => return Ok(RunOutcome::Ok),
        CommandOutcome::Exit(exit) => return Ok(RunOutcome::Exit(exit)),
        CommandOutcome::Help => {
            if let Some(help) = args.finish()? {
                print!("{help}");
            }
            return Ok(RunOutcome::Ok);
        }
    }
    match try_run_status(&mut args)? {
        CommandOutcome::NotHandled => {}
        CommandOutcome::Done => return Ok(RunOutcome::Ok),
        CommandOutcome::Exit(exit) => return Ok(RunOutcome::Exit(exit)),
        CommandOutcome::Help => {
            if let Some(help) = args.finish()? {
                print!("{help}");
            }
            return Ok(RunOutcome::Ok);
        }
    }

    if let Some(help) = args.finish()? {
        print!("{help}");
    }
    Ok(RunOutcome::Ok)
}

fn try_run_tell(args: &mut noargs::RawArgs) -> Result<CommandOutcome, RunError> {
    if !noargs::cmd("tell")
        .doc("Tell the agent what to do; it runs one turn against a persistent session")
        .take(args)
        .is_present()
    {
        return Ok(CommandOutcome::NotHandled);
    }

    let model: String = noargs::opt("model")
        .ty("NAME")
        .doc("Model name")
        .default(DEFAULT_MODEL)
        .env(MODEL_ENV)
        .take(args)
        .then(|o| o.value().parse())?;
    let turn_tool_call_limit: usize = noargs::opt("turn-tool-call-limit")
        .ty("N")
        .doc(
            "Maximum tool calls admitted per model turn. Extras get a synthetic error \
             result and the loop advances to the next turn.",
        )
        .default(DEFAULT_TURN_TOOL_CALL_LIMIT_STR)
        .take(args)
        .then(|o| o.value().parse())?;
    let tool_call_rate_raw: String = noargs::opt("tool-call-rate")
        .ty("CALLS/SECS|none")
        .doc(
            "Sliding-window rate cap on admitted tool calls, formatted as \
             <calls>/<window_seconds>. Use `none` to disable.",
        )
        .default(DEFAULT_TOOL_CALL_RATE_STR)
        .take(args)
        .then(|o| o.value().parse())?;
    let session_tool_call_max_raw: String = noargs::opt("session-tool-call-max")
        .ty("N|none")
        .doc(
            "Invocation-scope backstop on admitted tool calls. Reaching it ends the \
             invocation with reason=session_tool_call_exhausted. Use `none` to disable.",
        )
        .default(DEFAULT_SESSION_TOOL_CALL_MAX_STR)
        .take(args)
        .then(|o| o.value().parse())?;
    let max_turns: usize = noargs::opt("max-turns")
        .ty("N")
        .doc(
            "Maximum agent-loop turns for this invocation. Reaching it stops the \
             session so it can be resumed with `attini approve`.",
        )
        .default(DEFAULT_MAX_TURNS_STR)
        .env(MAX_TURNS_ENV)
        .take(args)
        .then(|o| o.value().parse())?;
    let max_tokens: Option<u64> = noargs::opt("max-tokens")
        .ty("N")
        .doc("Maximum completion tokens per model call; `none` uses the model default")
        .env(MAX_TOKENS_ENV)
        .take(args)
        .present_and_then(|o| o.value().parse::<u64>())?;

    let temperature: Option<f64> = noargs::opt("temperature")
        .short('t')
        .ty("N")
        .doc(
            "Sampling temperature for model calls; 0 is deterministic. Default 0 for code editing.",
        )
        .env(TEMPERATURE_ENV)
        .take(args)
        .present_and_then(|o| o.value().parse::<f64>())?;

    let command_timeout_seconds: Option<u64> = noargs::opt("command-timeout")
        .ty("N")
        .doc(
            "Wall-clock cap in seconds on a single `command` tool call; the child is killed \
             (SIGTERM, then SIGKILL) on expiry. Default 180. `0` disables the cap.",
        )
        .default(DEFAULT_COMMAND_TIMEOUT_STR)
        .env(COMMAND_TIMEOUT_ENV)
        .take(args)
        .present_and_then(|o| o.value().parse::<u64>())?;

    // No `.env()` here on purpose: the env var
    // (`ATTINI_COMPACTION_TRIGGER_TOKENS_KB`) is read separately by
    // `resolve_compaction_trigger_tokens`, which *warns and falls back*
    // on a bad value rather than aborting. Routing it through noargs'
    // `.env()` would make a typo a hard usage error, which is the right
    // call for the flag but not for the environment.
    let compaction_trigger_kb: Option<u64> = noargs::opt("compaction-trigger-kb")
        .ty("N")
        .doc(
            "Auto-compaction threshold in kilobytes (1 KB = 1024 tokens); when the previous \
             prompt exceeds it the next turn summarises first. Default 64 (65536 tokens). \
             Overrides ATTINI_COMPACTION_TRIGGER_TOKENS_KB.",
        )
        .take(args)
        .present_and_then(|o| o.value().parse::<u64>())?;

    // `--image` is repeatable: calling `take` in a loop collects every
    // occurrence in order, which is the shape `noargs`'s own
    // `examples/arrays.rs` documents for a same-name option. The order
    // is the order the user wrote the flags in, and it is the order the
    // images reach the model.
    let mut images: Vec<PathBuf> = Vec::new();
    let image_opt = noargs::opt("image").short('i').ty("PATH").doc(
        "Attach an image file (PNG, JPEG, GIF or WebP, up to 8 MiB) to this turn's user \
             message. Repeatable. The path is read under the same `read` rules as the `read` \
             tool; the bytes are sent once and stored nowhere.",
    );
    while let Some(o) = image_opt
        .take(args)
        .present_and_then(|o| o.value().parse::<PathBuf>())?
    {
        images.push(o);
    }

    let use_stdin = noargs::flag("stdin")
        .short('I')
        .doc(
            "Read standard input and append it to the prompt as auxiliary content \
             (not a file). Reads until EOF (from a terminal, press Ctrl+D); caps at 1 MiB.",
        )
        .take(args)
        .is_present();

    // `--quote` is repeatable, collected in the shape `--image` uses: the
    // order is the order the flags were written, and the order the replies
    // reach the prompt. The value is a directory whose `.attini/` holds the
    // state to quote (a repository or working directory); passing the
    // `.attini` directory itself still works. The resolving is done by
    // `resolve_quote_dir` inside `read_quote_reply`.
    let mut quotes: Vec<String> = Vec::new();
    let quote_opt = noargs::opt("quote").short('q').ty("PATH").doc(
        "Append another session's last reply (what `attini last` prints) to this turn's \
         prompt as a `--- <PATH> last reply ---` block. PATH is a directory whose \
         `.attini/` holds the state to quote (a repository or working directory); passing \
         the `.attini` directory itself still works. Repeatable; blocks appear in flag \
         order, before any `--stdin` block. Errors if PATH has no conversation.jsonl, has \
         no reply yet, is waiting for approval, or has a reply over 1 MiB. Read-only: no \
         LOCK is taken on the quoted session. The resolved `.attini` directory and the \
         start of the reply are echoed to stderr.",
    );
    while let Some(o) = quote_opt
        .take(args)
        .present_and_then(|o| o.value().parse::<String>())?
    {
        quotes.push(o);
    }

    let prompt: Option<String> = noargs::arg("[PROMPT]")
        .doc("User prompt for this turn")
        .example("List the files in src/")
        .take(args)
        .present_and_then(|a| a.value().parse())?;

    if args.metadata().help_mode {
        return Ok(CommandOutcome::Help);
    }
    // Validate that no unexpected arguments remain before running the agent.
    // Without this, `attini tell hello world` silently dropped `world`.
    check_unconsumed_args(args)?;

    let tool_call_rate = parse_tool_call_rate(&tool_call_rate_raw)?;
    let session_tool_call_max = parse_session_tool_call_max(&session_tool_call_max_raw)?;

    let p = match prompt {
        Some(p) => p,
        None => {
            return Err(RunError::Runtime(
                "PROMPT is required (to approve a pending call, use `attini approve`)".to_string(),
            ));
        }
    };
    let mut p = p;
    for (path, reply) in read_quote_auxiliary(&quotes)? {
        p = append_quote_aux(p, &path, &reply);
    }
    let p = if use_stdin {
        match read_stdin_auxiliary()? {
            Some(text) => append_stdin_aux(p, &text),
            None => p,
        }
    } else {
        p
    };
    let cont = Continuation::Prompt {
        text: p,
        origin: PromptOrigin::Tell,
    };

    let authorization = attini::sansio::permissions::Authorization::PerTool;

    let workspace_root = std::env::current_dir()
        .map_err(|e| RunError::Runtime(format!("failed to read current dir: {e}")))?;
    let cfg = TellConfig {
        model,
        max_tokens,
        workspace_root,
        max_turns,
        turn_tool_call_limit,
        tool_call_rate,
        session_tool_call_max,
        authorization,
        temperature,
        remember_grant: false,
        command_timeout_seconds,
        compaction_trigger_kb,
        follow_session_model: false,
        images,
        image_parts: (Vec::new(), Vec::new()),
    };
    match tell_cli::run(cfg, cont).map_err(|e| RunError::Runtime(e.to_string()))? {
        tell_cli::TellOutcome::Exit(code) => Ok(CommandOutcome::Exit(code)),
    }
}

// -------------------------------------------------------------------
// `attini approve` command
// -------------------------------------------------------------------

/// Resume a stopped session. Three cases, one human act — "yes, go on":
///
/// - the session has a pending tool call: it is approved and executed;
/// - the previous invocation ended in a transport failure before any
///   assistant output (e.g. connection reset): the identical request is
///   re-issued;
/// - the session stopped at `max_turns`: a fixed continuation message is
///   appended and the turn continues.
///
/// `--grant` only applies to the pending-call case and is ignored when
/// there is nothing to approve.
///
/// This is a dedicated subcommand rather than a `--approve` flag on
/// `tell`: `tell` keeps an optional positional `<PROMPT>`, so a
/// mistyped flag (`--approv`) is silently absorbed as the prompt and
/// starts an unintended model turn. A subcommand has no positional, so
/// an unknown flag fails cleanly. See `docs/design/approve-command.md`.
fn try_run_approve(args: &mut noargs::RawArgs) -> Result<CommandOutcome, RunError> {
    if !noargs::cmd("approve")
        .doc("Resume a stopped session: approve its pending tool call(s), or continue at max_turns")
        .take(args)
        .is_present()
    {
        return Ok(CommandOutcome::NotHandled);
    }
    // `approve` follows the session's own model (its plan and summariser
    // calls must match the model the conversation has been using), so
    // there is deliberately no `--model` option here.
    // --grant: fold a persistent auto-approve rule into the
    // approval, so the rule is written without editing permissions.jsonl.
    let remember_grant = noargs::flag("grant")
        .doc(
            "Also persist an auto-approve rule for the approved call in \
             .attini/permissions.jsonl. Without it the call is approved for this run only.",
        )
        .take(args)
        .is_present();
    let command_timeout_seconds: Option<u64> = noargs::opt("command-timeout")
        .ty("N")
        .doc(
            "Wall-clock cap in seconds on a single `command` tool call; the child is killed \
             (SIGTERM, then SIGKILL) on expiry. Default 180. `0` disables the cap.",
        )
        .default(DEFAULT_COMMAND_TIMEOUT_STR)
        .env(COMMAND_TIMEOUT_ENV)
        .take(args)
        .present_and_then(|o| o.value().parse::<u64>())?;
    // Resume honours the same turn cap as `tell` so a session cut off at
    // `max_turns` and continued here uses the limit the user chose (flag,
    // then `ATTINI_MAX_TURNS`, then the default).
    let max_turns: usize = noargs::opt("max-turns")
        .ty("N")
        .doc(
            "Maximum agent-loop turns for this invocation. Reaching it stops the \
             session so it can be resumed with `attini approve`.",
        )
        .default(DEFAULT_MAX_TURNS_STR)
        .env(MAX_TURNS_ENV)
        .take(args)
        .then(|o| o.value().parse())?;

    if args.metadata().help_mode {
        return Ok(CommandOutcome::Help);
    }
    // No positional: an unknown token (e.g. `--approv`) is a hard error,
    // not silently absorbed.
    check_unconsumed_args(args)?;

    let workspace_root = std::env::current_dir()
        .map_err(|e| RunError::Runtime(format!("failed to read current dir: {e}")))?;
    let cfg = TellConfig {
        model: DEFAULT_MODEL.to_string(),
        max_tokens: None,
        workspace_root,
        max_turns,
        turn_tool_call_limit: DEFAULT_TURN_TOOL_CALL_LIMIT_STR
            .parse()
            .map_err(|e| RunError::Runtime(format!("bad default turn limit: {e}")))?,
        tool_call_rate: parse_tool_call_rate(DEFAULT_TOOL_CALL_RATE_STR)?,
        session_tool_call_max: parse_session_tool_call_max(DEFAULT_SESSION_TOOL_CALL_MAX_STR)?,
        authorization: attini::sansio::permissions::Authorization::PerTool,
        temperature: None,
        remember_grant,
        command_timeout_seconds,
        compaction_trigger_kb: None,
        follow_session_model: true,
        // `approve` resumes a session and never attaches a new image: the
        // image would belong to a turn that is not being written here.
        images: Vec::new(),
        image_parts: (Vec::new(), Vec::new()),
    };
    match tell_cli::run(cfg, Continuation::Approve).map_err(|e| RunError::Runtime(e.to_string()))? {
        tell_cli::TellOutcome::Exit(code) => Ok(CommandOutcome::Exit(code)),
    }
}

fn parse_tool_call_rate(raw: &str) -> Result<Option<RateLimit>, RunError> {
    if raw == "none" {
        return Ok(None);
    }
    let (calls_str, window_str) = raw.split_once('/').ok_or_else(|| {
        RunError::Runtime(format!(
            "--tool-call-rate must be <calls>/<window_seconds> or `none` (got {raw:?})"
        ))
    })?;
    let calls: usize = calls_str.parse().map_err(|e| {
        RunError::Runtime(format!(
            "--tool-call-rate calls part {calls_str:?} is not a non-negative integer: {e}"
        ))
    })?;
    let window_secs: u64 = window_str.parse().map_err(|e| {
        RunError::Runtime(format!(
            "--tool-call-rate window part {window_str:?} is not a non-negative integer: {e}"
        ))
    })?;
    if calls == 0 || window_secs == 0 {
        return Err(RunError::Runtime(
            "--tool-call-rate calls and window must both be positive (use `none` to disable)"
                .to_string(),
        ));
    }
    Ok(Some(RateLimit {
        calls,
        window: std::time::Duration::from_secs(window_secs),
    }))
}

fn parse_session_tool_call_max(raw: &str) -> Result<Option<usize>, RunError> {
    if raw == "none" {
        return Ok(None);
    }
    let n: usize = raw.parse().map_err(|e| {
        RunError::Runtime(format!(
            "--session-tool-call-max must be a non-negative integer or `none` (got {raw:?}): {e}"
        ))
    })?;
    if n == 0 {
        return Err(RunError::Runtime(
            "--session-tool-call-max must be positive (use `none` to disable)".to_string(),
        ));
    }
    Ok(Some(n))
}

fn try_run_last(args: &mut noargs::RawArgs) -> Result<CommandOutcome, RunError> {
    if !noargs::cmd("last")
        .doc("Print the end of one session: the model's reply to the last prompt, or the approval it stopped on.")
        .take(args)
        .is_present()
    {
        return Ok(CommandOutcome::NotHandled);
    }
    if args.metadata().help_mode {
        return Ok(CommandOutcome::Help);
    }
    check_unconsumed_args(args)?;
    session_cmd::run_last().map_err(|e| RunError::Runtime(e.to_string()))?;
    Ok(CommandOutcome::Done)
}

fn try_run_status(args: &mut noargs::RawArgs) -> Result<CommandOutcome, RunError> {
    if !noargs::cmd("status")
        .doc("Show one session's current state (lock, summary, pending) and aggregate metrics.")
        .take(args)
        .is_present()
    {
        return Ok(CommandOutcome::NotHandled);
    }
    let json = noargs::flag("json")
        .doc("Emit the whole overview as a JSON object")
        .take(args)
        .is_present();
    if args.metadata().help_mode {
        return Ok(CommandOutcome::Help);
    }
    session_cmd::run_status(json).map_err(|e| RunError::Runtime(e.to_string()))?;
    Ok(CommandOutcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use attini::tell_cli::{
        DEFAULT_COMMAND_TIMEOUT_SECONDS, DEFAULT_MAX_TURNS, DEFAULT_SESSION_TOOL_CALL_MAX,
        DEFAULT_TOOL_CALL_RATE_CALLS, DEFAULT_TOOL_CALL_RATE_WINDOW_SECS,
        DEFAULT_TURN_TOOL_CALL_LIMIT,
    };

    #[test]
    fn default_string_constants_stay_in_sync() {
        // The `.default()` argument of noargs::opt requires a
        // `&'static str`, so the CLI mirrors the numeric defaults in
        // `tell_cli` with these string constants. This test guards
        // against them silently drifting apart.
        assert_eq!(
            DEFAULT_TURN_TOOL_CALL_LIMIT_STR,
            DEFAULT_TURN_TOOL_CALL_LIMIT.to_string()
        );
        assert_eq!(
            DEFAULT_TOOL_CALL_RATE_STR,
            format!(
                "{}/{}",
                DEFAULT_TOOL_CALL_RATE_CALLS, DEFAULT_TOOL_CALL_RATE_WINDOW_SECS
            )
        );
        assert_eq!(
            DEFAULT_SESSION_TOOL_CALL_MAX_STR,
            DEFAULT_SESSION_TOOL_CALL_MAX.to_string()
        );
        assert_eq!(DEFAULT_MAX_TURNS_STR, DEFAULT_MAX_TURNS.to_string());
        assert_eq!(
            DEFAULT_COMMAND_TIMEOUT_STR,
            DEFAULT_COMMAND_TIMEOUT_SECONDS.to_string()
        );
    }

    #[test]
    fn tool_call_rate_none_disables() {
        match parse_tool_call_rate("none") {
            Ok(None) => {}
            other => panic!("expected Ok(None), got is_ok={}", other.is_ok()),
        }
    }

    #[test]
    fn tool_call_rate_valid_form_parses() {
        match parse_tool_call_rate("30/15") {
            Ok(Some(rl)) => {
                assert_eq!(rl.calls, 30);
                assert_eq!(rl.window, std::time::Duration::from_secs(15));
            }
            other => panic!("expected Ok(Some(...)), got is_ok={}", other.is_ok()),
        }
    }

    #[test]
    fn tool_call_rate_missing_slash_errors() {
        assert!(parse_tool_call_rate("30").is_err());
    }

    #[test]
    fn tool_call_rate_zero_parts_error() {
        assert!(parse_tool_call_rate("0/60").is_err());
        assert!(parse_tool_call_rate("60/0").is_err());
    }

    #[test]
    fn tool_call_rate_non_integer_errors() {
        assert!(parse_tool_call_rate("abc/60").is_err());
        assert!(parse_tool_call_rate("60/xyz").is_err());
    }

    #[test]
    fn session_tool_call_max_none_disables() {
        match parse_session_tool_call_max("none") {
            Ok(None) => {}
            other => panic!("expected Ok(None), got is_ok={}", other.is_ok()),
        }
    }

    #[test]
    fn session_tool_call_max_positive_parses() {
        match parse_session_tool_call_max("42") {
            Ok(Some(n)) => assert_eq!(n, 42),
            other => panic!("expected Ok(Some(42)), got is_ok={}", other.is_ok()),
        }
    }

    #[test]
    fn session_tool_call_max_zero_errors() {
        assert!(parse_session_tool_call_max("0").is_err());
    }

    #[test]
    fn session_tool_call_max_non_integer_errors() {
        assert!(parse_session_tool_call_max("abc").is_err());
    }

    #[test]
    fn unconsumed_args_catch_extra_positions() {
        // `attini tell hello world` used to silently drop `world`; the
        // leftover check must now reject it as a usage error.
        let mut args = noargs::RawArgs::new(
            ["attini", "tell", "hello", "world"]
                .iter()
                .map(|s| s.to_string()),
        );
        noargs::cmd("tell").take(&mut args);
        noargs::arg("[PROMPT]").take(&mut args);
        assert!(check_unconsumed_args(&args).is_err());
    }

    #[test]
    fn unconsumed_args_ok_when_all_consumed() {
        let mut args =
            noargs::RawArgs::new(["attini", "tell", "hello"].iter().map(|s| s.to_string()));
        noargs::cmd("tell").take(&mut args);
        noargs::arg("[PROMPT]").take(&mut args);
        assert!(check_unconsumed_args(&args).is_ok());
    }

    #[test]
    fn append_stdin_aux_wraps_content() {
        let out = append_stdin_aux("summarise".to_string(), "the quick brown fox");
        assert_eq!(
            out,
            "summarise\n\n--- stdin ---\nthe quick brown fox\n--- end stdin ---"
        );
    }

    #[test]
    fn append_quote_aux_wraps_content_with_path() {
        let out = append_quote_aux("continue".to_string(), "../other/.attini", "done");
        assert_eq!(
            out,
            "continue\n\n--- ../other/.attini last reply ---\ndone\n--- end ../other/.attini last reply ---"
        );
    }

    #[test]
    fn quote_blocks_precede_the_stdin_block() {
        let p = append_quote_aux("go".to_string(), "a/.attini", "r1");
        let p = append_quote_aux(p, "b/.attini", "r2");
        let p = append_stdin_aux(p, "pasted");
        assert_eq!(
            p,
            "go\n\n--- a/.attini last reply ---\nr1\n--- end a/.attini last reply ---\n\n--- b/.attini last reply ---\nr2\n--- end b/.attini last reply ---\n\n--- stdin ---\npasted\n--- end stdin ---"
        );
    }

    #[test]
    fn read_quote_reply_errors_for_a_missing_path() {
        let err = read_quote_reply("/nonexistent/attini-quote-test").unwrap_err();
        match err {
            RunError::Runtime(msg) => assert!(msg.contains("not a session directory"), "{msg}"),
            _ => panic!("expected Runtime error"),
        }
    }

    #[test]
    fn read_quote_reply_returns_the_last_turn_reply() {
        let dir = std::env::temp_dir().join(format!("attini-quote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conversation = dir.join("conversation.jsonl");
        std::fs::write(
            &conversation,
            concat!(
                r#"{"kind":"user","ts":1,"text":"hi"}"#,
                "\n",
                r#"{"kind":"assistant","ts":2,"content":"first","tool_calls":[]}"#,
                "\n",
                r#"{"kind":"user","ts":3,"text":"again"}"#,
                "\n",
                r#"{"kind":"assistant","ts":4,"content":"the last reply","tool_calls":[]}"#,
                "\n"
            ),
        )
        .unwrap();
        let reply = read_quote_reply(dir.to_str().unwrap()).unwrap_or_else(|e| match e {
            RunError::Runtime(msg) => panic!("{msg}"),
            RunError::Usage(e) => panic!("{e:?}"),
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(reply, "the last reply");
    }

    #[test]
    fn read_quote_reply_errors_when_the_session_is_waiting_for_approval() {
        let dir =
            std::env::temp_dir().join(format!("attini-quote-pending-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("conversation.jsonl"),
            concat!(
                r#"{"kind":"user","ts":1,"text":"hi"}"#,
                "\n",
                r#"{"kind":"assistant","ts":2,"content":"done","tool_calls":[]}"#,
                "\n"
            ),
        )
        .unwrap();
        // A pending.json with one parked call is all `read_pending_summary`
        // needs to report the session as waiting.
        std::fs::write(
            dir.join("pending.json"),
            r#"[{"call_id":"c1","tool_kind":"command","function_name":"command","arguments_json":"{}","preview":"ls","ts":3}]"#,
        )
        .unwrap();
        let err = read_quote_reply(dir.to_str().unwrap()).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        match err {
            RunError::Runtime(msg) => assert!(msg.contains("waiting for approval"), "{msg}"),
            _ => panic!("expected Runtime error"),
        }
    }

    #[test]
    fn read_quote_reply_errors_when_there_is_no_reply_yet() {
        let dir =
            std::env::temp_dir().join(format!("attini-quote-empty-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("conversation.jsonl"), "").unwrap();
        let err = read_quote_reply(dir.to_str().unwrap()).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        match err {
            RunError::Runtime(msg) => assert!(msg.contains("no reply yet"), "{msg}"),
            _ => panic!("expected Runtime error"),
        }
    }

    #[test]
    fn resolve_quote_dir_takes_a_plain_directory_to_its_attini() {
        let root =
            std::env::temp_dir().join(format!("attini-resolve-quote-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let state = root.join("repo").join(".attini");
        std::fs::create_dir_all(&state).unwrap();
        let repo = root.join("repo");
        assert_eq!(resolve_quote_dir(repo.to_str().unwrap()), state);
        assert_eq!(resolve_quote_dir(state.to_str().unwrap()), state);
        let state_slash = format!("{}/", state.to_str().unwrap());
        assert_eq!(resolve_quote_dir(&state_slash), state);
        // A directory with no `.attini` below it stays as written.
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(resolve_quote_dir(plain.to_str().unwrap()), plain);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_quote_reply_resolves_a_repository_directory() {
        let root =
            std::env::temp_dir().join(format!("attini-quote-repo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let state = root.join("other").join(".attini");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("conversation.jsonl"),
            concat!(
                r#"{"kind":"user","ts":1,"text":"hi"}"#,
                "\n",
                r#"{"kind":"assistant","ts":2,"content":"from the other repo","tool_calls":[]}"#,
                "\n"
            ),
        )
        .unwrap();
        let repo = root.join("other");
        let reply = read_quote_reply(repo.to_str().unwrap()).unwrap_or_else(|e| match e {
            RunError::Runtime(msg) => panic!("{msg}"),
            RunError::Usage(e) => panic!("{e:?}"),
        });
        assert_eq!(reply, "from the other repo");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalize_display_path_drops_curdir_and_resolves_parent() {
        assert_eq!(
            normalize_display_path(Path::new("./other/.attini")),
            PathBuf::from("other/.attini")
        );
        assert_eq!(
            normalize_display_path(Path::new("../other/.attini")),
            PathBuf::from("../other/.attini")
        );
        assert_eq!(
            normalize_display_path(Path::new("a/b/../other/.attini")),
            PathBuf::from("a/other/.attini")
        );
    }

    #[test]
    fn quote_preview_shows_the_head_and_a_tail() {
        let dir = Path::new("./other/.attini");
        let reply = "line one\nline two";
        assert_eq!(
            format_quote_preview(dir, reply),
            "quoted other/.attini:\nline one\nline two"
        );

        let long = (1..=15)
            .map(|i| format!("l{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let out = format_quote_preview(dir, &long);
        assert!(out.starts_with("quoted other/.attini:\nl1\nl2\n"), "{out}");
        assert!(out.ends_with("\n... (5 more lines, 19 chars)"), "{out}");

        // A first line that is blank starts at the first non-blank line;
        // the tail does not count the skipped blank lines as omitted.
        let out = format_quote_preview(dir, "\n\nhello");
        assert_eq!(out, "quoted other/.attini:\nhello");
    }

    #[test]
    fn quote_preview_caps_characters_not_bytes() {
        let dir = Path::new(".attini");
        let reply = "あ".repeat(QUOTE_PREVIEW_CHARS + 10);
        let out = format_quote_preview(dir, &reply);
        let body = out.strip_prefix("quoted .attini:\n").unwrap();
        let body = body.split('\n').next().unwrap();
        assert_eq!(body.chars().count(), QUOTE_PREVIEW_CHARS);
        assert!(out.ends_with("\n... (0 more lines, 10 chars)"), "{out}");
    }
}
