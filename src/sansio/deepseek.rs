//! DeepSeek Chat Completions request / response types.
//!
//! The Chat Completions API is compatible with the OpenAI schema. This
//! module models the subset that the prototype currently needs:
//!
//! - Serialising a streaming request with an optional `system` prompt,
//!   one or more chat messages, and optional tool definitions
//! - Decoding the streamed response chunks into content deltas,
//!   tool-call deltas, and finish reasons
//! - Recognising the `[DONE]` sentinel that terminates the stream
//!
//! Everything in this module is Sans I/O: types are constructed and
//! validated purely from strings.

use nojson::{DisplayJson, Json, JsonFormatter, JsonParseError, RawJsonValue};

/// A single message in a chat conversation.
///
/// Modelled as an enum per role because OpenAI-compatible messages
/// have very different shapes: user / system carry plain text,
/// assistant may carry text plus tool calls, and tool result messages
/// carry the id of the call they answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMessage {
    System(String),
    User {
        text: String,
        /// Images attached to the turn, in the order they were given.
        /// Each entry names the bytes; it does not carry them -- see
        /// [`ImageRef`] for why. The shell replaces this variant with
        /// [`Self::Images`] once it has read the bytes; a message still
        /// in this form is text only.
        images: Vec<ImageRef>,
    },
    /// A user turn carrying images, with the bytes in hand. Built by the
    /// shell from [`Self::User`] just before the request is serialised,
    /// for the one invocation that passed the images; it is never
    /// stored. A replayed turn comes back as [`Self::User`] and goes on
    /// the wire as its text alone.
    Images(UserContent),
    Assistant {
        content: String,
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

/// A reference to one image attached to a user turn. The bytes are not
/// here on purpose: they belong to the invocation that passed the
/// image, and are read by the shell into an [`ImagePart`] when the
/// request is built. Keeping base64 out of the message type keeps the
/// conversation the agent holds small.
///
/// A reference recorded in `conversation.jsonl` is a statement that an
/// image was sent, not a handle to bytes that can be fetched back: an
/// image is never written to disk, so a resumed session replays the
/// turn as its text alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// Media type sniffed from the file's leading bytes, e.g.
    /// `image/png`.
    pub media_type: String,
    /// Size of the original (decoded) bytes, for the session record.
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the original bytes, so the record says
    /// precisely which image was sent.
    pub sha256: String,
}

/// The wire-only shape of one image: what the request body carries for
/// a `"type": "image_url"` part once the shell has read the bytes and
/// encoded them. This is built at request time and never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePart {
    pub media_type: String,
    pub data_base64: String,
}
impl ImagePart {
    /// The `data:` URL this part is sent as.
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.media_type, self.data_base64)
    }
}

/// The `content` array of a user message that carries images, as it
/// goes on the wire: a `text` part first, then one `image_url` part per
/// image. The message itself holds [`ImageRef`]s (no bytes); the shell
/// turns each one into an [`ImagePart`] when it builds the request, and
/// [`ChatRequest`] is built with the same images substituted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserContent {
    pub text: String,
    pub images: Vec<ImagePart>,
}

impl ChatMessage {
    /// Convenience constructor for a plain assistant text turn.
    pub fn assistant_text(content: impl Into<String>) -> Self {
        Self::Assistant {
            content: content.into(),
            tool_calls: Vec::new(),
        }
    }

    /// Convenience constructor for a user turn with no images. Keeps
    /// the call sites and tests that predate image input one line long.
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            text: text.into(),
            images: Vec::new(),
        }
    }

    /// A user turn that carries images: `refs` are the references the
    /// conversation holds and the session records, `parts` are the bytes
    /// this invocation read, in the same order. With no refs this is
    /// exactly [`Self::user`], so a turn that attaches nothing serialises
    /// as the plain string it always did -- the substitution cannot change
    /// a request that had no images to begin with.
    ///
    /// Returns [`Self::User`] or [`Self::Images`] rather than failing when
    /// the two lists differ in length: the shell builds both from one list
    /// of paths, so a mismatch is a bug in the shell, and the debug
    /// assertion here catches it without giving the constructor a `Result`
    /// every caller has to unwrap.
    pub fn with_images(text: impl Into<String>, refs: &[ImageRef], parts: &[ImagePart]) -> Self {
        debug_assert_eq!(
            refs.len(),
            parts.len(),
            "every ImageRef must have the ImagePart read for it"
        );
        if parts.is_empty() {
            return Self::user(text);
        }
        Self::Images(UserContent {
            text: text.into(),
            images: parts.to_vec(),
        })
    }
}

