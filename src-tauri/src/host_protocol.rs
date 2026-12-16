//! Protocol 2 of the transcription host, as `host/PROTOCOL.md` describes it:
//! the options that a transcription request carries, the answer, the live
//! text events, and the codecs for request frames, audio frames and WAV
//! files. The host reads these types and a client writes them, so both sides
//! share one definition.
//!
//! Nothing here touches the network. Errors carry the HTTP status that the
//! host answers with, and no message quotes what the request contained.

// The host uses the decoding half of this module today. The encoding half and
// the live event parser are for the desktop app's client, which adopts them
// next.
#![cfg_attr(not(test), allow(dead_code))]

use crate::audio::{AudioFrame, Recording};
use bark_core::app_categories::AppCategory;
use bark_core::corrections::{Correction, Snippet};
use bark_core::polish::PolishTargetApp;
use bark_core::polish_input::Format;
use bark_core::style::Style;
use bark_core::transcript_cleanup::{CleanupEdit, CleanupSettings};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{Cursor, Read};

/// `protocol` in `GET /v1/hello`.
pub const PROTOCOL_VERSION: u32 = 2;
/// The informational content type of a transcription body.
pub const TRANSCRIPTION_CONTENT_TYPE: &str = "application/vnd.fairspoken.transcription";
/// The longest JSON that one request frame may carry.
pub const MAX_REQUEST_FRAME_BYTES: usize = 512 * 1024;
/// Request frames allowed in one stream body.
pub const MAX_REQUEST_FRAMES: usize = 8;
/// The highest sample rate of an audio frame or a WAV file.
pub const MAX_SAMPLE_RATE: u32 = 192_000;
/// The most samples that one audio frame may carry.
pub const MAX_FRAME_SAMPLES: usize = 192_000;
/// `vocabularyHints` and `vocabulary`: terms in each list.
pub const MAX_TERMS: usize = 1000;
/// The longest term in `vocabularyHints` or `vocabulary`, in characters.
pub const MAX_TERM_CHARS: usize = 200;
/// `vocabularyPacks`: ids in the list.
pub const MAX_PACKS: usize = 64;
pub const MAX_CORRECTIONS: usize = 2000;
pub const MAX_SNIPPETS: usize = 500;
/// The longest `from`, `to`, `trigger` or `expansion`, in characters.
pub const MAX_PHRASE_CHARS: usize = 8000;
/// The longest `textBefore` or `textAfter`, in characters.
pub const MAX_CONTEXT_CHARS: usize = 8000;
/// A BCP 47 tag is at most 35 characters.
pub const MAX_LANGUAGE_CHARS: usize = 35;
pub const MIN_LIVE_ID_CHARS: usize = 16;
pub const MAX_LIVE_ID_CHARS: usize = 64;
/// The engine id of Parakeet, the default engine.
pub const BACKEND_ID: &str = "parakeet";

/// The names in an answer's `steps`.
pub const STEP_TRANSCRIBE: &str = "transcribe";
pub const STEP_CLEANUP: &str = "cleanup";
pub const STEP_POLISH: &str = "polish";
pub const STEP_EDGES: &str = "edges";

/// A request that the host refuses, with the status that it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolError {
    pub status: u16,
    pub message: String,
}

impl ProtocolError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    pub fn too_large(message: impl Into<String>) -> Self {
        Self {
            status: 413,
            message: message.into(),
        }
    }
}

/// The tone that the polish model writes in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Default,
    Casual,
    Formal,
}

impl Tone {
    pub const ALL: [Tone; 3] = [Tone::Default, Tone::Casual, Tone::Formal];

    pub fn id(self) -> &'static str {
        match self {
            Tone::Default => "default",
            Tone::Casual => "casual",
            Tone::Formal => "formal",
        }
    }

    pub fn from_id(id: &str) -> Option<Tone> {
        Tone::ALL.into_iter().find(|tone| tone.id() == id)
    }
}

/// The app categories that `app.category` may name.
pub const CATEGORIES: [AppCategory; 6] = [
    AppCategory::Messaging,
    AppCategory::Email,
    AppCategory::Docs,
    AppCategory::Code,
    AppCategory::Terminal,
    AppCategory::Other,
];

pub fn category_from_id(id: &str) -> Option<AppCategory> {
    CATEGORIES.into_iter().find(|category| category.id() == id)
}

/// One of the person's corrections, as the request carries it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionOption {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_phrase: bool,
    /// The speech models that the correction applies to; empty means all.
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl CorrectionOption {
    pub fn to_correction(&self) -> Correction {
        Correction {
            enabled: self.enabled,
            from: self.from.clone(),
            to: self.to.clone(),
            case_sensitive: self.case_sensitive,
            whole_phrase: self.whole_phrase,
            models: self.models.clone(),
        }
    }
}

/// One of the person's snippets.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetOption {
    pub trigger: String,
    pub expansion: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl SnippetOption {
    pub fn to_snippet(&self) -> Snippet {
        Snippet {
            enabled: self.enabled,
            trigger: self.trigger.clone(),
            expansion: self.expansion.clone(),
        }
    }
}

/// The person's three cleanup switches. Each can only turn off steps that
/// the style runs.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CleanupSwitches {
    pub fillers: bool,
    pub self_corrections: bool,
    pub spoken_commands: bool,
}

impl Default for CleanupSwitches {
    fn default() -> Self {
        Self {
            fillers: true,
            self_corrections: true,
            spoken_commands: true,
        }
    }
}

