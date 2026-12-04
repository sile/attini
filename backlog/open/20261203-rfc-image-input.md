# RFC: let a prompt carry images, and attach them on the wire in the shape DeepSeek expects

## Summary

A new `attini tell` flag, `--image PATH` / `-i`, attaches an image to the
message that invocation sends, and that user message goes on the wire as
text plus OpenAI-shaped image parts instead of a bare string. The path is one
the human typed on the command line, so it is read as the operator's file and
is not filtered by the `read` rule, which exists to stop the model from
opening a path it chose; the file is still checked for existence, size and a
recognised format before anything is sent. The only encoding attini produces
is a data URL. What comes back from the model is text, as today: attini gains
no capability for images in tool results, and no image tool.

The motivating pairing is a drawing tool that emits a text-based image
format (SVG, for one): its output is already half-readable, so a text model
deals with most of it, but the judgement of what was drawn is weak from the
markup alone, and a multimodal model's direct look at the picture is where
that judgement comes from. attini has to be able to put the picture in front
of the model for that to happen.

## Motivation

Today a `tell` prompt is a string and nothing else. `ChatMessage::User`
carries a `String`, the session record stores it, compaction counts its
length, and the request serialises it as `"content": "..."`. There is no
place in any of those for bytes that are not text, so an image cannot reach
the model at all, whatever the model can accept.

The concrete case: a session in which the model writes an SVG, the human
renders it, and the next turn asks "is this what I asked for?". With text
only, the answer is a guess about markup. With the image attached, it is a
look at the picture -- which is the whole reason the drawing tool was paired
with a multimodal model in the first place.

Without this, the fallback is `command` and something that prints the file as
base64 into the tool result, which the model then cannot see as an image
anyway, or a shell one-liner that reaches the API outside attini, which
bypasses the permission rules and the recorded transcript both.

## Design

### The message type

`ChatMessage::User` becomes a struct variant whose images are *references*
(media type, size, sha256), never bytes:

```rust
User {
    text: String,
    images: Vec<ImageRef>,
}
```

`ImagePart { media_type, data_base64 }` is the wire-only shape, and
`ChatMessage::Images(UserContent)` is the transient variant the shell builds
from `User` just before serialising. Keeping base64 out of the stored message
is what lets the record written to `conversation.jsonl` stay small. The
constructor `ChatMessage::user(text)` keeps every existing call site a
one-line change and keeps the tests that build a user turn unchanged in
meaning. `ChatMessage::User` is matched in a handful of places -- the
compaction length and boundary helpers in `src/tell_cli.rs`, the record
parser and writer in `src/session.rs`, the request serialiser in
`src/sansio/deepseek.rs` -- and each of those learns about `images` in the
same change.

The split is the one this RFC settled after the first draft: bytes in the message
would have been megabytes in memory for the whole conversation, and would have
made "record the references, not the pixels" impossible to state in the type.

### The wire shape

With no images, the serialiser emits the string it emits today:

```json
{"role": "user", "content": "hello"}
```

With images, it emits an array of parts, text first and images after:

```json
{"role": "user", "content": [
  {"type": "text", "text": "hello"},
  {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0..."}}
]}
```

which is the OpenAI Chat Completions shape that DeepSeek's API advertises
for image input. The two shapes differ by one `if`, so a session that never
attaches an image sends exactly the body it sends today, and the wire tests
that assert that string keep passing.

### Reading the file

`--image PATH` names a file the human chose when they typed the command, so
it is read as that: relative paths are joined against the workspace root and
canonicalised exactly as `read` does (so `..` and symlinks resolve the same
way), and the `read` rule is not consulted. The file's bytes are read by the
shell (the sans-I/O core never touches the filesystem), the media type is
sniffed from the first bytes -- PNG, JPEG, GIF, WebP -- and the encoded form
is a data URL. `--image` may repeat; each occurrence is one part.

Why not the `read` rule, when an earlier draft of this RFC used it? The
`read` rule answers one question -- may the *model* open this path, given a
path that arrived as a tool argument it chose? `--image` is not that: it is
an argv entry the operator wrote, in the same position as `--stdin` content.
Applying the rule would have attini refuse a file its own operator handed it
("you have not allowed reading that place"), which nothing in the rule's
purpose supports. The first draft reused it because a new permission kind
looked like more change than the trial wanted to carry; that is a cost
argument, not a reason the rule's purpose gives, and it lost to the fact that
it makes the flag behave against the human's expressed intent.

