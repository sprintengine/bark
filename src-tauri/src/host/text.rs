//! The text steps of a transcription (PROTOCOL.md, "What the host does"):
//! bark-core's pipeline over what the speech model heard, the polish model,
//! and the fit to the text around the cursor. A stream also has its live
//! text and the polish passes that run while the person is still speaking,
//! so that at release only the last stretch waits for the model.

use super::live::LiveHandle;
use super::*;
use crate::host_protocol::{
    LivePartial, Timings, TranscriptionAnswer, TranscriptionOptions, CATEGORIES, STEP_CLEANUP,
    STEP_EDGES, STEP_POLISH, STEP_TRANSCRIBE,
};
use crate::polish::PolishDecision;
use crate::polish_stream::{PolishStream, TailJob};
use crate::preview::LatestPreview;
use crate::transcription::{TranscriptPreview, TranscriptionPreviewSender};
use bark_core::app_categories::AppCategory;
use bark_core::pipeline::{Dictation, Processed};
use bark_core::style::Style;
use bark_core::tagger::WordTagger;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;

/// The one session id that a stream's `PolishStream` is bound to.
const SESSION: u64 = 1;
/// How long the polish loop waits for a preview before it checks whether
/// the stream has ended. Release wakes it at once, so this only bounds a
/// loop whose stream went quiet.
const PREVIEW_WAIT: Duration = Duration::from_millis(500);

/// The vocabulary packs that the request turned on and that the host knows.
fn known_packs(options: &TranscriptionOptions) -> Vec<String> {
    let bundled = crate::vocabulary_packs::bundled_packs();
    options
        .vocabulary_packs()
        .iter()
        .filter(|id| bundled.iter().any(|pack| &pack.id == *id))
        .cloned()
        .collect()
}

/// The settings that the speech model runs with: the request's language,
/// the words it is primed with (the hints, then the person's dictionary),
/// and the vocabulary packs, whose terms prime Whisper.
pub(super) fn speech_settings(options: &TranscriptionOptions) -> Settings {
    let mut hints: Vec<String> = Vec::new();
    for term in options
        .vocabulary_hints()
        .iter()
        .chain(options.vocabulary())
        .map(|term| term.trim())
        .filter(|term| !term.is_empty())
    {
        if !hints.iter().any(|known| known.eq_ignore_ascii_case(term)) {
            hints.push(term.to_string());
        }
    }
    Settings {
        language: options.language().to_string(),
        vocabulary_hints: hints,
        enabled_packs: known_packs(options),
        ..Settings::default()
    }
}

/// What bark-core's pipeline runs `text` with: the style and the switches
/// that it allows, the dictionary, the kept terms (the hints and the pack
/// terms that the text writes), the corrections and snippets for the model
/// that ran, the destination's layout, and the cleanup tagger when the host
/// has one.
pub(super) fn dictation(
    options: &TranscriptionOptions,
    speech_model: &str,
    text: &str,
    tagger: Option<Arc<dyn WordTagger>>,
) -> Dictation {
    let style = options.style();
    let switches = options.cleanup();
    let kept = Settings {
        vocabulary_hints: options.vocabulary_hints().to_vec(),
        enabled_packs: known_packs(options),
        ..Settings::default()
    };
    Dictation {
        language: options.language().to_string(),
        style,
        cleanup: style.cleanup_options().restricted_by(switches.settings()),
        vocabulary: options.vocabulary().to_vec(),
        kept_terms: crate::vocabulary_packs::capitalised_terms(text, &kept),
        corrections: options.corrections(),
        snippets: options.snippets(),
        speech_model: speech_model.to_string(),
        allows_multiline: options.multiline(),
        allows_rich_text: options.rich_text(),
        layout: true,
        spoken_cues: switches.spoken_commands,
        tagger,
    }
}

pub(super) fn clean(
    options: &TranscriptionOptions,
    speech_model: &str,
    text: &str,
    tagger: Option<Arc<dyn WordTagger>>,
) -> Processed {
    bark_core::pipeline::process(text, &dictation(options, speech_model, text, tagger))
}

/// Whether the request's text goes through the polish model: it asked for
/// it, the host has a model, the style is not verbatim and the text is not
/// for a terminal.
pub(super) fn polish_wanted(options: &TranscriptionOptions, polish: &HostPolish) -> bool {
    options.polish()
        && options.style() != Style::Verbatim
        && options.category() != AppCategory::Terminal
        && polish.available()
}