impl CleanupSwitches {
    pub fn settings(self) -> CleanupSettings {
        CleanupSettings {
            remove_fillers: self.fillers,
            fix_self_corrections: self.self_corrections,
            spoken_commands: self.spoken_commands,
        }
    }
}

/// Where the text goes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A category id; validated when the request is parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

/// The options of a transcription request, as one request frame or the merge
/// of several. Every field is optional, and the accessors give the defaults
/// of PROTOCOL.md for an absent one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranscriptionOptions {
    pub language: Option<String>,
    pub vocabulary_hints: Option<Vec<String>>,
    pub vocabulary: Option<Vec<String>>,
    pub vocabulary_packs: Option<Vec<String>>,
    pub corrections: Option<Vec<CorrectionOption>>,
    pub snippets: Option<Vec<SnippetOption>>,
    pub style: Option<Style>,
    pub cleanup: Option<CleanupSwitches>,
    pub app: Option<AppOption>,
    pub format: Option<Format>,
    pub multiline: Option<bool>,
    pub rich_text: Option<bool>,
    pub polish: Option<bool>,
    pub tone: Option<Tone>,
    pub text_before: Option<String>,
    pub text_after: Option<String>,
    pub super_mode: Option<bool>,
    pub live_id: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Reads one field's value as `T`. The message names the field, never the
