//! Client and relay wire messages. Mirrors `src/@types/messages.ts`,
//! `src/utils/messages.ts` and `src/schemas/message-schema.ts`.
//!
//! The wire form is a positional JSON array whose first element is the verb. [`decode`]
//! parses the five client kinds and reports the schema's message when a frame is malformed.
//! [`RelayMessage::to_text`] encodes every server→client frame except a live `EVENT`
//! fan-out, whose body is encoded once per publish by [`EncodedEventBody`] and copied into
//! each subscription's frame (ADR 0034); the bytes either writer produces are the capture's
//! `JSON.stringify` output.
//!
//! The positional decoder replaces the capture's `attemptValidation(messageSchema)` call
//! (`src/adapters/web-socket-adapter.ts:199`). The zod messages it reports are reproduced
//! from `src/schemas/{message,event,filter}-schema.ts`. This list is the decoder's own
//! statement of where it differs from the capture, and which of those the tree decided.
//!
//! Decided, so reproducing it is the job:
//!
//! - The detail after `invalid: ` for unparseable JSON, where V8's `JSON.parse` diagnosis is
//!   not reproducible (tolerance T1, ADR 0004 records it).
//! - A `kind` — an event's, or a filter's `kinds` element — or a filter's `limit` that no `u64`
//!   can hold is refused rather than accepted: the capture admits it and this cannot represent
//!   it, so the refusal is decided, not borrowed. `filter::U64_RANGE_END` bounds both values;
//!   `filter::KIND_DOES_NOT_FIT` and `validate_limit` own the two wordings (ADR 0002,
//!   `docs/rewrite/decisions/0002-core-crypto-and-negentropy.md:125-136`).
//!
//! Matched, so these follow the capture's zod model rather than diverging from it:
//!
//! - `z.union` (`src/schemas/message-schema.ts:61`) reports one `invalid_union` issue with
//!   message `Invalid input` when every branch aborts on an `invalid_type` finding (a
//!   wrong-typed or missing required field, or a wrong container type), and reports the
//!   recorded issues of a branch that parsed far enough otherwise. Event and filter findings
//!   are classified that way here; constraints (hex alphabet and length, `min(0)`, `Invalid
//!   timestamp`, `.strict()` unknown keys, filter custom issues) keep their own message.
//! - A fixed tuple's over-long `Array must contain at most N element(s)` issue precedes
//!   recorded field issues, while an aborted field still answers `Invalid input`
//!   (`["CLOSE","","junk"]` is the tuple's, `["CLOSE",42,"junk"]` is `Invalid input`).
//!   `REQ`/`COUNT` `.superRefine` length issues follow the filter parse.

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::{AtomicU64, Ordering};

use crate::event::{Event, EventId, Pubkey, Signature};
use crate::filter::{
    Filter, KIND_DOES_NOT_FIT, SubscriptionId, U64_RANGE_END, validate_filter_issues,
};
use crate::nip77::decode_negentropy_hex;
pub use crate::nip77::{NegCloseMessage, NegErrMessage, NegMsgMessage, NegOpenMessage};
use crate::validation::CREATED_AT_LIMIT;

/// The wire message kinds (`src/@types/messages.ts` `MessageType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MessageType {
    Req,
    Event,
    Close,
    Notice,
    Eose,
    Ok,
    Count,
    Closed,
    Auth,
    #[serde(rename = "NEG-OPEN")]
    NegOpen,
    #[serde(rename = "NEG-MSG")]
    NegMsg,
    #[serde(rename = "NEG-CLOSE")]
    NegClose,
    #[serde(rename = "NEG-ERR")]
    NegErr,
}

/// `["REQ", <subscription id>, <filters…>]` (`src/@types/messages.ts` `SubscribeMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeMessage {
    pub subscription_id: SubscriptionId,
    pub filters: Vec<Filter>,
}

/// `["COUNT", <subscription id>, <filters…>]` (`src/@types/messages.ts` `CountMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountMessage {
    pub subscription_id: SubscriptionId,
    pub filters: Vec<Filter>,
}

/// `["CLOSE", <subscription id>]` (`src/@types/messages.ts` `UnsubscribeMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsubscribeMessage {
    pub subscription_id: SubscriptionId,
}

/// `["AUTH", <event>]` (`src/@types/messages.ts` `AuthMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthMessage {
    pub event: Event,
}

/// `["NOTICE", <message>]` (`src/@types/messages.ts` `NoticeMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeMessage {
    pub message: String,
}

/// `["OK", <event id>, <accepted>, <message>, <params>?]` (`src/@types/messages.ts`
/// `CommandResult`). `params` is the NIP-01 optional slot the `rate-limited` backoff fills
/// (`createCommandResult`, `src/utils/messages.ts:31-37`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub event_id: EventId,
    pub accepted: bool,
    pub message: String,
    pub params: Option<String>,
}