/// The settings of one polish pass for the request as it stands: its
/// language, the person's dictionary (which the model is told about and
/// which the guards check), the packs, and the tone on every row, because
/// the request chose it for this destination.
pub(super) fn polish_settings(options: &TranscriptionOptions, polish: &HostPolish) -> Settings {
    let tone = options.tone().id().to_string();
    Settings {
        language: options.language().to_string(),
        vocabulary_hints: options.vocabulary().to_vec(),
        enabled_packs: known_packs(options),
        polish_tones: CATEGORIES
            .iter()
            .map(|category| (category.id().to_string(), tone.clone()))
            .collect(),
        ..polish.pass_settings()
    }
}

/// Logs why a pass's answer was not used, without the text.
fn log_decision(decision: &PolishDecision) {
    match decision {
        PolishDecision::Skipped(reason) => eprintln!("Polish pass skipped: {reason}"),
        PolishDecision::Rejected(reason) | PolishDecision::Failed(reason) => {
            eprintln!("Polish pass not used: {reason}")
        }
        PolishDecision::Polished(_) | PolishDecision::Unchanged | PolishDecision::Disabled => {}
    }
}

/// Whether the model's answer was used, changed or not.
fn answered(decision: &PolishDecision) -> bool {
    matches!(
        decision,
        PolishDecision::Polished(_) | PolishDecision::Unchanged
    )
}

/// Whether the polish model ran for a pass, whatever became of its answer.
/// A pass that was skipped or disabled never reached the model.
fn model_ran(decision: &PolishDecision) -> bool {
    !matches!(
        decision,
        PolishDecision::Disabled | PolishDecision::Skipped(_)
    )
}

/// Whether a pass failed or ran out of time, which the answer reports as
/// `polishFailed`. A pass that a guard rejected, that was skipped because
/// the model was busy or not installed yet, or that the host stopped itself,
/// is not a failure.
fn failed(decision: &PolishDecision) -> bool {
    matches!(decision, PolishDecision::Failed(reason) if reason != "Cancelled")
}

/// What a pass contributes to a stream: the model's answer with its edges
/// repaired against `lead_in` (a stretch may continue a sentence, and before
/// release it may stop in the middle of one), or the raw stretch when the
/// answer was not used, so that the text always covers every word.
fn pass_text(decision: &PolishDecision, job: &TailJob, lead_in: &str, is_final: bool) -> String {
    match decision {
        PolishDecision::Polished(outcome) => {
            bark_core::cursor::repair_fragment_edges(&job.raw, &outcome.text, lead_in, is_final)
        }
        _ => job.raw.clone(),
    }
}

/// One pass over a whole transcript, for a complete recording or a stream
/// whose text was rebuilt at release. The model's text, or `None`, whether
/// the model ran, and whether the pass failed.
fn polish_whole(
    raw: &str,
    options: &TranscriptionOptions,
    polish: &HostPolish,
) -> (Option<String>, bool, bool) {
    let settings = polish_settings(options, polish);
    let target = options.polish_target();
    let decision = polish.run_pass(raw, &settings, Some(&target), &AtomicBool::new(false));
    log_decision(&decision);
    let ran = model_ran(&decision);
    let failed = failed(&decision);
    let text = match decision {
        PolishDecision::Polished(outcome) => Some(outcome.text),
        PolishDecision::Unchanged => Some(raw.trim().to_string()),
        _ => None,
    };
    (text, ran, failed)
}

