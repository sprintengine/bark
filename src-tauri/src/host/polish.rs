//! `POST /v1/polish`: cleans up a transcript that a client already has. The
//! deterministic `tidy` always runs. When the operator configured a local
//! polish model (`FAIRSPOKEN_HOST_POLISH_MODEL` or `polishModel`), the model
//! pass runs after it, with the same guards as on the desktop. Without a
//! model, or when the model's answer is rejected, the client gets the tidied
//! text and `polished: false`, which is not an error.

use super::*;
use crate::local_models::{LocalModels, LOCAL_POLISH_MAX_CHARS};
use crate::model_link::ModelLink;
use crate::polish::{PolishDecision, PolishTargetApp};
use crate::polish_input::Format;
use crate::settings::PolishProvider;
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;

/// The longest `text`, `surroundingText` or `afterText` the route takes, in
/// characters: the local model's own limit.
pub(super) const MAX_POLISH_CHARS: usize = LOCAL_POLISH_MAX_CHARS;
/// Room for three fields at the character limit in four-byte characters, and
/// the vocabulary.
pub(super) const MAX_POLISH_BODY_BYTES: u64 = 256 * 1024;
const MAX_VOCABULARY_TERMS: usize = 1000;
const MAX_VOCABULARY_TERM_CHARS: usize = 200;
/// A BCP 47 tag is at most 35 characters.
const MAX_LANGUAGE_CHARS: usize = 35;
/// Model passes running or waiting for the model at once. The model runs one
/// pass at a time, so a request beyond this would only wait a long time; it
/// gets the tidied text straight away instead.
const MAX_MODEL_PASSES: usize = 4;