/// value, so that it cannot quote the request.
fn field<T: DeserializeOwned>(name: &str, value: Value) -> Result<T, ProtocolError> {
    serde_json::from_value(value)
        .map_err(|_| ProtocolError::bad_request(format!("{name} has the wrong type")))
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

impl TranscriptionOptions {
    /// Parses and validates the JSON of one request frame. Unknown fields
    /// are ignored, and a field that is `null` counts as absent.
    pub fn parse(json: &[u8]) -> Result<Self, ProtocolError> {
        Self::parse_frame(json, true)
    }

    /// Parses the request frame of a complete recording. It has no live
    /// text, so its `liveId` is ignored without being checked.
    pub fn parse_batch(json: &[u8]) -> Result<Self, ProtocolError> {
        Self::parse_frame(json, false)
    }

    fn parse_frame(json: &[u8], live: bool) -> Result<Self, ProtocolError> {
        let value: Value = serde_json::from_slice(json)
            .map_err(|_| ProtocolError::bad_request("The request frame is not valid JSON"))?;
        let Value::Object(mut map) = value else {
            return Err(ProtocolError::bad_request(
                "The request frame must hold a JSON object",
            ));
        };
        if !live {
            map.remove("liveId");
        }
        let options = Self::from_map(map)?;
        options.validate()?;
        Ok(options)
    }

    fn from_map(map: Map<String, Value>) -> Result<Self, ProtocolError> {
        let mut options = Self::default();
        for (key, value) in map {
            if value.is_null() {
                continue;
            }
            match key.as_str() {
                "language" => options.language = Some(field(&key, value)?),
                "vocabularyHints" => options.vocabulary_hints = Some(field(&key, value)?),
                "vocabulary" => options.vocabulary = Some(field(&key, value)?),
                "vocabularyPacks" => options.vocabulary_packs = Some(field(&key, value)?),
                "corrections" => options.corrections = Some(field(&key, value)?),
                "snippets" => options.snippets = Some(field(&key, value)?),
                "style" => {
                    let id: String = field(&key, value)?;
                    options.style = Some(Style::from_id(&id).ok_or_else(|| {
                        ProtocolError::bad_request(format!(
                            "style must be one of {}",
                            Style::ALL.map(Style::id).join(", ")
                        ))
                    })?);
                }
                "cleanup" => options.cleanup = Some(field(&key, value)?),
                "app" => {
                    let app: AppOption = field(&key, value)?;
                    if app
                        .category
                        .as_deref()
                        .is_some_and(|category| category_from_id(category).is_none())
                    {
                        return Err(ProtocolError::bad_request(format!(
                            "app.category must be one of {}",
                            CATEGORIES.map(AppCategory::id).join(", ")
                        )));
                    }
                    options.app = Some(app);
                }
                "format" => {
                    let id: String = field(&key, value)?;
                    options.format = Some(Format::from_id(&id).ok_or_else(|| {
                        ProtocolError::bad_request(format!(
                            "format must be one of {}",
                            Format::ALL.map(Format::id).join(", ")
                        ))
                    })?);
                }
                "multiline" => options.multiline = Some(field(&key, value)?),
                "richText" => options.rich_text = Some(field(&key, value)?),
                "polish" => options.polish = Some(field(&key, value)?),
                "tone" => {
                    let id: String = field(&key, value)?;
                    options.tone = Some(Tone::from_id(&id).ok_or_else(|| {
                        ProtocolError::bad_request("tone must be one of default, casual, formal")
                    })?);
                }
                "textBefore" => options.text_before = Some(field(&key, value)?),
                "textAfter" => options.text_after = Some(field(&key, value)?),
                "superMode" => options.super_mode = Some(field(&key, value)?),
                "liveId" => options.live_id = Some(field(&key, value)?),
                _ => {}
            }
        }
        Ok(options)
    }

    /// The limits of PROTOCOL.md: `400` for a malformed value, `413` for one
    /// over its size limit.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self
            .language
            .as_deref()
            .is_some_and(|language| chars(language) > MAX_LANGUAGE_CHARS)
        {
            return Err(ProtocolError::bad_request("language is not a language tag"));
        }
        if let Some(id) = &self.live_id {
            if !is_live_id(id) {
                return Err(ProtocolError::bad_request(format!(
                    "liveId must be {MIN_LIVE_ID_CHARS} to {MAX_LIVE_ID_CHARS} characters of A-Z, a-z, 0-9, - and _"
                )));
            }
        }
        for (name, terms) in [
            ("vocabularyHints", &self.vocabulary_hints),
            ("vocabulary", &self.vocabulary),
        ] {
            let terms = terms.as_deref().unwrap_or_default();
            if terms.len() > MAX_TERMS {
                return Err(ProtocolError::too_large(format!(
                    "{name} has more than {MAX_TERMS} terms"
                )));
            }
            if terms.iter().any(|term| chars(term) > MAX_TERM_CHARS) {
                return Err(ProtocolError::too_large(format!(
                    "a term in {name} is longer than {MAX_TERM_CHARS} characters"
                )));
            }
        }
        if self
            .vocabulary_packs
            .as_ref()
            .is_some_and(|packs| packs.len() > MAX_PACKS)
        {
            return Err(ProtocolError::too_large(format!(
                "vocabularyPacks has more than {MAX_PACKS} ids"
            )));
        }
        let corrections = self.corrections.as_deref().unwrap_or_default();
        if corrections.len() > MAX_CORRECTIONS {
            return Err(ProtocolError::too_large(format!(
                "corrections has more than {MAX_CORRECTIONS} entries"
            )));
        }
        if corrections
            .iter()
            .any(|c| chars(&c.from) > MAX_PHRASE_CHARS || chars(&c.to) > MAX_PHRASE_CHARS)
        {
            return Err(ProtocolError::too_large(format!(
                "a correction is longer than {MAX_PHRASE_CHARS} characters"
            )));
        }
        let snippets = self.snippets.as_deref().unwrap_or_default();
        if snippets.len() > MAX_SNIPPETS {
            return Err(ProtocolError::too_large(format!(
                "snippets has more than {MAX_SNIPPETS} entries"
            )));
        }
        if snippets
            .iter()
            .any(|s| chars(&s.trigger) > MAX_PHRASE_CHARS || chars(&s.expansion) > MAX_PHRASE_CHARS)
        {
            return Err(ProtocolError::too_large(format!(
                "a snippet is longer than {MAX_PHRASE_CHARS} characters"
            )));
        }
        for (name, text) in [
            ("textBefore", &self.text_before),
            ("textAfter", &self.text_after),
        ] {
            if text
                .as_deref()
                .is_some_and(|text| chars(text) > MAX_CONTEXT_CHARS)
            {
                return Err(ProtocolError::too_large(format!(
                    "{name} is longer than {MAX_CONTEXT_CHARS} characters"
                )));
            }
        }
        Ok(())
    }

    /// Takes the fields of a later request frame of the same stream. Its
    /// fields replace the same fields of the frames before it, except the
    /// ones that only the first frame sets, because the speech model is
    /// already running: `language`, `vocabularyHints`, `superMode` and
    /// `liveId`.
    pub fn merge_later(&mut self, later: TranscriptionOptions) {
        fn take<T>(target: &mut Option<T>, value: Option<T>) {
            if value.is_some() {
                *target = value;
            }
        }
        take(&mut self.vocabulary, later.vocabulary);
        take(&mut self.vocabulary_packs, later.vocabulary_packs);
        take(&mut self.corrections, later.corrections);
        take(&mut self.snippets, later.snippets);
        take(&mut self.style, later.style);
        take(&mut self.cleanup, later.cleanup);
        take(&mut self.app, later.app);
        take(&mut self.format, later.format);
        take(&mut self.multiline, later.multiline);
        take(&mut self.rich_text, later.rich_text);
        take(&mut self.polish, later.polish);
        take(&mut self.tone, later.tone);
        take(&mut self.text_before, later.text_before);
        take(&mut self.text_after, later.text_after);
    }

    /// The JSON of a request frame with these options.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                map.insert(key.to_string(), value);
            }
        };
        fn json<T: Serialize>(value: &T) -> Value {
            serde_json::to_value(value).unwrap_or(Value::Null)
        }
        put("language", self.language.as_ref().map(json));
        put("vocabularyHints", self.vocabulary_hints.as_ref().map(json));
        put("vocabulary", self.vocabulary.as_ref().map(json));
        put("vocabularyPacks", self.vocabulary_packs.as_ref().map(json));
        put("corrections", self.corrections.as_ref().map(json));
        put("snippets", self.snippets.as_ref().map(json));
        put("style", self.style.map(|style| Value::from(style.id())));
        put("cleanup", self.cleanup.as_ref().map(json));
        put("app", self.app.as_ref().map(json));
        put("format", self.format.map(|format| Value::from(format.id())));
        put("multiline", self.multiline.map(Value::from));
        put("richText", self.rich_text.map(Value::from));
        put("polish", self.polish.map(Value::from));
        put("tone", self.tone.map(|tone| Value::from(tone.id())));
        put("textBefore", self.text_before.as_ref().map(json));
        put("textAfter", self.text_after.as_ref().map(json));
        put("superMode", self.super_mode.map(Value::from));
        put("liveId", self.live_id.as_ref().map(json));
        Value::Object(map)
    }

    /// The language that picks the cleanup rules and the speech model's
    /// language: `auto` when the request names none.
    pub fn language(&self) -> &str {
        match self.language.as_deref().map(str::trim) {
            None | Some("") => "auto",
            Some(language) => language,
        }
    }

    pub fn vocabulary_hints(&self) -> &[String] {
        self.vocabulary_hints.as_deref().unwrap_or_default()
    }

    pub fn vocabulary(&self) -> &[String] {
        self.vocabulary.as_deref().unwrap_or_default()
    }

    pub fn vocabulary_packs(&self) -> &[String] {
        self.vocabulary_packs.as_deref().unwrap_or_default()
    }

    pub fn corrections(&self) -> Vec<Correction> {
        self.corrections
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(CorrectionOption::to_correction)
            .collect()
    }

    pub fn snippets(&self) -> Vec<Snippet> {
        self.snippets
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(SnippetOption::to_snippet)
            .collect()
    }

    pub fn style(&self) -> Style {
        self.style.unwrap_or_default()
    }

    pub fn cleanup(&self) -> CleanupSwitches {
        self.cleanup.unwrap_or_default()
    }

    /// The destination's category: the one that the request names, else the
    /// one that its bundle id belongs to.
    pub fn category(&self) -> AppCategory {
        let app = self.app.as_ref();
        app.and_then(|app| app.category.as_deref())
            .and_then(category_from_id)
            .unwrap_or_else(|| {
                bark_core::app_categories::categorize(
                    app.and_then(|app| app.bundle_id.as_deref()).unwrap_or(""),
                )
            })
    }

    /// The shape of text that the polish model is asked for: the request's
    /// `format`, else the style's.
    pub fn format(&self) -> Format {
        self.format.unwrap_or(match self.style() {
            Style::Email => Format::Email,
            Style::Document => Format::Document,
            Style::Notes => Format::Notes,
            Style::Code => Format::Code,
            Style::Verbatim | Style::Casual | Style::Clean => Format::Plain,
        })
    }

    pub fn multiline(&self) -> bool {
        self.multiline.unwrap_or(true)
    }

    pub fn rich_text(&self) -> bool {
        self.rich_text.unwrap_or(false)
    }

    pub fn polish(&self) -> bool {
        self.polish.unwrap_or(false)
    }

    pub fn tone(&self) -> Tone {
        self.tone.unwrap_or_default()
    }

    pub fn text_before(&self) -> Option<&str> {
        self.text_before.as_deref()
    }

    pub fn text_after(&self) -> Option<&str> {
        self.text_after.as_deref()
    }

    pub fn super_mode(&self) -> bool {
        self.super_mode.unwrap_or(false)
    }

    pub fn live_id(&self) -> Option<&str> {
        self.live_id.as_deref()
    }

    /// The destination as the polish model's checks see it.
    pub fn polish_target(&self) -> PolishTargetApp {
        let app = self.app.clone().unwrap_or_default();
        PolishTargetApp {
            bundle_id: app.bundle_id.unwrap_or_default(),
            name: app.name.unwrap_or_default(),
            format: self.format(),
        }
    }
}