/// A single tool invocation requested by the model.
///
/// Constructed while streaming from `choices[0].delta.tool_calls[]`
/// fragments (see [`StreamToolCallDelta`]) and finalised on the
/// terminating chunk when `finish_reason == "tool_calls"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub function_name: String,
    pub arguments_json: String,
}

impl DisplayJson for ChatMessage {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        match self {
            ChatMessage::System(content) => f.object(|f| {
                f.member("role", "system")?;
                f.member("content", content)
            }),
            ChatMessage::User { text, images } => f.object(|f| {
                f.member("role", "user")?;
                // No bytes in the message means no images on the wire: a
                // user turn is a string unless the shell has substituted
                // [`UserContent`] for it. Keeping the plain-string shape
                // for the common case is what leaves a session that never
                // attaches an image sending the body it sent before.
                debug_assert!(
                    images.is_empty(),
                    "a user message with an ImageRef needs its bytes substituted before serialising"
                );
                f.member("content", text)
            }),
            ChatMessage::Images(UserContent { text, images }) => f.object(|f| {
                f.member("role", "user")?;
                f.member("content", &ContentParts { text, images })
            }),
            ChatMessage::Assistant {
                content,
                tool_calls,
            } => f.object(|f| {
                f.member("role", "assistant")?;
                if tool_calls.is_empty() {
                    f.member("content", content)?;
                } else {
                    // OpenAI schema: content may be null when the turn
                    // consists only of tool_calls.
                    if content.is_empty() {
                        f.member("content", Option::<&str>::None)?;
                    } else {
                        f.member("content", content)?;
                    }
                    f.member("tool_calls", tool_calls)?;
                }
                Ok(())
            }),
            ChatMessage::Tool {
                tool_call_id,
                content,
            } => f.object(|f| {
                f.member("role", "tool")?;
                f.member("tool_call_id", tool_call_id)?;
                f.member("content", content)
            }),
        }
    }
}

/// The `content` array's JSON form: `[{"type":"text",...}, {"type":"image_url",...}, ...]`.
struct ContentParts<'a> {
    text: &'a str,
    images: &'a [ImagePart],
}

impl DisplayJson for ContentParts<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.array(|f| {
            f.element(&PartOnWire {
                kind: "text",
                text: self.text,
            })?;
            for image in self.images {
                let url = image.data_url();
                f.element(&ImagePartOnWire { url: &url })?;
            }
            Ok(())
        })
    }
}

struct PartOnWire<'a> {
    kind: &'a str,
    text: &'a str,
}

impl DisplayJson for PartOnWire<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| {
            f.member("type", self.kind)?;
            f.member("text", self.text)
        })
    }
}

struct ImagePartOnWire<'a> {
    url: &'a str,
}

impl DisplayJson for ImagePartOnWire<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| {
            f.member("type", "image_url")?;
            f.member("image_url", &ImageUrlOnWire { url: self.url })
        })
    }
}

struct ImageUrlOnWire<'a> {
    url: &'a str,
}

impl DisplayJson for ImageUrlOnWire<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| f.member("url", self.url))
    }
}

impl DisplayJson for ToolCall {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        // OpenAI wire format uses `{"id": ..., "type": "function",
        // "function": {"name": ..., "arguments": <json string>}}`.
        f.object(|f| {
            f.member("id", &self.id)?;
            f.member("type", "function")?;
            f.member(
                "function",
                &FunctionOnWire {
                    name: &self.function_name,
                    arguments: &self.arguments_json,
                },
            )
        })
    }
}

struct FunctionOnWire<'a> {
    name: &'a str,
    arguments: &'a str,
}

impl DisplayJson for FunctionOnWire<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| {
            f.member("name", self.name)?;
            f.member("arguments", self.arguments)
        })
    }
}

/// A tool definition sent to the model as part of a [`ChatRequest`].
///
/// `parameters_json` is a JSON schema string (typically an object with
/// `type: "object"` and a `properties` map) that describes the
/// arguments the model is allowed to synthesise for the function call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters_json: String,
}

impl DisplayJson for ToolDef {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| {
            f.member("type", "function")?;
            f.member(
                "function",
                &ToolDefFunction {
                    name: &self.name,
                    description: &self.description,
                    parameters_json: &self.parameters_json,
                },
            )
        })
    }
}

