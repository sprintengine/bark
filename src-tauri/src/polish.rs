//! Client side of the AI polish pass: sends the raw transcript to the cloud
//! Worker's `/v1/polish` between ASR and the user's deterministic
//! post-processing rules. Polish failure is never a dictation failure — any
//! error, timeout, or suspicious response falls back to the raw transcript
//! and the pipeline continues exactly as if polish were off. A pass that is
//! stopped (the user skipped it, or the dictation was cancelled) hangs up on
//! the Worker at once.

use crate::settings::{cloud_url, Settings, CLOUD_UNAVAILABLE};
use bark_core::app_categories::AppCategory;
use bark_core::polish::{polish_gate, GateRefusal, PolishGate, PolishTargetApp};
use bark_core::polish_input::Format;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Matches the Worker's POLISH_MAX_CHARS; longer dictations skip polish
/// (long-form is where LLM latency and mangling risk are worst).
pub const POLISH_MAX_CHARS: usize = 4000;

/// Hard total budget for the polish HTTP call (connect + response). The
/// dictation already succeeded; polish may only add a bounded wait.
const POLISH_TIMEOUT: Duration = Duration::from_secs(2);

/// One HTTP client for the cloud calls on the dictation path (polish, the
/// format classifier), so each pass reuses a pooled connection instead of
/// paying a fresh TCP and TLS handshake. Every request sets its own timeout.
pub fn shared_client() -> Result<&'static Client, String> {
    static CLIENT: std::sync::OnceLock<Result<Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .build()
                .map_err(|err| format!("HTTP client failed: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The asynchronous client for the polish call. A blocking request cannot be
/// abandoned halfway, and an asynchronous one can: dropping it closes the
/// connection.
fn polish_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .build()
                .map_err(|err| format!("HTTP client failed: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// What a stopped polish call returns.
pub const POLISH_STOPPED: &str = "Cancelled";

/// Runs `request` on the async runtime and waits for it, unless `stop` is set
/// first. Then the request is aborted, which hangs up on the server, and the
/// call returns `POLISH_STOPPED` straight away.
fn send_unless_stopped<F>(request: F, stop: &AtomicBool) -> Result<serde_json::Value, String>
where
    F: std::future::Future<Output = Result<serde_json::Value, String>> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    let task = tauri::async_runtime::spawn(async move {
        let _ = sender.send(request.await);
    });
    match crate::dictation_lifecycle::recv_unless_cancelled(
        &receiver,
        stop,
        Duration::from_millis(10),
    ) {
        Ok(result) => result,
        Err(crate::dictation_lifecycle::WaitError::Cancelled) => {
            task.abort();
            Err(POLISH_STOPPED.to_string())
        }
        Err(crate::dictation_lifecycle::WaitError::Disconnected) => {
            Err("polish request ended without an answer".to_string())
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PolishAppContext {
    bundle_id: String,
    app_name: String,
    category: String,
    tone: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PolishRequest<'a> {
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_context: Option<PolishAppContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    surrounding_text: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    vocabulary: Vec<String>,
    /// The `<format>` label of the local contract (docs/polish-input.md),
    /// omitted when `plain`. Optional for the Worker: one that predates it
    /// ignores the field and polishes exactly as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'static str>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PolishResponse {
    text: String,
    changed: bool,
    model: String,
    duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolishOutcome {
    pub text: String,
    pub model: String,
    pub duration_ms: u64,
}

/// What the polish stage decided, so the pipeline can log honestly without
/// ever failing the dictation.
#[derive(Clone, Debug)]
pub enum PolishDecision {
    /// Polish is off — behavior must stay byte-identical to before the
    /// feature existed, including no extra events.
    Disabled,
    /// Pre-call condition — no request was made. The reason is event copy.
    Skipped(&'static str),
    /// The call succeeded and changed the text.
    Polished(PolishOutcome),
    /// The call succeeded but the text is unchanged (includes Worker
    /// guardrail trips, which return the raw text with changed=false).
    Unchanged { duration_ms: u64 },
    /// The model answered, but the answer did not parse or failed the output
    /// checks, so the unpolished text is used. The reason is recorded; the
    /// user is not told, because nothing went wrong that they could act on.
    Rejected(String),
    /// The call failed: a timeout, the network, a non-2xx status, a bad body,
    /// or a local model that is missing or would not run. The unpolished text
    /// is used and the user is told that polish failed.
    Failed(String),
}

#[cfg(test)]
pub fn maybe_polish(
    raw: &str,
    settings: &Settings,
    target: Option<&PolishTargetApp>,
    caret_context: Option<&str>,
) -> PolishDecision {
    maybe_polish_traced(
        raw,
        settings,
        target,
        None,
        caret_context,
        &AtomicBool::new(false),
        None,
    )
}
/// `lead_in` is this dictation's own polished text before `raw` (a streamed
/// tail's sealed prefix); `caret_context` is the field's text before the
/// caret, read through Accessibility. Only the latter is screen content.
/// Setting `stop` abandons the request.
pub fn maybe_polish_traced(
    raw: &str,
    settings: &Settings,
    target: Option<&PolishTargetApp>,
    lead_in: Option<&str>,
    caret_context: Option<&str>,
    stop: &AtomicBool,
    span: Option<&crate::note_debug::Span>,
) -> PolishDecision {
    let surrounding = surrounding_text(settings, lead_in, caret_context);
    let result = maybe_polish_impl(raw, settings, target, surrounding, stop, span);
    if let Some(span) = span {
        span.finish(raw, &result);
    }
    result
}

/// What the Worker's `surroundingText` carries: the dictation's own lead-in
/// when there is one — the user's words, already headed off-device with the
/// rest of the dictation — else the text around the caret, which goes
/// off-device only when the user opted into BOTH polish and context
/// awareness (Phase C of context-awareness-ax). One field, as before, so a
/// Worker that predates the split reads it unchanged.
fn surrounding_text<'a>(
    settings: &Settings,
    lead_in: Option<&'a str>,
    caret_context: Option<&'a str>,
) -> Option<&'a str> {
    let present = |text: &&str| !text.trim().is_empty();
    lead_in.filter(present).or_else(|| {
        caret_context
            .filter(present)
            .filter(|_| settings.context_awareness)
    })
}
fn maybe_polish_impl(
    raw_transcript: &str,
    settings: &Settings,
    target_app: Option<&PolishTargetApp>,
    surrounding: Option<&str>,
    stop: &AtomicBool,
    span: Option<&crate::note_debug::Span>,
) -> PolishDecision {
    if !settings.polish_enabled {
        return PolishDecision::Disabled;
    }
    if settings.cloud_auth_token.trim().is_empty() {
        return PolishDecision::Skipped("no Bark Cloud token");
    }
    let PolishGate { category, tone, .. } = match polish_gate(
        raw_transcript,
        settings.polish_enabled,
        &settings.polish_tones,
        target_app,
        POLISH_MAX_CHARS,
        "transcript too long",
    ) {
        Ok(gate) => gate,
        Err(refusal) => return refusal.into(),
    };
    if cloud_url().is_none() {
        return PolishDecision::Skipped("Bark Cloud is not available in this build");
    }

    match polish_transcript(
        raw_transcript,
        settings,
        target_app,
        category,
        tone,
        surrounding,
        stop,
        span,
    ) {
        Ok(response) => {
            let text = response.text.trim();
            // The cloud is given the raw transcript, so that is what the
            // guards compare against.
            if let Err(reason) = polish_guards(
                raw_transcript,
                text,
                &settings.vocabulary_hints,
                &settings.enabled_packs,
            ) {
                return PolishDecision::Rejected(format!("polish {reason}"));
            }
            if !response.changed || text.is_empty() || text == raw_transcript.trim() {
                PolishDecision::Unchanged {
                    duration_ms: response.duration_ms,
                }
            } else {
                PolishDecision::Polished(PolishOutcome {
                    text: text.to_string(),
                    model: response.model,
                    duration_ms: response.duration_ms,
                })
            }
        }
        Err(err) => PolishDecision::Failed(err),
    }
}

/// The guards that the cloud pass applies to a polished `output`: the shared
/// dictionary guard (`bark_core::polish::vocabulary_guard`), then the
/// vocabulary packs' check for pack terms nobody said and for one medicine
/// turned into another. The reason reads after "polish".
pub fn polish_guards(
    input: &str,
    output: &str,
    vocabulary: &[String],
    enabled_packs: &[String],
) -> Result<(), String> {
    bark_core::polish::vocabulary_guard(input, output, vocabulary)?;
    crate::vocabulary_packs::check_polish(input, output, enabled_packs)
}

impl From<GateRefusal> for PolishDecision {
    fn from(refusal: GateRefusal) -> Self {
        match refusal {
            GateRefusal::Disabled => PolishDecision::Disabled,
            GateRefusal::Skipped(reason) => PolishDecision::Skipped(reason),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn polish_transcript(
    raw_transcript: &str,
    settings: &Settings,
    target_app: Option<&PolishTargetApp>,
    category: AppCategory,
    tone: String,
    surrounding_text: Option<&str>,
    stop: &AtomicBool,
    span: Option<&crate::note_debug::Span>,
) -> Result<PolishResponse, String> {
    let base_url = reqwest::Url::parse(&cloud_url().ok_or_else(|| CLOUD_UNAVAILABLE.to_string())?)
        .map_err(|err| format!("invalid cloud URL: {err}"))?;
    let url = base_url
        .join("v1/polish")
        .map_err(|err| format!("invalid polish URL: {err}"))?;

    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", settings.cloud_auth_token.trim()))
            .map_err(|err| format!("invalid cloud token: {err}"))?,
    );

    let language = match settings.language.trim() {
        "" | "auto" => None,
        language => Some(language),
    };
    let request = PolishRequest {
        text: raw_transcript,
        language,
        app_context: target_app.map(|app| PolishAppContext {
            bundle_id: app.bundle_id.clone(),
            app_name: app.name.clone(),
            category: category.id().to_string(),
            tone,
        }),
        surrounding_text,
        // Only the terms something in the transcript sounds like (the user's
        // own, then the enabled packs'): the rest cannot help, tempt the
        // model, and need not leave the device.
        vocabulary: crate::vocabulary_packs::polish_vocabulary(raw_transcript, settings),
        format: target_app
            .map(|app| app.format)
            .filter(|format| *format != Format::Plain)
            .map(Format::id),
    };

    if let Some(span) = span {
        span.event("polish-request", serde_json::json!({"provider":"cloud","body":request,"prompt":"The cloud service owns its system prompt; it is not available to this client."}));
    }
    let request = polish_client()?
        .post(url)
        .timeout(POLISH_TIMEOUT)
        .headers(headers)
        .json(&request);
    let value = send_unless_stopped(
        async move {
            let response = request
                .send()
                .await
                .map_err(|err| format!("polish request failed: {err}"))?;
            if !response.status().is_success() {
                return Err(format!("polish returned {}", response.status()));
            }
            response
                .json::<serde_json::Value>()
                .await
                .map_err(|err| format!("polish response was invalid: {err}"))
        },
        stop,
    )?;
    if let Some(span) = span {
        span.event("polish-response", value.clone());
    }
    serde_json::from_value(value).map_err(|err| format!("polish response was invalid: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn polish_settings() -> Settings {
        Settings {
            polish_enabled: true,
            cloud_auth_token: "jwt".to_string(),
            ..Settings::default()
        }
    }

    fn app(bundle_id: &str) -> PolishTargetApp {
        PolishTargetApp {
            bundle_id: bundle_id.to_string(),
            name: "App".to_string(),
            format: Format::Plain,
        }
    }

    #[test]
    fn request_serializes_to_the_worker_contract() {
        let request = PolishRequest {
            text: "um hello",
            language: Some("en"),
            app_context: Some(PolishAppContext {
                bundle_id: "com.tinyspeck.slackmacgap".to_string(),
                app_name: "Slack".to_string(),
                category: "messaging".to_string(),
                tone: "default".to_string(),
            }),
            surrounding_text: Some("earlier text"),
            vocabulary: vec!["Tauri".to_string()],
            format: Some("email"),
        };

        let json = serde_json::to_value(&request).expect("serialize");
        assert_eq!(json["text"], "um hello");
        assert_eq!(json["language"], "en");
        assert_eq!(json["appContext"]["bundleId"], "com.tinyspeck.slackmacgap");
        assert_eq!(json["appContext"]["appName"], "Slack");
        assert_eq!(json["appContext"]["category"], "messaging");
        assert_eq!(json["appContext"]["tone"], "default");
        assert_eq!(json["surroundingText"], "earlier text");
        assert_eq!(json["vocabulary"][0], "Tauri");
        assert_eq!(json["format"], "email");
    }

    #[test]
    fn optional_request_fields_are_omitted_not_null() {
        let request = PolishRequest {
            text: "hello",
            language: None,
            app_context: None,
            surrounding_text: None,
            vocabulary: Vec::new(),
            format: None,
        };

        let json = serde_json::to_value(&request).expect("serialize");
        let object = json.as_object().expect("object");
        assert_eq!(object.keys().collect::<Vec<_>>(), vec!["text"]);
    }

    #[test]
    fn response_deserializes_from_the_worker_shape() {
        // Copied from the Bark Cloud Worker's /v1/polish contract.
        let body = r#"{
            "text": "cleaned transcript",
            "changed": true,
            "model": "@cf/meta/llama-3.1-8b-instruct-fast",
            "durationMs": 412
        }"#;

        let response: PolishResponse = serde_json::from_str(body).expect("deserialize");
        assert_eq!(response.text, "cleaned transcript");
        assert!(response.changed);
        assert_eq!(response.model, "@cf/meta/llama-3.1-8b-instruct-fast");
        assert_eq!(response.duration_ms, 412);
    }

    #[test]
    fn maybe_polish_skips_before_any_network_call() {
        let raw = "um hello world";

        assert!(matches!(
            maybe_polish(raw, &Settings::default(), None, None),
            PolishDecision::Disabled
        ));

        let no_token = Settings {
            polish_enabled: true,
            ..Settings::default()
        };
        assert!(matches!(
            maybe_polish(raw, &no_token, None, None),
            PolishDecision::Skipped("no Bark Cloud token")
        ));

        assert!(matches!(
            maybe_polish("   ", &polish_settings(), None, None),
            PolishDecision::Skipped("empty transcript")
        ));

        let long = "a".repeat(POLISH_MAX_CHARS + 1);
        assert!(matches!(
            maybe_polish(&long, &polish_settings(), None, None),
            PolishDecision::Skipped("transcript too long")
        ));

        assert!(matches!(
            maybe_polish(
                raw,
                &polish_settings(),
                Some(&app("com.googlecode.iterm2")),
                None
            ),
            PolishDecision::Skipped("terminal app frontmost")
        ));
    }

    #[test]
    fn the_dictations_own_lead_in_is_sent_but_screen_text_needs_consent() {
        let mut settings = polish_settings();
        assert!(!settings.context_awareness);
        // A streamed tail's sealed prefix is the user's own dictation.
        assert_eq!(
            surrounding_text(&settings, Some("Book it for Friday."), Some("Dear Sam,")),
            Some("Book it for Friday.")
        );
        // Text read from the field stays on the device without consent.
        assert_eq!(surrounding_text(&settings, None, Some("Dear Sam,")), None);
        assert_eq!(
            surrounding_text(&settings, Some("  "), Some("Dear Sam,")),
            None
        );
        settings.context_awareness = true;
        assert_eq!(
            surrounding_text(&settings, Some(""), Some("Dear Sam,")),
            Some("Dear Sam,")
        );
        assert_eq!(
            surrounding_text(&settings, Some("Okay."), Some("Dear Sam,")),
            Some("Okay.")
        );
    }

    #[test]
    fn a_stopped_request_returns_at_once_and_hangs_up() {
        use std::io::Read;
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        // A server that takes the request and never answers it.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/polish", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut buffer = [0u8; 4096];
            // Read until the client hangs up; a timeout would mean it never did.
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => return true,
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        });
        let stop = Arc::new(AtomicBool::new(false));
        let setter = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, Ordering::SeqCst);
            })
        };
        let request = polish_client()
            .unwrap()
            .post(url)
            .timeout(Duration::from_secs(30))
            .json(&serde_json::json!({"text": "um hello"}));
        let started = std::time::Instant::now();
        let result = send_unless_stopped(
            async move {
                let response = request.send().await.map_err(|err| err.to_string())?;
                response.json().await.map_err(|err| err.to_string())
            },
            &stop,
        );
        assert_eq!(result.unwrap_err(), POLISH_STOPPED);
        assert!(started.elapsed() < Duration::from_secs(2));
        setter.join().unwrap();
        assert!(server.join().unwrap(), "the request was not hung up");
    }

    #[test]
    fn the_shared_guards_reject_invented_terms_and_swapped_medicines() {
        let vocabulary = vec!["RocketDeck".to_string()];
        let reason = polish_guards(
            "we need to worry about the",
            "We need to worry about the RocketDeck.",
            &vocabulary,
            &[],
        )
        .unwrap_err();
        assert!(reason.starts_with("inserted the dictionary term \"RocketDeck\""));
        assert!(polish_guards("swap atorvastatin", "Swap rosuvastatin.", &[], &[]).is_err());
        assert!(polish_guards("ship rocket deck", "Ship RocketDeck.", &vocabulary, &[]).is_ok());
    }

    #[test]
    fn every_terminal_stays_skipped_after_the_category_refactor() {
        for bundle_id in [
            "com.apple.Terminal",
            "com.googlecode.iterm2",
            "dev.warp.Warp-Stable",
            "com.github.wez.wezterm",
            "net.kovidgoyal.kitty",
            "com.mitchellh.ghostty",
            "co.zeit.hyper",
        ] {
            assert!(
                matches!(
                    maybe_polish("um hello", &polish_settings(), Some(&app(bundle_id)), None),
                    PolishDecision::Skipped("terminal app frontmost")
                ),
                "{bundle_id} should skip polish"
            );
        }
    }

    #[test]
    fn tone_off_short_circuits_before_any_network_call() {
        let mut settings = polish_settings();
        settings
            .polish_tones
            .insert("docs".to_string(), "off".to_string());

        assert!(matches!(
            maybe_polish("um hello", &settings, Some(&app("com.apple.Notes")), None),
            PolishDecision::Skipped("polish is off for this app type")
        ));

        // `off` for `other` also covers dictations with no frontmost app info.
        settings
            .polish_tones
            .insert("other".to_string(), "off".to_string());
        assert!(matches!(
            maybe_polish("um hello", &settings, None, None),
            PolishDecision::Skipped("polish is off for this app type")
        ));
    }

    #[test]
    fn a_browser_takes_the_tone_of_its_decided_format() {
        // Email tone "off" now covers a Gmail tab too.
        let mut settings = polish_settings();
        settings
            .polish_tones
            .insert("email".to_string(), "off".to_string());
        let gmail = PolishTargetApp {
            format: Format::Email,
            ..app("com.google.Chrome")
        };
        assert!(matches!(
            maybe_polish("um hello", &settings, Some(&gmail), None),
            PolishDecision::Skipped("polish is off for this app type")
        ));
    }
}
