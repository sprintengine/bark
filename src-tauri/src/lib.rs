mod app_dirs;
mod audio;
// Consumed by the macOS-only AX integration; compiled everywhere so the pure
// logic and its tests stay platform-neutral.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod ax_context;
mod clipboard;
mod cursor_preview;
mod dictation_lifecycle;
// The edit watcher is macOS-only; its diffing stays platform-neutral and tested.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod edit_diff;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod edit_watch;
mod ensemble;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod format_classifier;
mod format_context;
mod host;
mod host_client;
mod host_protocol;
mod hugging_face;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod learned;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod insertion;
mod live_preview;
mod local_models;
mod machine;
mod model_link;
#[cfg(target_os = "macos")]
mod macos_ax;
#[cfg(target_os = "macos")]
mod macos_input;
mod models;
mod note_debug;
mod notes;
mod onboarding;
mod phonetic_index;
mod polish;
mod polish_adapters;
mod polish_stream;
mod preview;
mod settings;
mod sounds;
mod speed_test;
mod super_mode;
#[cfg(test)]
mod super_mode_eval;
mod tailnet_discovery;
mod training_capture;
mod transcript_history;
mod transcription;
mod updates;
mod usage_stats;
mod vad;
mod vocabulary_packs;

pub use host::run_transcription_host;

use audio::{AudioService, LevelSample, Recording, StreamErrorCallback};
use clipboard::ClipboardService;
use bark_core::app_categories::{self, AppCategory};
use bark_core::style::Style;
use dictation_lifecycle::{
    CancelDecision, DictationLifecycle, DictationSignals, EndReason, Expiry, Phase,
};
use host::embedded::{EmbeddedHost, EmbeddedOptions, PolishOverrides};
use host_client::{ServerTarget, StreamFinish, StreamSession};
use host_protocol::{
    AppOption, CorrectionOption, Health as RemoteHealth, LiveEvent, LivePartial, SnippetOption,
    Timings, Tone, TranscriptionAnswer, TranscriptionOptions, STEP_CLEANUP, STEP_TRANSCRIBE,
};
use models::{ModelPrepareProgress, ModelService, ModelStatus, SttModel};
use notes::{NewNote, Note, NotesService};
use serde::{Deserialize, Serialize};
use settings::{Settings, SettingsService, Snippet, TranscriptCorrection, TranscriptionLocation};
use sounds::{play_interaction_sound, InteractionSound};
use speed_test::{
    build_capture_result, SpeedTestCapture, SpeedTestRecord, SpeedTestService, SpeedTestSummary,
};
use std::sync::atomic::AtomicU64;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Position, Size, State, WindowEvent,
};
use transcript_history::{
    NewTranscriptHistoryItem, TranscriptHistoryItem, TranscriptHistoryService,
};
use usage_stats::{UsageStatsService, UsageStatsSummary};

const MIN_RECORDING_SECONDS: f32 = 0.35;
const SILENCE_RMS_THRESHOLD: f32 = 0.001;
const SILENCE_PEAK_THRESHOLD: f32 = 0.008;
static BACKEND_EVENT_ID: AtomicU64 = AtomicU64::new(1);
/// How long the finished preview stays up so the last edits can be read.
const CURSOR_PREVIEW_LINGER: Duration = Duration::from_millis(1200);

struct AppServices {
    debug_capture_enabled: AtomicBool,
    debug_trace: Mutex<Option<note_debug::Trace>>,
    operation: Mutex<()>,
    /// The cursor session whose live text may still be shown. Moving it on
    /// drops the live text of a dictation that has ended.
    preview_generation: AtomicU64,
    preview_gate: Mutex<()>,
    cursor_snapshot: Mutex<live_preview::Snapshot>,
    /// The llama.cpp runtime manager, shared with the server's polish model
    /// so that the format classifier and the server use one runtime.
    local_models: Arc<local_models::LocalModels>,
    /// The server that the app runs on this computer, once it has started.
    server: Mutex<Option<EmbeddedHost>>,
    /// Why the person's other devices can't reach the server now, while
    /// sharing with them is on.
    device_error: Mutex<Option<String>>,
    audio: Mutex<AudioService>,
    clipboard: ClipboardService,
    models: ModelService,
    /// Which dictation is current and where it is, so late work for one
    /// dictation (its finish, a cancel, the max-duration watchdog, the
    /// finishing deadline) never touches the next one.
    dictations: Mutex<DictationLifecycle>,
    model_prepare_running: Arc<AtomicBool>,
    settings: Mutex<SettingsService>,
    transcript_history: Mutex<TranscriptHistoryService>,
    notes: Mutex<NotesService>,
    usage_stats: Mutex<UsageStatsService>,
    speed_test: Mutex<SpeedTestService>,
    /// The current dictation's stream to its server.
    dictation_stream: Mutex<Option<ActiveStream>>,
    /// The current recording's format decision (`format_context`), and the
    /// learned and user-set site/app mappings it reads.
    format_session: Mutex<Option<Arc<format_context::FormatSession>>>,
    format_memory: Arc<Mutex<format_context::FormatMemory>>,
    transcript_shelf_positioned: AtomicBool,
    #[cfg(target_os = "macos")]
    fn_push_to_talk_enabled: Arc<AtomicBool>,
    #[cfg(target_os = "macos")]
    fn_push_to_talk_tap_started: AtomicBool,
}

impl AppServices {
    /// A copy of the current settings.
    fn settings_snapshot(&self) -> Result<Settings, String> {
        self.settings
            .lock()
            .map(|service| service.current())
            .map_err(|_| "Settings service lock failed".to_string())
    }