/// `["CLOSED", <subscription id>, <message>, <params>?]` (`src/@types/messages.ts`
/// `ClosedMessage`), with the same optional slot (`createClosedMessage`,
/// `src/utils/messages.ts:45-47`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedMessage {
    pub subscription_id: SubscriptionId,
    pub message: String,
    pub params: Option<String>,
}

/// `["EOSE", <subscription id>, <hints>?]` (`src/@types/messages.ts` `EndOfStoredEventsNotice`,
/// NIP-15; the optional third element is NIP-67).
///
/// The third element is **an array of hint strings** — `67.md` §"Specification": *"A relay that
/// implements this NIP MAY append a third element to the `EOSE` message: an array of hint
/// strings"*. Issue cameri/nostream#718 proposed `{"completeness": "limit"|"full"}` instead; that
/// object is **rejected** here, because the registry defines an array, an object is a different
/// message, and a client parsing one would not parse the other.
///
/// The hints stay [`String`] rather than an enum: `67.md` says clients MUST ignore unknown hint
/// values, and nothing in this tree decodes an `EOSE`, so no code path could reject one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EoseMessage {
    pub subscription_id: SubscriptionId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<String>,
}

/// `67.md` §"Specification": the relay withheld stored events that `AUTH` could release.
pub const EOSE_HINT_AUTH: &str = "auth";
/// `67.md` §"Specification": every stored event matching the filters has been sent.
pub const EOSE_HINT_FINISH: &str = "finish";
/// `67.md` §"Specification": the relay holds more matching stored events than it sent.
pub const EOSE_HINT_MORE: &str = "more";

/// `["EVENT", <subscription id>, <event>]` (`src/@types/messages.ts` `OutgoingEventMessage`).
///
/// The event is shared: the hub hands one `Arc` to every connection and each matching
/// subscription clones the pointer, not the event, so a fan-out costs one increment per
/// receiver rather than a copy of the payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingEventMessage {
    pub subscription_id: SubscriptionId,
    pub event: std::sync::Arc<Event>,
}

/// `["COUNT", <subscription id>, {"count": <number>}]` (`src/@types/messages.ts`
/// `CountResultMessage`, NIP-45).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountResultMessage {
    pub subscription_id: SubscriptionId,
    pub count: u64,
}

/// The NIP-42 challenge a relay sends on connect (`src/@types/messages.ts`
/// `AuthChallengeMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthChallengeMessage {
    pub challenge: String,
}

/// A relay-signed event published by another relay (`src/@types/messages.ts` `IncomingRelayedEventMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayedEvent {
    pub event: Event,
    pub source: Pubkey,
}

/// A message a client sends, decoded (`src/@types/messages.ts` `IncomingMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMessage {
    Event(Event),
    Subscribe(SubscribeMessage),
    Count(CountMessage),
    Unsubscribe(UnsubscribeMessage),
    Auth(AuthMessage),
    NegOpen(NegOpenMessage),
    NegMsg(NegMsgMessage),
    NegClose(NegCloseMessage),
}

impl ClientMessage {
    /// The verb's name, as the capture's `message[0]` switch reads it.
    pub fn message_type(&self) -> MessageType {
        match self {
            Self::Event(_) => MessageType::Event,
            Self::Subscribe(_) => MessageType::Req,
            Self::Count(_) => MessageType::Count,
            Self::Unsubscribe(_) => MessageType::Close,
            Self::Auth(_) => MessageType::Auth,
            Self::NegOpen(_) => MessageType::NegOpen,
            Self::NegMsg(_) => MessageType::NegMsg,
            Self::NegClose(_) => MessageType::NegClose,
        }
    }
}

/// A message the relay sends (`src/@types/messages.ts` `OutgoingMessage`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayMessage {
    Notice(NoticeMessage),
    Ok(CommandResult),
    Closed(ClosedMessage),
    Eose(EoseMessage),
    Event(OutgoingEventMessage),
    Count(CountResultMessage),
    Auth(AuthChallengeMessage),
    NegMsg(NegMsgMessage),
    NegErr(NegErrMessage),
}