/// The request body. It is the Bark Cloud `/v1/polish` request plus
/// `afterText`, so one client can send the same body to either. Unknown
/// fields are ignored, so a client that sends a newer field still works.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PolishRequest {
    pub(super) text: String,
    #[serde(default)]
    pub(super) language: Option<String>,
    #[serde(default)]
    pub(super) app_context: Option<AppContext>,
    /// The text before the cursor.
    #[serde(default)]
    pub(super) surrounding_text: Option<String>,
    /// The text after the cursor.
    #[serde(default)]
    pub(super) after_text: Option<String>,
    #[serde(default)]
    pub(super) vocabulary: Vec<String>,
    #[serde(default)]
    pub(super) format: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppContext {
    #[serde(default)]
    pub(super) bundle_id: Option<String>,
    #[serde(default)]
    pub(super) app_name: Option<String>,
    /// Accepted for the Cloud contract; the host categorizes the bundle id
    /// itself.
    #[serde(default)]
    #[allow(dead_code)]
    pub(super) category: Option<String>,
    /// `default`, `casual`, `formal` or `off` (no model pass).
    #[serde(default)]
    pub(super) tone: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub(super) struct PolishResponse {
    pub(super) text: String,
    /// Whether the text is the model's answer.
    pub(super) polished: bool,
    /// What shaped the text, in order: `tidy`, then `model` when the model's
    /// answer was used.
    pub(super) steps: Vec<&'static str>,
}

impl PolishRequest {
    /// Why the request cannot be served, with its status: `413` for a field
    /// over its size limit, `400` for a value the route does not know.
    pub(super) fn validate(&self) -> Result<(), (StatusCode, String)> {
        let too_long = |field: &str, value: &str| {
            (value.chars().count() > MAX_POLISH_CHARS).then(|| {
                (
                    StatusCode(413),
                    format!("{field} is longer than {MAX_POLISH_CHARS} characters"),
                )
            })
        };
        if let Some(err) = too_long("text", &self.text)
            .or_else(|| {
                too_long(
                    "surroundingText",
                    self.surrounding_text.as_deref().unwrap_or(""),
                )
            })
            .or_else(|| too_long("afterText", self.after_text.as_deref().unwrap_or("")))
        {
            return Err(err);
        }
        if self.vocabulary.len() > MAX_VOCABULARY_TERMS {
            return Err((
                StatusCode(413),
                format!("vocabulary has more than {MAX_VOCABULARY_TERMS} terms"),
            ));
        }
        if self
            .vocabulary
            .iter()
            .any(|term| term.chars().count() > MAX_VOCABULARY_TERM_CHARS)
        {
            return Err((
                StatusCode(413),
                format!("a vocabulary term is longer than {MAX_VOCABULARY_TERM_CHARS} characters"),
            ));
        }
        if self
            .language
            .as_deref()
            .is_some_and(|language| language.chars().count() > MAX_LANGUAGE_CHARS)
        {
            return Err((
                StatusCode(400),
                "language is not a language tag".to_string(),
            ));
        }
        if let Some(format) = self.format.as_deref() {
            if Format::from_id(format).is_none() {
                return Err((
                    StatusCode(400),
                    format!(
                        "format must be one of {}",
                        Format::ALL.map(Format::id).join(", ")
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The language the cleanup rules are chosen by. Without one the host
    /// does not guess: only rules that suit every language apply.
    fn language(&self) -> String {
        match self.language.as_deref().map(str::trim) {
            None | Some("") => "auto".to_string(),
            Some(language) => language.to_string(),
        }
    }

    /// The desktop settings that a polish pass for this request reads: the
    /// request's language and vocabulary, its tone on the row that the
    /// destination maps to, and the host's model. Vocabulary packs stay off.
    fn settings(&self, model: &str) -> Settings {
        let mut settings = Settings {
            language: self.language(),
            vocabulary_hints: self
                .vocabulary
                .iter()
                .map(|term| term.trim().to_string())
                .filter(|term| !term.is_empty())
                .collect(),
            enabled_packs: Vec::new(),
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            polish_model: model.to_string(),
            polish_local_model_path: String::new(),
            polish_local_adapters: Vec::new(),
            ..Settings::default()
        };
        if let Some(tone) = self
            .app_context
            .as_ref()
            .and_then(|app| app.tone.as_deref())
        {
            let target = self.target();
            let category = crate::app_categories::categorize(
                target.as_ref().map_or("", |app| app.bundle_id.as_str()),
            );
            let format = target.map(|app| app.format).unwrap_or_default();
            let row = crate::polish::tone_category(category, format);
            settings
                .polish_tones
                .insert(row.id().to_string(), tone.trim().to_string());
        }
        settings
    }

    /// The destination, when the request names one.
    fn target(&self) -> Option<PolishTargetApp> {
        let format = self.format.as_deref().and_then(Format::from_id);
        if self.app_context.is_none() && format.is_none() {
            return None;
        }
        let app = self.app_context.as_ref();
        Some(PolishTargetApp {
            bundle_id: app
                .and_then(|app| app.bundle_id.clone())
                .unwrap_or_default(),
            name: app.and_then(|app| app.app_name.clone()).unwrap_or_default(),
            format: format.unwrap_or_default(),
        })
    }
}

/// The host's polish model: the managed llama.cpp runtime that the desktop
/// app uses, serving the model that the operator chose.
pub(super) struct HostPolish {
    models: LocalModels,
    model: &'static str,
    passes: Slots,
}

/// The one polish model this process serves, so the update restart and the
/// signal handler can stop its runtime.
static SERVING: OnceLock<Arc<HostPolish>> = OnceLock::new();

impl HostPolish {
    /// Serves `model` from the model directory that the desktop app also
    /// uses. A background thread installs the model and the runtime when
    /// they are missing (from `link` when the operator set one), then loads
    /// the model so that the first request does not wait for it. Until then
    /// requests get the tidied text.
    pub(super) fn start(model: &'static str, link: Option<ModelLink>) -> Arc<Self> {
        let polish = Arc::new(Self {
            models: LocalModels::new(crate::models::default_model_dir().join("polish")),
            model,
            passes: Slots::new(MAX_MODEL_PASSES),
        });
        let _ = SERVING.set(Arc::clone(&polish));
        stop_runtime_on_termination();
        let preparing = Arc::clone(&polish);
        let spawned = thread::Builder::new()
            .name("transcription-host-polish".to_string())
            .spawn(move || preparing.prepare(link.as_ref()));
        if let Err(err) = spawned {
            eprintln!("Polish model {model}: could not start preparing it: {err}");
        }
        polish
    }

    #[cfg(test)]
    pub(super) fn for_tests(root: PathBuf, model: &'static str) -> Self {
        Self {
            models: LocalModels::new(root),
            model,
            passes: Slots::new(MAX_MODEL_PASSES),
        }
    }

    fn prepare(&self, link: Option<&ModelLink>) {
        let model = self.model;
        if let Err(err) = self.models.begin_download() {
            eprintln!("Polish model {model}: {err}");
            return;
        }
        let last_report = Mutex::new((String::new(), 0u64));
        let downloaded = self.models.download_reporting(model, link, &|state| {
            // One line per stage and per tenth of a download.
            let tenth = (state.downloaded * 10)
                .checked_div(state.total)
                .unwrap_or(0);
            let mut last = lock_unpoisoned(&last_report);
            if state.stage == "complete" || *last == (state.stage.clone(), tenth) {
                return;
            }
            *last = (state.stage.clone(), tenth);
            if state.total > 0 && state.downloaded > 0 {
                println!("Polish model {model}: {} ({}%)", state.message, tenth * 10);
            } else if state.stage != "error" {
                println!("Polish model {model}: {}", state.message);
            }
        });
        if let Err(err) = downloaded {
            eprintln!("Polish model {model} could not be installed: {err}. /v1/polish answers with the tidied text until a restart.");
            return;
        }
        let settings = Settings {
            polish_enabled: true,
            polish_provider: PolishProvider::Local,
            polish_model: model.to_string(),
            ..Settings::default()
        };
        match self.models.warm(&settings, &AtomicBool::new(false)) {
            Ok(()) => {
                println!("Polish model {model} is loaded; /v1/polish runs it after the cleanup")
            }
            Err(err) => {
                eprintln!("Polish model {model} could not be loaded: {err}. Requests try again.")
            }
        }
    }
}

/// Stops the polish runtime, if this process started one. The host calls it
/// before it restarts into an update, because the runtime is a separate
/// process that would otherwise keep running.
pub(super) fn stop_polish_runtime() {
    if let Some(polish) = SERVING.get() {
        polish.models.unload();
    }
}

/// A host stopped by its service manager or by Ctrl-C would leave the
/// runtime running, because the default action for those signals ends the
/// process without running any cleanup. This handler stops the runtime
/// first and then ends the host the usual way. It only calls functions that
/// are safe in a signal handler: `kill`, `signal` and `raise`. A signal that
/// the host was started ignoring (`nohup` ignores SIGHUP) stays ignored.
#[cfg(unix)]
fn stop_runtime_on_termination() {
    extern "C" fn stop(signal: libc::c_int) {
        if let Some(pid) = crate::local_models::runtime_pid() {
            // SAFETY: kill(2) is async-signal-safe, and the id is the
            // runtime that this process started.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        // SAFETY: restoring the default action and raising the signal again
        // are async-signal-safe, and end the process as the signal would have.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
    let handler = stop as extern "C" fn(libc::c_int) as libc::sighandler_t;
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: the handler only makes async-signal-safe calls, and an
        // ignored signal gets its disposition back straight away.
        unsafe {
            if libc::signal(signal, handler) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
}

/// Windows has no such signals; a host ended from the outside leaves the
/// runtime running until the next start replaces it.
#[cfg(not(unix))]
fn stop_runtime_on_termination() {}

/// `POST /v1/polish`.
pub(super) fn handle_polish(mut request: Request, runtime: &HostRuntime) -> Result<(), String> {
    let polish: PolishRequest = match read_json_body(
        &mut request,
        MAX_POLISH_BODY_BYTES,
        |_, err| {
            // serde quotes the offending value, which is the user's text.
            format!(
            "Invalid polish request: expected {{\"text\": \"<string>\"}} with the documented optional fields (error at line {}, column {})",
            err.line(),
            err.column()
        )
        },
    ) {
        Ok(polish) => polish,
        Err((status, message)) => return respond_error(request, status, &message),
    };
    if let Err((status, message)) = polish.validate() {
        return respond_error(request, status, &message);
    }
    let response = polish_text(&polish, runtime.polish.as_deref());
    let body = serde_json::to_string(&response)
        .map_err(|err| format!("Failed to serialize polish response: {err}"))?;
    respond_json(request, StatusCode(200), body)
}

/// Cleans `request.text`: the deterministic tidy, then the model pass when
/// `polish` has a model and room for another pass, then the edges fitted to
/// the text around the cursor. Never fails: whatever goes wrong with the
/// model leaves the tidied text.
pub(super) fn polish_text(request: &PolishRequest, polish: Option<&HostPolish>) -> PolishResponse {
    let raw = request.text.as_str();
    let settings = request.settings(polish.map_or("", |polish| polish.model));
    let tidied = crate::transcript_cleanup::tidy(
        raw,
        &settings.language,
        &crate::vocabulary_packs::capitalised_terms(raw, &settings),
    );
    let mut text = tidied.trim().to_string();
    let mut steps = vec!["tidy"];
    if let Some(polish) = polish {
        match polish.passes.try_take() {
            Some(_pass) => {
                let target = request.target();
                // The model is not shown the text around the cursor: small
                // models copy it into their answer (docs/polish-input.md).
                match polish.models.polish(
                    raw,
                    &settings,
                    target.as_ref(),
                    None,
                    &AtomicBool::new(false),
                ) {
                    PolishDecision::Polished(outcome) => {
                        text = outcome.text;
                        steps.push("model");
                    }
                    PolishDecision::Unchanged { .. } => {
                        text = raw.trim().to_string();
                        steps.push("model");
                    }
                    PolishDecision::Skipped(reason) => {
                        eprintln!("Polish model pass skipped: {reason}");
                    }
                    PolishDecision::Failed(reason) => {
                        eprintln!("Polish model pass not used: {reason}");
                    }
                    PolishDecision::Disabled => {}
                }
            }
            None => eprintln!("Polish model is busy; answering with the tidied text"),
        }
    }
    PolishResponse {
        text: fit_to_cursor(
            raw,
            &text,
            request.surrounding_text.as_deref(),
            request.after_text.as_deref(),
        ),
        polished: steps.contains(&"model"),
        steps,
    }
}

/// Fits the edges of `text` to where it is inserted, without a model. After
/// text that ends mid-sentence, a capital that the cleanup added comes off
/// (`transcript_cleanup::repair_fragment_edges`, as the desktop does). Before
/// text that carries on the same sentence (it starts with a lowercase letter
/// or with `,`, `;`, `:` or `)`), a final period that was not spoken comes off.
fn fit_to_cursor(raw: &str, text: &str, before: Option<&str>, after: Option<&str>) -> String {
    let mut text = match before.filter(|before| !before.trim().is_empty()) {
        Some(before) => crate::transcript_cleanup::repair_fragment_edges(raw, text, before, true),
        None => text.to_string(),
    };
    let continues = after
        .and_then(|after| after.trim_start().chars().next())
        .is_some_and(|c| c.is_lowercase() || matches!(c, ',' | ';' | ':' | ')'));
    if continues && text.ends_with('.') && !text.ends_with("..") && !raw.trim_end().ends_with('.') {
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::*;

    fn request(text: &str) -> PolishRequest {
        serde_json::from_value(serde_json::json!({ "text": text })).unwrap()
    }

    fn post(addr: std::net::SocketAddr, token: Option<&str>, body: &str) -> (u16, String) {
        let auth = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        exchange(
            addr,
            &format!(
                "POST /v1/polish HTTP/1.1\r\nHost: test\r\n{auth}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    fn token_host() -> (tempfile::TempDir, std::net::SocketAddr) {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _) = HostAuth::resolve(Some("secret".to_string()), None, None, None).unwrap();
        let runtime = token_runtime(dir.path().join("host-config.json"), auth);
        let addr = serve_test_host(runtime);
        (dir, addr)
    }

    #[test]
    fn without_a_model_the_answer_is_the_tidied_text() {
        let mut english = request("um so i think we should uh go with the second option");
        english.language = Some("en".to_string());
        let answer = polish_text(&english, None);
        assert_eq!(
            answer,
            PolishResponse {
                text: "So i think we should go with the second option".to_string(),
                polished: false,
                steps: vec!["tidy"],
            }
        );
        assert_eq!(polish_text(&request("   "), None).text, "");
    }

    #[test]
    fn vocabulary_keeps_the_capitals_of_spoken_terms() {
        let mut with_terms = request("we moved the deploy to Railway today");
        with_terms.language = Some("en".to_string());
        with_terms.vocabulary = vec!["Railway".to_string()];
        assert!(polish_text(&with_terms, None).text.contains("Railway"));
    }

    #[test]
    fn the_text_around_the_cursor_fits_the_edges() {
        let mut middle = request("um and then we ship it");
        middle.language = Some("en".to_string());
        middle.surrounding_text = Some("We test it on Monday".to_string());
        middle.after_text = Some(", unless it rains.".to_string());
        assert_eq!(polish_text(&middle, None).text, "and then we ship it");
        middle.surrounding_text = Some("We test it on Monday.".to_string());
        assert_eq!(polish_text(&middle, None).text, "And then we ship it");

        // A model's period comes off inside a sentence and stays before a new one.
        let raw = "and then we ship it";
        let model = "And then we ship it.";
        let fit = |before, after| fit_to_cursor(raw, model, before, after);
        assert_eq!(
            fit(Some("We test it on Monday"), Some(", unless it rains.")),
            "and then we ship it"
        );
        assert_eq!(
            fit(Some("We test it on Monday."), Some(" Then we rest.")),
            "And then we ship it."
        );
        assert_eq!(fit(None, Some(" and rest")), "And then we ship it");
        assert_eq!(fit(Some("  "), Some("")), "And then we ship it.");
        // A period that was spoken stays.
        assert_eq!(
            fit_to_cursor("we ship it.", "We ship it.", None, Some(", then")),
            "We ship it."
        );
    }

    #[test]
    fn a_model_that_is_not_installed_leaves_the_tidied_text() {
        let dir = tempfile::tempdir().unwrap();
        let polish = HostPolish::for_tests(dir.path().to_path_buf(), "qwen3.5-0.8b");
        let mut english = request("um hello there");
        english.language = Some("en".to_string());
        let answer = polish_text(&english, Some(&polish));
        assert_eq!(answer.text, "Hello there");
        assert!(!answer.polished);
        assert_eq!(answer.steps, vec!["tidy"]);
    }

    #[test]
    fn validation_names_the_field_and_uses_the_local_limit() {
        let at_limit = request(&"a".repeat(MAX_POLISH_CHARS));
        assert!(at_limit.validate().is_ok());
        let over = request(&"é".repeat(MAX_POLISH_CHARS + 1));
        let (status, message) = over.validate().unwrap_err();
        assert_eq!(status, StatusCode(413));
        assert_eq!(message, "text is longer than 8000 characters");

        let mut context = request("hi");
        context.after_text = Some("a".repeat(MAX_POLISH_CHARS + 1));
        assert_eq!(
            context.validate().unwrap_err().1,
            "afterText is longer than 8000 characters"
        );
        context.after_text = None;
        context.surrounding_text = Some("a".repeat(MAX_POLISH_CHARS + 1));
        assert_eq!(context.validate().unwrap_err().0, StatusCode(413));

        let mut terms = request("hi");
        terms.vocabulary = vec!["Term".to_string(); MAX_VOCABULARY_TERMS + 1];
        assert_eq!(terms.validate().unwrap_err().0, StatusCode(413));

        let mut format = request("hi");
        format.format = Some("letter".to_string());
        assert_eq!(format.validate().unwrap_err().0, StatusCode(400));
        format.format = Some("email".to_string());
        assert!(format.validate().is_ok());
    }

    #[test]
    fn the_route_needs_the_token_like_the_other_routes() {
        let (_dir, addr) = token_host();
        let body = r#"{"text":"um hello"}"#;
        let (status, answer) = post(addr, None, body);
        assert_eq!(status, 401, "{answer}");
        assert_eq!(answer, r#"{"error":"unauthorized"}"#);
        let (status, _) = post(addr, Some("wrong"), body);
        assert_eq!(status, 401);
        // The query token is for GET only.
        let (status, _) = exchange(
            addr,
            &format!(
                "POST /v1/polish?token=secret HTTP/1.1\r\nHost: test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert_eq!(status, 401);
    }

    #[test]
    fn the_route_answers_the_tidied_text_and_rejects_bad_bodies() {
        let (_dir, addr) = token_host();
        let (status, answer) = post(
            addr,
            Some("secret"),
            r#"{"text":"um so i think we should uh go with the second option","language":"en","vocabulary":[],"appContext":{"bundleId":"com.example.notes","appName":"Notes","category":"docs","tone":"default"},"surroundingText":"","afterText":"","format":"plain","someNewField":1}"#,
        );
        assert_eq!(status, 200, "{answer}");
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            answer,
            serde_json::json!({
                "text": "So i think we should go with the second option",
                "polished": false,
                "steps": ["tidy"],
            })
        );

        for (body, expected) in [
            ("{}", 400),
            (r#"{"text":42}"#, 400),
            (r#"{"text":"hi","vocabulary":"Railway"}"#, 400),
            (r#"{"text":"hi","format":"letter"}"#, 400),
            ("not json", 400),
        ] {
            let (status, answer) = post(addr, Some("secret"), body);
            assert_eq!(status, expected, "{body}: {answer}");
            assert!(answer.starts_with(r#"{"error":"#), "{answer}");
        }
        // The error never quotes the user's text back.
        let (_, answer) = post(addr, Some("secret"), r#"{"text":["private words"]}"#);
        assert!(!answer.contains("private words"), "{answer}");

        let long = format!(r#"{{"text":"{}"}}"#, "a".repeat(MAX_POLISH_CHARS + 1));
        let (status, answer) = post(addr, Some("secret"), &long);
        assert_eq!(status, 413, "{answer}");
        let huge = format!(
            r#"{{"text":"hi","afterText":"{}"}}"#,
            "a".repeat(MAX_POLISH_BODY_BYTES as usize)
        );
        let (status, _) = post(addr, Some("secret"), &huge);
        assert_eq!(status, 413);
    }

    #[test]
    fn hello_advertises_polish() {
        let (_dir, addr) = token_host();
        let (status, answer) = exchange(
            addr,
            "GET /v1/hello HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(status, 200);
        let hello: serde_json::Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(hello["features"], serde_json::json!(["polish"]));
        assert_eq!(hello["protocol"], 1);
    }
}