/// Builds the answer from what the speech model heard. `stream` is the
/// stream's text state, whose polish passes already covered all but the
/// last stretch. `upload_end` is when the upload ended, where `totalMs`
/// starts. `tagger` is the host's cleanup tagger, if it has one.
#[allow(clippy::too_many_arguments)]
pub(super) fn answer(
    outcome: TranscriptionOutcome,
    options: &TranscriptionOptions,
    polish: &HostPolish,
    tagger: Option<Arc<dyn WordTagger>>,
    stream: Option<&StreamText>,
    duration_seconds: f32,
    super_request: super_mode::SuperModeRequest,
    upload_end: Instant,
) -> TranscriptionAnswer {
    let (super_mode, secondary_model) =
        super_mode::response_fields(super_request, outcome.super_mode.as_ref());
    let raw = outcome.text.trim().to_string();
    let mut answer = TranscriptionAnswer {
        raw_text: raw.clone(),
        steps: vec![STEP_TRANSCRIBE.to_string()],
        duration_seconds,
        backend: outcome.backend.clone(),
        model: outcome.model.clone(),
        server_version: Some(SERVER_VERSION.to_string()),
        super_mode,
        secondary_model,
        ..TranscriptionAnswer::default()
    };
    if raw.is_empty() {
        if let Some(stream) = stream {
            stream.cleaned("");
        }
        answer.timings = Timings {
            queue_ms: outcome.queue_ms,
            transcribe_ms: outcome.transcribe_ms,
            total_ms: upload_end.elapsed().as_millis() as u64,
            ..Timings::default()
        };
        return answer;
    }

    let cleanup_started = Instant::now();
    let cleaned = clean(options, &outcome.model, &raw, tagger.clone());
    let mut cleanup_ms = cleanup_started.elapsed().as_millis() as u64;
    answer.steps.push(STEP_CLEANUP.to_string());
    let fits_edges = options.text_before().is_some() || options.text_after().is_some();
    let fit = |text: String| {
        if fits_edges {
            bark_core::cursor::fit_to_cursor(&raw, &text, options.text_before(), options.text_after())
        } else {
            text
        }
    };
    // What `text` is when the polish model's answer is not used, for a
    // client that lets the person skip the polish.
    if let Some(stream) = stream {
        stream.cleaned(&fit(cleaned.plain_text.clone()));
    }

    let polish_started = Instant::now();
    let wanted = polish_wanted(options, polish);
    // polishMs is the wait for the model after the upload ended, so it is 0
    // when every stretch was polished during the stream, or when no pass
    // reached the model.
    let (polished_raw, ran, polish_failed) = match stream {
        Some(stream) => match stream.finish(&raw) {
            (StreamPolish::NotWanted, ran, _) => (None, ran, false),
            (StreamPolish::Polished(text), ran, failed) => (Some(text), ran, failed),
            (StreamPolish::Unpolished, ran, failed) => (None, ran, failed),
            (StreamPolish::Rebuilt, ran, _) if wanted => {
                let (text, whole, failed) = polish_whole(&raw, options, polish);
                (text, ran || whole, failed)
            }
            (StreamPolish::Rebuilt, ran, failed) => (None, ran, failed),
        },
        None if wanted => polish_whole(&raw, options, polish),
        None => (None, false, false),
    };
    answer.polish_failed = polish_failed;
    let polish_ms = if ran {
        polish_started.elapsed().as_millis() as u64
    } else {
        0
    };
    let polished = polished_raw.map(|text| {
        let started = Instant::now();
        let processed = clean(options, &outcome.model, &text, tagger.clone());
        cleanup_ms += started.elapsed().as_millis() as u64;
        processed
    });

    answer.cleaned_text = cleaned.plain_text.clone();
    answer.edits = cleaned.edits;
    let (text, html) = match polished {
        Some(processed) => {
            answer.steps.push(STEP_POLISH.to_string());
            answer.polished_text = Some(processed.plain_text.clone());
            (processed.plain_text, processed.html)
        }
        None => (cleaned.plain_text, cleaned.html),
    };
    answer.html = html.filter(|_| options.rich_text());
    if fits_edges {
        answer.steps.push(STEP_EDGES.to_string());
    }
    answer.text = fit(text);
    answer.timings = Timings {
        queue_ms: outcome.queue_ms,
        transcribe_ms: outcome.transcribe_ms,
        cleanup_ms,
        polish_ms,
        total_ms: upload_end.elapsed().as_millis() as u64,
    };
    answer
}

/// How a stream's polish ended at release.
pub(super) enum StreamPolish {
    /// The request does not want the polish model, or the host has none.
    NotWanted,
    /// The stream's text, every stretch polished or left raw where a pass's
    /// answer was not used.
    Polished(String),
    /// No pass's answer was used.
    Unpolished,
    /// The final transcript does not extend what the passes covered (it was
    /// transcribed again), so the whole text needs one pass.
    Rebuilt,
}