impl RelayMessage {
    /// The frame's wire text: `JSON.stringify(message)` for the matching constructor of
    /// `src/utils/messages.ts:20-51`, byte for byte.
    pub fn to_text(&self) -> String {
        match self {
            Self::Notice(message) => frame("NOTICE", &[&quote(&message.message)]),
            Self::Ok(result) => match &result.params {
                Some(params) => frame(
                    "OK",
                    &[
                        &quote(&result.event_id.to_string()),
                        &result.accepted.to_string(),
                        &quote(&result.message),
                        &quote(params),
                    ],
                ),
                None => frame(
                    "OK",
                    &[
                        &quote(&result.event_id.to_string()),
                        &result.accepted.to_string(),
                        &quote(&result.message),
                    ],
                ),
            },
            Self::Closed(message) => match &message.params {
                Some(params) => frame(
                    "CLOSED",
                    &[
                        &quote(&message.subscription_id),
                        &quote(&message.message),
                        &quote(params),
                    ],
                ),
                None => frame(
                    "CLOSED",
                    &[&quote(&message.subscription_id), &quote(&message.message)],
                ),
            },
            Self::Eose(message) => eose_frame(message),
            Self::Event(message) => event_frame(message),
            Self::Count(message) => frame(
                "COUNT",
                &[
                    &quote(&message.subscription_id),
                    &format!("{{\"count\":{}}}", message.count),
                ],
            ),
            Self::Auth(message) => frame("AUTH", &[&quote(&message.challenge)]),
            Self::NegMsg(message) => frame(
                "NEG-MSG",
                &[
                    &quote(&message.subscription_id),
                    &quote(&hex::encode(&message.message)),
                ],
            ),
            Self::NegErr(message) => {
                let subscription_id = quote(&message.subscription_id);
                let reason = quote(&message.message);

                match message.max_records {
                    Some(max_records) => frame(
                        "NEG-ERR",
                        &[&subscription_id, &reason, &max_records.to_string()],
                    ),
                    None => frame("NEG-ERR", &[&subscription_id, &reason]),
                }
            }
        }
    }

    /// The message-level rate-limit frame (`createRateLimitedMessage`,
    /// `src/adapters/web-socket-adapter.ts:284-307`): reads are `CLOSED` with the backoff,
    /// everything else is the plain notice.
    pub fn rate_limited(
        verb: Option<MessageType>,
        subscription_id: Option<&str>,
        retry_after_ms: u64,
    ) -> Self {
        match (verb, subscription_id) {
            (Some(MessageType::Req | MessageType::Count), Some(subscription_id)) => {
                Self::Closed(ClosedMessage {
                    subscription_id: subscription_id.to_owned(),
                    message: "rate-limited: slow down".to_owned(),
                    params: Some(retry_after_ms.to_string()),
                })
            }
            _ => Self::Notice(NoticeMessage {
                message: "rate limited".to_owned(),
            }),
        }
    }
}

impl From<CommandResult> for RelayMessage {
    fn from(result: CommandResult) -> Self {
        Self::Ok(result)
    }
}

impl From<ClosedMessage> for RelayMessage {
    fn from(message: ClosedMessage) -> Self {
        Self::Closed(message)
    }
}

impl From<NoticeMessage> for RelayMessage {
    fn from(message: NoticeMessage) -> Self {
        Self::Notice(message)
    }
}

// Allow for the fixed fields, the content and one typical tag element per entry.
// Escaping and longer tags can still grow the buffer.
fn event_buffer(event: &Event) -> Vec<u8> {
    Vec::with_capacity(512 + event.content.len() + 96 * event.tags.len())
}

/// `["EVENT", <id>, <event>]` in one pass: the tuple serializes straight into the frame's
/// buffer, so the event's JSON is written once instead of into a `String` and then copied
/// into the frame.
fn event_frame(message: &OutgoingEventMessage) -> String {
    let mut buffer = event_buffer(&message.event);

    let written = serde_json::to_writer(
        &mut buffer,
        &("EVENT", &message.subscription_id, &*message.event),
    );

    match written {
        Ok(()) => String::from_utf8(buffer)
            .unwrap_or_else(|_| frame("EVENT", &[&quote(&message.subscription_id), "null"])),
        Err(_) => frame("EVENT", &[&quote(&message.subscription_id), "null"]),
    }
}

/// How many event bodies this process has encoded, for the live fan-out's test (ADR 0034,
/// D50). It exists only with the `testing` seam on, so a shipped build pays neither the
/// counter nor the increment, and `EncodedEventBody::encode` is the one place it moves.
#[cfg(any(test, feature = "testing"))]
static ENCODED_EVENT_BODIES: AtomicU64 = AtomicU64::new(0);

/// How many event bodies this process has encoded since it started.
#[cfg(any(test, feature = "testing"))]
pub fn encoded_event_bodies() -> u64 {
    ENCODED_EVENT_BODIES.load(Ordering::Relaxed)
}

