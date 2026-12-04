# Plan: implement `attini tell --image` and carry a user turn as text plus images

## Goal

`attini tell --image PATH` (repeatable, `-i`) attaches the file at `PATH` to
the user message that invocation sends, and that message goes on the wire as
a `content` array of a text part followed by one `image_url` part per image,
each a base64 data URL. A session that attaches no image sends exactly the
body it sends today. The crate's own test suite passes, and these are
exercised: a request built with an image serialises to the array shape, a
request built without one serialises to the plain string, a file whose first
bytes are not PNG / JPEG / GIF / WebP is refused before anything is sent
naming the flag and the path, a file over the size cap is refused the same
way, and an image path is read as the operator's file rather than filtered
by the `read` rule.

The image belongs to the one invocation that passes it, like `--stdin`: no
session directory, no state file, nothing to clear. The turn's record in
`conversation.jsonl` keeps the `images` entries (media type, size, sha256) so
a reader can see a picture was sent, but the bytes are not written anywhere,
and a resumed session replays that turn as text alone. A picture that earned
its place in the trial can be given storage by a new item; adding it to this
one would enlarge the block that makes the flag cheap to delete.

The flag is a trial of minimum scope, carried by
[rfc-image-input](../closed/20261203-rfc-image-input.md): `--image PATH` and nothing
else. The RFC settles the wire shape, the size cap, the omission of `detail`,
and the reason the image belongs to one invocation and is not stored.
This plan assumes the RFC is accepted as written. Where a step departs from
it, the step argues the departure, and the Notes say which step is the one to
cut if the trial turns out too big for what it is meant to measure.

## Steps

- [x] Split the message side of the change in two: `ChatMessage::User`
      carries `text` and a `Vec` of image references (media type plus
      sha256), not base64 -- the bytes stay out of the message type -- and a
      new `ImagePart { media_type, data_base64 }` is the wire-only shape the
      serialiser builds from one. `ChatMessage::user(text)` is the
      constructor every existing call site and test adopts, so the change is
      one line per site.
- [x] Teach the serialiser the one `if`: with no images the request body's
      user `content` is the string it is today, with images it is the text
      part followed by the `image_url` parts. A test asserts both bodies
      byte-for-byte, so a session that attaches no image is provably unchanged.
- [x] Add `--image PATH` / `-i`, repeatable, to `tell` and its argument
      parsing in `src/main.rs`; the paths reach the shell as a list on the
      config and are resolved and read there, never in the sans-I/O core.
- [x] Read each path in the shell: join-and-canonicalise as `read` does, so
      `..` and symlinks resolve the same way, but do **not** consult the
      `read` rule -- the path is the operator's argv entry, not a model
      choice. Sniff the media type from the leading bytes and refuse
      anything that is not PNG, JPEG, GIF or WebP before a request is
      built, with an error that names `--image` and the path.
- [x] Cap the file at `IMAGE_MAX_BYTES`, placed beside
      `PATCH_MAX_FILE_BYTES`, and refuse an over-cap file with `--image` and
      the path in the error. The RFC's open question settles the number and
      the reasoning; the step carries that number into the constant.
- [x] Record only the image references in `conversation.jsonl`: the user
      record keeps `text` and gains an `images` array of `{media_type, bytes,
      sha256}`. The bytes are written nowhere -- no `.attini/<NAME>/images/`.
      Replay builds the turn as text alone, so a resumed session sends the
      conversation without the picture it can no longer prove it has.
- [x] Keep the compaction side text-only for images: an image contributes
      nothing to the length the threshold compares, and a summary that covers
      a turn carries no image, because a summary is text and there is no way
      to summarise a picture. This step is now only the assertion that
      `message_raw_char_len` and `render_summary_block` already see an image
      turn as its text.
- [x] Run `cargo fmt`, `cargo clippy --all-targets -D warnings`, and the
      test suite; every failure that lands here is this plan's to fix.

## Notes

The whole change is a block that can be removed as a block, which is what the
RFC argues makes a flag the right shape for a trial: one argument, one field
on the message type, one `if` in the serialiser. Nothing is added to the
session directory, so a trial of this shape leaves no state behind -- there
is nothing to clean up after a bad run and nothing to migrate if the flag is
deleted.

The look-back question is settled: an image belongs to the invocation that
passes it, so nothing carries it into the next `tell`. A shell re-runs the
previous command line from history in one keystroke, which is the whole
convenience a stored default would have bought, and it cannot attach a
picture to a turn the human did not write. A `--image last`-style shortcut is
not part of this trial: if the trial shows re-specifying the path is the real
friction, that shortcut is its own item and `--image PATH` stays as it lands.

The step order is the shape's order, not the code's: the message type and the
serialiser come first because every later step is easier to test once a user
turn with an image can be built and serialised in a test with no file on disk.
The flag and the file read come after, because the read is where the file is
opened, and it is the part of this change a reader should be able to check
against the `read` code beside it.

The `read` rule is not applied to `--image`, and that is a change from this
plan's first draft, which said "the same rule, the same approval and the same
code `read` uses". That wording came from an implementation-cost argument --
reusing `read`'s resolver and approval flow was less new code than a
permission kind for images -- and it produced a flag that refuses a file the
operator typed on their own command line. The `read` rule guards a path the
model chose; `--image` is an argv entry the human wrote, like `--stdin`. The
code now resolves the path with join-and-canonicalise only (shared behaviour
with `read`, no root check), and the RFC's "Reading the file" section carries
the reasoning. What this drops is the planned test that a path outside every
read root is refused -- it is now read instead, which is the point.

`IMAGE_MAX_BYTES` is 8 MiB of the *original* file. Base64 inflates it about
4/3, and the DeepSeek docs put the request body at 48 MiB and a single base64
image at 32 MiB, so two or three images still leave room. The cap is attini's
own guard, not a restatement of the service's limits.

The model needs no change: today's `DEFAULT_MODEL` is `deepseek-flash`, which
the image docs name. No `detail` field is sent; the default is what the trial
measures.

## Outcome

All eight steps ran; none were dropped, including the record and compaction
steps the Notes named as the cut candidates -- nothing here needed a session
directory, so they came down to an `images` array on the user record and the
assertion that an image turn is measured as its text. Carried out by `8a47a5a`
("Add `tell --image`, and read a named path without the read rule").

Two things changed while the plan ran, both recorded above rather than here:
the image belongs to one invocation and nothing is stored, so the storage
steps were removed before they were reached; and step 4 no longer applies the
`read` rule to `--image`, because that rule guards a path the model chose and
`--image` is an argv entry the human typed.