/// The text of one stream while the person speaks: its options as the
/// request frames leave them, its live text, and its polish passes.
pub(super) struct StreamText {
    options: Arc<Mutex<TranscriptionOptions>>,
    polish: Arc<HostPolish>,
    live: Option<Arc<LiveHandle>>,
    state: Mutex<StreamState>,
    pending: LatestPreview,
    /// Stops the pass in flight at release, so that the last stretch gets
    /// the model straight away.
    cancel: AtomicBool,
    ended: AtomicBool,
    polisher: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct StreamState {
    stream: PolishStream,
    /// The newest text from the speech model.
    preview: Option<TranscriptPreview>,
    /// The last partial sent, and its revision.
    sent: Option<(String, String)>,
    revision: u64,
    /// A pass's answer was used.
    answered: bool,
}

impl StreamText {
    /// Starts the polish loop. It polishes only while the options ask for
    /// it, so a request frame that turns polish on mid-stream takes effect
    /// at the next pass.
    pub(super) fn start(
        options: Arc<Mutex<TranscriptionOptions>>,
        polish: Arc<HostPolish>,
        live: Option<Arc<LiveHandle>>,
    ) -> Arc<Self> {
        let mut state = StreamState::default();
        state.stream.begin(SESSION);
        let text = Arc::new(Self {
            options,
            polish,
            live,
            state: Mutex::new(state),
            pending: LatestPreview::default(),
            cancel: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            polisher: Mutex::new(None),
        });
        let looping = Arc::clone(&text);
        match thread::Builder::new()
            .name("transcription-host-stream-polish".to_string())
            .spawn(move || looping.polish_loop())
        {
            Ok(handle) => *lock_unpoisoned(&text.polisher) = Some(handle),
            Err(err) => eprintln!("Could not start a stream's polish passes: {err}"),
        }
        text
    }

    /// The sender that the speech model's session sends its text to. A
    /// thread hands each preview on until the session ends.
    pub(super) fn preview_sender(self: &Arc<Self>) -> TranscriptionPreviewSender {
        let (tx, rx) = mpsc::channel::<TranscriptPreview>();
        let text = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("transcription-host-stream-previews".to_string())
            .spawn(move || {
                for preview in rx {
                    text.on_preview(preview);
                }
            });
        if let Err(err) = spawned {
            eprintln!("Could not follow a stream's text: {err}");
        }
        tx
    }

    pub(super) fn options(&self) -> TranscriptionOptions {
        lock_unpoisoned(&self.options).clone()
    }