/// An event serialized once, so a live fan-out pays one encode per publish rather than one
/// per matching subscription (ADR 0034, D49–D50).
///
/// The body is the event's own JSON, exactly what [`event_frame`]'s tuple writes as its third
/// element; [`EncodedEventBody::frame`] copies it into the `["EVENT",<id>,<body>]` frame
/// because [`RelayMessage`]'s text is one contiguous buffer. What the body shares is the
/// encode, not the buffer. Stored reads never build one: they keep `to_text` and
/// `event_frame`'s single pass (ADR 0008).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedEventBody {
    // PublishedEvent already shares this body. Keep the writer's allocation.
    body: String,
}

impl EncodedEventBody {
    /// Serializes `event` into one shared string, the only `serde_json` pass the body costs.
    pub fn encode(event: &Event) -> Self {
        #[cfg(any(test, feature = "testing"))]
        ENCODED_EVENT_BODIES.fetch_add(1, Ordering::Relaxed);

        let mut buffer = event_buffer(event);
        let mut body = serde_json::to_writer(&mut buffer, event)
            .ok()
            .and_then(|()| String::from_utf8(buffer).ok())
            .unwrap_or_else(|| "null".to_owned());

        // The hub keeps the buffer. Many short tags can leave most of the estimate unused.
        if body.capacity() > 2 * body.len() {
            body.shrink_to_fit();
        }

        Self { body }
    }

    /// The event's JSON, as [`event_frame`] would write it.
    pub fn as_str(&self) -> &str {
        &self.body
    }

    /// `["EVENT", <quoted subscription id>, <body>]`: the frame's one buffer, presized from
    /// the body, with the body copied in rather than serialized again.
    pub fn frame(&self, subscription_id: &str) -> String {
        // `["EVENT",` (9) + a quoted id (its bytes plus two) + `,` + the body + `]`.
        let mut text = String::with_capacity(13 + subscription_id.len() + self.body.len());

        text.push_str(r#"["EVENT","#);
        text.push_str(&quote(subscription_id));
        text.push(',');
        text.push_str(&self.body);
        text.push(']');

        text
    }
}

/// `["EOSE", <id>]`, or `["EOSE", <id>, ["auth","finish"]]` when the relay has hints to give
/// (`67.md` §"Specification"). The hints keep the order the builder pushed them in, which is
/// why the caller puts `auth` before a completeness hint.
fn eose_frame(message: &EoseMessage) -> String {
    if message.hints.is_empty() {
        return frame("EOSE", &[&quote(&message.subscription_id)]);
    }

    let hints: Vec<String> = message.hints.iter().map(|hint| quote(hint)).collect();

    frame(
        "EOSE",
        &[
            &quote(&message.subscription_id),
            &format!("[{}]", hints.join(",")),
        ],
    )
}

fn frame(verb: &str, parts: &[&str]) -> String {
    let mut text = format!("[{}", quote(verb));

    for part in parts {
        text.push(',');
        text.push_str(part);
    }

    text.push(']');
    text
}

fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

/// Why a client frame could not be decoded. The capture's adapter logs the message and
/// answers `["NOTICE", "invalid: <message>"]` (`web-socket-adapter.ts:234-240`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// `JSON.parse` rejected the text. V8's diagnosis is not reproducible; only the
    /// `invalid: ` prefix is compared (tolerance T1, ADR 0004).
    Json(String),
    /// The frame parsed but failed `messageSchema`; the message is the schema's first issue.
    Validation(String),
}

impl WireError {
    /// The text after `invalid: `.
    pub fn detail(&self) -> &str {
        match self {
            Self::Json(detail) | Self::Validation(detail) => detail,
        }
    }

    /// The NOTICE the capture sends (`invalid: ${error.message}`).
    pub fn notice(&self) -> String {
        format!("invalid: {}", self.detail())
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.detail())
    }
}

/// Findings from decoding one frame option: the first recorded issue's message in zod
/// order, and whether an `invalid_type` finding aborted the branch (the union then reports
/// `Invalid input`).
#[derive(Default)]
struct Findings {
    aborted: bool,
    first: Option<String>,
}

impl Findings {
    fn record(&mut self, message: impl Into<String>) {
        if self.first.is_none() {
            self.first = Some(message.into());
        }
    }

    fn abort(&mut self, message: impl Into<String>) {
        self.aborted = true;
        self.record(message);
    }

    fn first_message(&self) -> &str {
        self.first.as_deref().unwrap_or("Invalid input")
    }
}