impl Serialize for TranscriptionOptions {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

/// Whether `id` is a well-formed `liveId`.
pub fn is_live_id(id: &str) -> bool {
    (MIN_LIVE_ID_CHARS..=MAX_LIVE_ID_CHARS).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// How long each part of a transcription took, in milliseconds.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timings {
    /// How long the job waited for a worker.
    pub queue_ms: u64,
    /// From the end of the upload (a stream) or the start of the job (a
    /// complete recording) until the speech model's text was ready.
    pub transcribe_ms: u64,
    /// The pipeline runs: the cleanup and the run on the polish model's text.
    pub cleanup_ms: u64,
    /// The wait for the polish model after the upload ended.
    pub polish_ms: u64,
    /// From the end of the upload until the answer was ready.
    pub total_ms: u64,
}

/// The answer to a transcription, from either upload route.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionAnswer {
    /// The text to insert.
    pub text: String,
    pub raw_text: String,
    pub cleaned_text: String,
    pub polished_text: Option<String>,
    pub html: Option<String>,
    pub edits: Vec<CleanupEdit>,
    pub steps: Vec<String>,
    /// The request asked for polish, the host has a polish model, and the
    /// model's pass failed or ran out of time, so `text` is not polished.
    #[serde(default)]
    pub polish_failed: bool,
    pub timings: Timings,
    pub duration_seconds: f32,
    pub backend: String,
    pub model: String,
    #[serde(default)]
    pub server_version: Option<String>,
    /// `used`, `shed`, `unavailable` or `off`, when the request asked for
    /// super mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub super_mode: Option<String>,
    /// The Whisper side of a super mode pair that was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_model: Option<String>,
}

/// `GET /v1/health`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub ok: bool,
    pub mode: String,
    pub backend: String,
    pub server_version: Option<String>,
}

/// The text of a stream so far.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePartial {
    /// Counts up from 1.
    pub revision: u64,
    /// The text of audio that the speech model will not decode again.
    pub committed: String,
    /// The rest, which may change with the next partial.
    pub tentative: String,
}

/// The text of a stream without polish, sent once after the last partial
/// and before the polish step at release: `cleanedText` with its edges
/// fitted. A client that lets the person skip the polish inserts it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct LiveCleaned {
    pub text: String,
}

/// How a stream ended when it did not answer `200`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct LiveError {
    pub status: u16,
    pub error: String,
}

/// One event of `GET /v1/transcriptions/live`.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveEvent {
    Partial(LivePartial),
    Cleaned(LiveCleaned),
    Final(Box<TranscriptionAnswer>),
    Error(LiveError),
}