    fn on_preview(&self, preview: TranscriptPreview) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut state = lock_unpoisoned(&self.state);
            state.stream.observe(SESSION, preview.sealed_len);
            state.preview = Some(preview.clone());
            self.publish(&mut state);
        }
        self.pending.submit(preview);
    }

    /// Sends a partial when the text changed: the sealed prefix in its
    /// polished form, then the rest of the text that the speech model will
    /// not decode again, as `committed`, and what is still open as
    /// `tentative`.
    fn publish(&self, state: &mut StreamState) {
        let Some(live) = &self.live else {
            return;
        };
        let Some(preview) = &state.preview else {
            return;
        };
        let (committed, tentative) = split_partial(&state.stream, preview);
        if state.sent.as_ref() == Some(&(committed.clone(), tentative.clone())) {
            return;
        }
        state.revision += 1;
        live.partial(&LivePartial {
            revision: state.revision,
            committed: committed.clone(),
            tentative: tentative.clone(),
        });
        state.sent = Some((committed, tentative));
    }

    /// At most one pass runs at a time, on the newest preview; previews that
    /// arrive meanwhile replace each other. A pass never holds up the speech
    /// model, which runs on its worker.
    fn polish_loop(self: Arc<Self>) {
        while !self.ended.load(Ordering::SeqCst) {
            let Some((revision, preview)) = self.pending.wait_take(PREVIEW_WAIT) else {
                continue;
            };
            // A stretch was sealed: polish the tail of the same preview next.
            loop {
                if self.ended.load(Ordering::SeqCst) {
                    return;
                }
                let options = self.options();
                if !polish_wanted(&options, &self.polish) {
                    break;
                }
                let job = lock_unpoisoned(&self.state).stream.next_job(
                    SESSION,
                    &preview.text,
                    preview.sealed_len,
                );
                let Some(job) = job else {
                    break;
                };
                let settings = polish_settings(&options, &self.polish);
                let target = options.polish_target();
                let decision =
                    self.polish
                        .run_pass(&job.raw, &settings, Some(&target), &self.cancel);
                // A pass stopped by release contributes nothing.
                if self.cancel.load(Ordering::SeqCst) {
                    return;
                }
                if matches!(decision, PolishDecision::Disabled) {
                    break;
                }
                log_decision(&decision);
                let text = pass_text(&decision, &job, &job.context, false);
                {
                    let mut state = lock_unpoisoned(&self.state);
                    let outcome = match &decision {
                        PolishDecision::Polished(outcome) => Some(outcome),
                        _ => None,
                    };
                    if state.stream.apply_pass(SESSION, &job, &text, outcome) {
                        state.answered |= answered(&decision);
                        self.publish(&mut state);
                    }
                }
                if !job.seal || !self.pending.is_current(revision) {
                    break;
                }
            }
        }
    }

    /// Ends the polish loop, stopping a pass in flight.
    pub(super) fn stop(&self) {
        self.ended.store(true, Ordering::SeqCst);
        self.cancel.store(true, Ordering::SeqCst);
        // Wakes a loop that is waiting for a preview.
        self.pending.submit(TranscriptPreview {
            text: String::new(),
            sealed_len: 0,
        });
        let handle = lock_unpoisoned(&self.polisher).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Ends the polish loop and sends the `cleaned` event, after which no
    /// partial is sent.
    pub(super) fn cleaned(&self, text: &str) {
        self.stop();
        if let Some(live) = &self.live {
            live.cleaned(text);
        }
    }

    /// Polishes what the passes during the stream did not reach, at most the
    /// last stretch, once `raw` is the speech model's final text. A pass that
    /// the stream already made for exactly this stretch is reused. The flags
    /// say whether the model ran for the last stretch, and whether that pass
    /// failed.
    pub(super) fn finish(&self, raw: &str) -> (StreamPolish, bool, bool) {
        self.stop();
        let options = self.options();
        if !polish_wanted(&options, &self.polish) {
            return (StreamPolish::NotWanted, false, false);
        }
        let mut state = lock_unpoisoned(&self.state);
        let Some(job) = state.stream.finish_job(SESSION, raw) else {
            return (StreamPolish::Rebuilt, false, false);
        };
        let decision = match &job.reuse {
            _ if job.raw.is_empty() => PolishDecision::Disabled,
            Some(outcome) => PolishDecision::Polished(crate::polish::PolishOutcome {
                duration_ms: 0,
                ..outcome.clone()
            }),
            None => {
                let settings = polish_settings(&options, &self.polish);
                let target = options.polish_target();
                self.polish
                    .run_pass(&job.raw, &settings, Some(&target), &AtomicBool::new(false))
            }
        };
        log_decision(&decision);
        let ran = job.reuse.is_none() && model_ran(&decision);
        let failed = failed(&decision);
        // With nothing sealed, the text before the cursor stands in for the
        // lead-in, as on the desktop.
        let lead_in = if job.context.is_empty() {
            options.text_before().unwrap_or_default()
        } else {
            job.context.as_str()
        };
        let text = pass_text(&decision, &job, lead_in, true);
        state.answered |= answered(&decision);
        if !state.stream.apply(SESSION, &job, &text) {
            return (StreamPolish::Rebuilt, ran, failed);
        }
        let polish = if state.answered || state.stream.changed() {
            StreamPolish::Polished(state.stream.composed())
        } else {
            StreamPolish::Unpolished
        };
        (polish, ran, failed)
    }
}