/// Decodes one client frame: `attemptValidation(messageSchema)(JSON.parse(text))`
/// (`src/schemas/message-schema.ts:46`, `web-socket-adapter.ts:199`).
pub fn decode(text: &str) -> Result<ClientMessage, WireError> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| WireError::Json(error.to_string()))?;

    let Value::Array(items) = value else {
        return Err(WireError::Validation("Invalid input".to_owned()));
    };

    let verb = items.first().and_then(Value::as_str);

    match verb {
        Some("EVENT") => {
            let event = decode_event_frame(&items)?;

            Ok(ClientMessage::Event(event))
        }
        Some("REQ") => {
            let (subscription_id, filters) = decode_request(&items, "REQ")?;

            Ok(ClientMessage::Subscribe(SubscribeMessage {
                subscription_id,
                filters,
            }))
        }
        Some("COUNT") => {
            let (subscription_id, filters) = decode_request(&items, "COUNT")?;

            Ok(ClientMessage::Count(CountMessage {
                subscription_id,
                filters,
            }))
        }
        Some("CLOSE") => {
            let Some(Value::String(subscription_id)) = items.get(1) else {
                return Err(invalid("Invalid input"));
            };

            exactly(&items, 2)?;

            if subscription_id.is_empty() {
                return Err(invalid("String must contain at least 1 character(s)"));
            }

            Ok(ClientMessage::Unsubscribe(UnsubscribeMessage {
                subscription_id: subscription_id.clone(),
            }))
        }
        Some("AUTH") => {
            let event = decode_event_frame(&items)?;

            Ok(ClientMessage::Auth(AuthMessage { event }))
        }
        Some("NEG-OPEN") => decode_neg_open(&items).map(ClientMessage::NegOpen),
        Some("NEG-MSG") => decode_neg_msg(&items).map(ClientMessage::NegMsg),
        Some("NEG-CLOSE") => decode_neg_close(&items).map(ClientMessage::NegClose),
        _ => Err(invalid("Invalid input")),
    }
}

/// A fixed-arity client verb refuses a frame longer than its tuple: `EVENT`, `AUTH` and
/// `CLOSE` are `z.tuple`s with no `.rest()` (`src/schemas/message-schema.ts:8,56,59`), and
/// zod reports the tuple's `too_big` issue, whose message is this one. The lower bound stays
/// each arm's own `Invalid input` — what an aborted union answers for a missing element — so
/// this never reports one.
///
/// The capture records the `too_big` issue before parsing the elements, so a recorded
/// element constraint answers after it (`["CLOSE","","junk"]` is this message), while an
/// element that aborts answers `Invalid input` first (`["CLOSE",42,"junk"]`).
fn exactly(items: &[Value], expected: usize) -> Result<(), WireError> {
    if items.len() > expected {
        return Err(invalid(&format!(
            "Array must contain at most {expected} element(s)"
        )));
    }

    Ok(())
}

/// `eventMessageSchema`/`authMessageSchema`: `["<verb>", <event>]`, a fixed two-element
/// tuple whose over-long issue precedes recorded field issues but not an aborted field.
fn decode_event_frame(items: &[Value]) -> Result<Event, WireError> {
    let Some(value) = items.get(1) else {
        return Err(invalid("Invalid input"));
    };

    let parsed = decode_event_fields_issues(value);

    if let Err(findings) = &parsed
        && findings.aborted
    {
        return Err(invalid("Invalid input"));
    }

    exactly(items, 2)?;

    let event = match parsed {
        Ok(event) => event,
        Err(findings) => return Err(invalid(findings.first_message())),
    };

    crate::validation::validate_event(&event)
        .map_err(|error| invalid(&strip_invalid_event(&error.to_string())))?;

    Ok(event)
}

/// `reqMessageSchema`/`countMessageSchema`: the id, then one to eleven filters. The tuple's
/// `.rest` parses every filter before `.superRefine` records the length issue, and any
/// aborted filter makes the whole branch abort.
fn decode_request(items: &[Value], verb: &str) -> Result<(String, Vec<Filter>), WireError> {
    let Some(Value::String(subscription_id)) = items.get(1) else {
        return Err(invalid("Invalid input"));
    };

    let mut findings = Findings::default();
    let length = subscription_id.encode_utf16().count();

    if length == 0 {
        findings.record("String must contain at least 1 character(s)");
    }

    if length > 256 {
        findings.record("String must contain at most 256 character(s)");
    }

    let mut filters = Vec::with_capacity(items.len().saturating_sub(2));

    for value in &items[2..] {
        match validate_filter_issues(value) {
            Ok(filter) => filters.push(filter),
            Err(failure) if failure.aborted => return Err(invalid("Invalid input")),
            Err(failure) => {
                if let Some(issue) = failure.issues.first() {
                    findings.record(&issue.message);
                }
            }
        }
    }

    if items.len() < 3 {
        findings.record(format!("{verb} message must contain at least one filter"));
    } else if items.len() > 12 {
        findings.record(format!("{verb} message must contain at most 12 elements"));
    }

    if let Some(message) = findings.first {
        return Err(invalid(&message));
    }

    Ok((subscription_id.clone(), filters))
}