impl LiveEvent {
    pub fn name(&self) -> &'static str {
        match self {
            LiveEvent::Partial(_) => "partial",
            LiveEvent::Cleaned(_) => "cleaned",
            LiveEvent::Final(_) => "final",
            LiveEvent::Error(_) => "error",
        }
    }

    /// The event's `data:` line.
    pub fn data(&self) -> String {
        let value = match self {
            LiveEvent::Partial(partial) => serde_json::to_string(partial),
            LiveEvent::Cleaned(cleaned) => serde_json::to_string(cleaned),
            LiveEvent::Final(answer) => serde_json::to_string(answer),
            LiveEvent::Error(error) => serde_json::to_string(error),
        };
        value.unwrap_or_else(|_| "{}".to_string())
    }

    /// Reads one event. Events of a type that this client does not know are
    /// `None`, because the set may grow.
    pub fn parse(event: &str, data: &str) -> Result<Option<LiveEvent>, String> {
        let invalid = |err: serde_json::Error| format!("Invalid live {event} event: {err}");
        Ok(Some(match event {
            "partial" => LiveEvent::Partial(serde_json::from_str(data).map_err(invalid)?),
            "cleaned" => LiveEvent::Cleaned(serde_json::from_str(data).map_err(invalid)?),
            "final" => LiveEvent::Final(Box::new(serde_json::from_str(data).map_err(invalid)?)),
            "error" => LiveEvent::Error(serde_json::from_str(data).map_err(invalid)?),
            _ => return Ok(None),
        }))
    }
}

/// One frame of a transcription body.
#[derive(Clone, Debug)]
pub enum BodyFrame {
    /// Boxed, because the options are much larger than an audio frame.
    Request(Box<TranscriptionOptions>),
    Audio(AudioFrame),
}

/// Writes a request frame for `options`.
pub fn encode_request_frame(options: &TranscriptionOptions) -> Vec<u8> {
    let json = options.to_json().to_string();
    let mut frame = Vec::with_capacity(8 + json.len());
    frame.extend_from_slice(&0u32.to_le_bytes());
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(json.as_bytes());
    frame
}

/// Appends an audio frame to `target`.
pub fn encode_audio_frame(frame: &AudioFrame, target: &mut Vec<u8>) {
    target.extend_from_slice(&frame.sample_rate.to_le_bytes());
    target.extend_from_slice(&(frame.pcm_i16.len() as u32).to_le_bytes());
    for sample in &frame.pcm_i16 {
        target.extend_from_slice(&sample.to_le_bytes());
    }
}

/// Reads the next frame of a body, or `None` at its end.
pub fn read_body_frame(reader: &mut impl Read) -> Result<Option<BodyFrame>, ProtocolError> {
    let mut header = [0_u8; 8];
    if !read_exact_or_eof(reader, &mut header)? {
        return Ok(None);
    }
    let first = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if first == 0 {
        if count > MAX_REQUEST_FRAME_BYTES {
            return Err(ProtocolError::too_large(format!(
                "A request frame is larger than {MAX_REQUEST_FRAME_BYTES} bytes"
            )));
        }
        let mut json = vec![0_u8; count];
        reader
            .read_exact(&mut json)
            .map_err(|_| ProtocolError::bad_request("The upload ended inside a request frame"))?;
        return TranscriptionOptions::parse(&json)
            .map(|options| Some(BodyFrame::Request(Box::new(options))));
    }
    let sample_rate = first;
    if sample_rate > MAX_SAMPLE_RATE {
        return Err(ProtocolError::bad_request(format!(
            "An audio frame's sample rate must be 1 to {MAX_SAMPLE_RATE} Hz"
        )));
    }
    if count > MAX_FRAME_SAMPLES {
        return Err(ProtocolError::too_large(format!(
            "An audio frame carries more than {MAX_FRAME_SAMPLES} samples"
        )));
    }
    let mut payload = vec![0_u8; count * 2];
    reader
        .read_exact(&mut payload)
        .map_err(|_| ProtocolError::bad_request("The upload ended inside an audio frame"))?;
    let pcm_i16 = payload
        .chunks_exact(2)
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    Ok(Some(BodyFrame::Audio(AudioFrame {
        pcm_i16,
        sample_rate,
    })))
}

fn read_exact_or_eof(reader: &mut impl Read, target: &mut [u8]) -> Result<bool, ProtocolError> {
    let mut read = 0;
    while read < target.len() {
        match reader.read(&mut target[read..]) {
            Ok(0) if read == 0 => return Ok(false),
            Ok(0) => {
                return Err(ProtocolError::bad_request(
                    "The upload ended inside a frame",
                ))
            }
            Ok(n) => read += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(ProtocolError::bad_request("The upload could not be read")),
        }
    }
    Ok(true)
}

/// Splits a complete recording's body into its request frame, when it has
/// one, and the WAV file after it. Only the one request frame at the start
/// is allowed.
pub fn split_request_frame(
    body: &[u8],
) -> Result<(Option<TranscriptionOptions>, &[u8]), ProtocolError> {
    if body.len() < 4 || body[..4] != [0, 0, 0, 0] {
        return Ok((None, body));
    }
    if body.len() < 8 {
        return Err(ProtocolError::bad_request(
            "The upload ended inside a request frame",
        ));
    }
    let count = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if count > MAX_REQUEST_FRAME_BYTES {
        return Err(ProtocolError::too_large(format!(
            "A request frame is larger than {MAX_REQUEST_FRAME_BYTES} bytes"
        )));
    }
    let Some(json) = body.get(8..8 + count) else {
        return Err(ProtocolError::bad_request(
            "The upload ended inside a request frame",
        ));
    };
    let options = TranscriptionOptions::parse_batch(json)?;
    let rest = &body[8 + count..];
    if rest.len() >= 4 && rest[..4] == [0, 0, 0, 0] {
        return Err(ProtocolError::bad_request(
            "A complete recording takes only one request frame, at the start",
        ));
    }
    Ok((Some(options), rest))
}