impl Drop for StreamText {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// `committed` and `tentative` for a preview: the polished sealed prefix and
/// the raw text that is frozen behind it, then the open rest.
fn split_partial(stream: &PolishStream, preview: &TranscriptPreview) -> (String, String) {
    let raw = preview.text.as_str();
    let mut frozen = preview.sealed_len.min(raw.len());
    while frozen > 0 && !raw.is_char_boundary(frozen) {
        frozen -= 1;
    }
    let (sealed, sealed_len) = if stream.extends_sealed(raw) {
        (stream.sealed(), stream.sealed_raw_len())
    } else {
        ("", 0)
    };
    let committed_raw = raw.get(sealed_len..frozen.max(sealed_len)).unwrap_or("");
    let committed = join(sealed, committed_raw);
    let tentative = raw
        .get(frozen.max(sealed_len)..)
        .unwrap_or("")
        .trim()
        .to_string();
    (committed, tentative)
}

fn join(first: &str, second: &str) -> String {
    let (first, second) = (first.trim(), second.trim());
    match (first.is_empty(), second.is_empty()) {
        (true, _) => second.to_string(),
        (_, true) => first.to_string(),
        _ => format!("{first} {second}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_protocol::TranscriptionOptions;
    use bark_core::transcript_cleanup::EditKind;

    fn options(json: &str) -> TranscriptionOptions {
        TranscriptionOptions::parse(json.as_bytes()).unwrap()
    }

    fn heard(text: &str) -> TranscriptionOutcome {
        TranscriptionOutcome {
            text: text.to_string(),
            backend: "parakeet".to_string(),
            model: "parakeet-tdt-0.6b-v3".to_string(),
            super_mode: None,
            queue_ms: 3,
            transcribe_ms: 120,
        }
    }

    fn no_model() -> Arc<HostPolish> {
        HostPolish::for_tests(std::env::temp_dir().join("bark-host-text-no-model"), None)
    }

    fn answer_for(text: &str, json: &str) -> TranscriptionAnswer {
        answer(
            heard(text),
            &options(json),
            &no_model(),
            None,
            None,
            2.5,
            super_mode::SuperModeRequest::NotRequested,
            Instant::now(),
        )
    }

    #[test]
    fn clean_is_the_default_and_verbatim_keeps_what_was_heard() {
        // Parakeet punctuates what it hears, so the raw text has its own
        // capitals and periods.
        let raw = "Um, so I think we should, uh, go with the second option.";
        let clean = answer_for(raw, r#"{"language":"en"}"#);
        assert_eq!(
            clean.text,
            "So I think we should go with the second option."
        );
        assert_eq!(clean.cleaned_text, clean.text);
        assert_eq!(clean.raw_text, raw);
        assert_eq!(clean.polished_text, None);
        assert_eq!(clean.steps, ["transcribe", "cleanup"]);
        assert!(
            clean.edits.iter().any(|edit| edit.kind == EditKind::Filler
                && edit.removed.to_lowercase().starts_with("um")),
            "{:?}",
            clean.edits
        );
        assert_eq!(clean.timings.queue_ms, 3);
        assert_eq!(clean.timings.transcribe_ms, 120);
        assert_eq!(clean.timings.polish_ms, 0);
        assert_eq!(clean.duration_seconds, 2.5);
        assert_eq!(clean.server_version.as_deref(), Some(SERVER_VERSION));

        let verbatim = answer_for(raw, r#"{"language":"en","style":"verbatim"}"#);
        assert_eq!(verbatim.text, raw);
        assert!(verbatim.edits.is_empty());

        // The person's switch turns a step of the style off.
        let fillers_kept = answer_for(
            "Um, so we ship it.",
            r#"{"language":"en","cleanup":{"fillers":false}}"#,
        );
        assert!(
            fillers_kept.text.to_lowercase().starts_with("um"),
            "{}",
            fillers_kept.text
        );
    }

    #[test]
    fn corrections_snippets_and_the_dictionary_apply() {
        let answer = answer_for(
            "Send it to my email and deploy on cube cuddle.",
            r#"{"language":"en",
            "corrections":[{"from":"cube cuddle","to":"Kubernetes"}],
            "snippets":[{"trigger":"my email","expansion":"dev@example.com"}]}"#,
        );
        assert_eq!(
            answer.text,
            "Send it to dev@example.com and deploy on Kubernetes."
        );
        assert!(answer
            .edits
            .iter()
            .any(|edit| edit.kind == EditKind::Vocabulary));

        // A correction scoped to another speech model does not apply.
        let scoped = answer_for(
            "Deploy on cube cuddle.",
            r#"{"language":"en","corrections":[{"from":"cube cuddle","to":"Kubernetes","models":["base"]}]}"#,
        );
        assert!(scoped.text.contains("cube cuddle"), "{}", scoped.text);
        // A disabled snippet does not expand.
        let disabled = answer_for(
            "Send it to my email.",
            r#"{"language":"en","snippets":[{"trigger":"my email","expansion":"dev@example.com","enabled":false}]}"#,
        );
        assert!(!disabled.text.contains("dev@example.com"));
        // Hints keep their capitals.
        let hints = answer_for(
            "We moved the deploy to Railway today.",
            r#"{"language":"en","vocabularyHints":["Railway"]}"#,
        );
        assert!(hints.text.contains("Railway"), "{}", hints.text);
    }

    #[test]
    fn the_edges_fit_the_text_around_the_cursor() {
        let answer = answer_for(
            "And then we ship it.",
            r#"{"language":"en","textBefore":"We test it on Monday","textAfter":", unless it rains."}"#,
        );
        // The period was spoken, so it stays before the text that carries on.
        assert_eq!(answer.text, "and then we ship it.");
        assert_eq!(answer.cleaned_text, "And then we ship it.");
        assert_eq!(answer.steps, ["transcribe", "cleanup", "edges"]);
        // Only the edges step is added, even when the text needs no change.
        let unchanged = answer_for("We ship it.", r#"{"language":"en","textBefore":""}"#);
        assert_eq!(unchanged.steps, ["transcribe", "cleanup", "edges"]);
        assert_eq!(unchanged.text, "We ship it.");
    }

    #[test]
    fn nothing_heard_has_only_the_transcribe_step() {
        let answer = answer_for("   ", r#"{"textBefore":"Hi"}"#);
        assert_eq!(answer.steps, ["transcribe"]);
        assert_eq!(answer.text, "");
        assert_eq!(answer.cleaned_text, "");
        assert_eq!(answer.polished_text, None);
    }

    #[test]
    fn rich_text_gets_the_layouts_html_only_when_asked_for() {
        let raw = "hi sam new paragraph thanks for the notes new paragraph best wishes dev";
        let plain = answer_for(raw, r#"{"language":"en","style":"email"}"#);
        assert_eq!(plain.html, None);
        let rich = answer_for(raw, r#"{"language":"en","style":"email","richText":true}"#);
        assert!(rich.html.is_some(), "{rich:?}");
    }

    #[test]
    fn polish_is_wanted_only_when_asked_for_and_never_for_verbatim_or_a_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let polish = HostPolish::for_tests(dir.path().to_path_buf(), Some("qwen3.5-0.8b"));
        assert!(polish_wanted(&options(r#"{"polish":true}"#), &polish));
        assert!(!polish_wanted(&options(r#"{}"#), &polish));
        assert!(!polish_wanted(
            &options(r#"{"polish":true,"style":"verbatim"}"#),
            &polish
        ));
        assert!(!polish_wanted(
            &options(r#"{"polish":true,"app":{"bundleId":"com.apple.Terminal"}}"#),
            &polish
        ));
        assert!(!polish_wanted(
            &options(r#"{"polish":true,"app":{"category":"terminal"}}"#),
            &polish
        ));
        assert!(!polish_wanted(&options(r#"{"polish":true}"#), &no_model()));

        // The tone applies on every row, and the dictionary goes to the guards.
        let settings = polish_settings(
            &options(
                r#"{"polish":true,"tone":"formal","vocabulary":["Kubernetes"],"language":"en"}"#,
            ),
            &polish,
        );
        assert_eq!(settings.polish_tones["email"], "formal");
        assert_eq!(settings.polish_tones["other"], "formal");
        assert_eq!(settings.vocabulary_hints, ["Kubernetes"]);
        assert_eq!(settings.polish_model, "qwen3.5-0.8b");

        // A model that is not installed leaves the cleaned text, never an error.
        let answer = answer(
            heard("Um, hello there."),
            &options(r#"{"language":"en","polish":true}"#),
            &polish,
            None,
            None,
            1.0,
            super_mode::SuperModeRequest::NotRequested,
            Instant::now(),
        );
        assert_eq!(answer.text, "Hello there.");
        assert_eq!(answer.polished_text, None);
        assert_eq!(answer.steps, ["transcribe", "cleanup"]);
        // A model that is still being installed has not failed.
        assert!(!answer.polish_failed);
    }

    #[test]
    fn only_a_pass_that_failed_or_ran_out_of_time_counts_as_a_failure() {
        assert!(failed(&PolishDecision::Failed(
            "Local polish failed: operation timed out".to_string()
        )));
        assert!(failed(&PolishDecision::Failed(
            "The local polish model file was not found".to_string()
        )));
        // A pass that the host stopped itself is not the model failing.
        assert!(!failed(&PolishDecision::Failed("Cancelled".to_string())));
        assert!(!failed(&PolishDecision::Rejected(
            "the reply dropped a word".to_string()
        )));
        assert!(!failed(&PolishDecision::Skipped("the polish model is busy")));
        assert!(!failed(&PolishDecision::Disabled));
        assert!(!failed(&PolishDecision::Unchanged));
    }

    #[test]
    fn a_failed_polish_pass_is_reported_and_leaves_the_cleaned_text() {
        let dir = tempfile::tempdir().unwrap();
        let polish = HostPolish::for_tests(dir.path().to_path_buf(), None);
        // A model file that cannot be found makes every pass fail.
        polish.set_overrides(super::super::polish::PolishOverrides {
            local_model_path: dir.path().join("gone.gguf").display().to_string(),
            ..Default::default()
        });
        let run = |json: &str| {
            answer(
                heard("Um, hello there."),
                &options(json),
                &polish,
                None,
                None,
                1.0,
                super_mode::SuperModeRequest::NotRequested,
                Instant::now(),
            )
        };
        let asked = run(r#"{"language":"en","polish":true}"#);
        assert!(asked.polish_failed);
        assert_eq!(asked.text, "Hello there.");
        assert_eq!(asked.polished_text, None);
        // Without polish asked for, or for verbatim text, nothing failed.
        assert!(!run(r#"{"language":"en"}"#).polish_failed);
        assert!(!run(r#"{"language":"en","polish":true,"style":"verbatim"}"#).polish_failed);
        // Nor without a polish model.
        let answer = answer(
            heard("Um, hello there."),
            &options(r#"{"language":"en","polish":true}"#),
            &no_model(),
            None,
            None,
            1.0,
            super_mode::SuperModeRequest::NotRequested,
            Instant::now(),
        );
        assert!(!answer.polish_failed);
    }

    #[test]
    fn a_stream_sends_its_cleaned_text_with_the_edges_fitted_before_the_answer() {
        let registry = Arc::new(super::super::live::LiveRegistry::default());
        let id = "8f3c0e9a1b2d4c5e";
        let mut watching = registry.subscribe(id).unwrap();
        let live = registry.claim(id).unwrap();
        let shared = Arc::new(Mutex::new(options(
            r#"{"language":"en","textBefore":"We test it on Monday","polish":true}"#,
        )));
        let stream = StreamText::start(shared, no_model(), Some(Arc::clone(&live)));
        let answer = answer(
            heard("And then we ship it."),
            &stream.options(),
            &no_model(),
            None,
            Some(&stream),
            1.0,
            super_mode::SuperModeRequest::NotRequested,
            Instant::now(),
        );
        live.finish(&answer);
        struct Frames(Vec<String>);
        impl super::super::events::FrameWriter for Frames {
            fn write_frame(&mut self, frame: &[u8]) -> std::io::Result<()> {
                self.0.push(String::from_utf8_lossy(frame).into_owned());
                Ok(())
            }
        }
        let mut frames = Frames(Vec::new());
        watching
            .pump(&mut frames, Duration::from_secs(5))
            .unwrap();
        assert_eq!(frames.0.len(), 2, "{:?}", frames.0);
        assert_eq!(
            frames.0[0],
            "event: cleaned\ndata: {\"text\":\"and then we ship it.\"}\n\n"
        );
        assert!(frames.0[1].starts_with("event: final\n"));
        // With no polish, the answer's text is the cleaned text.
        assert_eq!(answer.text, "and then we ship it.");
        assert!(!answer.polish_failed);
    }

    #[test]
    fn speech_settings_prime_the_model_with_hints_and_the_dictionary() {
        let settings = speech_settings(&options(
            r#"{"language":"de","vocabularyHints":["Railway"," "],"vocabulary":["railway","Kubernetes"],"vocabularyPacks":["no-such-pack"]}"#,
        ));
        assert_eq!(settings.language, "de");
        assert_eq!(settings.vocabulary_hints, ["Railway", "Kubernetes"]);
        assert!(settings.enabled_packs.is_empty());
        assert_eq!(speech_settings(&options("{}")).language, "auto");
    }

    #[test]
    fn partials_commit_the_frozen_text_and_its_polished_form() {
        let mut stream = PolishStream::default();
        stream.begin(SESSION);
        let preview = TranscriptPreview {
            text: "so we ship it. Then we rest and".to_string(),
            sealed_len: "so we ship it.".len(),
        };
        assert_eq!(
            split_partial(&stream, &preview),
            ("so we ship it.".to_string(), "Then we rest and".to_string())
        );
        // Once its stretch is polished, the committed text is the polished form.
        let job = stream
            .next_job(SESSION, &preview.text, preview.sealed_len)
            .expect("a seal pass");
        assert!(job.seal);
        assert!(stream.apply(SESSION, &job, "So we ship it."));
        assert_eq!(
            split_partial(&stream, &preview),
            ("So we ship it.".to_string(), "Then we rest and".to_string())
        );
    }

    #[test]
    fn a_stream_that_does_not_want_polish_ends_its_loop_and_says_so() {
        let shared = Arc::new(Mutex::new(options(r#"{"language":"en"}"#)));
        let text = StreamText::start(shared, no_model(), None);
        let sender = text.preview_sender();
        sender
            .send(TranscriptPreview {
                text: "hello there".to_string(),
                sealed_len: 0,
            })
            .unwrap();
        drop(sender);
        assert!(matches!(
            text.finish("hello there"),
            (StreamPolish::NotWanted, false, false)
        ));
        assert!(lock_unpoisoned(&text.polisher).is_none());
    }
}