/// `NEG-OPEN`: `["NEG-OPEN", <id>, <filter>, <hex>]` (`negOpenMessageSchema` in
/// `src/schemas/message-schema.ts:61-66`). Missing or wrong-typed fields abort the union as
/// `Invalid input`; then the fixed tuple's upper length bound is reported; only then are the
/// recorded field constraints answered, in element order.
fn decode_neg_open(items: &[Value]) -> Result<NegOpenMessage, WireError> {
    let Some(Value::String(subscription_id)) = items.get(1) else {
        return Err(invalid("Invalid input"));
    };

    let Some(filter_value) = items.get(2) else {
        return Err(invalid("Invalid input"));
    };
    let filter = match validate_filter_issues(filter_value) {
        Ok(filter) => Ok(filter),
        Err(failure) if failure.aborted => return Err(invalid("Invalid input")),
        Err(failure) => {
            let message = failure
                .issues
                .into_iter()
                .next()
                .map(|issue| issue.message)
                .unwrap_or_else(|| "Invalid input".to_owned());

            Err(invalid(&message))
        }
    };

    let Some(Value::String(hex_message)) = items.get(3) else {
        return Err(invalid("Invalid input"));
    };

    exactly(items, 4)?;
    validate_neg_subscription_id(subscription_id)?;
    let filter = filter?;
    let initial_message = decode_neg_hex(hex_message)?;

    Ok(NegOpenMessage {
        subscription_id: subscription_id.clone(),
        filter,
        initial_message,
    })
}

/// `NEG-MSG`: `["NEG-MSG", <id>, <hex>]` (`negMsgMessageSchema`): field aborts first, then
/// the tuple's upper length bound, then the id and hex constraints.
fn decode_neg_msg(items: &[Value]) -> Result<NegMsgMessage, WireError> {
    let Some(Value::String(subscription_id)) = items.get(1) else {
        return Err(invalid("Invalid input"));
    };
    let Some(Value::String(hex_message)) = items.get(2) else {
        return Err(invalid("Invalid input"));
    };

    exactly(items, 3)?;
    validate_neg_subscription_id(subscription_id)?;
    let message = decode_neg_hex(hex_message)?;

    Ok(NegMsgMessage {
        subscription_id: subscription_id.clone(),
        message,
    })
}

/// `NEG-CLOSE`: `["NEG-CLOSE", <id>]` (`negCloseMessageSchema`): field aborts first, then
/// the tuple's upper length bound, then the id constraint.
fn decode_neg_close(items: &[Value]) -> Result<NegCloseMessage, WireError> {
    let Some(Value::String(subscription_id)) = items.get(1) else {
        return Err(invalid("Invalid input"));
    };

    exactly(items, 2)?;
    validate_neg_subscription_id(subscription_id)?;

    Ok(NegCloseMessage {
        subscription_id: subscription_id.clone(),
    })
}

/// `subscriptionSchema` on the NIP-77 handlers: non-empty and at most 256 UTF-16 units,
/// like the other subscription ids.
fn validate_neg_subscription_id(subscription_id: &str) -> Result<(), WireError> {
    let length = subscription_id.encode_utf16().count();

    if length == 0 {
        return Err(invalid("String must contain at least 1 character(s)"));
    }
    if length > 256 {
        return Err(invalid("String must contain at most 256 character(s)"));
    }

    Ok(())
}

/// `negentropyHexSchema`: one or more hex byte pairs, mixed case accepted.
fn decode_neg_hex(value: &str) -> Result<Vec<u8>, WireError> {
    decode_negentropy_hex(value)
        .ok_or_else(|| invalid("negentropy message must be hex-encoded bytes"))
}

/// `z.number().int().min(0)` for an event's numeric fields (`src/schemas/base-schema.ts:17`),
/// in zod's order: a fractional value records `Expected integer, received float`, then a
/// negative one records `Number must be greater than or equal to 0`. A zero-fraction float
/// spelling is the integer it denotes — JavaScript has no float/int distinction after
/// `JSON.parse`, so the capture admits `1700000000.0`.
///
/// The value comes back as an `f64`; each caller bounds its own domain and casts only after
/// that check, which is what keeps the cast exact.
fn integer_value(number: &Number, findings: &mut Findings) -> Option<f64> {
    let Some(value) = number.as_f64() else {
        findings.abort("Invalid input");
        return None;
    };

    let mut valid = true;

    if value.fract() != 0.0 {
        findings.record("Expected integer, received float");
        valid = false;
    }

    if value < 0.0 {
        findings.record("Number must be greater than or equal to 0");
        valid = false;
    }

    if valid { Some(value) } else { None }
}