struct ToolDefFunction<'a> {
    name: &'a str,
    description: &'a str,
    parameters_json: &'a str,
}

impl DisplayJson for ToolDefFunction<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        // `parameters_json` is already-serialised JSON; wrap it in
        // `RawJsonSlice` so nojson emits it verbatim instead of
        // re-quoting it as a string.
        f.object(|f| {
            f.member("name", self.name)?;
            f.member("description", self.description)?;
            f.member("parameters", RawJsonSlice(self.parameters_json))
        })
    }
}

struct RawJsonSlice<'a>(&'a str);

impl DisplayJson for RawJsonSlice<'_> {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.inner_mut().write_str(self.0)
    }
}

/// A streaming Chat Completions request.
///
/// The wire representation always sets `"stream": true` because that
/// is the only mode the prototype uses. `tools` is omitted from the
/// wire body when empty so requests without tool support look
/// identical to a plain messages-only request.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDef>,
    /// Maximum completion tokens the model may emit in one call.
    /// `None` omits the field so the upstream model applies its own
    /// default; `Some(n)` caps the response size (and cost).
    pub max_tokens: Option<u64>,
    /// Sampling temperature. `Some(t)` sends `"temperature": t`;
    /// `None` omits the field so the upstream model applies its own
    /// default. The constructor defaults to `Some(0.0)` to make
    /// code-editing responses deterministic; DeepSeek recommends 0
    /// for coding/math. Note sampling parameters are ignored while
    /// thinking mode is enabled.
    pub temperature: Option<f64>,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, messages: Vec<ChatMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Vec::new(),
            max_tokens: None,
            temperature: Some(0.0),
        }
    }

    pub fn with_tools(mut self, tools: Vec<ToolDef>) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: Option<u64>) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// Set the sampling temperature for this request. `Some(t)`
    /// sends `"temperature": t`; `None` omits the field entirely.
    pub fn with_temperature(mut self, temperature: Option<f64>) -> Self {
        self.temperature = temperature;
        self
    }

    /// Serialise the request as compact JSON suitable for the request
    /// body.
    pub fn to_json_string(&self) -> String {
        Json(self).to_string()
    }
}

impl DisplayJson for ChatRequest {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| {
            f.member("model", &self.model)?;
            f.member("messages", &self.messages)?;
            f.member("stream", true)?;
            f.member("stream_options", &StreamOptions)?;
            if let Some(max_tokens) = self.max_tokens {
                f.member("max_tokens", max_tokens)?;
            }
            // attini never enables chain-of-thought: the human is the
            // final gate, so a private exploration is mostly wasted and
            // was the largest source of context bloat. See
            // `docs/design/thinking-mode.md`.
            f.member("thinking", &ThinkingToggleDisabled)?;
            if let Some(temperature) = self.temperature {
                f.member("temperature", temperature)?;
            }
            if !self.tools.is_empty() {
                f.member("tools", &self.tools)?;
            }
            Ok(())
        })
    }
}

struct StreamOptions;

impl DisplayJson for StreamOptions {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| f.member("include_usage", true))
    }
}

struct ThinkingToggleDisabled;

impl DisplayJson for ThinkingToggleDisabled {
    fn fmt(&self, f: &mut JsonFormatter<'_, '_>) -> std::fmt::Result {
        f.object(|f| f.member("type", "disabled"))
    }
}

/// A fragment of a tool call arriving in one streaming chunk.
///
/// The model sends the id, function name, and arguments in pieces
/// across chunks. `index` is the identity used to reassemble them:
/// same `index` = same tool call. See [`StreamChunk::tool_call_deltas`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamToolCallDelta {
    pub index: u64,
    pub id: Option<String>,
    pub function_name: Option<String>,
    pub arguments_fragment: Option<String>,
}

/// A single decoded chunk from a streaming Chat Completions response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StreamChunk {
    pub content_delta: Option<String>,
    pub tool_call_deltas: Vec<StreamToolCallDelta>,
    pub finish_reason: Option<String>,
    /// Token usage counters. OpenAI-compatible APIs return these only
    /// on the final `usage`-only chunk (typically with an empty
    /// `choices` array). Requested by setting `stream_options.include_usage`.
    pub usage: Option<Usage>,
}