A file that is not one of those types is refused before anything is sent,
with an error naming the flag and the path, and so is a missing one. Size is
capped by a `IMAGE_MAX_BYTES` beside `PATCH_MAX_FILE_BYTES`, and a file over
it is refused for the same reason a patch larger than the cap is: the cap is
what keeps one turn's request from becoming unbounded.

### What is recorded

`conversation.jsonl` gains nothing new for the common case: the user record
keeps its `text`, plus an `images` array of `{media_type, bytes, sha256}`, so
the transcript says which image was attached without carrying a copy of the
bytes. The bytes are written nowhere. `.attini/<NAME>/images/` does not
exist, and there is no side copy and no session-side state to clear.

An image therefore belongs to the one invocation that passes it, the way
`--stdin` content does. Replaying a session builds that turn as text alone,
so a resumed session sends the history without a picture it can no longer
prove it has, and the model is told in the same turn only. Should the trial
show the picture earns a place in the history, storage is a new item that
adds it; folding it in now would enlarge the block that makes the flag cheap
to delete, which is the property the trial is buying.

## Alternatives

Making the prompt itself able to name an image, as a markdown reference the
model resolves: it needs a tool and a turn before the model sees anything,
and it puts an image the model "decided" to look at into the transcript,
which is a consent question attini answers by keeping image input where the
human put it.

Letting `read` take an image and returning the bytes in the tool result: it
needs no flag and reuses the read rule exactly. It is rejected because the
bytes would arrive as the *result* of a call -- after the request that asked
for it -- so a turn would be spent fetching a file the model cannot see yet,
and a tool result is a string, which is the wrong carrier for a picture.

The same rule on `--image` itself was considered and dropped, for the reason
given under "Reading the file": the rule guards a model-chosen path, and
`--image` is a human-chosen one. A first draft had the flag park a `read`
approval when the path fell outside the read roots; that version made the
operator ask themselves for permission, which is the part this RFC now
rejects rather than the cost of the extra code.

The alternative that is worth weighing is the opposite one: an image tool. It
is deferred rather than rejected, and the shape is the reason. An image has to
reach the model as an image *before* it can answer, so the only useful
position for one is a user message, and a tool result is not one. A tool could
fetch an image into a later turn's user message, but that turn is a new
request with a new approval, so the tool saves a flag in exchange for a state
machine that has to remember which images are pending, and it spends a turn
fetching a file the model cannot see until the next one.

The consent part of that objection is answerable: an image rule in the
permission file, shaped like the `read` rule, would keep a tool inside a
boundary the human drew in advance, so "an image arrives at a moment the human
did not pick" becomes "an image arrives where the human pre-approved". What
is left is cost and reversibility. A tool touches the tool registry, its
schema and description, the execution arm, a permission kind, the session
record and the tests, and once the model has an image tool in its list, that
habit is part of the transcript's behaviour; deleting it later is not
subtracting one flag. A `--image` flag is one argument, one message field and one
`if` in the serialiser -- a block that can be removed as a block, and one that
now leaves nothing behind on disk to clean up.

That matters because whether image input is worth having is itself unproven.
This is a trial, not a settled feature: the flag goes in so that the pairing
with a drawing tool can be tried on real work, and if the trial shows it does
not earn its keep, it is removed. A form that can be removed cheaply is worth
more at this stage than a form that is easier to call, and the cheap removal
is the flag.

The trial's scope is deliberately the minimum: `--image PATH`, repeatable,
and nothing else. A shortcut for re-attaching the image from the previous turn
is the obvious next convenience, and it stays out until there is evidence that
the plain flag is being used -- a shortcut added before the trial would make
the trial measure the shortcut instead of the feature.

Inlining the base64 into `conversation.jsonl`: it needs no separate image
directory, and it is rejected because every record line becomes megabytes and
compaction, which is line-based, has to carry them or drop them. The hash
alone keeps the transcript readable and records that an image was there.