/// `eventSchema.parse` at the value level: the shape checks in field order, the `.strict()`
/// rule, and the kind-7/17/10002/geohash refinements of `src/schemas/event-schema.ts`.
///
/// The typed [`Event`] carries part of this in its field types (hex length and alphabet);
/// this pass reports the schema's own message for whatever is left, which is what the
/// NOTICE carries.
pub fn validate_event_value(value: &Value) -> Result<Event, WireError> {
    let event = decode_event_fields(value)?;

    crate::validation::validate_event(&event)
        .map_err(|error| invalid(&strip_invalid_event(&error.to_string())))?;

    Ok(event)
}

/// The field schemas and the `.strict()` rule of [`validate_event_value`], without the
/// kind-7/17/10002/geohash refinements. NIP-98 parses its event with exactly these
/// (`nip98EventSchema`, `src/utils/nip98.ts:24-35`).
pub(crate) fn decode_event_fields(value: &Value) -> Result<Event, WireError> {
    decode_event_fields_issues(value).map_err(|findings| invalid(findings.first_message()))
}

/// [`decode_event_fields`] keeping the zod distinction between a recorded issue and an
/// aborted (`invalid_type`) one, which a `z.union` branch collapses to `Invalid input`.
fn decode_event_fields_issues(value: &Value) -> Result<Event, Findings> {
    let Value::Object(object) = value else {
        let mut findings = Findings::default();
        findings.abort(format!("Expected object, received {}", json_type(value)));
        return Err(findings);
    };

    let mut findings = Findings::default();

    // The schema's field order (`src/schemas/event-schema.ts:30-41`): every recorded issue
    // keeps that order, and any invalid_type later in the object still aborts the branch.
    let id = validate_hex_field(object.get("id"), 64, &mut findings);
    let pubkey = validate_hex_field(object.get("pubkey"), 64, &mut findings);

    let created_at = match object.get("created_at") {
        Some(Value::Number(number)) => match integer_value(number, &mut findings) {
            Some(value) if value >= CREATED_AT_LIMIT as f64 => {
                findings.record("Invalid timestamp");
                None
            }
            Some(value) => Some(value as i64),
            None => None,
        },
        other => {
            findings.abort(type_error("number", other));
            None
        }
    };

    let kind = match object.get("kind") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(value) => Some(crate::event::Kind(value)),
            None => match integer_value(number, &mut findings) {
                Some(value) if value >= U64_RANGE_END => {
                    findings.record(KIND_DOES_NOT_FIT);
                    None
                }
                Some(value) => Some(crate::event::Kind(value as u64)),
                None => None,
            },
        },
        other => {
            findings.abort(type_error("number", other));
            None
        }
    };

    let tags = validate_tags(object.get("tags"), &mut findings);

    let content = match object.get("content") {
        Some(Value::String(text)) => Some(text.clone()),
        other => {
            findings.abort(type_error("string", other));
            None
        }
    };

    let sig = validate_hex_field(object.get("sig"), 128, &mut findings);

    // `ZodObject._parse` records `.strict()`'s unrecognized_keys issue after the shape
    // fields have parsed.
    let unknown: Vec<&String> = object
        .keys()
        .filter(|key| {
            !matches!(
                key.as_str(),
                "id" | "pubkey" | "created_at" | "kind" | "tags" | "content" | "sig"
            )
        })
        .collect();

    if !unknown.is_empty() {
        let keys = unknown
            .iter()
            .map(|key| format!("'{key}'"))
            .collect::<Vec<_>>()
            .join(", ");
        findings.record(format!("Unrecognized key(s) in object: {keys}"));
    }

    if findings.first.is_some() {
        return Err(findings);
    }

    // Every `None` above recorded a finding, so these are `Some` whenever the findings are
    // empty; the let-else keeps the library free of `unwrap`.
    let (
        Some(id),
        Some(pubkey),
        Some(created_at),
        Some(kind),
        Some(tags),
        Some(content),
        Some(sig),
    ) = (id, pubkey, created_at, kind, tags, content, sig)
    else {
        return Err(findings);
    };

    let id: EventId = match id.parse() {
        Ok(value) => value,
        Err(error) => {
            findings.record(error.to_string());
            return Err(findings);
        }
    };
    let pubkey: Pubkey = match pubkey.parse() {
        Ok(value) => value,
        Err(error) => {
            findings.record(error.to_string());
            return Err(findings);
        }
    };
    let sig: Signature = match sig.parse() {
        Ok(value) => value,
        Err(error) => {
            findings.record(error.to_string());
            return Err(findings);
        }
    };

    Ok(Event {
        id,
        pubkey,
        created_at,
        kind,
        tags,
        content,
        sig,
    })
}