/// Token usage counters returned by an OpenAI-compatible chat
/// completions response.
///
/// All fields are optional because different models and different
/// modes populate different subsets. `prompt_tokens` is what
/// compaction triggers on; the DeepSeek-specific cache hit / miss
/// breakdown is preserved for observability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub prompt_cache_hit_tokens: Option<u64>,
    pub prompt_cache_miss_tokens: Option<u64>,
}

/// Payload of one SSE `data:` frame from the streaming response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamPayload {
    /// A regular streaming chunk.
    Chunk(StreamChunk),
    /// The `[DONE]` sentinel that terminates the stream.
    Done,
}

/// Decode one SSE data payload into a [`StreamPayload`].
///
/// The value passed in is the accumulated `data:` field from a single
/// SSE event (see [`crate::sansio::sse`]), stripped of leading and
/// trailing whitespace before the `[DONE]` comparison so keep-alive
/// artifacts do not confuse the sentinel check.
pub fn decode_stream_payload(data: &str) -> Result<StreamPayload, JsonParseError> {
    if data.trim() == "[DONE]" {
        return Ok(StreamPayload::Done);
    }
    let parsed: Json<StreamChunk> = data.parse()?;
    Ok(StreamPayload::Chunk(parsed.0))
}

impl<'text, 'raw> TryFrom<RawJsonValue<'text, 'raw>> for StreamChunk {
    type Error = JsonParseError;

    fn try_from(value: RawJsonValue<'text, 'raw>) -> Result<Self, Self::Error> {
        let usage = decode_optional_usage(value)?;
        let choices = value.to_member("choices")?.optional();
        let choice = match choices {
            Some(choices) => choices.to_array()?.next(),
            None => None,
        };
        // `choices: []` plus a top-level `usage` is how OpenAI-compatible
        // APIs deliver the terminating usage chunk when `include_usage`
        // is enabled. Treat the absence of a choice as a usage-only
        // chunk instead of a parse error.
        let Some(choice) = choice else {
            return Ok(StreamChunk {
                usage,
                ..Default::default()
            });
        };
        let delta = choice.to_member("delta")?.optional();
        let (content_delta, tool_call_deltas) = match delta {
            Some(delta) => (
                optional_string(delta, "content")?,
                decode_tool_call_deltas(delta)?,
            ),
            None => (None, Vec::new()),
        };
        let finish_reason = optional_string(choice, "finish_reason")?;
        Ok(StreamChunk {
            content_delta,
            tool_call_deltas,
            finish_reason,
            usage,
        })
    }
}

fn decode_optional_usage(value: RawJsonValue<'_, '_>) -> Result<Option<Usage>, JsonParseError> {
    let Some(usage_value) = value.to_member("usage")?.optional() else {
        return Ok(None);
    };
    if usage_value.as_raw_str().trim() == "null" {
        return Ok(None);
    }
    Ok(Some(Usage {
        prompt_tokens: optional_u64(usage_value, "prompt_tokens")?,
        completion_tokens: optional_u64(usage_value, "completion_tokens")?,
        total_tokens: optional_u64(usage_value, "total_tokens")?,
        prompt_cache_hit_tokens: optional_u64(usage_value, "prompt_cache_hit_tokens")?,
        prompt_cache_miss_tokens: optional_u64(usage_value, "prompt_cache_miss_tokens")?,
    }))
}

fn optional_u64(parent: RawJsonValue<'_, '_>, name: &str) -> Result<Option<u64>, JsonParseError> {
    match parent.to_member(name)?.optional() {
        Some(v) if v.as_raw_str().trim() == "null" => Ok(None),
        Some(v) => v.try_into().map(Some),
        None => Ok(None),
    }
}

fn decode_tool_call_deltas<'text, 'raw>(
    delta: RawJsonValue<'text, 'raw>,
) -> Result<Vec<StreamToolCallDelta>, JsonParseError> {
    let tool_calls = match delta.to_member("tool_calls")?.optional() {
        Some(v) => v,
        None => return Ok(Vec::new()),
    };
    let mut deltas = Vec::new();
    for item in tool_calls.to_array()? {
        let index: u64 = item
            .to_member("index")?
            .required()?
            .try_into()
            .map_err(|_e| item.invalid("tool_calls[].index must be a u64"))?;
        let id = optional_string(item, "id")?;
        let function = item.to_member("function")?.optional();
        let (function_name, arguments_fragment) = match function {
            Some(function) => (
                optional_string(function, "name")?,
                optional_string(function, "arguments")?,
            ),
            None => (None, None),
        };
        deltas.push(StreamToolCallDelta {
            index,
            id,
            function_name,
            arguments_fragment,
        });
    }
    Ok(deltas)
}