A session-side copy under `.attini/<NAME>/images/<sha256>`, written once and
reused on replay: rejected for this trial because it is the one part of the
change that adds state -- a directory to create, a lifetime to define, a
cleanup question -- and the trial is trying to measure whether attaching a
picture at all is useful. A session that cannot resend an old picture still
answers that question. No storage also means deleting the flag deletes
everything it touched.

`--image URL`: the fetch happens outside the permission model that exists to
keep attini from reaching the network unasked, and no local file means there
is nothing the operator can inspect before sending. Local files only.

Every image in every message on every request, including the ones from
earlier turns: the API is stateless, so an image from an earlier turn would
have to be resent as part of the history for a follow-up turn to refer to it.
This is what a stored geometry would buy, and it is the cost this trial
deliberately does not pay: without session-side bytes an earlier turn is
resent as its text, so a follow-up turn that says "the left half" has no
picture to resolve it against. The trial measures a one-turn question -- attach
a drawing, ask about it, get an answer -- and that is exactly the case the
no-storage design carries. Multi-turn reference to an old picture is the case
that would justify the storage item if it proves needed.

## Open questions

Should the file be re-read for every request, or is there a session-side copy?
Settled for this trial: neither is kept. The file is read once, on the
invocation that names it, and no later turn sends it. That is the minimum the
flag needs, and it removes both failure modes a copy would have -- a directory
that grows without bound and a picture that changes under the session when the
file is rebuilt.

Does compaction have anything to decide about images? No, and the trial
settles it by construction: no bytes are stored, so there is nothing for a
summary to drop or carry. The image count of a turn is not part of the length
the threshold compares -- `message_raw_char_len` and `render_summary_block`
see an image turn as its `text`, which is what the plan's last step asserts
rather than implements.

Does DeepSeek's image input take a data URL or an uploaded file id, and what
is the exact parameter name? Settled: the DeepSeek API docs describe the
OpenAI-compatible Chat Completions shape this design assumes. A base64 data
URL in an `image_url` part is method 1 of the three they document, and it is
the only one this design uses -- no upload, no external URL. The part is
`{"type": "image_url", "image_url": {"url": "data:..."}}`, text and images
in a `content` array, in `user` messages (images in `assistant` messages are
rejected with a 400, which attini never produces). The defaults the docs give
are the ones the design relies on: format is detected from the file content,
not the name or a declared MIME type, and the formats are JPEG, PNG, GIF and
WebP -- the same four the sniff accepts.

Does the model DeepSeek serves keep taking images after the first turn, or
must each request resend them? The API is stateless, so the client resends
what the conversation holds, which the design already does; the docs describe
only per-request inputs, so resending the history is the only way an earlier
image can matter again.

What cap does `IMAGE_MAX_BYTES` take? The docs give a 48 MiB request body, a
32 MiB cap per base64 image, and 1024 tokens per image after the service
resizes it to roughly a 1300x1300 pixel count. The cap here is 8 MiB of the
*original* file: base64 inflates it about 4/3 to ~10.7 MiB, so two or three
images still leave room under the body limit, and an image past 8 MiB cannot
show anything an image under it does not, since the service shrinks it before
inference anyway. The cap is attini's own guard -- it keeps one turn's memory
and one turn's request bounded -- not a restatement of the service's limits;
the service's own limits are still checked against the encoded size.

Is a `detail` field sent? No. The docs offer `low` (downscale to 512x512),
`high` / `original` / `auto` (keep the original); omitting it takes the
default. The trial sends no `detail` and takes the default, so that the first
thing measured is the picture, not a downscaling choice; `low` is a later
flag of its own if cost turns out to matter.

Which model carries the images? Today's `DEFAULT_MODEL` is `deepseek-flash`,
which the image docs name, so the trial needs no model change.

How are multiple images on one turn ordered and labelled? Array order, no
labels, which is also the wire array's order. If a label turns out to matter
to the model, it is one string per part, not a redesign.

Does the trial earn its place? That is the question the item exists to put to
real use, and it is answered by using it, not by this document. If a session
with a drawing tool and `--image` produces corrections the markup alone would
not have, the flag stays and an image tool may be worth a new item; if it does
not, the flag is removed and this record of the trial is what says why.

Should a shortcut re-attach the image from the previous turn (`--image -` or
similar)? Not in this trial. The flag alone is the feature being measured, and
a shortcut added up front would blur what the trial shows.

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