/// `invalid_type`'s message, with zod's `Required` wording for a missing key.
fn type_error(expected: &str, value: Option<&Value>) -> String {
    match value {
        None => "Required".to_owned(),
        Some(value) => format!("Expected {expected}, received {}", json_type(value)),
    }
}

fn validate_hex_field(
    value: Option<&Value>,
    length: usize,
    findings: &mut Findings,
) -> Option<String> {
    let Some(Value::String(text)) = value else {
        findings.abort(type_error("string", value));
        return None;
    };

    let mut valid = true;

    if !text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        || text.is_empty()
    {
        findings.record("Invalid");
        valid = false;
    }

    if text.chars().count() != length {
        findings.record(format!("String must contain exactly {length} character(s)"));
        valid = false;
    }

    if valid { Some(text.clone()) } else { None }
}

fn validate_tags(value: Option<&Value>, findings: &mut Findings) -> Option<Vec<Vec<String>>> {
    let Some(Value::Array(tags)) = value else {
        findings.abort(type_error("array", value));
        return None;
    };

    let mut parsed = Vec::with_capacity(tags.len());
    let mut valid = true;

    for tag in tags {
        let Value::Array(elements) = tag else {
            findings.abort(format!("Expected array, received {}", json_type(tag)));
            valid = false;
            continue;
        };

        // `tagSchema` is `z.tuple([z.string().min(1)]).rest(z.string())`: an empty array is
        // the tuple's too_small abort, while an empty first element is a recorded min issue.
        if elements.is_empty() {
            findings.abort("Array must contain at least 1 element(s)");
            valid = false;
            continue;
        }

        let mut parsed_tag = Vec::with_capacity(elements.len());

        for (index, element) in elements.iter().enumerate() {
            let Value::String(text) = element else {
                findings.abort(format!("Expected string, received {}", json_type(element)));
                valid = false;
                continue;
            };

            if index == 0 && text.is_empty() {
                findings.record("String must contain at least 1 character(s)");
                valid = false;
            }

            parsed_tag.push(text.clone());
        }

        parsed.push(parsed_tag);
    }

    if valid { Some(parsed) } else { None }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// `CoreError::InvalidEvent`'s prefix is an internal spelling; the schema message is the
/// text after it.
fn strip_invalid_event(message: &str) -> String {
    message
        .strip_prefix("invalid event: ")
        .unwrap_or(message)
        .to_owned()
}

fn invalid(message: &str) -> WireError {
    WireError::Validation(message.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::event::Signature;

    /// An event whose content needs escaping and whose tags are non-empty, so a body that
    /// dropped either would not match the tuple's bytes.
    fn outgoing() -> OutgoingEventMessage {
        OutgoingEventMessage {
            subscription_id: "notes".to_owned(),
            event: std::sync::Arc::new(Event {
                id: "aa".repeat(32).parse().expect("a 64-hex id"),
                pubkey: "bb".repeat(32).parse().expect("a 64-hex pubkey"),
                created_at: 1_700_000_000,
                kind: crate::event::Kind(1),
                tags: vec![vec!["p".to_owned(), "cc".repeat(32)]],
                content: "line\n\"quoted\" \\ tab\t".to_owned(),
                sig: Signature::from_byte_array([0; 64]),
            }),
        }
    }

    #[test]
    fn a_note_with_several_tags_fits_the_initial_buffer() {
        let mut event = (*outgoing().event).clone();
        event.content = "a".repeat(1024);
        event.tags = vec![event.tags[0].clone(); 4];

        let body = EncodedEventBody::encode(&event);
        assert_eq!(body.body.capacity(), event_buffer(&event).capacity());
        assert_eq!(
            body.as_str(),
            serde_json::to_string(&event).expect("event JSON")
        );
    }

    #[test]
    fn many_short_tags_do_not_keep_a_mostly_empty_buffer() {
        let mut event = (*outgoing().event).clone();
        event.tags = vec![vec!["-".to_owned()]; 100];

        let body = EncodedEventBody::encode(&event);
        assert!(body.body.capacity() <= 2 * body.as_str().len());
    }

    #[test]
    fn a_pre_encoded_body_frames_the_same_bytes_as_event_frame() {
        let message = outgoing();
        let body = EncodedEventBody::encode(&message.event);

        assert_eq!(event_frame(&message), body.frame(&message.subscription_id));
        assert!(
            body.as_str().contains(r#"line\n\"quoted\" \\ tab\t"#),
            "the body is the event's JSON: {}",
            body.as_str()
        );
    }
}