fn optional_string<'text, 'raw>(
    parent: RawJsonValue<'text, 'raw>,
    name: &str,
) -> Result<Option<String>, JsonParseError> {
    match parent.to_member(name)?.optional() {
        Some(v) => v.try_into(),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_request_serialises_model_messages_and_stream_flag() {
        let request = ChatRequest::new(
            "deepseek-v4-flash",
            vec![
                ChatMessage::System("You are a helpful assistant.".to_string()),
                ChatMessage::user("Hello"),
            ],
        );
        assert_eq!(
            request.to_json_string(),
            r#"{"model":"deepseek-v4-flash","messages":[{"role":"system","content":"You are a helpful assistant."},{"role":"user","content":"Hello"}],"stream":true,"stream_options":{"include_usage":true},"thinking":{"type":"disabled"},"temperature":0}"#
        );
    }

    #[test]
    fn chat_request_escapes_special_characters() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("line1\nline2\t\"quoted\"")]);
        let json = request.to_json_string();
        assert!(json.contains(r#""content":"line1\nline2\t\"quoted\"""#));
    }

    #[test]
    fn chat_request_defaults_to_temperature_zero() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("hi")]);
        let json = request.to_json_string();
        assert!(json.contains(r#""temperature":0"#), "unexpected: {json}");
    }

    #[test]
    fn chat_request_serialises_temperature_when_overridden() {
        let request =
            ChatRequest::new("m", vec![ChatMessage::user("hi")]).with_temperature(Some(1.0));
        let json = request.to_json_string();
        assert!(json.contains(r#""temperature":1"#), "unexpected: {json}");
    }

    #[test]
    fn chat_request_omits_temperature_when_none() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("hi")]).with_temperature(None);
        let json = request.to_json_string();
        assert!(!json.contains("temperature"), "unexpected: {json}");
    }

    #[test]
    fn chat_request_serialises_max_tokens_when_present() {
        let request =
            ChatRequest::new("m", vec![ChatMessage::user("hi")]).with_max_tokens(Some(512));
        let json = request.to_json_string();
        assert!(json.contains(r#""max_tokens":512"#), "unexpected: {json}");
    }

    #[test]
    fn chat_request_omits_max_tokens_when_absent() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("hi")]);
        let json = request.to_json_string();
        assert!(!json.contains("max_tokens"), "unexpected: {json}");
    }

    #[test]
    fn chat_request_always_disables_thinking() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("hi")]);
        let json = request.to_json_string();
        assert!(
            json.contains(r#""thinking":{"type":"disabled"}"#),
            "unexpected: {json}"
        );
        assert!(
            !json.contains("reasoning_effort"),
            "unexpected effort: {json}"
        );
    }

    #[test]
    fn chat_request_omits_tools_when_empty() {
        let request = ChatRequest::new("m", vec![ChatMessage::user("hi")]);
        let json = request.to_json_string();
        assert!(!json.contains("\"tools\""), "unexpected tools: {json}");
    }

    #[test]
    fn chat_request_serialises_tools_when_present() {
        let request =
            ChatRequest::new("m", vec![ChatMessage::user("hi")]).with_tools(vec![ToolDef {
                name: "list".to_string(),
                description: "List entries".to_string(),
                parameters_json: r#"{"type":"object","properties":{}}"#.to_string(),
            }]);
        let json = request.to_json_string();
        assert!(json.contains(r#""tools":[{"type":"function","function":{"name":"list","description":"List entries","parameters":{"type":"object","properties":{}}}}]"#), "unexpected: {json}");
    }

    #[test]
    fn user_message_without_images_serialises_content_as_a_string() {
        // The common case: a turn with no image is still a bare string on
        // the wire, which is the body every pre-image session sends.
        let msg = ChatMessage::user("hello");
        assert_eq!(
            Json(&msg).to_string(),
            r#"{"role":"user","content":"hello"}"#
        );
    }

    #[test]
    fn user_message_with_images_serialises_a_content_array() {
        let msg = ChatMessage::Images(UserContent {
            text: "what is this?".to_string(),
            images: vec![ImagePart {
                media_type: "image/png".to_string(),
                data_base64: "iVBORw0".to_string(),
            }],
        });
        assert_eq!(
            Json(&msg).to_string(),
            r#"{"role":"user","content":[{"type":"text","text":"what is this?"},{"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0"}}]}"#
        );
    }

    #[test]
    fn user_message_with_several_images_keeps_their_order() {
        let msg = ChatMessage::Images(UserContent {
            text: "compare".to_string(),
            images: vec![
                ImagePart {
                    media_type: "image/png".to_string(),
                    data_base64: "AAA".to_string(),
                },
                ImagePart {
                    media_type: "image/jpeg".to_string(),
                    data_base64: "BBB".to_string(),
                },
            ],
        });
        assert_eq!(
            Json(&msg).to_string(),
            r#"{"role":"user","content":[{"type":"text","text":"compare"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AAA"}},{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,BBB"}}]}"#
        );
    }

    #[test]
    fn with_images_with_no_parts_is_the_plain_string_turn() {
        // The substitution cannot change a request that attached nothing:
        // an empty part list returns `User`, whose serialised form is the
        // same byte-for-byte string as `ChatMessage::user`. This is what
        // makes "a session that never attaches an image sends the body it
        // sent before" true by construction rather than by inspection.
        let msg = ChatMessage::with_images("hello", &[], &[]);
        assert_eq!(msg, ChatMessage::user("hello"));
        assert_eq!(
            Json(&msg).to_string(),
            r#"{"role":"user","content":"hello"}"#
        );
    }

    #[test]
    fn with_images_substitutes_the_parts_it_is_given() {
        let image_ref = ImageRef {
            media_type: "image/png".to_string(),
            bytes: 4,
            sha256: "deadbeef".to_string(),
        };
        let part = ImagePart {
            media_type: "image/png".to_string(),
            data_base64: "iVBORw0".to_string(),
        };
        let msg =
            ChatMessage::with_images("what is this?", std::slice::from_ref(&image_ref), &[part]);
        assert_eq!(
            Json(&msg).to_string(),
            r#"{"role":"user","content":[{"type":"text","text":"what is this?"},{"type":"image_url","image_url":{"url":"data:image/png;base64,iVBORw0"}}]}"#
        );
    }

    #[test]
    fn assistant_message_without_tool_calls_serialises_content() {
        let msg = ChatMessage::assistant_text("hello");
        let json = Json(&msg).to_string();
        assert_eq!(json, r#"{"role":"assistant","content":"hello"}"#);
    }

    #[test]
    fn assistant_message_with_tool_calls_uses_null_content_when_empty() {
        let msg = ChatMessage::Assistant {
            content: String::new(),
            tool_calls: vec![ToolCall {
                id: "call_1".to_string(),
                function_name: "list".to_string(),
                arguments_json: r#"{"path":"."}"#.to_string(),
            }],
        };
        let json = Json(&msg).to_string();
        assert_eq!(
            json,
            r#"{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"list","arguments":"{\"path\":\".\"}"}}]}"#
        );
    }

    #[test]
    fn tool_message_serialises_role_and_call_id() {
        let msg = ChatMessage::Tool {
            tool_call_id: "call_1".to_string(),
            content: "[]".to_string(),
        };
        let json = Json(&msg).to_string();
        assert_eq!(
            json,
            r#"{"role":"tool","tool_call_id":"call_1","content":"[]"}"#
        );
    }

    #[test]
    fn decodes_content_delta_chunk() {
        let payload = r#"{"id":"c","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hi"},"finish_reason":null}]}"#;
        let got = decode_stream_payload(payload).expect("decode");
        assert_eq!(
            got,
            StreamPayload::Chunk(StreamChunk {
                content_delta: Some("hi".to_string()),
                ..Default::default()
            })
        );
    }

    #[test]
    fn decodes_tool_call_deltas() {
        let payload = r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"list","arguments":"{\"pa"}},{"index":1,"function":{"arguments":"th"}}]},"finish_reason":null}]}"#;
        let got = decode_stream_payload(payload).expect("decode");
        let chunk = match got {
            StreamPayload::Chunk(c) => c,
            _ => panic!("expected chunk"),
        };
        assert_eq!(chunk.tool_call_deltas.len(), 2);
        assert_eq!(chunk.tool_call_deltas[0].index, 0);
        assert_eq!(chunk.tool_call_deltas[0].id.as_deref(), Some("call_1"));
        assert_eq!(
            chunk.tool_call_deltas[0].function_name.as_deref(),
            Some("list")
        );
        assert_eq!(
            chunk.tool_call_deltas[0].arguments_fragment.as_deref(),
            Some(r#"{"pa"#)
        );
        assert_eq!(chunk.tool_call_deltas[1].index, 1);
        assert!(chunk.tool_call_deltas[1].id.is_none());
        assert!(chunk.tool_call_deltas[1].function_name.is_none());
        assert_eq!(
            chunk.tool_call_deltas[1].arguments_fragment.as_deref(),
            Some("th")
        );
    }

    #[test]
    fn decodes_finish_reason_on_terminating_chunk() {
        let payload = r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#;
        let got = decode_stream_payload(payload).expect("decode");
        assert_eq!(
            got,
            StreamPayload::Chunk(StreamChunk {
                finish_reason: Some("stop".to_string()),
                ..Default::default()
            })
        );
    }

    #[test]
    fn missing_delta_yields_empty_deltas() {
        let payload = r#"{"choices":[{"index":0,"finish_reason":null}]}"#;
        let got = decode_stream_payload(payload).expect("decode");
        assert_eq!(got, StreamPayload::Chunk(StreamChunk::default()));
    }

    #[test]
    fn missing_choices_yields_empty_chunk() {
        let payload = r#"{"id":"c","object":"chat.completion.chunk"}"#;
        let got = decode_stream_payload(payload).expect("decode");
        assert_eq!(got, StreamPayload::Chunk(StreamChunk::default()));
    }

    #[test]
    fn empty_choices_array_with_usage_yields_usage_only_chunk() {
        // OpenAI-compatible APIs deliver the terminating usage payload
        // as a chunk with an empty `choices` array plus a top-level
        // `usage` object. Historically we rejected this shape as
        // malformed; enabling `stream_options.include_usage` now makes
        // it the normal way to receive token counters.
        let payload = r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3,"total_tokens":13,"prompt_cache_hit_tokens":8,"prompt_cache_miss_tokens":2}}"#;
        let got = decode_stream_payload(payload).expect("usage-only chunk parses");
        assert_eq!(
            got,
            StreamPayload::Chunk(StreamChunk {
                usage: Some(Usage {
                    prompt_tokens: Some(10),
                    completion_tokens: Some(3),
                    total_tokens: Some(13),
                    prompt_cache_hit_tokens: Some(8),
                    prompt_cache_miss_tokens: Some(2),
                }),
                ..Default::default()
            })
        );
    }

    #[test]
    fn empty_choices_array_without_usage_yields_empty_chunk() {
        let payload = r#"{"choices":[]}"#;
        let got = decode_stream_payload(payload).expect("empty chunk parses");
        assert_eq!(got, StreamPayload::Chunk(StreamChunk::default()));
    }

    #[test]
    fn done_sentinel_is_recognised() {
        assert_eq!(
            decode_stream_payload("[DONE]").expect("decode"),
            StreamPayload::Done
        );
        assert_eq!(
            decode_stream_payload("  [DONE]\n").expect("decode with whitespace"),
            StreamPayload::Done
        );
    }

    #[test]
    fn empty_tool_calls_array_yields_no_deltas() {
        // Previously covered by `ignores_unknown_top_level_fields`; now
        // we explicitly assert that an empty tool_calls array parses
        // into an empty `tool_call_deltas` vector so callers can rely
        // on the absence of any delta. The top-level `usage` in this
        // payload is also decoded when present.
        let payload = r#"{"choices":[{"index":0,"delta":{"content":"x","tool_calls":[]},"finish_reason":null,"logprobs":null}],"usage":{"total_tokens":1}}"#;
        let got = decode_stream_payload(payload).expect("decode");
        assert_eq!(
            got,
            StreamPayload::Chunk(StreamChunk {
                content_delta: Some("x".to_string()),
                usage: Some(Usage {
                    total_tokens: Some(1),
                    ..Default::default()
                }),
                ..Default::default()
            })
        );
    }

    #[test]
    fn malformed_json_returns_parse_error() {
        let err = decode_stream_payload("{not json").expect_err("malformed json");
        // Just verify we get a JsonParseError back rather than a panic; the
        // exact message is nojson's concern and may evolve.
        let _ = err.to_string();
    }
}
