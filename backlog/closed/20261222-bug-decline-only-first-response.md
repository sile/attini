# Bug: decline applies to every response after `tell`, not just the first

## Summary

In a turn started by `attini tell`, a tool call without content is declined
not only when it is the first response but also on every response after a
tool has already run. A model that says something and calls a tool, then
calls a tool again without repeating content, is declined three times in a
row and the turn ends at the cap, even though its report already arrived in
the first response. The decline was meant to apply to the first response
after a prompt only.

## Reproduction

Start a turn from the human in a repository with a model that calls tools:

```text
attini tell "ok. palette ni susumou"
```

Observed on attini 0.0.4 (from a sibling repository):

```text
[tell] model=deepseek-flash session=main ctx=63673
(proceeding to the palette step; first RFC and SPEC.md ...)
[search ...] ok
[list ...] ok
[decline] tool calls declined: the model called tools without any content
[decline] tool calls declined: the model called tools without any content
[decline] tool calls declined: the model called tools without any content
```

The first response had content and its calls ran. The next three responses
had no content and were declined; the third hit `MAX_CONSECUTIVE_DECLINES`
(3) and the turn ended with `ToolsDeclined`.

## Observed behavior

`tell_cli::drive` sets `decline_tools` for the whole turn when the
continuation is a `Tell`-sourced `Prompt`, and `should_decline_tools` is
checked on every model response, not only the first. So after the first
response (content, calls executed) every later response with empty content
and tool calls is declined again, and three consecutive ones end the turn
with `InvocationEndReason::ToolsDeclined`.

The decline was introduced as a guard on the response that answers the
human's prompt itself: the model must say what it understood before the
first tool runs. Once it has said that and a tool has run, the following
responses are ordinary work in the same turn.

## Expected behavior

Only the first response of a `Tell` turn is declined. After the model has
answered with content and its calls have run, an empty-content tool call in
a later response of the same turn is executed as in any other turn.

This is what the human asked for when the decline was introduced: the
report is due once, at the prompt; the work that follows the report is
allowed to be silent tool use, the same as work anywhere else. A model that
has begun working and calls tools silently is not skipping the report -- it
has already given it.

## Notes

The closed RFC [20261221-rfc-decline-tool-calls-after-a-user-prompt](../closed/20261221-rfc-decline-tool-calls-after-a-user-prompt.md)
wrote the broad rule down ("The retry is not exempt"), so the code matches
its text; the text is what is wrong, and this bug records the correction.
The fix is to make the decline apply to the first response only: once a
response with content has been accepted and its calls have run, later
empty-content responses in the turn are not declined. `MAX_CONSECUTIVE_DECLINES`
stays as the guard for a model that answers the decline itself with another
empty call.

## Outcome

Fixed in 074d066 (PR #2). `tell_cli::drive` now tracks `decline_pending`
(initially `decline_tools`) and clears it once a response with content is
accepted, so only the first response of a `tell` turn is declined; a helper
`decline_pending_after` and a unit test record the transition.