    /// Runs `f` on the dictation lifecycle. A poisoned lock is recovered: the
    /// lifecycle is plain data, and refusing it would leave a recording that
    /// nothing could stop.
    fn lifecycle<R>(&self, f: impl FnOnce(&mut DictationLifecycle) -> R) -> R {
        f(&mut self.dictations.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendStatus {
    state: &'static str,
    message: &'static str,
    /// The current dictation, so a pill that resyncs can still cancel it.
    dictation_id: Option<u64>,
}

#[tauri::command]
fn get_app_status(services: State<'_, AppServices>) -> BackendStatus {
    let dictation_id = services.lifecycle(|lifecycle| lifecycle.active().map(|(id, _)| id));
    if services
        .audio
        .lock()
        .map(|audio| audio.is_recording())
        .unwrap_or(false)
    {
        return BackendStatus {
            state: "recording",
            message: "Recording",
            dictation_id,
        };
    }

    BackendStatus {
        state: "idle",
        message: "Ready",
        dictation_id,
    }
}

#[tauri::command]
fn get_update_status(app: AppHandle) -> updates::UpdateStatus {
    updates::status(&app)
}
#[tauri::command]
async fn check_for_updates(app: AppHandle) -> Result<updates::UpdateStatus, String> {
    updates::check(&app).await
}
#[tauri::command]
async fn download_and_install_update(app: AppHandle) -> Result<updates::UpdateStatus, String> {
    updates::download_and_install(&app).await
}
#[tauri::command]
fn restart_to_update(app: AppHandle) -> Result<(), String> {
    updates::restart(&app)
}
#[tauri::command]
async fn set_update_channel(
    app: AppHandle,
    channel: updates::Channel,
) -> Result<updates::UpdateStatus, String> {
    tauri::async_runtime::spawn_blocking(move || updates::set_channel(&app, channel))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Clone, Serialize)]
struct NoteDebugStatus {
    available: bool,
    enabled: bool,
}
#[tauri::command]
fn get_note_debug_status(services: State<'_, AppServices>) -> NoteDebugStatus {
    NoteDebugStatus {
        available: note_debug::AVAILABLE,
        enabled: note_debug::AVAILABLE && services.debug_capture_enabled.load(Ordering::SeqCst),
    }
}
#[tauri::command]
fn set_note_debug_capture(
    app: AppHandle,
    enabled: bool,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    if !note_debug::AVAILABLE {
        return Err("Note metadata is development-only".into());
    }
    services
        .debug_capture_enabled
        .store(enabled, Ordering::SeqCst);
    let _ = app.emit(
        "note-debug-status",
        NoteDebugStatus {
            available: true,
            enabled,
        },
    );
    Ok(())
}
#[tauri::command]
async fn get_note_metadata(
    app: AppHandle,
    id: String,
) -> Result<Option<note_debug::NoteMetadata>, String> {
    if !note_debug::AVAILABLE {
        return Err("Note metadata is development-only".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppServices>()
            .notes
            .lock()
            .map_err(|e| e.to_string())?
            .metadata(&id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_settings(services: State<'_, AppServices>) -> Result<Settings, String> {
    services.settings_snapshot()
}

fn save_settings_inner(
    app: AppHandle,
    settings: Option<Settings>,
    shortcut_patch: Option<ShortcutPatch>,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    let _operation = services
        .operation
        .try_lock()
        .map_err(|_| "Wait for the current dictation to finish".to_string())?;
    save_settings_locked(&app, settings, shortcut_patch, &services)
}

/// The settings to persist: the caller's edit (or shortcut patch) applied to
/// the latest stored settings for everything the Settings screen does not own.
/// The dictionary (vocabulary, corrections, snippets) belongs to the
/// Dictionary screen and the edit watcher, which can write it at any moment,
/// and registered chords change only through a shortcut patch.
fn settings_to_save(
    settings: Option<Settings>,
    shortcut_patch: Option<ShortcutPatch>,
    latest: &Settings,
) -> Settings {
    let mut settings = merge_settings_shortcuts(settings, shortcut_patch, latest);
    settings.vocabulary_hints = latest.vocabulary_hints.clone();
    settings.transcript_corrections = latest.transcript_corrections.clone();
    settings.snippets = latest.snippets.clone();
    settings.learned_vocabulary_hints = latest.learned_vocabulary_hints.clone();
    settings.learn_from_edits = latest.learn_from_edits;
    settings.enabled_packs = latest.enabled_packs.clone();
    // Download links belong to the Models screen (`set_model_link`).
    settings.model_links = latest.model_links.clone();
    settings
}

/// `save_settings_inner` for a caller already holding the operation lock.
fn save_settings_locked(
    app: &AppHandle,
    settings: Option<Settings>,
    shortcut_patch: Option<ShortcutPatch>,
    services: &AppServices,
) -> Result<(), String> {
    let current_settings = services.settings_snapshot()?;

    let settings = settings_to_save(settings, shortcut_patch.clone(), &current_settings);

    if services
        .audio
        .lock()
        .map_err(|_| "Audio service lock failed".to_string())?
        .is_recording()
    {
        return Err("Settings cannot be changed while recording is active".to_string());
    }

    let polish_config_changed = settings.polish_enabled != current_settings.polish_enabled
        || settings.polish_model != current_settings.polish_model
        || settings.polish_local_model_path != current_settings.polish_local_model_path
        || settings.polish_local_model_prompt != current_settings.polish_local_model_prompt
        || settings.polish_local_adapters != current_settings.polish_local_adapters;
    // Only a polish model being chosen now is checked, so a model file that
    // went missing later never blocks saving unrelated changes. Checked
    // before anything is saved, so a refused save changes nothing.
    if polish_config_changed && settings.polish_enabled {
        services.local_models.served(&settings)?;
    }

    let normalized = {
        let mut service = services
            .settings
            .lock()
            .map_err(|_| "Settings service lock failed".to_string())?;
        // The edit watcher may have learned words since the snapshot above.
        let latest = service.current();
        service.save(settings_to_save(Some(settings), shortcut_patch, &latest))?;
        service.current()
    };
    if let Err(err) = apply_server_settings(services, Some(&current_settings), &normalized) {
        emit_backend_event(
            app,
            "warning",
            format!("Could not apply the settings to this computer's server: {err}"),
        );
    }

    let _ = app.emit("settings-updated", &normalized);
    #[cfg(target_os = "macos")]
    sync_fn_push_to_talk(app, services, normalized.fn_push_to_talk);
    Ok(())
}

/// The polish model that this computer's server should load: the chosen
/// catalog model while polish is on and the model is installed. A missing
/// model is never downloaded behind the person's back; the Models screen
/// downloads it.
fn server_polish_model(services: &AppServices, settings: &Settings) -> Option<String> {
    (settings.polish_enabled
        && (!settings.polish_local_model_path.is_empty()
            || services.local_models.installed(&settings.polish_model)))
    .then(|| settings.polish_model.clone())
}

/// Applies the settings that belong to this computer's server: sharing,
/// with `EmbeddedHost::set_sharing`; the speech model, GPU use, speech
/// detection and the polish model, with `POST /v1/config`; and the custom
/// polish model file, prompt and adapters, which name files on this
/// computer, with `set_polish_overrides`. Only what changed since
/// `previous` is applied; with none, everything is.
fn apply_server_settings(
    services: &AppServices,
    previous: Option<&Settings>,
    next: &Settings,
) -> Result<(), String> {
    let changed = |field: fn(&Settings) -> String| previous.is_none_or(|p| field(p) != field(next));
    let target = {
        let server = lock_unpoisoned(&services.server);
        let Some(server) = server.as_ref() else {
            return Ok(());
        };
        if changed(|s| s.share_server.to_string()) {
            server.set_sharing(next.share_server)?;
        }
        if changed(|s| {
            format!(
                "{}|{:?}|{:?}",
                s.polish_local_model_path, s.polish_local_model_prompt, s.polish_local_adapters
            )
        }) {
            server.set_polish_overrides(PolishOverrides {
                local_model_path: next.polish_local_model_path.clone(),
                local_model_prompt: next.polish_local_model_prompt,
                local_adapters: next.polish_local_adapters.clone(),
            });
        }
        ServerTarget::this_computer(&server.base_url(), &server.token())?
    };
    if changed(|s| format!("{}|{}", s.share_server, s.share_with_my_devices)) {
        share_with_devices(services, next);
    }
    let mut body = serde_json::Map::new();
    if changed(|s| s.model.model_id().to_string()) {
        body.insert("model".into(), next.model.model_id().into());
    }
    if changed(|s| s.use_gpu.to_string()) {
        body.insert("useGpu".into(), next.use_gpu.into());
    }
    if changed(|s| s.voice_activity_detection.to_string()) {
        body.insert(
            "voiceActivityDetection".into(),
            next.voice_activity_detection.into(),
        );
    }
    let polish_model = server_polish_model(services, next);
    if previous.is_none_or(|previous| server_polish_model(services, previous) != polish_model) {
        body.insert("polishModel".into(), polish_model.into());
    }
    if !body.is_empty() {
        host_client::post_config(&target, &serde_json::Value::Object(body))?;
    }
    Ok(())
}

/// Opens or closes the server's listener for the person's other devices, to
/// match the settings and this computer's Tailscale address now, and keeps
/// why they can't reach it. Returns that reason when it changed, so that the
/// caller can report it once.
fn share_with_devices(services: &AppServices, settings: &Settings) -> Option<Option<String>> {
    let wanted = settings.share_server && settings.share_with_my_devices;
    let address = wanted.then(host::embedded::tailnet_address).flatten();
    let problem = {
        let server = lock_unpoisoned(&services.server);
        let server = server.as_ref()?;
        match server.share_on(address) {
            Ok(()) if wanted && address.is_none() => {
                Some("Tailscale isn't connected on this computer.".to_string())
            }
            Ok(()) => None,
            Err(err) => Some(err),
        }
    };
    let mut current = lock_unpoisoned(&services.device_error);
    (*current != problem).then(|| {
        current.clone_from(&problem);
        problem
    })
}

/// While the app runs, checks every 15 seconds that other devices can reach
/// the server: Tailscale often connects after the app starts, and its
/// address can change.
fn watch_device_sharing(app: AppHandle) {
    let _ = thread::Builder::new()
        .name("share-with-devices".to_string())
        .spawn(move || loop {
            let services = app.state::<AppServices>();
            let settings = services.settings_snapshot().unwrap_or_default();
            if let Some(change) = share_with_devices(&services, &settings) {
                let url = lock_unpoisoned(&services.server)
                    .as_ref()
                    .and_then(EmbeddedHost::device_url);
                match (change, url) {
                    (Some(problem), _) => emit_backend_event(
                        &app,
                        "warning",
                        format!("Other devices can't reach this computer's server: {problem}"),
                    ),
                    (None, Some(url)) => emit_backend_event(
                        &app,
                        "info",
                        format!("Other devices can reach this computer's server at {url}"),
                    ),
                    (None, None) => {}
                }
            }
            thread::sleep(Duration::from_secs(15));
        });
}

/// Locks a mutex whose holders only read or replace its value, so that a
/// lock poisoned by a panicking holder still guards a usable one.
fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// This computer's server, as the client sees it now.
fn this_computer(services: &AppServices) -> Result<ServerTarget, String> {
    let server = lock_unpoisoned(&services.server);
    let server = server
        .as_ref()
        .ok_or("This computer's server is not running. Restart Bark and try again.")?;
    ServerTarget::this_computer(&server.base_url(), &server.token())
}

/// The server that the settings choose.
fn chosen_server(services: &AppServices, settings: &Settings) -> Result<ServerTarget, String> {
    match settings.transcription_location {
        TranscriptionLocation::Local => this_computer(services),
        TranscriptionLocation::RemoteHost => ServerTarget::tailnet(
            &settings.remote_url,
            &settings.remote_auth_token,
            settings.remote_timeout_seconds,
        ),
    }
}

/// Where this computer's server lives: its config file, next to the
/// settings (so that a development run with its own settings file has its
/// own server token too).
fn server_config_path() -> std::path::PathBuf {
    if let Some(settings) = app_dirs::env_var_os("FAIRSPOKEN_SETTINGS_PATH") {
        let settings = std::path::PathBuf::from(settings);
        let stem = settings
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "settings".to_string());
        return settings.with_file_name(format!("{stem}-server.json"));
    }
    app_dirs::config_dir()
        .map(|dir| dir.join("server.json"))
        .unwrap_or_else(|| std::path::PathBuf::from("server.json"))
}

/// Starts this computer's server with the app's model service and polish
/// runtime, and applies the settings that belong to it.
fn start_server(app: &AppHandle) {
    let services = app.state::<AppServices>();
    let settings = services.settings_snapshot().unwrap_or_default();
    match host::embedded::start(EmbeddedOptions {
        models: services.models.clone(),
        local_models: Arc::clone(&services.local_models),
        config_path: server_config_path(),
        sharing: settings.share_server,
    }) {
        Ok(server) => {
            emit_backend_event(
                app,
                "info",
                format!(
                    "This computer's server is listening on {}",
                    server.base_url()
                ),
            );
            *lock_unpoisoned(&services.server) = Some(server);
            if let Err(err) = apply_server_settings(&services, None, &settings) {
                emit_backend_event(
                    app,
                    "warning",
                    format!("Could not apply the settings to this computer's server: {err}"),
                );
            }
            watch_device_sharing(app.clone());
        }
        Err(err) => emit_backend_event(
            app,
            "error",
            format!("This computer's server did not start: {err}"),
        ),
    }
}

/// This computer's server, as Settings shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerStatus {
    url: String,
    token: String,
    sharing: bool,
    pairing_enabled: bool,
    /// Where other devices reach the server, while they can.
    device_url: Option<String>,
    /// Why other devices can't reach it, while sharing with them is on.
    device_error: Option<String>,
}

fn server_status(services: &AppServices) -> Result<ServerStatus, String> {
    let (url, token, sharing, device_url) = {
        let server = lock_unpoisoned(&services.server);
        let server = server
            .as_ref()
            .ok_or("This computer's server is not running. Restart Bark and try again.")?;
        (
            server.base_url(),
            server.token(),
            server.sharing(),
            server.device_url(),
        )
    };
    let stats = host_client::stats(&ServerTarget::this_computer(&url, &token)?)?;
    Ok(ServerStatus {
        url,
        token,
        sharing,
        pairing_enabled: stats["pairingEnabled"].as_bool().unwrap_or(false),
        device_url,
        device_error: lock_unpoisoned(&services.device_error).clone(),
    })
}

#[tauri::command]
async fn get_server_status(app: AppHandle) -> Result<ServerStatus, String> {
    run_blocking(app, |_, services| server_status(services)).await
}

/// Sets the password that other apps on this computer pair with, or turns
/// pairing off with none. Only while sharing is on.
#[tauri::command]
async fn set_server_pairing_password(
    app: AppHandle,
    password: Option<String>,
) -> Result<ServerStatus, String> {
    run_blocking(app, move |_, services| {
        if !services.settings_snapshot()?.share_server {
            return Err(
                "Turn on sharing first, so that other apps on this computer can pair with it."
                    .to_string(),
            );
        }
        let password = password.filter(|password| !password.is_empty());
        if password
            .as_ref()
            .is_some_and(|password| !(6..=128).contains(&password.chars().count()))
        {
            return Err("The password needs 6 to 128 characters.".to_string());
        }
        host_client::post_config(
            &this_computer(services)?,
            &serde_json::json!({ "pairingPassword": password }),
        )?;
        server_status(services)
    })
    .await
}

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShortcutPatch {
    recording_shortcut: Option<String>,
    transcript_stack_shortcut: Option<String>,
}

// Chords have a separate native-registration transaction. Ordinary preference
// saves cannot overwrite them using a stale snapshot from another webview.
fn merge_settings_shortcuts(
    settings: Option<Settings>,
    patch: Option<ShortcutPatch>,
    current: &Settings,
) -> Settings {
    if let Some(patch) = patch {
        let mut next = current.clone();
        if let Some(shortcut) = patch.recording_shortcut {
            next.recording_shortcut = shortcut;
        }
        if let Some(shortcut) = patch.transcript_stack_shortcut {
            next.transcript_stack_shortcut = shortcut;
        }
        next
    } else {
        let mut next = settings.unwrap_or_else(|| current.clone());
        next.recording_shortcut = current.recording_shortcut.clone();
        next.transcript_stack_shortcut = current.transcript_stack_shortcut.clone();
        next
    }
}

/// Runs a command body on a blocking worker. Tauri runs synchronous commands
/// on the main thread, where a file write (with fsync) or a network call
/// stalls every window until it finishes.
async fn run_blocking<T: Send + 'static>(
    app: AppHandle,
    body: impl FnOnce(&AppHandle, &AppServices) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || body(&app, &app.state::<AppServices>()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_shortcut_settings(app: AppHandle, patch: ShortcutPatch) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        save_settings_inner(app.clone(), None, Some(patch), app.state::<AppServices>())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        save_settings_inner(
            app.clone(),
            Some(settings),
            None,
            app.state::<AppServices>(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_local_model_catalog(
    app: AppHandle,
    refresh: bool,
) -> Result<local_models::Catalog, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let services = app.state::<AppServices>();
        let settings = services.settings_snapshot()?;
        Ok(services.local_models.catalog(&settings, refresh))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn download_local_model(app: AppHandle, model: String) -> Result<(), String> {
    local_models::spec(&model)?;
    let link = saved_model_link(&app.state::<AppServices>().settings_snapshot()?, &model)?;
    app.state::<AppServices>().local_models.begin_download()?;
    tauri::async_runtime::spawn_blocking(move || {
        let services = app.state::<AppServices>();
        services
            .local_models
            .download(&app, &model, link.as_ref())?;
        // A polish model that was chosen before it was downloaded is loaded
        // by this computer's server now.
        let settings = services.settings_snapshot()?;
        if let Some(polish_model) = server_polish_model(&services, &settings) {
            if lock_unpoisoned(&services.server).is_some() {
                host_client::post_config(
                    &this_computer(&services)?,
                    &serde_json::json!({ "polishModel": polish_model }),
                )?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_local_model_download(services: State<'_, AppServices>) {
    services.local_models.cancel_download();
}

#[tauri::command]
async fn remove_local_model(app: AppHandle, model: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let services = app.state::<AppServices>();
        let _operation = services
            .operation
            .try_lock()
            .map_err(|_| "Wait for dictation to finish".to_string())?;
        if services
            .audio
            .lock()
            .map_err(|e| e.to_string())?
            .is_recording()
        {
            return Err("Stop recording before removing a model".into());
        }
        services.local_models.remove(&model)?;
        let (previous, next) = {
            let mut store = services.settings.lock().map_err(|e| e.to_string())?;
            let previous = store.current();
            if previous.polish_model != model {
                return Ok(());
            }
            let mut settings = previous.clone();
            settings.polish_enabled = false;
            store.save(settings)?;
            (previous, store.current())
        };
        let _ = app.emit("settings-updated", &next);
        apply_server_settings(&services, Some(&previous), &next)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_dictation_models(services: State<'_, AppServices>) -> Vec<ModelStatus> {
    SttModel::all()
        .into_iter()
        .map(|m| ModelStatus {
            model: m,
            cached: services.models.files_present(m),
            model_path: services.models.path_for(m).display().to_string(),
            message: String::new(),
        })
        .collect()
}

/// The download link saved for `model` (`Settings::model_links`), if any.
/// A saved link that doesn't parse fails that model's download, saying why.
fn saved_model_link(settings: &Settings, model: &str) -> Result<Option<model_link::ModelLink>, String> {
    settings
        .model_links
        .get(model)
        .map(|raw| model_link::ModelLink::parse(raw))
        .transpose()
}

/// Every model id this app downloads: the speech models, then the polish
/// models. These are the keys `modelLinks` accepts.
fn downloadable_model_ids() -> Vec<&'static str> {
    SttModel::all()
        .into_iter()
        .map(SttModel::model_id)
        .chain(local_models::MODELS.iter().map(|m| m.id))
        .collect()
}

/// Models screen → Download from link: saves `link` for `model` (checked
/// first), or with no link (or an empty one) goes back to the standard
/// download. Returns the saved settings.
#[tauri::command]
fn set_model_link(
    app: AppHandle,
    model: String,
    link: Option<String>,
    services: State<'_, AppServices>,
) -> Result<Settings, String> {
    let model = model.trim().to_string();
    if !downloadable_model_ids().contains(&model.as_str()) {
        return Err(format!("{model} isn't a model this app downloads."));
    }
    let link = link
        .filter(|link| !link.trim().is_empty())
        .map(|link| model_link::ModelLink::normalize(&link))
        .transpose()?;
    let mut store = services.settings.lock().map_err(|e| e.to_string())?;
    let mut settings = store.current();
    match link {
        Some(link) => settings.model_links.insert(model, link),
        None => settings.model_links.remove(&model),
    };
    store.save(settings)?;
    let saved = store.current();
    drop(store);
    let _ = app.emit("settings-updated", saved.clone());
    Ok(saved)
}

#[tauri::command]
async fn search_hugging_face_models(query: String) -> Result<hugging_face::SearchResults, String> {
    tauri::async_runtime::spawn_blocking(move || hugging_face::search(&query))
        .await
        .map_err(|_| "Model search stopped unexpectedly".to_string())?
}

/// Applies the hold-Fn setting: the event tap is installed at most once per
/// app run (installing prompts for Input Monitoring, so it only happens when
/// the user has the feature on), and the enabled flag gates event emission so
/// later toggles apply instantly without reinstalling.
#[cfg(target_os = "macos")]
fn sync_fn_push_to_talk(app: &AppHandle, services: &AppServices, enabled: bool) {
    services
        .fn_push_to_talk_enabled
        .store(enabled, Ordering::SeqCst);
    if enabled
        && !services
            .fn_push_to_talk_tap_started
            .swap(true, Ordering::SeqCst)
    {
        macos_input::spawn_fn_push_to_talk_tap(
            app.clone(),
            Arc::clone(&services.fn_push_to_talk_enabled),
        );
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DictionaryUpdate {
    #[serde(default)]
    vocabulary_hints: Vec<String>,
    #[serde(default)]
    transcript_corrections: Vec<TranscriptCorrection>,
    #[serde(default)]
    snippets: Vec<Snippet>,
    /// Omitted by older frontends, which keeps the current value.
    #[serde(default)]
    learned_vocabulary_hints: Option<Vec<String>>,
    #[serde(default)]
    learn_from_edits: Option<bool>,
    /// Absent from older callers, which leaves the enabled packs alone.
    #[serde(default)]
    enabled_packs: Option<Vec<String>>,
}

#[tauri::command]
async fn save_dictionary(app: AppHandle, update: DictionaryUpdate) -> Result<(), String> {
    run_blocking(app, move |_, services| save_dictionary_inner(update, services)).await
}

fn save_dictionary_inner(update: DictionaryUpdate, services: &AppServices) -> Result<(), String> {
    let _operation = services
        .operation
        .try_lock()
        .map_err(|_| "Wait for the current settings operation to finish".to_string())?;
    let mut settings = services.settings_snapshot()?;
    // Zero-edit metric signal: adding a correction or dictionary term right
    // after a dictation means the user just taught the app a fix for it.
    let taught_a_fix = update.vocabulary_hints.len() > settings.vocabulary_hints.len()
        || update.transcript_corrections.len() > settings.transcript_corrections.len();
    settings.vocabulary_hints = update.vocabulary_hints;
    settings.transcript_corrections = update.transcript_corrections;
    settings.snippets = update.snippets;
    if let Some(learned) = update.learned_vocabulary_hints {
        settings.learned_vocabulary_hints = learned;
    }
    if let Some(learn) = update.learn_from_edits {
        settings.learn_from_edits = learn;
    }
    if let Some(enabled_packs) = update.enabled_packs {
        if enabled_packs != settings.enabled_packs {
            vocabulary_packs::warm_in_background(enabled_packs.clone());
        }
        settings.enabled_packs = enabled_packs;
    }
    services
        .settings
        .lock()
        .map_err(|_| "Settings service lock failed".to_string())?
        .save(settings)?;
    if taught_a_fix {
        if let Ok(mut usage_stats) = services.usage_stats.lock() {
            let _ = usage_stats.mark_recent_edited(current_epoch_seconds());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptionModelRequest {
    model: Option<SttModel>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelPrepareProgressEvent {
    model: String,
    stage: String,
    message: String,
    percentage: u8,
    done: bool,
    error: Option<String>,
    status: Option<ModelStatus>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendLogEvent {
    id: String,
    level: &'static str,
    message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptPreviewEvent {
    session_id: u64,
    revision: u64,
    polished: bool,
    index: usize,
    text: String,
    final_preview: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptHistoryUpdatedEvent {
    item: TranscriptHistoryItem,
}

#[tauri::command]
fn get_transcription_model_status(
    request: TranscriptionModelRequest,
    services: State<'_, AppServices>,
) -> Result<ModelStatus, String> {
    let settings = services.settings_snapshot()?;
    Ok(services
        .models
        .status(request.model.unwrap_or(settings.model)))
}

#[tauri::command]
fn begin_prepare_transcription_model(
    app: AppHandle,
    request: TranscriptionModelRequest,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    if services
        .model_prepare_running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("A model is already being prepared".to_string());
    }

    let settings = services.settings_snapshot()?;
    let model = request.model.unwrap_or(settings.model);
    let model_id = model.model_id().to_string();
    let link = match saved_model_link(&settings, &model_id) {
        Ok(link) => link,
        Err(err) => {
            services
                .model_prepare_running
                .store(false, Ordering::SeqCst);
            return Err(err);
        }
    };
    let models = services
        .models
        .clone()
        .with_links(link.map(|link| (model_id.clone(), link)).into_iter().collect());
    let running = Arc::clone(&services.model_prepare_running);

    thread::Builder::new()
        .name("model-preparation".to_string())
        .spawn(move || {
            emit_model_prepare_event(
                &app,
                &model_id,
                ModelPrepareProgress {
                    stage: "starting",
                    message: "Preparing model".to_string(),
                    percentage: 0,
                },
                false,
                None,
                None,
            );

            let result = models.prepare_with_progress(model, |progress| {
                emit_model_prepare_event(&app, &model_id, progress, false, None, None);
            });

            match result {
                Ok(status) => emit_model_prepare_event(
                    &app,
                    &model_id,
                    ModelPrepareProgress {
                        stage: "ready",
                        message: status.message.clone(),
                        percentage: 100,
                    },
                    true,
                    None,
                    Some(status),
                ),
                Err(err) => emit_model_prepare_event(
                    &app,
                    &model_id,
                    ModelPrepareProgress {
                        stage: "error",
                        message: err.clone(),
                        percentage: 0,
                    },
                    true,
                    Some(err),
                    None,
                ),
            }

            running.store(false, Ordering::SeqCst);
        })
        .map_err(|err| {
            services
                .model_prepare_running
                .store(false, Ordering::SeqCst);
            format!("Failed to start model preparation worker: {err}")
        })?;

    Ok(())
}

fn emit_model_prepare_event(
    app: &AppHandle,
    model: &str,
    progress: ModelPrepareProgress,
    done: bool,
    error: Option<String>,
    status: Option<ModelStatus>,
) {
    let _ = app.emit(
        "model-prepare-progress",
        ModelPrepareProgressEvent {
            model: model.to_string(),
            stage: progress.stage.to_string(),
            message: progress.message,
            percentage: progress.percentage,
            done,
            error,
            status,
        },
    );
}

#[tauri::command]
async fn test_remote_transcription_host(app: AppHandle) -> Result<RemoteHealth, String> {
    run_blocking(app, |_, services| {
        let settings = services.settings_snapshot()?;
        host_client::check(&ServerTarget::tailnet(
            &settings.remote_url,
            &settings.remote_auth_token,
            settings.remote_timeout_seconds,
        )?)
    })
    .await
}

/// Scans the tailnet for transcription hosts (Tailscale CLI + `/v1/hello`).
#[tauri::command]
async fn discover_tailnet_hosts() -> Result<Vec<tailnet_discovery::DiscoveredHost>, String> {
    tauri::async_runtime::spawn_blocking(tailnet_discovery::discover_hosts)
        .await
        .map_err(|e| e.to_string())?
}

/// Probes a typed machine name, `name:port` or URL for a transcription host.
#[tauri::command]
async fn probe_transcription_host(
    address: String,
) -> Result<tailnet_discovery::DiscoveredHost, String> {
    tauri::async_runtime::spawn_blocking(move || tailnet_discovery::probe_address(&address))
        .await
        .map_err(|e| e.to_string())?
}

/// Makes a discovered host the transcription location. With a password it
/// pairs first (`POST /v1/pair`) and saves the token it gets back; without
/// one (a host that has no token) it saves the URL alone.
#[tauri::command]
async fn connect_transcription_host(
    app: AppHandle,
    url: String,
    password: Option<String>,
) -> Result<Settings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let services = app.state::<AppServices>();
        // Pairing makes the host issue a device token, so the reasons a save
        // would be refused are checked first and the lock is held throughout:
        // a refused save must not leave an orphan device on the host.
        let _operation = services
            .operation
            .try_lock()
            .map_err(|_| "Wait for the current dictation to finish".to_string())?;
        if services
            .audio
            .lock()
            .map_err(|_| "Audio service lock failed".to_string())?
            .is_recording()
        {
            return Err("Settings cannot be changed while recording is active".to_string());
        }
        let token = match password {
            Some(password) => {
                let client_name =
                    machine::computer_name().unwrap_or_else(|| "Bark".to_string());
                tailnet_discovery::pair_with_host(&url, &password, &client_name)?
                    .unwrap_or_default()
            }
            None => String::new(),
        };
        let mut next = services.settings_snapshot()?;
        next.remote_url = url;
        next.remote_auth_token = token;
        next.transcription_location = TranscriptionLocation::RemoteHost;
        save_settings_locked(&app, Some(next), None, &services)?;
        services.settings_snapshot()
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Native window bounds (logical points) for each mini-pill layout state.
/// Each is the visible capsule plus a 6 pt margin so the capsule's shadow is
/// not clipped; the margin is part of the always-on-top hit area, which is why
/// idle is kept as small as possible.
fn pill_window_bounds(state: &str) -> Option<(f64, f64)> {
    match state {
        "idle" => Some((68.0, 24.0)),
        // The name, the shortcut and the settings gear side by side.
        "hover" => Some((208.0, 46.0)),
        "starting" | "transcribing" => Some((186.0, 46.0)),
        // The dog, the timer (up to "10:00"), the level meter and finish.
        "recording" => Some((172.0, 46.0)),
        "copied" => Some((128.0, 46.0)),
        // "Copied — press ⌘V to paste" and the other delivery notices.
        "notice" => Some((248.0, 46.0)),
        "polished" => Some((204.0, 46.0)),
        // Cancel, the spinner, "Polishing…" and Skip.
        "polishing" => Some((220.0, 46.0)),
        "error" => Some((280.0, 46.0)),
        _ => None,
    }
}

/// Gap between the capsule and the bottom of the monitor work area, so the
/// pill floats just above the Dock like the competitors' recorders.
const PILL_BOTTOM_GAP: f64 = 12.0;

/// Resizes the pill window for a layout state and re-anchors it bottom-center
/// of the work area of whichever monitor it is currently on.
#[tauri::command]
fn layout_pill_window(app: AppHandle, state: String) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "Pill window is not configured".to_string())?;
    let (width, height) =
        pill_window_bounds(&state).ok_or_else(|| format!("Unknown pill layout state: {state}"))?;
    let monitor = window
        .current_monitor()
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Pill window has no monitor".to_string())?;

    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let area_x = f64::from(area.position.x) / scale;
    let area_y = f64::from(area.position.y) / scale;
    let area_width = f64::from(area.size.width) / scale;
    let area_height = f64::from(area.size.height) / scale;

    let x = area_x + (area_width - width) / 2.0;
    let y = area_y + area_height - height - PILL_BOTTOM_GAP;

    window
        .set_size(Size::Logical(LogicalSize { width, height }))
        .map_err(|err| err.to_string())?;
    window
        .set_position(Position::Logical(LogicalPosition { x, y }))
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[tauri::command]
fn open_home_window(app: AppHandle, screen: Option<String>) -> Result<(), String> {
    let window = app
        .get_webview_window("home")
        .ok_or_else(|| "Home window is not configured".to_string())?;

    window.show().map_err(|err| err.to_string())?;
    let _ = window.unminimize();
    window.set_focus().map_err(|err| err.to_string())?;

    // The window is created hidden at startup, so its webview listeners are
    // already live before the first show; emitting here lands reliably.
    if let Some(screen) = screen {
        let _ = app.emit("home-navigate", screen);
    }
    Ok(())
}

#[tauri::command]
fn show_transcript_shelf_window(
    app: AppHandle,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    let window = app
        .get_webview_window("transcript-shelf")
        .ok_or_else(|| "Transcript shelf window is not configured".to_string())?;

    if !services.transcript_shelf_positioned.load(Ordering::SeqCst) {
        if let Some(monitor) = window.current_monitor().map_err(|err| err.to_string())? {
            let position = monitor.position();
            let size = monitor.size();
            let scale = monitor.scale_factor();
            let x = f64::from(position.x) / scale + 18.0;
            let y = (f64::from(position.y) + f64::from(size.height)) / scale - 240.0 - 56.0;
            window
                .set_position(Position::Logical(LogicalPosition { x, y: y.max(18.0) }))
                .map_err(|err| err.to_string())?;
            services
                .transcript_shelf_positioned
                .store(true, Ordering::SeqCst);
        }
    }

    // Transcript previews are passive status updates. Showing the shelf must not
    // steal focus from the application the user is dictating or typing into.
    window.show().map_err(|err| err.to_string())?;
    Ok(())
}

#[tauri::command]
fn hide_transcript_shelf_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("transcript-shelf") {
        window.hide().map_err(|err| err.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn get_notes(app: AppHandle) -> Result<Vec<Note>, String> {
    // Listing sweeps expired notes, which rewrites the library.
    run_blocking(app, |_, services| {
        let retention_minutes = services.settings_snapshot()?.note_retention_minutes;
        let mut notes = services
            .notes
            .lock()
            .map_err(|_| "Notes service lock failed".to_string())?;
        notes.sweep_expired(retention_minutes)?;
        Ok(notes.list())
    })
    .await
}

#[tauri::command]
async fn update_note(app: AppHandle, id: String, text: String) -> Result<Note, String> {
    run_blocking(app, move |_, services| {
        services
            .notes
            .lock()
            .map_err(|_| "Notes service lock failed".to_string())?
            .update_text(&id, &text)
    })
    .await
}

#[tauri::command]
async fn set_note_pinned(app: AppHandle, id: String, pinned: bool) -> Result<Note, String> {
    run_blocking(app, move |_, services| {
        services
            .notes
            .lock()
            .map_err(|_| "Notes service lock failed".to_string())?
            .set_pinned(&id, pinned)
    })
    .await
}

#[tauri::command]
async fn delete_note(app: AppHandle, id: String) -> Result<(), String> {
    run_blocking(app, move |_, services| {
        services
            .notes
            .lock()
            .map_err(|_| "Notes service lock failed".to_string())?
            .delete(&id)
    })
    .await
}

/// A note typed (or dictated) into Home's composer, kept in the library like
/// a dictation. It has no recording, so its duration is zero.
#[tauri::command]
async fn add_note(app: AppHandle, text: String) -> Result<Note, String> {
    let note = run_blocking(app.clone(), move |_, services| save_note(services, text, 0.0)).await?;
    let _ = app.emit("notes-updated", &note);
    Ok(note)
}

#[tauri::command]
fn copy_note(id: String, services: State<'_, AppServices>) -> Result<Note, String> {
    let note = services
        .notes
        .lock()
        .map_err(|_| "Notes service lock failed".to_string())?
        .find(&id)
        .ok_or_else(|| "Note was not found".to_string())?;
    services.clipboard.write_text(&note.text)?;
    Ok(note)
}

#[tauri::command]
fn get_usage_stats(services: State<'_, AppServices>) -> Result<UsageStatsSummary, String> {
    services
        .usage_stats
        .lock()
        .map_err(|_| "Usage stats service lock failed".to_string())
        .map(|service| service.summary(current_epoch_seconds()))
}

#[tauri::command]
fn get_transcript_history(
    services: State<'_, AppServices>,
) -> Result<Vec<TranscriptHistoryItem>, String> {
    services
        .transcript_history
        .lock()
        .map_err(|_| "Transcript history service lock failed".to_string())
        .map(|history| history.list())
}

#[tauri::command]
fn copy_transcript_history_item(
    app: AppHandle,
    id: String,
    services: State<'_, AppServices>,
) -> Result<TranscriptHistoryItem, String> {
    let item = services
        .transcript_history
        .lock()
        .map_err(|_| "Transcript history service lock failed".to_string())?
        .find(&id)
        .ok_or_else(|| "Transcript history item was not found".to_string())?;

    services
        .clipboard
        .write_text(&transcript_clipboard_text(&item.text))?;
    let _ = app.emit("transcript-copied", &item);
    Ok(item)
}

/// Copies the pre-polish transcript of a polished dictation to the clipboard
/// (the pill's "Undo AI edit" and history's "Copy original"). Undo is a copy,
/// not an in-place replacement: synthetic ⌘Z+⌘V and AX replacement were both
/// rejected as fragile.
#[tauri::command]
async fn copy_original_transcript(
    app: AppHandle,
    id: String,
) -> Result<TranscriptHistoryItem, String> {
    // Marking the dictation edited rewrites the usage stats.
    run_blocking(app, move |app, services| {
        let item = services
            .transcript_history
            .lock()
            .map_err(|_| "Transcript history service lock failed".to_string())?
            .find(&id)
            .ok_or_else(|| "Transcript history item was not found".to_string())?;
        let raw_text = item
            .raw_text
            .clone()
            .ok_or_else(|| "No original transcript is stored for this dictation".to_string())?;

        services
            .clipboard
            .write_text(&transcript_clipboard_text(&raw_text))?;
        mark_dictation_edited(services, &item.id);
        emit_backend_event(
            app,
            "info",
            "Original transcript copied — paste to replace",
        );
        Ok(item)
    })
    .await
}

/// Zero-edit metric signal — best-effort, never fails the calling action.
fn mark_dictation_edited(services: &AppServices, history_id: &str) {
    if let Ok(mut usage_stats) = services.usage_stats.lock() {
        let _ = usage_stats.mark_edited(history_id, current_epoch_seconds());
    }
}

#[tauri::command]
async fn delete_transcript_history_item(app: AppHandle, id: String) -> Result<(), String> {
    run_blocking(app, move |_, services| {
        services
            .transcript_history
            .lock()
            .map_err(|_| "Transcript history service lock failed".to_string())?
            .delete(&id)?;
        mark_dictation_edited(services, &id);
        Ok(())
    })
    .await
}

/// What the pill needs from a confirmed recording start.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingStarted {
    max_recording_seconds: u16,
    /// Carried by every later request and event for this dictation.
    dictation_id: u64,
}

/// How long a start waits for the previous dictation to finish unwinding
/// (just cancelled, or delivering its text) before it gives up.
const START_WAIT_FOR_FINISH: Duration = Duration::from_secs(3);

/// The operation lock, waiting up to `wait` for it. A poisoned lock guards no
/// data, so it is taken as free.
fn lock_operation_within(
    operation: &Mutex<()>,
    wait: Duration,
) -> Option<std::sync::MutexGuard<'_, ()>> {
    let deadline = Instant::now() + wait;
    loop {
        match operation.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(std::sync::TryLockError::WouldBlock) => return None,
        }
    }
}

/// A dictation that is streaming to a server.
struct ActiveStream {
    session: StreamSession,
    /// Every request frame sent so far, merged, so that a fallback to this
    /// computer's server can send the same request.
    sent: Arc<Mutex<TranscriptionOptions>>,
}

/// The app that a dictation is for.
struct Destination {
    bundle_id: String,
    name: String,
    category: AppCategory,
}

/// The app in front now, which is where the text will go.
fn frontmost_destination() -> Option<Destination> {
    #[cfg(target_os = "macos")]
    {
        macos_input::frontmost_app().map(|app| Destination {
            category: app_categories::categorize(&app.bundle_id),
            bundle_id: app.bundle_id,
            name: app.name,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Keeps a term list inside what the protocol accepts.
fn bounded_terms(terms: Vec<String>) -> Vec<String> {
    terms
        .into_iter()
        .filter(|term| term.chars().count() <= host_protocol::MAX_TERM_CHARS)
        .take(host_protocol::MAX_TERMS)
        .collect()
}

/// The part of a request that comes from the person's settings: the
/// language, the terms on screen (`hints`), the dictionary, the packs, the
/// corrections and snippets, the style and super mode. A server keeps none
/// of these, so every dictation carries them.
fn request_options(settings: &Settings, hints: Vec<String>) -> TranscriptionOptions {
    TranscriptionOptions {
        language: Some(settings.language.clone()),
        vocabulary_hints: Some(bounded_terms(hints)),
        vocabulary: Some(bounded_terms(settings.dictionary_terms())),
        vocabulary_packs: Some(
            settings
                .enabled_packs
                .iter()
                .take(host_protocol::MAX_PACKS)
                .cloned()
                .collect(),
        ),
        corrections: Some(
            settings
                .transcript_corrections
                .iter()
                .take(host_protocol::MAX_CORRECTIONS)
                .map(|correction| CorrectionOption {
                    from: correction.from.clone(),
                    to: correction.to.clone(),
                    case_sensitive: correction.case_sensitive,
                    whole_phrase: correction.whole_phrase,
                    models: correction.models.clone(),
                    enabled: correction.enabled,
                })
                .collect(),
        ),
        snippets: Some(
            settings
                .snippets
                .iter()
                .take(host_protocol::MAX_SNIPPETS)
                .map(|snippet| SnippetOption {
                    trigger: snippet.trigger.clone(),
                    expansion: snippet.expansion.clone(),
                    enabled: snippet.enabled,
                })
                .collect(),
        ),
        style: Some(if settings.post_process {
            Style::Clean
        } else {
            Style::Verbatim
        }),
        super_mode: Some(settings.super_mode != settings::SuperModeSetting::Off),
        ..TranscriptionOptions::default()
    }
}

/// The part of a request that depends on where the text goes: the app, and
/// whether and in which tone to polish for its category. `format` is the
/// layout that the format decision chose for it, once there is one.
fn destination_options(
    settings: &Settings,
    destination: Option<&Destination>,
    format: Option<bark_core::polish_input::Format>,
) -> TranscriptionOptions {
    let category = destination.map_or(AppCategory::Other, |destination| destination.category);
    let tone = settings
        .polish_tones
        .get(category.id())
        .map_or("default", String::as_str);
    TranscriptionOptions {
        app: destination.map(|destination| AppOption {
            bundle_id: Some(destination.bundle_id.clone()),
            name: Some(destination.name.clone()),
            category: Some(category.id().to_string()),
        }),
        polish: Some(settings.polish_enabled && tone != "off"),
        tone: Some(Tone::from_id(tone).unwrap_or_default()),
        format,
        ..TranscriptionOptions::default()
    }
}

/// Shows the live text of dictation preview `session` in the preview box.
fn show_live_text(app: &AppHandle, session: u64, partial: LivePartial) {
    let services = app.state::<AppServices>();
    let Ok(_gate) = services.preview_gate.lock() else {
        return;
    };
    if services.preview_generation.load(Ordering::SeqCst) != session {
        return;
    }
    let text = [partial.committed.trim(), partial.tentative.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    emit_transcript_preview(
        app,
        TranscriptPreviewEvent {
            session_id: session,
            revision: partial.revision,
            polished: false,
            index: partial.revision as usize,
            text,
            final_preview: false,
        },
    );
}

/// Sends the destination's format to the server once the format decision
/// settles, so that the polish model can lay out the text before release.
/// Nothing is sent when polish is off, because only polish uses it.
fn send_format_when_settled(
    session: &StreamSession,
    sent: Arc<Mutex<TranscriptionOptions>>,
    format: Arc<format_context::FormatSession>,
    settings: &Settings,
    destination: Option<Destination>,
) {
    if !settings.polish_enabled {
        return;
    }
    let updater = session.updater();
    let _ = thread::Builder::new()
        .name("format-frame".to_string())
        .spawn(move || {
            let decision = format.wait_settled(format_context::FIRST_PASS_WAIT);
            let format = match &destination {
                Some(destination) => decision.for_target(&destination.bundle_id).format,
                None => decision.format,
            };
            let frame = TranscriptionOptions {
                format: Some(format),
                ..TranscriptionOptions::default()
            };
            if updater.update(frame.clone()) {
                lock_unpoisoned(&sent).merge_later(frame);
            }
        });
}

/// The pill offers Skip for dictation `dictation_id` while `active`: from the
/// server's `cleaned` text until the answer, when polish was asked for.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DictationPolishingEvent {
    dictation_id: u64,
    active: bool,
}

/// The live text of a dictation's stream: partials go to the preview box,
/// and the `cleaned` text, when the dictation asked for polish, lets the pill
/// offer Skip while the server polishes.
fn on_live_event(
    app: &AppHandle,
    session: u64,
    sent: &Mutex<TranscriptionOptions>,
    event: LiveEvent,
) {
    match event {
        LiveEvent::Partial(partial) => show_live_text(app, session, partial),
        LiveEvent::Cleaned(_) if lock_unpoisoned(sent).polish() => {
            let services = app.state::<AppServices>();
            if let Some((dictation, Phase::Finishing)) =
                services.lifecycle(|lifecycle| lifecycle.active())
            {
                let _ = app.emit(
                    "dictation-polishing",
                    DictationPolishingEvent {
                        dictation_id: dictation,
                        active: true,
                    },
                );
            }
        }
        _ => {}
    }
}

/// Offers Skip no longer for dictation `dictation`.
fn end_polishing(app: &AppHandle, dictation: u64) {
    let _ = app.emit(
        "dictation-polishing",
        DictationPolishingEvent {
            dictation_id: dictation,
            active: false,
        },
    );
}

/// The person pressed Skip while the server polished dictation
/// `dictation_id`: its stream's `cleaned` text is delivered instead of the
/// answer.
#[tauri::command]
async fn skip_polish(app: AppHandle, dictation_id: u64) -> Result<(), String> {
    run_blocking(app, move |app, services| {
        if services.lifecycle(|lifecycle| lifecycle.skip_polish(dictation_id)) {
            emit_backend_event(
                app,
                "info",
                format!("Dictation {dictation_id}: polish skipped"),
            );
        }
        Ok(())
    })
    .await
}

/// How the server finished a dictation.
struct ServerFinish {
    answer: TranscriptionAnswer,
    /// This computer's server gave the answer in place of the tailnet server.
    fell_back: bool,
    /// The person skipped the polish, so the answer holds only the stream's
    /// `cleaned` text.
    skipped: bool,
}

/// The answer for a dictation whose polish was skipped: the stream's
/// `cleaned` text, which is all that the app has. The speech model's own
/// words never came, so the cleaned text stands in for them.
fn skipped_answer(text: String) -> TranscriptionAnswer {
    TranscriptionAnswer {
        raw_text: text.clone(),
        cleaned_text: text.clone(),
        text,
        steps: vec![STEP_TRANSCRIBE.to_string(), STEP_CLEANUP.to_string()],
        timings: Timings::default(),
        ..TranscriptionAnswer::default()
    }
}

/// Ends the dictation's stream with `last` and returns how the server
/// finished it. A tailnet server that fails is replaced by this computer's
/// server, which transcribes the whole recording. Audio never goes the other
/// way: when this computer's server fails, the dictation fails.
fn finish_on_server(
    app: &AppHandle,
    services: &AppServices,
    dictation: u64,
    settings: &Settings,
    recording: &Recording,
    last: TranscriptionOptions,
    signals: &DictationSignals,
) -> Result<ServerFinish, String> {
    let active = lock_unpoisoned(&services.dictation_stream)
        .take()
        .ok_or("The dictation's stream to the server was lost. Please try again.")?;
    let remote = active.session.target().remote;
    // The live text reads whether the dictation asked for polish from here.
    lock_unpoisoned(&active.sent).merge_later(last.clone());
    let mut request = lock_unpoisoned(&active.sent).clone();
    let wait = remote.then(|| Duration::from_secs(u64::from(settings.remote_timeout_seconds)));
    let err = match active
        .session
        .finish(last, signals.cancel_flag(), signals.skip_flag(), wait)
    {
        Ok(StreamFinish::Answer(answer)) => {
            return Ok(ServerFinish {
                answer: *answer,
                fell_back: false,
                skipped: false,
            })
        }
        Ok(StreamFinish::Skipped(text)) => {
            return Ok(ServerFinish {
                answer: skipped_answer(text),
                fell_back: false,
                skipped: true,
            })
        }
        Err(err) => err,
    };
    if signals.is_cancelled() {
        return Err(host_client::CANCELLED.to_string());
    }
    if !remote {
        return Err(err);
    }
    // This computer starts again from the audio, so there is nothing to skip
    // to until it answers.
    end_polishing(app, dictation);
    emit_backend_event(
        app,
        "warning",
        format!("{err}; transcribing the dictation on this computer instead"),
    );
    request.live_id = None;
    let answer = host_client::transcribe(
        &this_computer(services)?,
        &request,
        recording,
        signals.cancel_flag(),
    )
    .map_err(|local| format!("{err}, and this computer could not transcribe it either: {local}"))?;
    Ok(ServerFinish {
        answer,
        fell_back: true,
        skipped: false,
    })
}

#[tauri::command]
async fn start_recording(app: AppHandle) -> Result<RecordingStarted, String> {
    tauri::async_runtime::spawn_blocking(move || {
        start_recording_inner(app.clone(), app.state::<AppServices>())
    })
    .await
    .map_err(|e| e.to_string())?
}
fn start_recording_inner(
    app: AppHandle,
    services: State<'_, AppServices>,
) -> Result<RecordingStarted, String> {
    let _operation = lock_operation_within(&services.operation, START_WAIT_FOR_FINISH)
        .ok_or_else(|| "Dictation is still finishing".to_string())?;
    // A recording the max-duration watchdog claimed is waiting for this lock
    // to commit: starting now would take its stream to the server from it.
    if let Some(previous) = services.lifecycle(|lifecycle| lifecycle.awaiting_commit()) {
        emit_backend_event(
            &app,
            "info",
            format!("Dictation {previous} is waiting to be committed; not starting another yet"),
        );
        return Err("Dictation is still finishing".to_string());
    }
    edit_watch::flush(&app);
    let recording_active = services
        .audio
        .lock()
        .map_err(|_| "Audio service lock failed".to_string())?
        .is_recording();
    if recording_active {
        return Err("Recording already in progress".to_string());
    }

    let settings = services.settings_snapshot()?;

    let trace = note_debug::Trace::new(services.debug_capture_enabled.load(Ordering::SeqCst));
    *services.debug_trace.lock().map_err(|e| e.to_string())? = trace.clone();
    if let Some(trace) = &trace {
        trace.event("recording-settings", serde_json::json!({"speechModel":settings.model,"location":settings.transcription_location,"polishEnabled":settings.polish_enabled,"polishModel":settings.polish_model,"contextAwareness":settings.context_awareness,"dictionaryVocabulary":settings.vocabulary_hints,"note":"Accessibility collection is unchanged by debug capture. Configured authentication secrets and audio samples are not captured."}));
    }
    // Context awareness Phase B: harvest on-screen terms into this session's
    // vocabulary hints (session-only, except optional dev metadata). Budgeted and
    // thread-timed so a wedged app cannot delay recording start beyond the
    // AX timeout. The terms are kept in service state so the finish flow
    // (which re-reads settings) sees the same hints.
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut harvested_terms: Vec<String> = Vec::new();
    #[cfg(target_os = "macos")]
    if settings.context_awareness {
        let harvest = with_ax_timeout(macos_ax::harvest_screen_context);
        if let Some(trace) = &trace {
            trace.event("accessibility-harvest", serde_json::json!({"status":match &harvest { Some(Some(_)) => "read", Some(None) => "excluded-or-unavailable", None => "timeout" },"windowTexts":harvest.as_ref().and_then(|v|v.as_ref()).map(|v|&v.0),"extractedTerms":harvest.as_ref().and_then(|v|v.as_ref()).map(|v|&v.1),"sentToPolish":"Only extracted terms, not the windowTexts, are added to vocabulary."}));
        }
        match harvest {
            Some(Some((_, terms))) if !terms.is_empty() => {
                emit_backend_event(
                    &app,
                    "info",
                    format!(
                        "Context harvest: {} on-screen terms added as hints",
                        terms.len()
                    ),
                );
                harvested_terms = terms;
            }
            Some(None) => emit_backend_event(
                &app,
                "info",
                "Context harvest skipped (password manager or no frontmost app)",
            ),
            _ => {}
        }
    }
    #[cfg(not(target_os = "macos"))]
    if settings.context_awareness {
        if let Some(trace) = &trace {
            trace.event(
                "accessibility-harvest",
                serde_json::json!({"status":"platform-unavailable"}),
            );
        }
    }
    if !settings.context_awareness {
        if let Some(trace) = &trace {
            trace.event(
                "accessibility-harvest",
                serde_json::json!({"status":"disabled"}),
            );
        }
    }
    // A start that failed after opening a stream but before capture went
    // live leaves that stream behind; it is dropped before the next one.
    cancel_dictation_stream(&services);
    invalidate_previews(&services);
    let target = chosen_server(&services, &settings)?;
    // Decide the polish format (docs/polish-input.md) on a background thread
    // while the user speaks; the previous recording's session ends here.
    let format_session = format_context::begin_recording(
        &app,
        &settings,
        services.format_memory.clone(),
        trace.clone(),
    );
    if let Some(previous) = services
        .format_session
        .lock()
        .map_err(|e| e.to_string())?
        .replace(Arc::clone(&format_session))
    {
        previous.stop();
    }
    let cursor_session = services.preview_generation.load(Ordering::SeqCst);
    update_cursor_snapshot(&app, |s| {
        s.begin(cursor_session);
        true
    });
    let mut cursor_guard = CursorSessionGuard::new(&app, cursor_session);
    let _ = app.emit("transcript-session-started", cursor_session);

    let destination = frontmost_destination();
    let mut first = request_options(&settings, harvested_terms);
    first.merge_later(destination_options(&settings, destination.as_ref(), None));
    first.live_id = Some(uuid::Uuid::new_v4().simple().to_string());
    emit_backend_event(
        &app,
        "info",
        format!("Streaming the dictation to {}", target.display_name()),
    );
    let preview_app = app.clone();
    let sent = Arc::new(Mutex::new(first.clone()));
    let live_sent = Arc::clone(&sent);
    let (session, stream_sink) = host_client::start_stream(&target, first, move |event| {
        on_live_event(&preview_app, cursor_session, &live_sent, event)
    })
    .inspect_err(|_| invalidate_previews(&services))?;
    send_format_when_settled(
        &session,
        Arc::clone(&sent),
        format_session,
        &settings,
        destination,
    );
    *lock_unpoisoned(&services.dictation_stream) = Some(ActiveStream { session, sent });
    let stream_sink = Some(stream_sink);

    let level_sink = start_audio_level_forwarder(app.clone());
    let stream_error_app = app.clone();
    let on_stream_error: StreamErrorCallback = Box::new(move |message: String| {
        emit_backend_event(
            &stream_error_app,
            "error",
            format!("Microphone stream failed: {message}"),
        );
        hide_cursor_session(&stream_error_app, cursor_session);
        let _ = stream_error_app.emit("recording-stream-error", message);
    });

    if let Err(err) = services
        .audio
        .lock()
        .map_err(|_| "Audio service lock failed".to_string())?
        .start(
            settings.max_recording_seconds,
            settings.input_gain,
            stream_sink,
            Some(level_sink),
            Some(on_stream_error),
        )
    {
        invalidate_previews(&services);
        cancel_dictation_stream(&services);
        return Err(err);
    }

    // The start click plays only once native capture is confirmed, so the
    // click never lies about recording being live.
    if settings.interaction_sounds {
        play_interaction_sound(InteractionSound::RecordingStart);
    }

    // Zero-edit metric signal: a recording starting right after a short
    // dictation is treated as the user scrapping it and re-dictating. Fired
    // only now that capture is confirmed live — a failed start (mic missing,
    // host down) is not a re-dictation.
    if let Ok(mut usage_stats) = services.usage_stats.lock() {
        let _ = usage_stats.note_recording_started(current_epoch_seconds());
    }

    let (dictation, superseded) = services.lifecycle(|lifecycle| lifecycle.begin_recording());
    if let Some((previous, phase)) = superseded {
        emit_backend_event(
            &app,
            "warning",
            format!(
                "Dictation {previous} was still marked {phase:?} when dictation {dictation} started; it is superseded"
            ),
        );
    }
    start_max_duration_watchdog(app.clone(), dictation, settings.max_recording_seconds);

    emit_backend_event(
        &app,
        "info",
        format!(
            "Dictation {dictation}: recording started: location={:?}, model={:?}, gain={}x",
            settings.transcription_location, settings.model, settings.input_gain
        ),
    );
    if let Ok(snapshot) = services.cursor_snapshot.lock() {
        if snapshot.session_id == cursor_session && snapshot.phase == live_preview::Phase::Recording
        {
            cursor_preview::show(&app, cursor_session);
        }
    }
    cursor_guard.keep_visible = true;
    Ok(RecordingStarted {
        max_recording_seconds: settings.max_recording_seconds,
        dictation_id: dictation,
    })
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioLevelEvent {
    peak: f32,
    rms: f32,
}

const AUDIO_LEVEL_EMIT_INTERVAL: Duration = Duration::from_millis(40);

/// Receives per-callback capture levels and forwards them to the pill as a
/// throttled `audio-level` event stream (~25 Hz). Ends when capture stops and
/// the audio stream drops its sender, parking the meter at zero.
fn start_audio_level_forwarder(app: AppHandle) -> mpsc::SyncSender<LevelSample> {
    let (tx, rx) = mpsc::sync_channel::<LevelSample>(32);
    thread::Builder::new()
        .name("audio-level-forwarder".to_string())
        .spawn(move || {
            let mut window_peak = 0.0_f32;
            let mut window_rms = 0.0_f32;
            let mut last_emit = std::time::Instant::now();
            while let Ok(sample) = rx.recv() {
                window_peak = window_peak.max(sample.peak);
                window_rms = window_rms.max(sample.rms);
                if last_emit.elapsed() >= AUDIO_LEVEL_EMIT_INTERVAL {
                    let _ = app.emit(
                        "audio-level",
                        AudioLevelEvent {
                            peak: window_peak,
                            rms: window_rms,
                        },
                    );
                    window_peak = 0.0;
                    window_rms = 0.0;
                    last_emit = std::time::Instant::now();
                }
            }
            let _ = app.emit(
                "audio-level",
                AudioLevelEvent {
                    peak: 0.0,
                    rms: 0.0,
                },
            );
        })
        .ok();
    tx
}

/// Grace past the frontend's own max-duration timer, so the watchdog only
/// ever acts when the webview failed to stop the recording itself.
const MAX_DURATION_WATCHDOG_GRACE: Duration = Duration::from_secs(2);
/// When another stop holds the dictation, the watchdog waits this long and
/// looks again, this many times, before it discards the recording itself.
const MAX_DURATION_WATCHDOG_RETRY: Duration = Duration::from_secs(2);
const MAX_DURATION_WATCHDOG_RETRIES: u32 = 5;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingAutoStoppedEvent {
    dictation_id: u64,
    committed: bool,
    message: String,
    /// Where the text went, when it was committed.
    delivery: Option<DictationDelivery>,
    /// The tailnet server failed, so this computer transcribed the text.
    fell_back: bool,
    /// Polish was asked for, and the server's polish model failed or ran
    /// out of time, so the text went in unpolished.
    polish_failed: bool,
}

/// Where a finished dictation went, so the pill can say what the user has to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum DictationDelivery {
    /// Inserted at the cursor (and also left on the clipboard).
    Inserted,
    /// On the clipboard, as asked: insert at cursor is off, or the preview took it.
    Copied,
    /// Insertion was wanted but did not happen: the text is on the clipboard to paste by hand.
    InsertFailed,
    /// The clipboard write failed: the text is only in History and Notes.
    NotCopied,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DictationOutcome {
    transcript: String,
    delivery: DictationDelivery,
    /// The tailnet server failed, so this computer transcribed the text.
    fell_back: bool,
    /// Polish was asked for, and the server's polish model failed or ran
    /// out of time, so the text went in unpolished.
    polish_failed: bool,
}

/// Backend enforcement of the recording cap. The frontend stops recordings on
/// its own timer; if the webview is wedged, this thread commits the dictation
/// through the real stop pipeline so capture can never silently run forever.
fn start_max_duration_watchdog(app: AppHandle, dictation: u64, max_recording_seconds: u16) {
    thread::Builder::new()
        .name("max-recording-watchdog".to_string())
        .spawn(move || {
            thread::sleep(
                Duration::from_secs(u64::from(max_recording_seconds)) + MAX_DURATION_WATCHDOG_GRACE,
            );
            let services = app.state::<AppServices>();
            for attempt in 0..=MAX_DURATION_WATCHDOG_RETRIES {
                if !services.lifecycle(|lifecycle| lifecycle.is_recording(dictation)) {
                    return;
                }
                let still_recording = services
                    .audio
                    .lock()
                    .map(|audio| audio.is_recording())
                    .unwrap_or(false);
                if !still_recording {
                    // Capture ended outside the stop pipeline; nothing is live
                    // to stop, so the dictation is simply over. Checked again
                    // under the lock: a stop that has just begun finishing it
                    // stopped capture itself, and owns it now.
                    if services.lifecycle(|lifecycle| {
                        lifecycle.is_recording(dictation) && lifecycle.end(dictation)
                    }) {
                        emit_backend_event(
                            &app,
                            "warning",
                            format!("Dictation {dictation}: marked recording, but capture had already stopped"),
                        );
                    }
                    return;
                }
                if attempt == 0 {
                    emit_backend_event(
                        &app,
                        "warning",
                        format!(
                            "Dictation {dictation}: max recording duration reached; committing the dictation from the backend"
                        ),
                    );
                }
                let event = match perform_stop_and_transcribe(&app, &services) {
                    // Another stop holds the dictation; look again shortly.
                    Err(err) if err == FINISH_BUSY => {
                        thread::sleep(MAX_DURATION_WATCHDOG_RETRY);
                        continue;
                    }
                    Ok(outcome) => RecordingAutoStoppedEvent {
                        dictation_id: dictation,
                        committed: true,
                        message: "Recording hit the maximum duration and was transcribed".to_string(),
                        delivery: Some(outcome.delivery),
                        fell_back: outcome.fell_back,
                        polish_failed: outcome.polish_failed,
                    },
                    Err(err) => RecordingAutoStoppedEvent {
                        dictation_id: dictation,
                        committed: false,
                        message: format!(
                            "Recording hit the maximum duration but could not be transcribed: {err}"
                        ),
                        delivery: None,
                        fell_back: false,
                        polish_failed: false,
                    },
                };
                let _ = app.emit("recording-auto-stopped", event);
                return;
            }
            // Something other than a stop (a settings save, a model removal,
            // host pairing) has held the dictation lock all this time. Capture
            // must not run on: claim the recording so no other stop finishes
            // it, stop capture now, keep the audio, and commit it once the
            // lock is free.
            let Some(signals) =
                services.lifecycle(|lifecycle| lifecycle.claim_for_stop(dictation))
            else {
                return;
            };
            let captured = services
                .audio
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .stop();
            emit_backend_event(
                &app,
                "warning",
                format!(
                    "Dictation {dictation}: capture stopped at its maximum length while another task held the dictation; it will be transcribed once that task ends"
                ),
            );
            let _operation = services
                .operation
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Still ours under the lock (a cancel meanwhile ends it): only then may it
            // use the stream to the server.
            if services.lifecycle(|lifecycle| lifecycle.active())
                != Some((dictation, dictation_lifecycle::Phase::Finishing))
            {
                emit_backend_event(
                    &app,
                    "info",
                    format!("Dictation {dictation} ended while it waited to be committed; dropped"),
                );
                return;
            }
            let result = finish_dictation(&app, &services, dictation, &signals, Some(captured));
            let _ = app.emit(
                "recording-auto-stopped",
                RecordingAutoStoppedEvent {
                    dictation_id: dictation,
                    committed: result.is_ok(),
                    message: match &result {
                        Ok(_) => "Recording hit the maximum duration and was transcribed".to_string(),
                        Err(err) => format!(
                            "Recording hit the maximum duration but could not be transcribed: {err}"
                        ),
                    },
                    fell_back: result.as_ref().is_ok_and(|outcome| outcome.fell_back),
                    polish_failed: result.as_ref().is_ok_and(|outcome| outcome.polish_failed),
                    delivery: result.ok().map(|outcome| outcome.delivery),
                },
            );
        })
        .ok();
}

#[tauri::command]
async fn stop_and_transcribe(app: AppHandle) -> Result<DictationOutcome, String> {
    tauri::async_runtime::spawn_blocking(move || {
        perform_stop_and_transcribe(&app, &app.state::<AppServices>())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The error a stop returns while another stop already holds the dictation.
const FINISH_BUSY: &str = "Dictation is already finishing";
/// The error a dictation ends with when it passes its finishing deadline.
const FINISH_TIMED_OUT: &str = "Transcription took too long and was stopped. Please try again.";
/// How often the finishing deadline looks at whether its dictation is done.
const FINISHING_DEADLINE_POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DictationTimedOutEvent {
    dictation_id: u64,
    message: String,
}

/// The full dictation commit pipeline. Free of the command layer so both the
/// `stop_and_transcribe` command and the max-duration watchdog can run it.
fn perform_stop_and_transcribe(
    app: &AppHandle,
    services: &AppServices,
) -> Result<DictationOutcome, String> {
    let _operation = services
        .operation
        .try_lock()
        .map_err(|_| FINISH_BUSY.to_string())?;
    let finishing = services.lifecycle(|lifecycle| lifecycle.begin_finishing());
    let dictation = finishing.id;
    emit_backend_event(
        app,
        "info",
        if finishing.tracked {
            format!("Dictation {dictation}: stopping")
        } else {
            format!("Dictation {dictation}: stop requested with no recording tracked")
        },
    );
    finish_dictation(app, services, dictation, &finishing.signals, None)
}

/// Commits dictation `dictation` and ends it, with the operation lock held.
/// `captured` is audio the watchdog already stopped; otherwise capture is
/// stopped here.
fn finish_dictation(
    app: &AppHandle,
    services: &AppServices,
    dictation: u64,
    signals: &DictationSignals,
    captured: Option<Result<Recording, String>>,
) -> Result<DictationOutcome, String> {
    let result = commit_dictation(app, services, dictation, signals, captured);
    let (ended_by, was_current) = services.lifecycle(|lifecycle| {
        (lifecycle.end_reason(dictation), lifecycle.end(dictation))
    });
    if !was_current {
        emit_backend_event(
            app,
            "warning",
            format!("Dictation {dictation}: was no longer current when its stop returned"),
        );
    }
    match result {
        Ok(outcome) => {
            emit_backend_event(app, "info", format!("Dictation {dictation}: delivered"));
            Ok(outcome)
        }
        Err(_) if ended_by == Some(EndReason::TimedOut) => {
            emit_backend_event(
                app,
                "error",
                format!("Dictation {dictation}: ended after passing its finishing deadline"),
            );
            Err(FINISH_TIMED_OUT.to_string())
        }
        Err(err) => {
            emit_backend_event(app, "info", format!("Dictation {dictation}: ended: {err}"));
            Err(err)
        }
    }
}

/// The commit pipeline for dictation `dictation`, with the operation lock
/// held. Its work watches `signals`, never another dictation's.
fn commit_dictation(
    app: &AppHandle,
    services: &AppServices,
    dictation: u64,
    signals: &DictationSignals,
    captured: Option<Result<Recording, String>>,
) -> Result<DictationOutcome, String> {
    invalidate_previews(services);
    let cursor_session = {
        // Plain data: a poisoned lock must not stop the recording stopping.
        let mut snapshot = services
            .cursor_snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if snapshot.phase == live_preview::Phase::Recording {
            snapshot.finishing();
            let _ = app.emit("cursor-preview-state", &*snapshot);
        }
        snapshot.session_id
    };
    let mut cursor_guard = CursorSessionGuard::new(app, cursor_session);

    let trace = services.debug_trace.lock().ok().and_then(|mut t| t.take());
    let format_decision = format_context::end_recording(&services.format_session);
    let settings = match services.settings_snapshot() {
        Ok(settings) => settings,
        Err(err) => {
            // Without settings the recording cannot be finished, but it must
            // still end: a stop never leaves the microphone live.
            abort_live_recording(app, services, dictation, "warning", &err);
            return Err(err);
        }
    };
    let recording = match captured {
        Some(captured) => validate_stopped_recording(app, services, &settings, captured)?,
        None => stop_and_validate_recording(app, services, &settings)?,
    };
    let stats = recording.stats();
    start_finishing_deadline(
        app.clone(),
        dictation,
        dictation_lifecycle::finishing_deadline(
            settings.transcription_location != TranscriptionLocation::Local,
            settings.remote_timeout_seconds,
            stats.duration_seconds,
        ),
    );
    let released_at = std::time::Instant::now();
    // The focused field is read once, now, while the server finishes the
    // audio, rather than in up to three serial reads after it.
    #[cfg(target_os = "macos")]
    let focused_read = start_focused_read(&settings);

    // The text goes to whichever app is in front at release, so the last
    // request frame names that app and the format decided for it.
    let destination = frontmost_destination();
    let format_record = settings.polish_enabled.then(|| match &destination {
        Some(destination) => format_decision.for_target(&destination.bundle_id),
        None => format_decision.clone(),
    });

    // Context awareness: one budgeted read of the text around the caret. The
    // server's polish model reads it, and the paste adapts its casing and
    // spacing to it. Any failure means no context.
    #[cfg(target_os = "macos")]
    let mut focused_read = focused_read
        .recv_timeout(Duration::from_millis(200))
        .ok()
        .flatten();
    #[cfg(target_os = "macos")]
    let caret_context = focused_read.as_mut().and_then(|read| read.caret.take());
    #[cfg(not(target_os = "macos"))]
    let caret_context: Option<bark_core::cursor::CaretContext> = None;
    if let Some(trace) = &trace {
        trace.event("accessibility-caret", serde_json::json!({"enabled":settings.context_awareness,"status":if !settings.context_awareness { "disabled" } else if caret_context.is_some() { "read" } else { "unavailable-excluded-or-timeout" },"before":caret_context.as_ref().map(|c|&c.before),"afterChar":caret_context.as_ref().and_then(|c|c.after_char),"sentToServer":"The text before the caret and the character after it."}));
    }

    let mut last = destination_options(
        &settings,
        destination.as_ref(),
        format_record.as_ref().map(|decision| decision.format),
    );
    if let Some(caret) = &caret_context {
        let before: Vec<char> = caret.before.chars().collect();
        let keep = before.len().min(host_protocol::MAX_CONTEXT_CHARS);
        last.text_before = Some(before[before.len() - keep..].iter().collect());
        last.text_after = caret.after_char.map(String::from);
    }
    emit_backend_event(
        app,
        "info",
        format!(
            "Dictation {dictation}: finishing on {}",
            location_id(settings.transcription_location)
        ),
    );
    let ServerFinish {
        answer,
        fell_back,
        skipped,
    } = finish_on_server(app, services, dictation, &settings, &recording, last, signals)?;
    if signals.is_cancelled() {
        return Err(host_client::CANCELLED.into());
    }
    let location = if fell_back {
        TranscriptionLocation::Local
    } else {
        settings.transcription_location
    };
    if skipped {
        emit_backend_event(
            app,
            "info",
            format!("Dictation {dictation}: polish skipped; inserting the text without it"),
        );
    }
    let raw_transcript = answer.raw_text.clone();
    if raw_transcript.trim().is_empty() {
        emit_backend_event(app, "warning", "The server heard no words");
        return Err("No speech detected".to_string());
    }
    if let Some(trace) = &trace {
        trace.event("server-answer", serde_json::json!({"rawText":answer.raw_text,"cleanedText":answer.cleaned_text,"polishedText":answer.polished_text,"text":answer.text,"steps":answer.steps,"timings":answer.timings,"backend":answer.backend,"model":answer.model,"superMode":answer.super_mode,"fellBack":fell_back,"polishFailed":answer.polish_failed,"polishSkipped":skipped,"droppedStreamFrames":stats.dropped_stream_frames}));
    }
    if !skipped {
        emit_backend_event(
            app,
            "info",
            format!(
                "Dictation {dictation}: answered by {} ({}) in {} ms: {}",
                answer.model,
                answer.backend,
                answer.timings.total_ms,
                answer.steps.join(", ")
            ),
        );
    }
    if answer.polish_failed {
        emit_backend_event(
            app,
            "warning",
            format!("Dictation {dictation}: polish failed; the text went in without it"),
        );
    }
    let polished = answer.polished_text.is_some();
    let transcript = answer.text.clone();
    // Written after the text is delivered, but timed now: total_ms ends when
    // the text is ready for insertion.
    let history_entry = NewTranscriptHistoryItem {
        text: transcript.clone(),
        backend: answer.backend.clone(),
        super_mode: super_mode::outcome_from_response(&answer),
        location: location_id(location).to_string(),
        duration_seconds: stats.duration_seconds,
        polished,
        // "Undo AI edit" yields what the person would have got with polish
        // off: the speech model's text with their own rules applied.
        raw_text: polished.then(|| answer.cleaned_text.clone()),
        timings: Some(transcript_history::DictationTimings {
            transcribe_ms: answer.timings.transcribe_ms,
            // Only this computer's speech model can be timed, and only on
            // the stream, where it runs in this process.
            speech_model_ms: if location == TranscriptionLocation::Local && !fell_back {
                transcription::speech_model_busy_ms()
            } else {
                0
            },
            polish_ms: answer.timings.polish_ms,
            total_ms: released_at.elapsed().as_millis() as u64,
        }),
        format: format_record,
        app_name: destination
            .as_ref()
            .map(|destination| destination.name.clone()),
        // A skipped dictation never got the answer that names the model.
        model: (!answer.model.is_empty()).then(|| answer.model.clone()),
    };

    #[cfg(target_os = "macos")]
    let will_insert_at_cursor = settings.insert_at_cursor && !transcript.is_empty();

    // Context awareness Phase A: when we are about to paste and the caret
    // situation is known, adapt leading capitalization and spacing to it.
    // Otherwise the clipboard text is byte-identical to today's behavior.
    #[cfg(target_os = "macos")]
    let clipboard_text = match caret_context.as_ref() {
        Some(context) if will_insert_at_cursor => {
            bark_core::cursor::adjust_for_caret(&transcript, context, &settings.vocabulary_hints)
        }
        _ => transcript_clipboard_text(&transcript),
    };
    #[cfg(not(target_os = "macos"))]
    let clipboard_text = transcript_clipboard_text(&transcript);

    if signals.is_cancelled() {
        return Err("Transcription was cancelled".into());
    }
    // From here the text is delivered: a cancel or the deadline can no longer
    // end this dictation, and one that already has is not delivered.
    if services
        .lifecycle(|lifecycle| lifecycle.begin_delivery(dictation))
        .is_err()
    {
        return Err("Transcription was cancelled".into());
    }
    // Only the macOS edit watcher attaches edits to the kept dictation.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    // A skipped dictation is not kept for training: the speech model's own
    // words never came, so its texts would be wrong.
    let capture_id = if skipped {
        None
    } else {
        training_capture::capture_dictation(
            app,
            &settings,
            &recording,
            training_capture::DictationTexts {
                speech_model: &answer.model,
                raw: &raw_transcript,
                polished: answer.polished_text.as_deref(),
                final_text: clipboard_text.trim_end(),
            },
            destination
                .as_ref()
                .map_or("other", |destination| destination.category.id()),
        )
    };
    // A clipboard failure must not lose the dictation: it skips insertion (a paste would
    // insert whatever was on the clipboard before) and the stores below still keep it.
    let delivery = match services.clipboard.write_text(&clipboard_text) {
        #[cfg(target_os = "macos")]
        Ok(()) if will_insert_at_cursor && !cursor_preview::is_claimed(cursor_session) => {
            // The target field as read at release, so the edit watcher knows
            // what surrounded the dictation. If the user has switched apps
            // since, it is read again now.
            let (watched_field, element) = match focused_read {
                Some(read) if macos_ax::frontmost_pid() == Some(read.pid) => {
                    (edit_watch::prepared(read.field), read.info)
                }
                _ => (edit_watch::prepare(&settings), None),
            };
            if deliver_transcript_at_cursor(
                app,
                &clipboard_text,
                settings.accessibility_insert,
                element,
            ) {
                edit_watch::arm(
                    app,
                    watched_field,
                    edit_watch::Dictation {
                        inserted: clipboard_text.clone(),
                        raw: raw_transcript.clone(),
                        speech_model: answer.model.clone(),
                        capture_id: capture_id.clone(),
                    },
                );
                DictationDelivery::Inserted
            } else {
                DictationDelivery::InsertFailed
            }
        }
        Ok(()) => {
            #[cfg(target_os = "macos")]
            let message = if cursor_preview::is_claimed(cursor_session) {
                "Insert skipped because the preview was claimed for editing; transcript is on the clipboard"
            } else {
                "Transcript copied to clipboard"
            };
            #[cfg(not(target_os = "macos"))]
            let message = "Transcript copied to clipboard";
            emit_backend_event(app, "info", message);
            DictationDelivery::Copied
        }
        Err(err) => {
            emit_backend_event(
                app,
                "warning",
                format!("Could not copy the transcript ({err}); it is saved in History and Notes"),
            );
            DictationDelivery::NotCopied
        }
    };

    // The stores below are written only once the text is delivered (or could not be), so
    // they never delay it, and are best-effort: the dictation already succeeded.
    let stored_item = services
        .transcript_history
        .lock()
        .map_err(|_| "Transcript history service lock failed".to_string())
        .and_then(|mut history| history.add(history_entry));
    match &stored_item {
        Ok(item) => {
            let _ = app.emit(
                "transcript-history-updated",
                TranscriptHistoryUpdatedEvent { item: item.clone() },
            );
        }
        Err(err) => emit_backend_event(
            app,
            "warning",
            format!("Could not save the transcript to history: {err}"),
        ),
    }

    // One stats write per dictation: the totals plus, for a dictation kept in
    // history, the zero-edit record later edit signals (undo, delete, new
    // correction, quick re-dictation) attribute to.
    let word_count = transcript.split_whitespace().count() as u64;
    let completed = stored_item
        .as_ref()
        .ok()
        .map(|item| (item.id.as_str(), polished, transcript.chars().count() as u32));
    if let Err(err) = services
        .usage_stats
        .lock()
        .map_err(|_| "Usage stats service lock failed".to_string())
        .and_then(|mut usage_stats| {
            usage_stats.record_dictation(
                word_count,
                stats.duration_seconds,
                completed,
                current_epoch_seconds(),
            )
        })
    {
        emit_backend_event(
            app,
            "warning",
            format!("Could not update usage stats: {err}"),
        );
    }

    // Refresh dashboards only after this dictation is in the durable totals.
    let _ = app.emit("usage-stats-updated", ());

    // Save to the durable notes library (also best-effort), then notify the
    // home window so the Notes screen refreshes live.
    match save_note(services, transcript.clone(), stats.duration_seconds) {
        Ok(note) => {
            if let Some(trace) = &trace {
                let metadata = trace.finish(
                    &raw_transcript,
                    answer
                        .polished_text
                        .as_deref()
                        .unwrap_or(&answer.cleaned_text),
                    &transcript,
                    &clipboard_text,
                );
                let saved = services
                    .notes
                    .lock()
                    .map_err(|e| e.to_string())
                    .and_then(|notes| notes.attach_metadata(&note.id, &metadata));
                if let Err(err) = saved {
                    emit_backend_event(
                        app,
                        "warning",
                        format!("Note saved but debug metadata could not be saved: {err}"),
                    );
                }
            }
            let _ = app.emit("notes-updated", &note);
        }
        Err(err) => emit_backend_event(app, "warning", format!("Could not save note: {err}")),
    }

    update_cursor_snapshot(app, |s| {
        s.full_text(cursor_session, &transcript, true, polished)
    });
    cursor_guard.keep_visible = true;
    let cursor_app = app.clone();
    thread::spawn(move || {
        // A short glance, then hide unless the reader is hovering or has
        // claimed the box to edit. Claim has no deadline; hover lasts until
        // they leave. Accidental hover at complete is ignored by the frontend.
        thread::sleep(CURSOR_PREVIEW_LINGER);
        while cursor_preview::is_claimed(cursor_session)
            || cursor_preview::is_interacting(cursor_session)
        {
            thread::sleep(Duration::from_millis(200));
        }
        hide_cursor_session(&cursor_app, cursor_session);
    });
    Ok(DictationOutcome {
        transcript,
        delivery,
        fell_back,
        polish_failed: answer.polish_failed,
    })
}

/// Delivers the freshly copied transcript into whichever app the user is
/// dictating into, via the three-tier pattern (AX insert → ⌘V →
/// AppleScript; see `insertion.rs` for why tiers are chosen by
/// pre-condition and never verified-and-retried). AX insert is only
/// considered when the user opted into `accessibility_insert`. Skipped when one of our
/// own windows is focused (the paste would land in Bark itself);
/// every other failure is surfaced as a backend event because the user is
/// otherwise left wondering why no text appeared.
///
/// The transcript always stays on the clipboard afterwards — paste or no
/// paste — so the user can paste the same dictation into multiple targets.
/// Returns whether an insertion was made (not verified, like the tiers).
#[cfg(target_os = "macos")]
/// `element` is the insertion facts already read for the focused element, if
/// any; without them they are read here.
fn deliver_transcript_at_cursor(
    app: &AppHandle,
    text: &str,
    accessibility_insert: bool,
    element: Option<insertion::FocusedElementInfo>,
) -> bool {
    use insertion::InsertionTier;

    let our_window_focused = app
        .webview_windows()
        .values()
        .any(|window| window.is_focused().unwrap_or(false));
    if our_window_focused {
        emit_backend_event(
            app,
            "info",
            "Insert at cursor skipped while a Bark window is focused; transcript is on the clipboard",
        );
        return false;
    }

    let bundle_id = macos_input::frontmost_app().map(|frontmost| frontmost.bundle_id);
    // Without a focused element the tier choice never picks AX insertion.
    let element = if accessibility_insert {
        element.or_else(|| with_ax_timeout(macos_ax::focused_element_info).flatten())
    } else {
        None
    };
    let tier = insertion::choose_insertion_tier(bundle_id.as_deref(), element.as_ref());

    if tier == InsertionTier::AxInsert {
        let text_for_ax = text.to_string();
        match with_ax_timeout(move || macos_ax::ax_insert_text(&text_for_ax)) {
            Some(Ok(())) => {
                // Success is trusted: no fallback, no verification read-back.
                emit_backend_event(
                    app,
                    "info",
                    format!(
                        "Transcript inserted via {} and kept on the clipboard",
                        InsertionTier::AxInsert.label()
                    ),
                );
                return true;
            }
            Some(Err(code)) => {
                // A returned AX error means nothing was inserted — falling
                // through to ⌘V cannot double-insert.
                emit_backend_event(
                    app,
                    "info",
                    format!("AX insertion declined (AXError {code}); using ⌘V"),
                );
            }
            None => {
                // Timeout = unknown state. Falling back could double-insert,
                // so we stop here; the transcript is on the clipboard.
                emit_backend_event(
                    app,
                    "warning",
                    "AX insertion timed out; not retrying to avoid a double paste — transcript is on the clipboard",
                );
                return false;
            }
        }
    }

    // Both remaining tiers synthesize ⌘V, which a still-held shortcut
    // modifier would turn into a different keystroke.
    if let Err(err) = macos_input::wait_for_modifier_release(Duration::from_millis(1500)) {
        emit_backend_event(
            app,
            "warning",
            format!("Insert at cursor skipped: {err}; transcript is on the clipboard"),
        );
        return false;
    }

    if tier == InsertionTier::AppleScript {
        return match applescript_paste_keystroke() {
            Ok(()) => {
                emit_backend_event(
                    app,
                    "info",
                    format!(
                        "Transcript inserted via {} and kept on the clipboard",
                        InsertionTier::AppleScript.label()
                    ),
                );
                true
            }
            Err(err) => {
                emit_backend_event(
                    app,
                    "warning",
                    format!("AppleScript insertion failed ({err}); transcript is on the clipboard"),
                );
                false
            }
        };
    }

    match macos_input::paste_clipboard_at_cursor() {
        Ok(()) => {
            emit_backend_event(
                app,
                "info",
                format!(
                    "Transcript inserted via {} and kept on the clipboard",
                    InsertionTier::CmdV.label()
                ),
            );
            true
        }
        Err(err) => {
            emit_backend_event(
                app,
                "warning",
                format!("Insert at cursor failed ({err}); transcript is on the clipboard"),
            );
            false
        }
    }
}

/// Tier 3: a System Events keystroke for apps that ignore HID-posted
/// CGEvents. First use per machine triggers the macOS Automation permission
/// prompt — acceptable because this tier only fires for bundles in
/// `insertion::PREFER_APPLESCRIPT`, which starts empty.
#[cfg(target_os = "macos")]
fn applescript_paste_keystroke() -> Result<(), String> {
    let output = std::process::Command::new("osascript")
        .arg("-e")
        .arg(r#"tell application "System Events" to keystroke "v" using command down"#)
        .output()
        .map_err(|err| format!("could not run osascript: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn transcript_clipboard_text(transcript: &str) -> String {
    let trimmed = transcript.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed} ")
    }
}

#[cfg(test)]
mod tests {
    use super::{pill_window_bounds, transcript_clipboard_text, DictationDelivery, DictationOutcome};

    #[test]
    fn dictation_outcome_names_the_delivery_for_the_pill() {
        let outcome = |delivery| {
            serde_json::to_value(DictationOutcome {
                transcript: "Hello.".to_string(),
                delivery,
                fell_back: delivery == DictationDelivery::Copied,
                polish_failed: delivery == DictationDelivery::Inserted,
            })
            .unwrap()
        };
        assert_eq!(
            outcome(DictationDelivery::InsertFailed),
            serde_json::json!({"transcript": "Hello.", "delivery": "insertFailed", "fellBack": false, "polishFailed": false})
        );
        assert_eq!(outcome(DictationDelivery::Copied)["fellBack"], true);
        assert_eq!(outcome(DictationDelivery::Inserted)["polishFailed"], true);
        assert_eq!(
            outcome(DictationDelivery::NotCopied)["delivery"],
            "notCopied"
        );
        assert_eq!(outcome(DictationDelivery::Inserted)["delivery"], "inserted");
        assert_eq!(outcome(DictationDelivery::Copied)["delivery"], "copied");
    }

    #[test]
    fn recording_pill_has_no_room_for_key_hints() {
        // Only the dog, the timer, the meter and finish: narrower than the transcribing pill.
        let (recording, _) = pill_window_bounds("recording").unwrap();
        let (transcribing, _) = pill_window_bounds("transcribing").unwrap();
        assert!(recording < transcribing);
    }

    #[test]
    fn notice_pill_is_wider_than_the_copied_flash() {
        let (copied, _) = pill_window_bounds("copied").unwrap();
        let (notice, height) = pill_window_bounds("notice").unwrap();
        assert!(notice > copied);
        assert_eq!(height, 46.0);
    }

    #[test]
    fn transcript_clipboard_text_adds_single_trailing_space() {
        assert_eq!(
            transcript_clipboard_text("First recording."),
            "First recording. "
        );
        assert_eq!(
            transcript_clipboard_text("First recording.   "),
            "First recording. "
        );
    }

    #[test]
    fn transcript_clipboard_text_preserves_empty_transcript() {
        assert_eq!(transcript_clipboard_text("   "), "");
    }
}

/// Stop audio capture and reject recordings that are too short or silent.
/// Shared by the dictation commit path and the speed test so neither forks the
/// validation. On rejection the stream to the server is dropped.
fn stop_and_validate_recording(
    app: &AppHandle,
    services: &AppServices,
    settings: &Settings,
) -> Result<Recording, String> {
    let stopped = services
        .audio
        .lock()
        .map_err(|_| "Audio service lock failed".to_string())?
        .stop();
    validate_stopped_recording(app, services, settings, stopped)
}

/// `stop_and_validate_recording` for capture that is already stopped.
fn validate_stopped_recording(
    app: &AppHandle,
    services: &AppServices,
    settings: &Settings,
    stopped: Result<Recording, String>,
) -> Result<Recording, String> {
    let recording = match stopped {
        Ok(recording) => recording,
        Err(err) => {
            cancel_dictation_stream(services);
            return Err(err);
        }
    };

    // Played on confirmed capture stop — before validation, because the user
    // action being acknowledged is "recording ended", not "transcript OK".
    if settings.interaction_sounds {
        play_interaction_sound(InteractionSound::RecordingStop);
    }

    let stats = recording.stats();
    emit_backend_event(
        app,
        "info",
        format!(
            "Recording stopped: {:.2}s, peak {:.4}, rms {:.4}, dropped stream frames {}",
            stats.duration_seconds, stats.peak, stats.rms, stats.dropped_stream_frames
        ),
    );

    if stats.dropped_stream_frames > 0 {
        emit_backend_event(
            app,
            "warning",
            format!(
                "{} audio frames were dropped from the stream; the text may be missing words",
                stats.dropped_stream_frames,
            ),
        );
    }

    if stats.duration_seconds < MIN_RECORDING_SECONDS {
        emit_backend_event(app, "warning", "Recording rejected as too short");
        cancel_dictation_stream(services);
        return Err("Recording was too short".to_string());
    }

    if stats.rms < SILENCE_RMS_THRESHOLD && stats.peak < SILENCE_PEAK_THRESHOLD {
        emit_backend_event(
            app,
            "warning",
            format!(
                "Recording rejected as silence: peak {:.4}, rms {:.4}",
                stats.peak, stats.rms
            ),
        );
        cancel_dictation_stream(services);
        return Err("No speech detected - raise input gain or change microphone".to_string());
    }

    // Background sound with no speech in it is caught by the server's own
    // speech detection, which answers with no words.
    Ok(recording)
}

fn stop_side_effect_free_test_capture(
    app: &AppHandle,
    services: &AppServices,
) -> Result<SpeedTestCapture, String> {
    let _operation = services
        .operation
        .try_lock()
        .map_err(|_| FINISH_BUSY.to_string())?;
    let finishing = services.lifecycle(|lifecycle| lifecycle.begin_finishing());
    let result = finish_test_capture(app, services, finishing.id, &finishing.signals);
    services.lifecycle(|lifecycle| lifecycle.end(finishing.id));
    result
}

fn finish_test_capture(
    app: &AppHandle,
    services: &AppServices,
    dictation: u64,
    signals: &DictationSignals,
) -> Result<SpeedTestCapture, String> {
    invalidate_previews(services);

    let settings = match services.settings_snapshot() {
        Ok(settings) => settings,
        Err(err) => {
            abort_live_recording(app, services, dictation, "warning", &err);
            return Err(err);
        }
    };

    let recording = stop_and_validate_recording(app, services, &settings)?;
    let stats = recording.stats();

    let started = std::time::Instant::now();
    // The tests score the speech model's own words, so nothing is polished.
    let last = TranscriptionOptions {
        polish: Some(false),
        ..TranscriptionOptions::default()
    };
    // Nothing is polished, so the pill never offers Skip here.
    let ServerFinish { answer, .. } =
        finish_on_server(app, services, dictation, &settings, &recording, last, signals)?;
    let transcribe_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;

    Ok(build_capture_result(
        &answer,
        stats.duration_seconds,
        transcribe_ms,
    ))
}

/// The speed test's speaking leg. Reuses the real capture + transcription path
/// (started via `start_recording`) but commits nothing — no clipboard, history,
/// notes, usage stats, or speed-test result persistence — so a benchmark run
/// never pollutes real data.
#[tauri::command]
async fn stop_speed_test_capture(app: AppHandle) -> Result<SpeedTestCapture, String> {
    run_blocking(app, stop_side_effect_free_test_capture).await
}

/// The voice accuracy test capture. This intentionally shares the same
/// side-effect-free path as the speed test while exposing a command name that
/// does not imply speed-test result persistence.
#[tauri::command]
async fn stop_voice_test_capture(app: AppHandle) -> Result<SpeedTestCapture, String> {
    run_blocking(app, stop_side_effect_free_test_capture).await
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpeedTestResultInput {
    typing_wpm: u32,
    speaking_wpm: u32,
    multiplier: f32,
    accuracy: u32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpeedTestOutcome {
    summary: SpeedTestSummary,
    is_best: bool,
}

#[tauri::command]
async fn save_speed_test_result(
    app: AppHandle,
    input: SpeedTestResultInput,
) -> Result<SpeedTestOutcome, String> {
    let record = SpeedTestRecord {
        typing_wpm: input.typing_wpm,
        speaking_wpm: input.speaking_wpm,
        multiplier: input.multiplier,
        accuracy: input.accuracy,
        recorded_at: current_epoch_seconds(),
    };
    run_blocking(app, move |_, services| {
        let (summary, is_best) = services
            .speed_test
            .lock()
            .map_err(|_| "Speed test service lock failed".to_string())?
            .record(record)?;
        Ok(SpeedTestOutcome { summary, is_best })
    })
    .await
}

#[tauri::command]
fn get_speed_test_summary(services: State<'_, AppServices>) -> Result<SpeedTestSummary, String> {
    services
        .speed_test
        .lock()
        .map_err(|_| "Speed test service lock failed".to_string())
        .map(|service| service.summary())
}

#[tauri::command]
async fn set_measured_typing_wpm(app: AppHandle, wpm: f64) -> Result<UsageStatsSummary, String> {
    run_blocking(app, move |app, services| {
        let summary = {
            let mut service = services
                .usage_stats
                .lock()
                .map_err(|_| "Usage stats service lock failed".to_string())?;
            service.set_measured_typing_wpm(wpm)?;
            service.summary(current_epoch_seconds())
        };
        let _ = app.emit("usage-stats-updated", &summary);
        Ok(summary)
    })
    .await
}

fn save_note(services: &AppServices, text: String, duration_seconds: f32) -> Result<Note, String> {
    services
        .notes
        .lock()
        .map_err(|_| "Notes service lock failed".to_string())?
        .add(NewNote {
            text,
            duration_seconds,
        })
}

fn current_epoch_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// Plays an interaction sound on demand (the Settings screen's preview when
/// the toggle is switched on). Deliberately ignores the interaction-sounds
/// setting: the user just asked to hear it.
#[tauri::command]
fn preview_interaction_sound(sound: String) -> Result<(), String> {
    match sound.as_str() {
        "recording-start" => play_interaction_sound(InteractionSound::RecordingStart),
        "recording-stop" => play_interaction_sound(InteractionSound::RecordingStop),
        other => return Err(format!("Unknown interaction sound: {other}")),
    }
    Ok(())
}

/// Cancels dictation `dictation_id` (or, with none given, whichever one is
/// current) in any state: a live recording is discarded, a finishing one is
/// stopped at its next check and its result dropped. A cancel meant for an
/// earlier dictation is ignored, so a late one cannot end the next recording.
#[tauri::command]
async fn cancel_transcription(app: AppHandle, dictation_id: Option<u64>) -> Result<(), String> {
    run_blocking(app, move |app, services| {
        cancel_dictation(app, services, dictation_id);
        Ok(())
    })
    .await
}

/// How long a cancel of a live recording waits for the operation lock.
const CANCEL_WAIT_FOR_LOCK: Duration = Duration::from_secs(3);

fn cancel_dictation(app: &AppHandle, services: &AppServices, requested: Option<u64>) {
    // A live recording is torn down under the operation lock, so no stop or
    // start can slip in between the decision and the teardown and have its
    // resources discarded instead. A finishing dictation holds that lock
    // itself, so it is reached through its own signals and resources.
    let wants_recording = || {
        services.lifecycle(|lifecycle| {
            matches!(lifecycle.active(), Some((id, Phase::Recording)) if requested.is_none_or(|r| r == id))
        })
    };
    let mut operation = None;
    if wants_recording() {
        let deadline = Instant::now() + CANCEL_WAIT_FOR_LOCK;
        while operation.is_none() && wants_recording() && Instant::now() < deadline {
            operation = match services.operation.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    thread::sleep(Duration::from_millis(20));
                    None
                }
            };
        }
    }
    let (decision, resources) = services.lifecycle(|lifecycle| {
        let decision = lifecycle.request_cancel(requested);
        let resources = matches!(decision, CancelDecision::Finishing(_))
            .then(|| take_finishing_resources(services));
        (decision, resources)
    });
    match decision {
        CancelDecision::Ignore(why) => emit_backend_event(
            app,
            "info",
            match requested {
                Some(id) => format!("Cancel for dictation {id} ignored: {why}"),
                None => format!("Cancel ignored: {why}"),
            },
        ),
        CancelDecision::Recording(id) => {
            if operation.is_none() {
                emit_backend_event(
                    app,
                    "warning",
                    format!("Dictation {id}: another task held the dictation; cancelling the recording anyway"),
                );
            }
            abort_live_recording(app, services, id, "info", "cancelled while recording");
            services.lifecycle(|lifecycle| lifecycle.end(id));
        }
        CancelDecision::Finishing(id) => {
            if let Some(resources) = resources {
                resources.release(app);
            }
            emit_backend_event(
                app,
                "info",
                format!("Dictation {id}: transcription cancellation requested"),
            );
        }
    }
    drop(operation);
}

/// What a finishing dictation holds that a cancel or the deadline must stop,
/// taken together with the decision under the lifecycle lock. While that lock
/// says the dictation is finishing, it still holds the operation lock, so no
/// new recording can have replaced any of these.
struct FinishingResources {
    cursor_session: u64,
    format_session: Option<Arc<format_context::FormatSession>>,
}

/// Drops the finishing dictation's live text, and
/// returns what is left to release once the lifecycle lock is free. Call
/// only inside `AppServices::lifecycle`, together with the decision.
fn take_finishing_resources(services: &AppServices) -> FinishingResources {
    // The finish itself stops waiting for the server once the dictation's
    // signals are set, and drops its stream.
    invalidate_previews(services);
    FinishingResources {
        cursor_session: services
            .cursor_snapshot
            .lock()
            .map(|s| s.session_id)
            .unwrap_or(0),
        format_session: format_context::current_session(&services.format_session),
    }
}

impl FinishingResources {
    fn release(self, app: &AppHandle) {
        hide_cursor_session(app, self.cursor_session);
        if let Some(session) = self.format_session {
            session.stop();
        }
    }
}

/// Ends a live recording without transcribing it: the microphone is released
/// and the stream to the server dropped. Used by cancel, and by any stop path
/// that cannot go on, so no failure leaves the microphone live.
fn abort_live_recording(
    app: &AppHandle,
    services: &AppServices,
    dictation: u64,
    level: &'static str,
    reason: &str,
) {
    let was_live = {
        // Stopping is still right even if another thread panicked mid-update.
        let mut audio = services
            .audio
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let live = audio.is_recording();
        if live {
            let _ = audio.stop();
        }
        live
    };
    cancel_dictation_stream(services);
    invalidate_previews(services);
    let cursor_session = services
        .cursor_snapshot
        .lock()
        .map(|s| s.session_id)
        .unwrap_or(0);
    hide_cursor_session(app, cursor_session);
    format_context::end_recording(&services.format_session);
    emit_backend_event(
        app,
        level,
        format!(
            "Dictation {dictation}: {reason}; {}",
            if was_live {
                "the recording was discarded"
            } else {
                "no recording was live"
            }
        ),
    );
}

/// Sleeps while dictation `dictation` is finishing, for up to `wait`. True
/// when it is still finishing at the end.
fn still_finishing_after(services: &AppServices, dictation: u64, wait: Duration) -> bool {
    let started = Instant::now();
    loop {
        if services.lifecycle(|lifecycle| lifecycle.active()) != Some((dictation, Phase::Finishing))
        {
            return false;
        }
        let left = wait.saturating_sub(started.elapsed());
        if left.is_zero() {
            return true;
        }
        thread::sleep(FINISHING_DEADLINE_POLL.min(left));
    }
}

/// The last resort for a finish that hangs. Once `deadline` has passed with
/// dictation `dictation` still finishing, it ends with a clear error, and
/// the pill is told directly in case the stop never returns.
fn start_finishing_deadline(app: AppHandle, dictation: u64, deadline: Duration) {
    thread::Builder::new()
        .name("dictation-deadline".to_string())
        .spawn(move || {
            let services = app.state::<AppServices>();
            if !still_finishing_after(&services, dictation, deadline) {
                return;
            }
            let (expiry, resources) = services.lifecycle(|lifecycle| {
                let expiry = lifecycle.expire(dictation);
                let resources =
                    (expiry == Expiry::End).then(|| take_finishing_resources(&services));
                (expiry, resources)
            });
            if expiry == Expiry::NotCurrent {
                return;
            }
            if let Some(resources) = resources {
                resources.release(&app);
            }
            emit_backend_event(
                &app,
                "error",
                format!(
                    "Dictation {dictation}: transcription passed its {}s deadline and was stopped",
                    deadline.as_secs()
                ),
            );
            let _ = app.emit(
                "dictation-timed-out",
                DictationTimedOutEvent {
                    dictation_id: dictation,
                    message: FINISH_TIMED_OUT.to_string(),
                },
            );
        })
        .ok();
}

/// Run an Accessibility read on an abandoned thread with a hard timeout: AX
/// calls are cross-process IPC and can hang; recording start and paste must
/// never wait on a wedged app. A timed-out thread is left to finish (or hang)
/// on its own and its result is dropped.
#[cfg(target_os = "macos")]
fn start_focused_read(settings: &Settings) -> mpsc::Receiver<Option<macos_ax::FocusedRead>> {
    // Asked for only what the commit path will use, as the single reads were.
    let caret = settings.context_awareness;
    let field = settings.insert_at_cursor && (settings.learn_from_edits || settings.training_capture);
    let info = settings.insert_at_cursor && settings.accessibility_insert;
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("ax-focused-read".to_string())
        .spawn(move || {
            let _ = tx.send(macos_ax::read_focused(caret, field, info));
        });
    rx
}

#[cfg(target_os = "macos")]
fn with_ax_timeout<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("ax-context-read".to_string())
        .spawn(move || {
            let _ = tx.send(read());
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(200)).ok()
}

pub(crate) fn emit_backend_event(app: &AppHandle, level: &'static str, message: impl Into<String>) {
    let id = BACKEND_EVENT_ID.fetch_add(1, Ordering::SeqCst);
    let _ = app.emit(
        "backend-event",
        BackendLogEvent {
            id: format!("backend-{id}"),
            level,
            message: message.into(),
        },
    );
}

#[tauri::command]
fn set_cursor_preview_size(
    app: AppHandle,
    session_id: u64,
    height: f64,
    dark: Option<bool>,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    if !height.is_finite() {
        return Err("Invalid preview height".into());
    }
    let snapshot = services
        .cursor_snapshot
        .lock()
        .map_err(|_| "Cursor preview lock failed".to_string())?;
    if snapshot.session_id == session_id && snapshot.phase != live_preview::Phase::Idle {
        cursor_preview::resize(&app, session_id, height, dark.unwrap_or(false));
    }
    Ok(())
}

#[tauri::command]
fn set_cursor_preview_interacting(
    session_id: u64,
    active: bool,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    let snapshot = services
        .cursor_snapshot
        .lock()
        .map_err(|_| "Cursor preview lock failed".to_string())?;
    if snapshot.session_id == session_id && snapshot.phase != live_preview::Phase::Idle {
        cursor_preview::set_interacting(session_id, active);
    }
    Ok(())
}

#[tauri::command]
fn set_cursor_preview_claimed(
    app: AppHandle,
    session_id: u64,
    claimed: bool,
    services: State<'_, AppServices>,
) -> Result<(), String> {
    let snapshot = services
        .cursor_snapshot
        .lock()
        .map_err(|_| "Cursor preview lock failed".to_string())?;
    if snapshot.session_id == session_id && snapshot.phase != live_preview::Phase::Idle {
        cursor_preview::set_claimed(&app, session_id, claimed);
        if claimed {
            cursor_preview::set_interacting(session_id, true);
        }
    }
    Ok(())
}

#[tauri::command]
fn copy_cursor_preview_text(text: String, services: State<'_, AppServices>) -> Result<(), String> {
    services.clipboard.write_text(&text)
}

#[tauri::command]
fn get_cursor_preview_state(
    services: State<'_, AppServices>,
) -> Result<live_preview::Snapshot, String> {
    services
        .cursor_snapshot
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}
fn update_cursor_snapshot(
    app: &AppHandle,
    update: impl FnOnce(&mut live_preview::Snapshot) -> bool,
) {
    if let Ok(mut snapshot) = app.state::<AppServices>().cursor_snapshot.lock() {
        if update(&mut snapshot) {
            let _ = app.emit("cursor-preview-state", &*snapshot);
        }
    }
}
fn hide_cursor_session(app: &AppHandle, session: u64) {
    if let Ok(mut snapshot) = app.state::<AppServices>().cursor_snapshot.lock() {
        if snapshot.hide(session) {
            let _ = app.emit("cursor-preview-state", &*snapshot);
            cursor_preview::hide(app);
        }
    }
}
fn emit_transcript_preview(app: &AppHandle, preview: TranscriptPreviewEvent) {
    update_cursor_snapshot(app, |s| {
        s.preview(
            preview.session_id,
            preview.revision,
            &preview.text,
            preview.polished,
        )
    });
    let _ = app.emit("transcript-preview", preview);
}
struct CursorSessionGuard {
    app: AppHandle,
    session: u64,
    keep_visible: bool,
}
impl CursorSessionGuard {
    fn new(app: &AppHandle, session: u64) -> Self {
        Self {
            app: app.clone(),
            session,
            keep_visible: false,
        }
    }
}
impl Drop for CursorSessionGuard {
    fn drop(&mut self) {
        if !self.keep_visible {
            hide_cursor_session(&self.app, self.session);
        }
    }
}

fn invalidate_previews(services: &AppServices) {
    if let Ok(_gate) = services.preview_gate.lock() {
        services.preview_generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// Once a minute while the app runs: frees a local polish model left idle,
/// and applies the note-retention setting so expired notes disappear without
/// waiting for the notes screen to reload them.
fn start_housekeeping(app: AppHandle) {
    thread::Builder::new()
        .name("housekeeping".to_string())
        .spawn(move || loop {
            thread::sleep(Duration::from_secs(60));
            let services = app.state::<AppServices>();
            services.local_models.unload_if_idle();
            let retention_minutes = services
                .settings_snapshot()
                .map(|settings| settings.note_retention_minutes)
                .unwrap_or(0);
            if retention_minutes == 0 {
                continue;
            }
            let removed = services
                .notes
                .lock()
                .ok()
                .and_then(|mut notes| notes.sweep_expired(retention_minutes).ok())
                .unwrap_or(false);
            if removed {
                let _ = app.emit("notes-updated", ());
            }
        })
        .ok();
}

/// The location that history records for a dictation.
fn location_id(location: TranscriptionLocation) -> &'static str {
    match location {
        TranscriptionLocation::Local => "local",
        TranscriptionLocation::RemoteHost => "remote-host",
    }
}

/// Drops the dictation stream, if one is open, so that its server drops
/// the job too.
fn cancel_dictation_stream(services: &AppServices) {
    if let Some(active) = lock_unpoisoned(&services.dictation_stream).take() {
        active.session.cancel();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Before any service below opens its files.
    app_dirs::migrate_legacy_dirs();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            onboarding::open_start_window(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .on_window_event(|window, event| {
            // The home window is a real app window: closing it should hide it
            // (keeping it reopenable from the pill), not tear it down.
            if window.label() == "home" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            // Closing onboarding before the end is "later": it opens again at
            // the next start, and Home opens now so the app is not windowless.
            if window.label() == onboarding::WINDOW_LABEL {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                    onboarding::defer_for_session();
                    let _ = open_home_window(window.app_handle().clone(), None);
                }
            }
        })
        .manage(AppServices {
            debug_capture_enabled: AtomicBool::new(false),
            debug_trace: Mutex::new(None),
            operation: Mutex::new(()),
            preview_generation: AtomicU64::new(0),
            preview_gate: Mutex::new(()),
            cursor_snapshot: Mutex::new(live_preview::Snapshot::default()),
            local_models: Arc::new(local_models::LocalModels::default()),
            audio: Mutex::new(AudioService::default()),
            clipboard: ClipboardService,
            models: ModelService::default(),
            dictations: Mutex::new(DictationLifecycle::default()),
            model_prepare_running: Arc::new(AtomicBool::new(false)),
            settings: Mutex::new(SettingsService::default()),
            transcript_history: Mutex::new(TranscriptHistoryService::default()),
            notes: Mutex::new(NotesService::default()),
            usage_stats: Mutex::new(UsageStatsService::default()),
            speed_test: Mutex::new(SpeedTestService::default()),
            server: Mutex::new(None),
            device_error: Mutex::new(None),
            dictation_stream: Mutex::new(None),
            format_session: Mutex::new(None),
            format_memory: Arc::new(Mutex::new(format_context::FormatMemory::default())),
            transcript_shelf_positioned: AtomicBool::new(false),
            #[cfg(target_os = "macos")]
            fn_push_to_talk_enabled: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "macos")]
            fn_push_to_talk_tap_started: AtomicBool::new(false),
        })
        .manage(updates::Updates::default())
        .setup(|app| {
            let handle = app.handle();
            if let Err(err) = layout_pill_window(handle.clone(), "idle".to_string()) {
                emit_backend_event(handle, "warning", format!("Could not position pill: {err}"));
            }
            start_housekeeping(handle.clone());
            // This computer's server starts in the background, so that the
            // windows do not wait for it. A dictation that comes first says
            // that the server is not running yet.
            let server_app = handle.clone();
            let _ = thread::Builder::new()
                .name("start-server".to_string())
                .spawn(move || start_server(&server_app));
            training_capture::start_retention_sweeper(handle.clone());
            vocabulary_packs::warm_in_background(
                app.state::<AppServices>()
                    .settings
                    .lock()
                    .map(|service| service.current().enabled_packs)
                    .unwrap_or_default(),
            );
            updates::start(handle.clone());
            onboarding::open_start_window(handle);
            #[cfg(target_os = "macos")]
            {
                let services = app.state::<AppServices>();
                let fn_enabled = services
                    .settings
                    .lock()
                    .map(|service| service.current().fn_push_to_talk)
                    .unwrap_or(false);
                sync_fn_push_to_talk(handle, services.inner(), fn_enabled);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_cursor_preview_state,
            set_cursor_preview_interacting,
            set_cursor_preview_claimed,
            copy_cursor_preview_text,
            get_note_debug_status,
            format_context::get_format_mappings,
            format_context::set_format_mapping,
            format_context::remove_format_mapping,
            set_note_debug_capture,
            get_note_metadata,
            get_local_model_catalog,
            get_dictation_models,
            search_hugging_face_models,
            set_model_link,
            set_cursor_preview_size,
            download_local_model,
            cancel_local_model_download,
            remove_local_model,
            get_app_status,
            get_settings,
            get_server_status,
            set_server_pairing_password,
            save_settings,
            save_shortcut_settings,
            save_dictionary,
            vocabulary_packs::list_vocabulary_packs,
            vocabulary_packs::search_vocabulary_pack,
            get_transcription_model_status,
            begin_prepare_transcription_model,
            test_remote_transcription_host,
            discover_tailnet_hosts,
            probe_transcription_host,
            connect_transcription_host,
            layout_pill_window,
            open_home_window,
            show_transcript_shelf_window,
            hide_transcript_shelf_window,
            get_usage_stats,
            get_notes,
            update_note,
            set_note_pinned,
            delete_note,
            add_note,
            copy_note,
            get_transcript_history,
            copy_transcript_history_item,
            copy_original_transcript,
            delete_transcript_history_item,
            start_recording,
            stop_and_transcribe,
            cancel_transcription,
            skip_polish,
            preview_interaction_sound,
            stop_speed_test_capture,
            stop_voice_test_capture,
            save_speed_test_result,
            get_speed_test_summary,
            set_measured_typing_wpm,
            get_update_status,
            check_for_updates,
            download_and_install_update,
            restart_to_update,
            set_update_channel,
            learned::get_learned_suggestions,
            learned::accept_learned_suggestion,
            learned::dismiss_learned_suggestion,
            training_capture::get_training_data_summary,
            training_capture::export_training_data,
            training_capture::delete_training_data,
            onboarding::get_onboarding_state,
            onboarding::complete_onboarding,
            onboarding::open_onboarding_window,
            onboarding::get_permission_status,
            onboarding::request_permission,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                onboarding::open_start_window(app);
            }
            tauri::RunEvent::Exit => {
                let services = app.state::<AppServices>();
                services.local_models.cancel_download();
                // Stop whatever dictation is in flight.
                services.lifecycle(|lifecycle| lifecycle.request_cancel(None));
                cancel_dictation_stream(&services);
                invalidate_previews(&services);
                if let Some(server) = lock_unpoisoned(&services.server).take() {
                    server.shutdown();
                }
                services.local_models.unload();
            }
            _ => {}
        });
}

#[cfg(test)]
mod shortcut_patch_tests {
    use super::*;
    #[test]
    fn shortcut_patch_preserves_latest_unrelated_preferences() {
        let current = Settings {
            interaction_sounds: false,
            recording_shortcut: "Control+K".into(),
            ..Settings::default()
        };
        let patched = merge_settings_shortcuts(
            None,
            Some(ShortcutPatch {
                recording_shortcut: None,
                transcript_stack_shortcut: Some("Control+L".into()),
            }),
            &current,
        );
        assert!(!patched.interaction_sounds);
        assert_eq!(patched.recording_shortcut, "Control+K");
        assert_eq!(patched.transcript_stack_shortcut, "Control+L");
    }
    #[test]
    fn ordinary_stale_save_cannot_revert_registered_chords() {
        let current = Settings {
            recording_shortcut: "Control+K".into(),
            transcript_stack_shortcut: "Control+L".into(),
            ..Settings::default()
        };
        let stale = Settings {
            interaction_sounds: false,
            ..Settings::default()
        };
        let merged = merge_settings_shortcuts(Some(stale), None, &current);
        assert_eq!(merged.recording_shortcut, current.recording_shortcut);
        assert_eq!(
            merged.transcript_stack_shortcut,
            current.transcript_stack_shortcut
        );
        assert!(!merged.interaction_sounds);
    }

    #[test]
    fn a_settings_save_keeps_words_learned_after_its_snapshot() {
        let snapshot = Settings::default();
        let edited = Settings {
            interaction_sounds: false,
            ..snapshot.clone()
        };
        // The edit watcher saved a learned word while the save was running.
        let latest = Settings {
            vocabulary_hints: vec!["Niamh".into()],
            learned_vocabulary_hints: vec!["Niamh".into()],
            transcript_corrections: vec![TranscriptCorrection {
                from: "knee of".into(),
                to: "Niamh".into(),
                ..TranscriptCorrection::default()
            }],
            ..snapshot.clone()
        };
        let saved = settings_to_save(Some(edited), None, &latest);
        assert!(!saved.interaction_sounds);
        assert_eq!(saved.vocabulary_hints, ["Niamh"]);
        assert_eq!(saved.learned_vocabulary_hints, ["Niamh"]);
        assert_eq!(saved.transcript_corrections[0].to, "Niamh");

        let patched = settings_to_save(
            Some(snapshot),
            Some(ShortcutPatch {
                recording_shortcut: Some("Control+K".into()),
                transcript_stack_shortcut: None,
            }),
            &latest,
        );
        assert_eq!(patched.recording_shortcut, "Control+K");
        assert_eq!(patched.vocabulary_hints, ["Niamh"]);
    }
}

#[cfg(test)]
mod capability_tests {
    use serde_json::Value;

    fn capabilities() -> Vec<Value> {
        [
            include_str!("../capabilities/pill.json"),
            include_str!("../capabilities/home.json"),
            include_str!("../capabilities/transcript-shelf.json"),
            include_str!("../capabilities/cursor-preview.json"),
            include_str!("../capabilities/onboarding.json"),
        ]
        .iter()
        .map(|raw| serde_json::from_str(raw).unwrap())
        .collect()
    }

    fn permission_ids(capability: &Value) -> Vec<String> {
        capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().or(p["identifier"].as_str()).unwrap().to_string())
            .collect()
    }

    /// Each window gets only the plugin APIs its own frontend calls; see the
    /// capability descriptions for which code needs each one.
    #[test]
    fn every_window_has_one_capability_granting_only_what_it_uses() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert!(config["app"].get("withGlobalTauri").is_none());
        let mut labels: Vec<String> = config["app"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["label"].as_str().unwrap().to_string())
            .collect();
        let capabilities = capabilities();
        let mut covered: Vec<String> = capabilities
            .iter()
            .flat_map(|c| c["windows"].as_array().unwrap().iter())
            .map(|w| w.as_str().unwrap().to_string())
            .collect();
        labels.sort();
        covered.sort();
        assert_eq!(covered, labels, "one capability per window");

        for capability in &capabilities {
            let window = capability["windows"][0].as_str().unwrap();
            let mut extra: Vec<String> = permission_ids(capability)
                .into_iter()
                .filter(|id| id != "core:default")
                .collect();
            extra.sort();
            let expected: &[&str] = match window {
                "main" => &[
                    "global-shortcut:allow-is-registered",
                    "global-shortcut:allow-register",
                    "global-shortcut:allow-unregister",
                ],
                "home" => &["core:window:allow-start-dragging", "opener:allow-open-url"],
                "transcript-shelf" => &["core:window:allow-start-dragging"],
                "cursor-preview" => &[],
                "onboarding" => &["core:window:allow-start-dragging"],
                other => panic!("unexpected window {other}"),
            };
            assert_eq!(extra, expected, "{window}");
            assert!(permission_ids(capability).contains(&"core:default".to_string()));
        }

        let home = &capabilities[1];
        let opener = home["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["identifier"] == "opener:allow-open-url")
            .unwrap();
        assert_eq!(opener["allow"], serde_json::json!([{ "url": "https://huggingface.co/*" }]));
    }
}