/// A recording as a mono 16-bit WAV file.
pub fn encode_wav(recording: &Recording) -> Result<Vec<u8>, String> {
    let mut cursor = Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: recording.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)
            .map_err(|err| format!("Failed to create WAV encoder: {err}"))?;
        for sample in &recording.pcm_i16 {
            writer
                .write_sample(*sample)
                .map_err(|err| format!("Failed to encode WAV sample: {err}"))?;
        }
        writer
            .finalize()
            .map_err(|err| format!("Failed to finalize WAV: {err}"))?;
    }
    Ok(cursor.into_inner())
}

/// Decodes a 16-bit PCM WAV file, mixing several channels down to one.
pub fn decode_wav(bytes: &[u8]) -> Result<Recording, String> {
    let cursor = Cursor::new(bytes);
    let mut reader =
        hound::WavReader::new(cursor).map_err(|err| format!("Failed to read WAV: {err}"))?;
    let spec = reader.spec();
    if spec.channels == 0 {
        return Err("WAV file has no audio channels".to_string());
    }
    if spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return Err("Only 16-bit PCM WAV audio is supported".to_string());
    }

    let channels = usize::from(spec.channels);
    let mut pcm_i16 = Vec::new();
    let mut frame = Vec::with_capacity(channels);
    for sample in reader.samples::<i16>() {
        frame.push(sample.map_err(|err| format!("Failed to decode WAV sample: {err}"))?);
        if frame.len() == channels {
            let sum: i32 = frame.iter().map(|sample| i32::from(*sample)).sum();
            pcm_i16.push((sum / channels as i32) as i16);
            frame.clear();
        }
    }

    Ok(Recording {
        pcm_i16,
        sample_rate: spec.sample_rate,
        dropped_stream_frames: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<TranscriptionOptions, ProtocolError> {
        TranscriptionOptions::parse(json.as_bytes())
    }

    fn frame_with_json(json: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&0u32.to_le_bytes());
        frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
        frame.extend_from_slice(json);
        frame
    }

    #[test]
    fn options_take_every_documented_field_and_ignore_unknown_ones() {
        let options = parse(
            r#"{"language":"en","vocabularyHints":["Railway"],"vocabulary":["Kubernetes"],
            "vocabularyPacks":["medical"],
            "corrections":[{"from":"cube cuddle","to":"Kubernetes","wholePhrase":true}],
            "snippets":[{"trigger":"my email","expansion":"dev@example.com"}],
            "style":"email","cleanup":{"fillers":false},
            "app":{"bundleId":"com.apple.mail","name":"Mail","category":"email"},
            "format":"email","multiline":false,"richText":true,"polish":true,"tone":"formal",
            "textBefore":"Hi Sam,","textAfter":"Thanks","superMode":true,
            "liveId":"8f3c0e9a1b2d4c5e","someNewField":{"nested":1}}"#,
        )
        .unwrap();
        assert_eq!(options.language(), "en");
        assert_eq!(options.vocabulary_hints(), ["Railway"]);
        assert_eq!(options.style(), Style::Email);
        assert_eq!(
            options.cleanup(),
            CleanupSwitches {
                fillers: false,
                self_corrections: true,
                spoken_commands: true
            }
        );
        let corrections = options.corrections();
        assert!(corrections[0].enabled && corrections[0].whole_phrase);
        assert!(!corrections[0].case_sensitive && corrections[0].models.is_empty());
        assert!(options.snippets()[0].enabled);
        assert_eq!(options.category(), AppCategory::Email);
        assert_eq!(options.format(), Format::Email);
        assert!(!options.multiline() && options.rich_text() && options.polish());
        assert_eq!(options.tone(), Tone::Formal);
        assert!(options.super_mode());
        assert_eq!(options.live_id(), Some("8f3c0e9a1b2d4c5e"));

        // Written back, it parses to the same options.
        let again = TranscriptionOptions::parse(options.to_json().to_string().as_bytes()).unwrap();
        assert_eq!(again, options);
    }

    #[test]
    fn absent_options_have_the_documented_defaults() {
        let options = parse("{}").unwrap();
        assert_eq!(options.language(), "auto");
        assert_eq!(options.style(), Style::Clean);
        assert_eq!(options.cleanup(), CleanupSwitches::default());
        assert_eq!(options.format(), Format::Plain);
        assert!(options.multiline() && !options.rich_text() && !options.polish());
        assert_eq!(options.tone(), Tone::Default);
        assert!(!options.super_mode() && options.live_id().is_none());
        assert_eq!(options.category(), AppCategory::Other);
        // The category comes from the bundle id when the request names none.
        let options = parse(r#"{"app":{"bundleId":"com.apple.Terminal"}}"#).unwrap();
        assert_eq!(options.category(), AppCategory::Terminal);
        // The style decides the format: casual is plain, not chat.
        assert_eq!(
            parse(r#"{"style":"casual"}"#).unwrap().format(),
            Format::Plain
        );
        assert_eq!(
            parse(r#"{"style":"notes"}"#).unwrap().format(),
            Format::Notes
        );
        // A null is the same as an absent field.
        assert_eq!(parse(r#"{"style":null}"#).unwrap().style(), Style::Clean);
    }

    #[test]
    fn malformed_options_answer_400_without_quoting_the_request() {
        for json in [
            "not json",
            "[1,2]",
            r#"{"polish":"yes please"}"#,
            r#"{"vocabulary":"private words"}"#,
            r#"{"style":"private words"}"#,
            r#"{"format":"private words"}"#,
            r#"{"tone":"private words"}"#,
            r#"{"app":{"category":"private words"}}"#,
            r#"{"cleanup":{"fillers":"private words"}}"#,
            r#"{"corrections":[{"from":"private words"}]}"#,
            r#"{"language":"private words private words private words"}"#,
            r#"{"liveId":"short"}"#,
            r#"{"liveId":"has spaces in it, private words"}"#,
        ] {
            let err = parse(json).unwrap_err();
            assert_eq!(err.status, 400, "{json}: {err:?}");
            assert!(!err.message.contains("private"), "{json}: {}", err.message);
        }
        assert!(is_live_id("8f3c0e9a1b2d4c5e"));
        assert!(is_live_id(&"a-_Z".repeat(16)));
        assert!(!is_live_id(&"a".repeat(65)));
    }

    #[test]
    fn options_over_a_limit_answer_413() {
        let terms = |count: usize, len: usize| serde_json::json!(vec!["a".repeat(len); count]);
        let over = [
            serde_json::json!({"vocabularyHints": terms(MAX_TERMS + 1, 1)}),
            serde_json::json!({"vocabulary": terms(1, MAX_TERM_CHARS + 1)}),
            serde_json::json!({"vocabularyPacks": terms(MAX_PACKS + 1, 1)}),
            serde_json::json!({"corrections": vec![serde_json::json!({"from":"a","to":"b"}); MAX_CORRECTIONS + 1]}),
            serde_json::json!({"corrections": [{"from":"a","to":"é".repeat(MAX_PHRASE_CHARS + 1)}]}),
            serde_json::json!({"snippets": vec![serde_json::json!({"trigger":"a","expansion":"b"}); MAX_SNIPPETS + 1]}),
            serde_json::json!({"snippets": [{"trigger":"a","expansion":"é".repeat(MAX_PHRASE_CHARS + 1)}]}),
            serde_json::json!({"textBefore": "a".repeat(MAX_CONTEXT_CHARS + 1)}),
            serde_json::json!({"textAfter": "a".repeat(MAX_CONTEXT_CHARS + 1)}),
        ];
        for json in over {
            let err = parse(&json.to_string()).unwrap_err();
            assert_eq!(err.status, 413, "{err:?}");
        }
        let at_limits = serde_json::json!({
            "vocabularyHints": terms(MAX_TERMS, MAX_TERM_CHARS),
            "vocabularyPacks": terms(MAX_PACKS, 4),
            "textBefore": "é".repeat(MAX_CONTEXT_CHARS),
        });
        assert!(parse(&at_limits.to_string()).is_ok());
    }

    #[test]
    fn later_frames_replace_fields_but_not_the_first_frames_own() {
        let mut options = parse(
            r#"{"language":"en","vocabularyHints":["Railway"],"superMode":true,
            "liveId":"8f3c0e9a1b2d4c5e","style":"clean","polish":false}"#,
        )
        .unwrap();
        options.merge_later(
            parse(
                r#"{"language":"de","vocabularyHints":["Other"],"superMode":false,
                "liveId":"another-live-id-0001","style":"email","textBefore":"Hi Sam,"}"#,
            )
            .unwrap(),
        );
        assert_eq!(options.language(), "en");
        assert_eq!(options.vocabulary_hints(), ["Railway"]);
        assert!(options.super_mode());
        assert_eq!(options.live_id(), Some("8f3c0e9a1b2d4c5e"));
        assert_eq!(options.style(), Style::Email);
        assert_eq!(options.text_before(), Some("Hi Sam,"));
        // A field that the later frame leaves out stays.
        assert_eq!(options.polish, Some(false));
    }

    #[test]
    fn body_frames_round_trip_and_tell_request_from_audio() {
        let options = parse(r#"{"language":"en","liveId":"8f3c0e9a1b2d4c5e"}"#).unwrap();
        let mut body = encode_request_frame(&options);
        encode_audio_frame(
            &AudioFrame {
                pcm_i16: vec![1, -2, 3],
                sample_rate: 16_000,
            },
            &mut body,
        );
        body.extend(encode_request_frame(
            &parse(r#"{"textAfter":"Thanks"}"#).unwrap(),
        ));
        let mut reader = body.as_slice();
        match read_body_frame(&mut reader).unwrap() {
            Some(BodyFrame::Request(read)) => assert_eq!(*read, options),
            other => panic!("expected a request frame, got {other:?}"),
        }
        match read_body_frame(&mut reader).unwrap() {
            Some(BodyFrame::Audio(frame)) => {
                assert_eq!(frame.sample_rate, 16_000);
                assert_eq!(frame.pcm_i16, vec![1, -2, 3]);
            }
            other => panic!("expected an audio frame, got {other:?}"),
        }
        assert!(matches!(
            read_body_frame(&mut reader).unwrap(),
            Some(BodyFrame::Request(_))
        ));
        assert!(read_body_frame(&mut reader).unwrap().is_none());
    }

    #[test]
    fn bad_frames_answer_with_their_status() {
        let mut huge = Vec::new();
        huge.extend_from_slice(&0u32.to_le_bytes());
        huge.extend_from_slice(&((MAX_REQUEST_FRAME_BYTES + 1) as u32).to_le_bytes());
        assert_eq!(
            read_body_frame(&mut huge.as_slice()).unwrap_err().status,
            413
        );
        assert_eq!(split_request_frame(&huge).unwrap_err().status, 413);

        let mut rate = Vec::new();
        rate.extend_from_slice(&384_000u32.to_le_bytes());
        rate.extend_from_slice(&1u32.to_le_bytes());
        rate.extend_from_slice(&[0, 0]);
        assert_eq!(
            read_body_frame(&mut rate.as_slice()).unwrap_err().status,
            400
        );

        let mut samples = Vec::new();
        samples.extend_from_slice(&16_000u32.to_le_bytes());
        samples.extend_from_slice(&((MAX_FRAME_SAMPLES + 1) as u32).to_le_bytes());
        assert_eq!(
            read_body_frame(&mut samples.as_slice()).unwrap_err().status,
            413
        );

        let truncated = &encode_request_frame(&TranscriptionOptions::default())[..9];
        assert_eq!(
            read_body_frame(&mut &truncated[..]).unwrap_err().status,
            400
        );
        let mut bad_json = Vec::new();
        bad_json.extend_from_slice(&0u32.to_le_bytes());
        bad_json.extend_from_slice(&3u32.to_le_bytes());
        bad_json.extend_from_slice(b"{x}");
        assert_eq!(
            read_body_frame(&mut bad_json.as_slice())
                .unwrap_err()
                .status,
            400
        );
    }

    #[test]
    fn a_complete_recording_takes_one_request_frame_before_its_wav() {
        let wav = encode_wav(&Recording {
            pcm_i16: vec![0; 160],
            sample_rate: 16_000,
            dropped_stream_frames: 0,
        })
        .unwrap();
        let (options, rest) = split_request_frame(&wav).unwrap();
        assert!(options.is_none());
        assert_eq!(rest, wav.as_slice());

        let options = parse(r#"{"style":"verbatim"}"#).unwrap();
        let mut body = encode_request_frame(&options);
        body.extend_from_slice(&wav);
        let (read, rest) = split_request_frame(&body).unwrap();
        assert_eq!(read, Some(options.clone()));
        assert_eq!(decode_wav(rest).unwrap().pcm_i16.len(), 160);

        let mut twice = encode_request_frame(&options);
        twice.extend(encode_request_frame(&options));
        twice.extend_from_slice(&wav);
        assert_eq!(split_request_frame(&twice).unwrap_err().status, 400);

        // A complete recording has no live text, so its liveId is ignored
        // without being checked, whatever its value.
        let mut with_id = frame_with_json(br#"{"style":"verbatim","liveId":7}"#);
        with_id.extend_from_slice(&wav);
        let (read, _) = split_request_frame(&with_id).unwrap();
        assert_eq!(read, Some(options));
        assert_eq!(parse(r#"{"liveId":"short"}"#).unwrap_err().status, 400);
    }

    #[test]
    fn the_transcription_content_type_is_the_documented_one() {
        assert_eq!(
            TRANSCRIPTION_CONTENT_TYPE,
            "application/vnd.fairspoken.transcription"
        );
    }

    #[test]
    fn wav_round_trip_mixes_stereo_down() {
        let recording = Recording {
            pcm_i16: vec![0, 120, -120, 32_000],
            sample_rate: 16_000,
            dropped_stream_frames: 0,
        };
        let decoded = decode_wav(&encode_wav(&recording).unwrap()).unwrap();
        assert_eq!(decoded.pcm_i16, recording.pcm_i16);

        let mut bytes = Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for sample in [100_i16, 300, -50, -150] {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let stereo = decode_wav(&bytes.into_inner()).unwrap();
        assert_eq!(stereo.pcm_i16, vec![200, -100]);
        assert_eq!(stereo.sample_rate, 8_000);
    }

    #[test]
    fn live_events_have_their_names_and_parse_back() {
        let partial = LiveEvent::Partial(LivePartial {
            revision: 3,
            committed: "So I think".to_string(),
            tentative: "we should".to_string(),
        });
        assert_eq!(partial.name(), "partial");
        assert_eq!(
            partial.data(),
            r#"{"revision":3,"committed":"So I think","tentative":"we should"}"#
        );
        assert_eq!(
            LiveEvent::parse("partial", &partial.data()).unwrap(),
            Some(partial)
        );
        let cleaned = LiveEvent::Cleaned(LiveCleaned {
            text: "So I think we should.".to_string(),
        });
        assert_eq!(cleaned.name(), "cleaned");
        assert_eq!(cleaned.data(), r#"{"text":"So I think we should."}"#);
        assert_eq!(
            LiveEvent::parse("cleaned", &cleaned.data()).unwrap(),
            Some(cleaned)
        );
        let error = LiveEvent::Error(LiveError {
            status: 404,
            error: "No stream with this id".to_string(),
        });
        assert_eq!(
            error.data(),
            r#"{"status":404,"error":"No stream with this id"}"#
        );
        let answer = TranscriptionAnswer {
            text: "Hi.".to_string(),
            steps: vec![STEP_TRANSCRIBE.to_string(), STEP_CLEANUP.to_string()],
            ..TranscriptionAnswer::default()
        };
        let data = LiveEvent::Final(Box::new(answer.clone())).data();
        assert!(data.contains(r#""polishFailed":false"#));
        // An answer from a host that does not send polishFailed reads as false.
        let without: TranscriptionAnswer =
            serde_json::from_str(&data.replace(r#""polishFailed":false,"#, "")).unwrap();
        assert_eq!(without, answer);
        let final_event = LiveEvent::Final(Box::new(answer));
        assert_eq!(
            LiveEvent::parse("final", &final_event.data()).unwrap(),
            Some(final_event)
        );
        assert_eq!(LiveEvent::parse("something-new", "{}").unwrap(), None);
    }
}
