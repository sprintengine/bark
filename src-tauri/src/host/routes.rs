//! The host's routes: `handle_request` dispatches each request to its
//! handler.

use super::*;

pub(super) const DASHBOARD_HTML: &str = include_str!("dashboard.html");

pub(super) fn handle_request(
    request: Request,
    runtime: Arc<HostRuntime>,
    metrics: Arc<Mutex<HostMetrics>>,
    updater: Option<&Arc<Updater>>,
    bind_addr: &str,
) -> Result<(), String> {
    let path = request_path(request.url());
    // The dashboard HTML itself is safe to serve without auth — it contains no secrets
    // and gates its own data calls behind the token. Every other route still authenticates.
    if matches!((request.method(), path), (&Method::Get, "/")) {
        return respond_html(request, DASHBOARD_HTML);
    }
    // Browsers request a favicon alongside the dashboard; answer it before
    // auth so it never surfaces as a 401 in the operator's console.
    if matches!((request.method(), path), (&Method::Get, "/favicon.ico")) {
        return request
            .respond(Response::empty(StatusCode(204)))
            .map_err(|err| format!("Failed to send favicon response: {err}"));
    }

    // Discovery and pairing are how a client without the token finds the
    // host and gets one; they reveal nothing else.
    if matches!((request.method(), path), (&Method::Get, "/v1/hello")) {
        let name = runtime.live.name();
        let hello = Hello::new(
            &name,
            SERVER_VERSION,
            runtime.live.auth().mode(),
            runtime.live.cleanup_tagger_model().is_some(),
        );
        let body = serde_json::to_string(&hello)
            .map_err(|err| format!("Failed to serialize hello response: {err}"))?;
        return respond_json(request, StatusCode(200), body);
    }
    if matches!((request.method(), path), (&Method::Post, "/v1/pair")) {
        return handle_pair(request, &runtime);
    }

    if !authorized(&request, runtime.live.token().as_deref()) {
        return respond_json(
            request,
            StatusCode(401),
            r#"{"error":"unauthorized"}"#.to_string(),
        );
    }

    match (request.method(), path) {
        (&Method::Get, "/v1/health") => {
            let health = Health {
                ok: true,
                mode: "standalone-host".to_string(),
                backend: BACKEND_ID.to_string(),
                server_version: Some(SERVER_VERSION.to_string()),
            };
            respond_json(
                request,
                StatusCode(200),
                serde_json::to_string(&health)
                    .map_err(|err| format!("Failed to serialize health response: {err}"))?,
            )
        }
        (&Method::Get, "/v1/stats") => {
            let inventory = runtime.model_inventory();
            let body = {
                let metrics = metrics
                    .lock()
                    .map_err(|_| "Host metrics lock failed".to_string())?;
                stats_json(&metrics, bind_addr, &runtime.live, inventory)?
            };
            respond_json(request, StatusCode(200), body)
        }
        (&Method::Get, "/v1/events") => spawn_event_stream(request, runtime, bind_addr),
        (&Method::Post, "/v1/config") => handle_config_update(request, runtime),
        (&Method::Post, "/v1/models/download") => handle_model_download(request, runtime),
        (&Method::Post, "/v1/polish") => handle_polish(request, &runtime),
        (&Method::Get, "/v1/transcriptions/live") => spawn_live_text(request, &runtime),
        (&Method::Get, "/v1/update")
        | (
            &Method::Post,
            "/v1/update/check"
            | "/v1/update/install"
            | "/v1/update/restart"
            | "/v1/update/settings",
        ) => match updater {
            Some(updater) => {
                let path = path.to_string();
                handle_update(request, &path, updater)
            }
            // A host that is updated some other way (one that an app runs in
            // its own process) has no self-updater.
            None => respond_json(
                request,
                StatusCode(404),
                r#"{"error":"not_found"}"#.to_string(),
            ),
        },
        (&Method::Post, "/v1/transcriptions") => {
            spawn_transcription_request(request, runtime, TranscriptionRequestKind::Batch)
        }
        (&Method::Post, "/v1/transcriptions/stream") => {
            spawn_transcription_request(request, runtime, TranscriptionRequestKind::Stream)
        }
        _ => respond_json(
            request,
            StatusCode(404),
            r#"{"error":"not_found"}"#.to_string(),
        ),
    }
}

/// The self-updater's routes.
fn handle_update(request: Request, path: &str, updater: &Arc<Updater>) -> Result<(), String> {
    let started = match path {
        "/v1/update" => return respond_update_status(request, StatusCode(200), updater),
        "/v1/update/settings" => return handle_update_settings(request, updater),
        "/v1/update/check" => updater.begin_check(false),
        "/v1/update/install" => updater.begin_install(false),
        _ => updater.begin_restart(),
    };
    match started {
        Ok(()) => respond_update_status(request, StatusCode(202), updater),
        Err(message) => respond_error(request, StatusCode(409), &message),
    }
}

pub(super) fn stats_json(
    metrics: &HostMetrics,
    bind_addr: &str,
    live: &HostLiveConfig,
    inventory: ModelInventory,
) -> Result<String, String> {
    serde_json::to_string(&metrics.snapshot(bind_addr, live, inventory))
        .map_err(|err| format!("Failed to serialize stats response: {err}"))
}

/// Streams live host activity to a dashboard as Server-Sent Events: a
/// `snapshot` frame (the `/v1/stats` body), then one frame per metrics change.
/// The connection gets its own thread so a long-lived stream never holds up
/// the accept loop.
pub(super) fn spawn_event_stream(
    request: Request,
    runtime: Arc<HostRuntime>,
    bind_addr: &str,
) -> Result<(), String> {
    // Subscribe and snapshot under one metrics lock: every mutation publishes
    // while holding it, so no event falls between the snapshot and the feed.
    // The disk checks happen first, outside it.
    let inventory = runtime.model_inventory();
    let subscribed = {
        let metrics = runtime
            .metrics
            .lock()
            .map_err(|_| "Host metrics lock failed".to_string())?;
        match metrics.events.subscribe() {
            Ok(subscription) => Ok((
                subscription,
                stats_json(&metrics, bind_addr, &runtime.live, inventory)?,
            )),
            Err(message) => Err(message),
        }
    };
    let (subscription, snapshot) = match subscribed {
        Ok(subscribed) => subscribed,
        Err(message) => return respond_error(request, StatusCode(503), &message),
    };
    let chunked = *request.http_version() != HTTPVersion(1, 0);
    thread::Builder::new()
        .name("transcription-host-events".to_string())
        .spawn(move || {
            let streamed =
                SseWriter::start(request.into_writer(), chunked).and_then(|mut writer| {
                    writer.write_frame(sse_frame("snapshot", &snapshot).as_bytes())?;
                    subscription.pump(&mut writer, HEARTBEAT_INTERVAL)
                });
            // A closed tab surfaces as a write error — the normal way a
            // stream ends — and dropping the subscription frees its slot.
            drop(streamed);
        })
        .map(|_| ())
        .map_err(|err| format!("Failed to start event stream worker: {err}"))
}

#[derive(Clone, Copy)]
pub(super) enum TranscriptionRequestKind {
    Batch,
    Stream,
}

pub(super) fn spawn_transcription_request(
    request: Request,
    runtime: Arc<HostRuntime>,
    kind: TranscriptionRequestKind,
) -> Result<(), String> {
    thread::Builder::new()
        .name("transcription-host-request".to_string())
        .spawn(move || {
            let result = match kind {
                TranscriptionRequestKind::Batch => handle_batch_transcription(request, runtime),
                TranscriptionRequestKind::Stream => handle_stream_transcription(request, runtime),
            };
            if let Err(err) = result {
                eprintln!("Failed to handle transcription host request: {err}");
            }
        })
        .map(|_| ())
        .map_err(|err| format!("Failed to start transcription request worker: {err}"))
}

pub(super) fn handle_batch_transcription(
    mut request: Request,
    runtime: Arc<HostRuntime>,
) -> Result<(), String> {
    let client = client_ip(&request);
    runtime.record_client_request(client.as_deref());
    // Admitted before the body is read: each upload in flight may buffer up
    // to `max_batch_body_bytes`, so only as many as the workers and queue
    // could ever take are let in.
    let Some(_admission) = runtime.try_admit_batch() else {
        runtime.record_rejection(client.as_deref());
        return respond_error(
            request,
            StatusCode(429),
            "Server is at batch upload capacity",
        );
    };
    let body = match read_limited_body(
        &mut request.as_reader(),
        max_batch_body_bytes(runtime.max_recording_seconds()),
    ) {
        Ok(body) => body,
        Err(err) => {
            runtime.record_rejection(client.as_deref());
            return respond_error(request, StatusCode(413), &err);
        }
    };
    let upload_end = Instant::now();
    let (options, wav) = match split_request_frame(&body) {
        Ok((options, wav)) => (options.unwrap_or_default(), wav),
        Err(err) => return respond_error(request, StatusCode(err.status), &err.message),
    };
    if let Err((status, err)) = check_wav_header(wav, runtime.max_recording_seconds()) {
        if status == StatusCode(413) {
            runtime.record_rejection(client.as_deref());
        }
        return respond_error(request, status, &err);
    }
    let recording = match decode_wav(wav) {
        Ok(recording) => recording,
        Err(err) => return respond_error(request, StatusCode(400), &err),
    };
    drop(body);
    let duration_seconds = recording.stats().duration_seconds;
    if let Err(err) = runtime.validate_recording_duration(duration_seconds) {
        runtime.record_rejection(client.as_deref());
        return respond_error(request, StatusCode(413), &err);
    }
    let mut settings = text::speech_settings(&options);
    let super_request = runtime.request_super_mode(options.super_mode(), &mut settings);
    let outcome = match runtime.transcribe(recording, settings, "batch", client) {
        Ok(outcome) => outcome,
        Err(HostRuntimeError::QueueFull(message)) => {
            runtime.cancel_super_grant(super_request);
            return respond_error(request, StatusCode(429), &message);
        }
        Err(HostRuntimeError::WorkerFailed(message)) => {
            return respond_error(request, StatusCode(500), &message)
        }
    };
    let answer = text::answer(
        outcome,
        &options,
        &runtime.polish,
        runtime.live.cleanup_tagger(),
        None,
        duration_seconds,
        super_request,
        upload_end,
    );
    respond_json(
        request,
        StatusCode(200),
        serde_json::to_string(&answer)
            .map_err(|err| format!("Failed to serialize transcription response: {err}"))?,
    )
}

/// Queues the job of a stream whose body failed before its first frame, so
/// that the job's events end it: no input at all reads as a recording with
/// no audio, and `Abort` as an upload that broke off.
fn queue_failed_stream(runtime: &HostRuntime, client: Option<String>, input: Option<StreamInput>) {
    let (frame_tx, frame_rx) = mpsc::channel::<StreamInput>();
    if let Some(input) = input {
        let _ = frame_tx.send(input);
    }
    drop(frame_tx);
    // A full queue already ended the job with its own failure event.
    let _ = runtime.enqueue(
        JobAudio::Stream(frame_rx),
        Settings::default(),
        "stream",
        client,
        0.0,
        None,
    );
}

/// Answers a stream's request with an error, and its live text too.
fn refuse_stream(
    request: Request,
    live: Option<&LiveHandle>,
    status: u16,
    message: &str,
) -> Result<(), String> {
    if let Some(live) = live {
        live.fail(status, message);
    }
    respond_error(request, StatusCode(status), message)
}

pub(super) fn handle_stream_transcription(
    mut request: Request,
    runtime: Arc<HostRuntime>,
) -> Result<(), String> {
    let client = client_ip(&request);
    runtime.record_client_request(client.as_deref());
    // Admission comes first, before any of the body is read, so that a
    // client over the stream limit learns it at once.
    let mut stream_guard = match runtime.try_begin_stream(client.clone()) {
        Ok(guard) => guard,
        Err(message) => return respond_error(request, StatusCode(429), &message),
    };
    // The first frame decides what only it may set: the language, the hints,
    // super mode and the live text's id. The speech model starts after it.
    let first = read_body_frame(&mut request.as_reader());
    let (options, first_audio) = match first {
        Ok(Some(BodyFrame::Request(options))) => (*options, None),
        Ok(Some(BodyFrame::Audio(frame))) => (TranscriptionOptions::default(), Some(frame)),
        Ok(None) => {
            // Every stream that opens has a job, as the events document, so
            // an empty one ends as a failed job with nothing to transcribe.
            queue_failed_stream(&runtime, client.clone(), None);
            return respond_error(request, StatusCode(400), NO_AUDIO);
        }
        Err(err) => {
            queue_failed_stream(&runtime, client.clone(), Some(StreamInput::Abort));
            runtime.record_rejection(client.as_deref());
            return respond_error(request, StatusCode(err.status), &err.message);
        }
    };
    let live = match options.live_id() {
        Some(id) => match runtime.live_streams.claim(id) {
            Ok(live) => Some(live),
            Err(refused) => {
                queue_failed_stream(&runtime, client.clone(), Some(StreamInput::Abort));
                let (status, message) = match refused {
                    live::ClaimError::InUse => (409, "Another stream is using this liveId"),
                    live::ClaimError::Full => (503, "Too many live streams; try again shortly"),
                };
                return respond_error(request, StatusCode(status), message);
            }
        },
        None => None,
    };
    let live_ref = live.as_deref();
    let mut settings = text::speech_settings(&options);
    // Decided once per dictation, before its audio is read.
    let super_request = runtime.request_super_mode(options.super_mode(), &mut settings);
    let shared = Arc::new(Mutex::new(options));
    let stream_text = StreamText::start(
        Arc::clone(&shared),
        Arc::clone(&runtime.polish),
        live.clone(),
    );
    // Queue the job before reading the rest of the body, so that a worker
    // decodes while the client is still speaking.
    let (frame_tx, frame_rx) = mpsc::channel::<StreamInput>();
    let result_rx = match runtime.enqueue(
        JobAudio::Stream(frame_rx),
        settings,
        "stream",
        client.clone(),
        0.0,
        Some(stream_text.preview_sender()),
    ) {
        Ok(result_rx) => result_rx,
        Err(err) => {
            stream_text.stop();
            let (status, message) = match err {
                HostRuntimeError::QueueFull(message) => {
                    runtime.cancel_super_grant(super_request);
                    (429, message)
                }
                HostRuntimeError::WorkerFailed(message) => (500, message),
            };
            return refuse_stream(request, live_ref, status, &message);
        }
    };
    let received = receive_stream(
        &mut request.as_reader(),
        runtime.max_recording_seconds(),
        first_audio,
        |input| match input {
            StreamUpload::Audio(frame) => {
                // A worker that already failed has dropped its receiver; keep
                // draining the body so the client still gets the worker's
                // error.
                let _ = frame_tx.send(StreamInput::Frame(frame));
            }
            StreamUpload::Options(later) => lock_unpoisoned(&shared).merge_later(*later),
        },
    );
    let upload_end = Instant::now();
    let duration_seconds = match received {
        Ok(received) => received.duration_seconds(),
        Err(err) => {
            let _ = frame_tx.send(StreamInput::Abort);
            stream_text.stop();
            runtime.record_rejection(client.as_deref());
            return refuse_stream(request, live_ref, err.status, &err.message);
        }
    };
    drop(frame_tx);
    stream_guard.audio_seconds = duration_seconds;
    drop(stream_guard);

    let outcome = match runtime.await_result(result_rx) {
        Ok(outcome) => outcome,
        Err(err) => {
            stream_text.stop();
            let (status, message) = match err {
                HostRuntimeError::QueueFull(message) => (429, message),
                HostRuntimeError::WorkerFailed(message) => (500, message),
            };
            return refuse_stream(request, live_ref, status, &message);
        }
    };
    let options = stream_text.options();
    let answer = text::answer(
        outcome,
        &options,
        &runtime.polish,
        runtime.live.cleanup_tagger(),
        Some(&stream_text),
        duration_seconds,
        super_request,
        upload_end,
    );
    let body = serde_json::to_string(&answer)
        .map_err(|err| format!("Failed to serialize streaming transcription response: {err}"))?;
    if let Some(live) = live_ref {
        live.finish(&answer);
    }
    respond_json(request, StatusCode(200), body)
}

pub(super) const MAX_CONFIG_BODY_BYTES: u64 = 4 * 1024;

pub(super) fn handle_config_update(
    mut request: Request,
    runtime: Arc<HostRuntime>,
) -> Result<(), String> {
    let update: HostConfigUpdate = match read_json_body(
        &mut request,
        MAX_CONFIG_BODY_BYTES,
        |body, err| {
            // serde quotes offending values, which could be the password.
            if String::from_utf8_lossy(body).contains("pairingPassword") {
                "Invalid config update: pairingPassword must be a string or null, and every other field as documented".to_string()
            } else {
                format!("Invalid config update: {err}")
            }
        },
    ) {
        Ok(update) => update,
        Err((status, message)) => return respond_error(request, status, &message),
    };

    // The env var wins on every start, so an edit here would be undone (or a
    // cleared password silently come back) at the next restart.
    if update.pairing_password.is_some() && runtime.live.auth().pairing_password_from_env {
        return respond_error(
            request,
            StatusCode(409),
            &format!("The pairing password is set by {PAIRING_PASSWORD_ENV} on the server; change or unset it there"),
        );
    }
    if update.pairing_password.is_some() && !runtime.live.sharing() {
        return respond_error(
            request,
            StatusCode(409),
            "Pairing is off while the app does not share its host; turn sharing on first",
        );
    }
    if update.polish_model.is_some() && runtime.polish.set_by_env() {
        return respond_error(
            request,
            StatusCode(409),
            &format!("The polish model is set by {POLISH_MODEL_ENV} on the server; change or unset it there"),
        );
    }
    let applied = match apply_config_update(&update, &runtime.live) {
        Ok(applied) => applied,
        Err(message) => return respond_error(request, StatusCode(400), &message),
    };
    if applied.polish_model_changed {
        runtime.polish.prepare_current();
    }
    // The dashboard is the durable configuration surface: a successful edit
    // must survive a restart, so a failed write is an explicit error rather
    // than a silently session-only change.
    if let Err(err) = persist_live_config(&runtime.config_path, &runtime.live) {
        return respond_error(
            request,
            StatusCode(500),
            &format!("Config applied for this session only — saving it failed: {err}"),
        );
    }

    let body = serde_json::json!({
        "maxActiveStreams": runtime.live.max_active_streams(),
        "maxRecordingSeconds": runtime.live.max_recording_seconds(),
        "useGpu": runtime.live.use_gpu(),
        "model": runtime.live.model_summary(),
        "workerModels": runtime
            .live
            .worker_models()
            .iter()
            .map(|model| model.model_id())
            .collect::<Vec<_>>(),
        "pairingEnabled": runtime.live.pairing_enabled(),
        "voiceActivityDetection": runtime.live.voice_activity_detection(),
        "polishModel": runtime.live.polish_model(),
    })
    .to_string();
    respond_json(request, StatusCode(200), body)
}

pub(super) const MAX_PAIR_BODY_BYTES: u64 = 4 * 1024;

/// `POST /v1/pair`: the pairing password in, the host token out. Answers
/// never echo the request, which carries the password.
pub(super) fn handle_pair(mut request: Request, runtime: &HostRuntime) -> Result<(), String> {
    let pair: PairRequest = match read_json_body(&mut request, MAX_PAIR_BODY_BYTES, |_, _| {
        r#"Invalid pair request: expected {"password": "<string>", "clientName": "<string>"}"#
            .to_string()
    }) {
        Ok(pair) => pair,
        Err((status, message)) => return respond_error(request, status, &message),
    };
    let outcome = {
        let auth = runtime.live.auth();
        let mut limiter = lock_unpoisoned(&runtime.pairing);
        attempt_pairing(
            &auth,
            &mut limiter,
            &pairing_rate_key(&request),
            &pair.password,
            Instant::now(),
        )
    };
    // A refused-for-rate attempt never reached the password check; an event
    // each would let a guessing client flood every dashboard with toasts.
    if !matches!(outcome, PairOutcome::RateLimited { .. }) {
        if let Ok(metrics) = runtime.metrics.lock() {
            metrics.publish(HostEventKind::Pairing {
                client: client_ip(&request),
                client_name: pair.client_name(),
                ok: matches!(outcome, PairOutcome::Paired { .. }),
            });
        }
    }
    let name = runtime.live.name();
    match outcome {
        PairOutcome::Paired { token } => respond_json(
            request,
            StatusCode(200),
            serde_json::json!({ "token": token, "name": name }).to_string(),
        ),
        PairOutcome::WrongPassword => respond_error(request, StatusCode(401), "wrong password"),
        PairOutcome::Disabled => respond_error(request, StatusCode(404), "pairing disabled"),
        PairOutcome::RateLimited {
            retry_after_seconds,
        } => {
            let retry_after = Header::from_bytes(
                &b"Retry-After"[..],
                retry_after_seconds.to_string().as_bytes(),
            )
            .map_err(|_| "Failed to create Retry-After header".to_string())?;
            let body = serde_json::json!({
                "error": "too many attempts",
                "retryAfterSeconds": retry_after_seconds,
            })
            .to_string();
            respond_json_with(request, StatusCode(429), body, Some(retry_after))
        }
    }
}

pub(super) fn respond_update_status(
    request: Request,
    status: StatusCode,
    updater: &Updater,
) -> Result<(), String> {
    let body = serde_json::to_string(&updater.status())
        .map_err(|err| format!("Failed to serialize update status: {err}"))?;
    respond_json(request, status, body)
}

pub(super) fn handle_update_settings(
    mut request: Request,
    updater: &Arc<Updater>,
) -> Result<(), String> {
    let settings: UpdateSettingsRequest =
        match read_json_body(&mut request, MAX_CONFIG_BODY_BYTES, |_, err| {
            format!("Invalid update settings: {err}")
        }) {
            Ok(settings) => settings,
            Err((status, message)) => return respond_error(request, status, &message),
        };
    if let Err(message) = updater.apply_settings(&settings) {
        let status = if message.starts_with("Saving") {
            500
        } else {
            400
        };
        return respond_error(request, StatusCode(status), &message);
    }
    respond_update_status(request, StatusCode(200), updater)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ModelDownloadRequest {
    pub(super) model: String,
}

/// Downloads a model file onto the host so a missing configured model is
/// recoverable from the dashboard instead of requiring the desktop app or a
/// manual file copy on the host machine. One download runs at a time and its
/// progress is published through `/v1/stats`.
pub(super) fn handle_model_download(
    mut request: Request,
    runtime: Arc<HostRuntime>,
) -> Result<(), String> {
    let download: ModelDownloadRequest =
        match read_json_body(&mut request, MAX_CONFIG_BODY_BYTES, |_, err| {
            format!("Invalid model download request: {err}")
        }) {
            Ok(download) => download,
            Err((status, message)) => return respond_error(request, status, &message),
        };
    let Some(model) = SttModel::from_model_id(&download.model) else {
        return respond_error(
            request,
            StatusCode(400),
            &format!("Unsupported model: {}", download.model),
        );
    };

    {
        let mut metrics = runtime
            .metrics
            .lock()
            .map_err(|_| "Host metrics lock failed".to_string())?;
        if metrics
            .model_download
            .as_ref()
            .is_some_and(ModelDownloadState::in_progress)
        {
            return respond_error(
                request,
                StatusCode(409),
                "A model download is already in progress",
            );
        }
        metrics.set_model_download(ModelDownloadState {
            model: model.model_id().to_string(),
            stage: "starting".to_string(),
            percentage: 0,
            error: None,
        });
    }

    let models = runtime.models.clone();
    let metrics = Arc::clone(&runtime.metrics);
    let spawned = thread::Builder::new()
        .name("transcription-host-model-download".to_string())
        .spawn(move || {
            let progress_metrics = Arc::clone(&metrics);
            let result = models.prepare_with_progress(model, move |progress| {
                if let Ok(mut metrics) = progress_metrics.lock() {
                    metrics.set_model_download(ModelDownloadState {
                        model: model.model_id().to_string(),
                        stage: progress.stage.to_string(),
                        percentage: progress.percentage,
                        error: None,
                    });
                }
            });
            if let Err(err) = result {
                if let Ok(mut metrics) = metrics.lock() {
                    metrics.set_model_download(ModelDownloadState {
                        model: model.model_id().to_string(),
                        stage: "error".to_string(),
                        percentage: 0,
                        error: Some(err),
                    });
                }
            }
        });
    if let Err(err) = spawned {
        // Clear the in-progress marker so the failure doesn't wedge every
        // future download behind a permanent 409.
        if let Ok(mut metrics) = runtime.metrics.lock() {
            metrics.set_model_download(ModelDownloadState {
                model: model.model_id().to_string(),
                stage: "error".to_string(),
                percentage: 0,
                error: Some(format!("Failed to start model download worker: {err}")),
            });
        }
        return respond_error(
            request,
            StatusCode(500),
            "Failed to start the model download",
        );
    }

    let body = serde_json::json!({
        "model": model.model_id(),
        "status": "downloading",
    })
    .to_string();
    respond_json(request, StatusCode(202), body)
}

/// How much audio a stream upload delivered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ReceivedStream {
    pub(super) samples: usize,
    pub(super) sample_rate: u32,
}

impl ReceivedStream {
    pub(super) fn duration_seconds(self) -> f32 {
        self.samples as f32 / self.sample_rate as f32
    }
}

pub(super) const NO_AUDIO: &str = "No audio samples were captured";

/// What a stream's body brings after its first frame.
pub(super) enum StreamUpload {
    Audio(AudioFrame),
    /// A later request frame, whose fields replace earlier ones. Boxed,
    /// because the options are much larger than an audio frame.
    Options(Box<TranscriptionOptions>),
}

/// Reads a stream's frames until the client closes the upload, handing each
/// one on as it arrives. `first_audio` is an audio frame that came first, in
/// place of a request frame. Refuses a sample-rate change (`413`, as the
/// host always has, since the duration limit was sized for one rate), an
/// over-long recording (`413`), a ninth request frame (`400`) and an upload
/// with no audio at all (`400`).
pub(super) fn receive_stream(
    reader: &mut impl Read,
    max_recording_seconds: u16,
    first_audio: Option<AudioFrame>,
    mut on_input: impl FnMut(StreamUpload),
) -> Result<ReceivedStream, ProtocolError> {
    let mut samples = 0usize;
    let mut recording_sample_rate = None;
    // The first frame was a request frame unless audio came first.
    let mut request_frames = usize::from(first_audio.is_none());
    let mut pending = first_audio.map(BodyFrame::Audio);

    loop {
        let frame = match pending.take() {
            Some(frame) => frame,
            None => match read_body_frame(reader)? {
                Some(frame) => frame,
                None => break,
            },
        };
        let frame = match frame {
            BodyFrame::Request(options) => {
                request_frames += 1;
                if request_frames > MAX_REQUEST_FRAMES {
                    return Err(ProtocolError::bad_request(format!(
                        "A stream takes at most {MAX_REQUEST_FRAMES} request frames"
                    )));
                }
                on_input(StreamUpload::Options(options));
                continue;
            }
            BodyFrame::Audio(frame) => frame,
        };
        if frame.pcm_i16.is_empty() {
            continue;
        }
        let sample_rate = match recording_sample_rate {
            Some(sample_rate) if sample_rate != frame.sample_rate => {
                return Err(ProtocolError::too_large(
                    "The stream's sample rate changed during the recording",
                ))
            }
            Some(sample_rate) => sample_rate,
            None => {
                recording_sample_rate = Some(frame.sample_rate);
                frame.sample_rate
            }
        };
        let max_samples = sample_rate as usize * usize::from(max_recording_seconds);
        samples = samples.saturating_add(frame.pcm_i16.len());
        if samples > max_samples {
            return Err(ProtocolError::too_large(format!(
                "Recording exceeds host maximum of {max_recording_seconds} seconds"
            )));
        }
        on_input(StreamUpload::Audio(frame));
    }

    match recording_sample_rate {
        Some(sample_rate) if samples > 0 => Ok(ReceivedStream {
            samples,
            sample_rate,
        }),
        _ => Err(ProtocolError::bad_request(NO_AUDIO)),
    }
}

/// Checks a WAV upload's header before it is decoded (which copies every
/// sample): a sample rate the body limit wasn't sized for is `400`, and a
/// header claiming more audio than the host takes is `413`. Malformed files
/// are left to `decode_wav`, which reports them.
pub(super) fn check_wav_header(
    body: &[u8],
    max_recording_seconds: u16,
) -> Result<(), (StatusCode, String)> {
    let Ok(reader) = hound::WavReader::new(std::io::Cursor::new(body)) else {
        return Ok(());
    };
    let sample_rate = reader.spec().sample_rate;
    if !(1..=MAX_STREAM_SAMPLE_RATE).contains(&sample_rate) {
        return Err((
            StatusCode(400),
            format!("WAV sample rate must be 1 to {MAX_STREAM_SAMPLE_RATE} Hz"),
        ));
    }
    if u64::from(reader.duration()) > u64::from(sample_rate) * u64::from(max_recording_seconds) {
        return Err((
            StatusCode(413),
            format!("Recording exceeds host maximum of {max_recording_seconds} seconds"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::test_support::*;
    use crate::host_protocol::TranscriptionAnswer;
    use std::io::{BufRead, BufReader, Cursor, Write};

    fn write_test_stream_frame(sample_rate: u32, samples: &[i16], target: &mut Vec<u8>) {
        target.extend_from_slice(&sample_rate.to_le_bytes());
        target.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        for sample in samples {
            target.extend_from_slice(&sample.to_le_bytes());
        }
    }

    fn received(
        encoded: &[u8],
        max_seconds: u16,
    ) -> Result<(ReceivedStream, Vec<i16>, usize), ProtocolError> {
        let mut pcm = Vec::new();
        let mut options = 0;
        let mut reader = encoded;
        let first = match read_body_frame(&mut reader)? {
            Some(BodyFrame::Audio(frame)) => Some(frame),
            Some(BodyFrame::Request(_)) => None,
            None => return Err(ProtocolError::bad_request(NO_AUDIO)),
        };
        let stream = receive_stream(&mut reader, max_seconds, first, |input| match input {
            StreamUpload::Audio(frame) => pcm.extend_from_slice(&frame.pcm_i16),
            StreamUpload::Options(_) => options += 1,
        })?;
        Ok((stream, pcm, options))
    }

    #[test]
    fn stream_recording_rejects_sample_rate_changes() {
        let mut encoded = Vec::new();
        write_test_stream_frame(16_000, &[1, 2, 3], &mut encoded);
        write_test_stream_frame(48_000, &[4, 5, 6], &mut encoded);

        let err = received(&encoded, 10).expect_err("mixed sample rates reject");
        assert_eq!(err.status, 413);
        assert!(err.message.contains("sample rate changed"));
    }

    #[test]
    fn stream_recording_preserves_consistent_sample_rate_and_takes_later_request_frames() {
        let mut encoded = crate::host_protocol::encode_request_frame(&Default::default());
        write_test_stream_frame(16_000, &[1, 2, 3], &mut encoded);
        encoded.extend(crate::host_protocol::encode_request_frame(
            &Default::default(),
        ));
        write_test_stream_frame(16_000, &[4, 5, 6], &mut encoded);
        encoded.extend(crate::host_protocol::encode_request_frame(
            &Default::default(),
        ));

        let (stream, pcm, options) = received(&encoded, 10).expect("recording");
        assert_eq!(stream.sample_rate, 16_000);
        assert_eq!(stream.samples, 6);
        assert_eq!(pcm, vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(options, 2);
    }

    #[test]
    fn a_ninth_request_frame_is_refused() {
        let frame = crate::host_protocol::encode_request_frame(&Default::default());
        let mut encoded = frame.repeat(8);
        write_test_stream_frame(16_000, &[1, 2, 3], &mut encoded);
        assert!(received(&encoded, 10).is_ok());
        encoded.extend(frame);
        let err = received(&encoded, 10).expect_err("a ninth frame");
        assert_eq!(err.status, 400);
    }

    #[test]
    fn stream_upload_without_audio_is_rejected() {
        let mut encoded = Vec::new();
        write_test_stream_frame(16_000, &[], &mut encoded);

        let err = received(&encoded, 10).expect_err("empty upload rejects");
        assert_eq!(err, ProtocolError::bad_request(NO_AUDIO));
        let only_options = crate::host_protocol::encode_request_frame(&Default::default());
        assert_eq!(received(&only_options, 10).unwrap_err().message, NO_AUDIO);
    }

    #[test]
    fn stream_upload_over_host_maximum_is_rejected() {
        let mut encoded = Vec::new();
        write_test_stream_frame(4, &[0; 4], &mut encoded);
        write_test_stream_frame(4, &[0; 4], &mut encoded);

        let err = received(&encoded, 1).expect_err("over-long upload rejects");
        assert_eq!(err.status, 413);
        assert!(err.message.contains("exceeds host maximum"));
    }

    #[test]
    fn event_stream_flushes_each_event_over_a_real_connection() {
        use std::io::{BufRead, BufReader, Write};

        let config = test_config();
        let metrics = Arc::new(Mutex::new(HostMetrics::new(&config)));
        let (job_tx, _job_rx) = mpsc::sync_channel(1);
        let runtime = Arc::new(test_runtime(config, job_tx, Arc::clone(&metrics)));
        runtime.live.set_auth(super::HostAuth {
            token: Some("secret".to_string()),
            ..Default::default()
        });
        let updater = test_updater(&runtime, "0.2.0", "http://127.0.0.1:9/");
        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
        let addr = server.server_addr().to_ip().expect("ip address");
        let accept_metrics = Arc::clone(&metrics);
        thread::spawn(move || {
            let request = server.recv().expect("request");
            super::handle_request(
                request,
                runtime,
                accept_metrics,
                Some(&updater),
                "127.0.0.1:0",
            )
            .expect("handled");
            // Keep the listener (and the connection it owns) alive while the
            // stream thread runs.
            thread::sleep(Duration::from_secs(5));
        });

        let mut socket = std::net::TcpStream::connect(addr).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        socket
            .write_all(b"GET /v1/events?token=secret HTTP/1.1\r\nHost: test\r\n\r\n")
            .expect("send request");
        let mut reader = BufReader::new(socket);
        let mut read_line = || {
            let mut line = String::new();
            reader.read_line(&mut line).expect("line before timeout");
            line
        };

        assert_eq!(read_line(), "HTTP/1.1 200 OK\r\n");
        let mut head = Vec::new();
        loop {
            let line = read_line();
            if line == "\r\n" {
                break;
            }
            head.push(line.to_ascii_lowercase());
        }
        assert!(head.contains(&"content-type: text/event-stream\r\n".to_string()));
        assert!(head.contains(&"cache-control: no-cache\r\n".to_string()));
        assert!(head.contains(&"transfer-encoding: chunked\r\n".to_string()));

        let _snapshot_size = read_line();
        assert_eq!(read_line(), "event: snapshot\n");
        assert!(read_line().starts_with("data: {\"serverVersion\""));
        assert_eq!(read_line(), "\n");
        assert_eq!(read_line(), "\r\n");

        // A single small event arrives on its own, well under the timeout.
        metrics
            .lock()
            .expect("metrics")
            .begin_stream(Some("10.0.0.2".to_string()));
        let _event_size = read_line();
        assert_eq!(read_line(), "event: stream_started\n");
        assert!(read_line().contains("\"streamId\":1,\"client\":\"10.0.0.2\""));
    }

    /// Opens `GET /v1/transcriptions/live` and reads the answer's head.
    fn open_live(addr: std::net::SocketAddr, id: &str) -> (String, BufReader<std::net::TcpStream>) {
        let mut socket = std::net::TcpStream::connect(addr).expect("connect");
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        socket
            .write_all(
                format!("GET /v1/transcriptions/live?id={id}&token=secret HTTP/1.1\r\nHost: test\r\n\r\n")
                    .as_bytes(),
            )
            .expect("send request");
        let mut reader = BufReader::new(socket);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("head before timeout");
            if line == "\r\n" || line.is_empty() {
                break;
            }
            head.push_str(&line.to_ascii_lowercase());
        }
        (head, reader)
    }

    /// The next event's name and data, skipping chunk sizes and heartbeats.
    fn next_event(reader: &mut BufReader<std::net::TcpStream>) -> (String, String) {
        let mut name = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("event before timeout");
            if let Some(event) = line.strip_prefix("event: ") {
                name = event.trim().to_string();
            } else if let Some(data) = line.strip_prefix("data: ") {
                return (name, data.trim().to_string());
            }
        }
    }

    #[test]
    fn live_text_reaches_a_get_over_http_and_ends_with_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _) =
            super::HostAuth::resolve(Some("secret".to_string()), None, None, None).unwrap();
        let runtime = token_runtime(dir.path().join("host-config.json"), auth);
        let addr = serve_test_host(Arc::clone(&runtime));
        let id = "8f3c0e9a1b2d4c5e-http";

        let (status, _) = exchange(
            addr,
            "GET /v1/transcriptions/live?id=short&token=secret HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(status, 400);

        // The head comes at once, before the stream has started.
        let (head, mut reader) = open_live(addr, id);
        assert!(head.starts_with("http/1.1 200"), "{head}");
        assert!(head.contains("content-type: text/event-stream"), "{head}");
        let mut others: Vec<_> = (0..3).map(|_| open_live(addr, id).1).collect();
        // A fifth GET for the same id is one too many, and live GETs are not
        // event subscribers.
        let (fifth, _) = open_live(addr, id);
        assert!(fifth.starts_with("http/1.1 503"), "{fifth}");
        assert_eq!(runtime.metrics.lock().unwrap().events.subscriber_count(), 0);

        let stream = runtime.live_streams.claim(id).expect("the id is free");
        stream.partial(&crate::host_protocol::LivePartial {
            revision: 1,
            committed: "So we ship it.".to_string(),
            tentative: " Then".to_string(),
        });
        let (name, data) = next_event(&mut reader);
        assert_eq!(name, "partial");
        assert!(data.contains(r#""committed":"So we ship it.""#), "{data}");
        stream.finish(&TranscriptionAnswer {
            text: "So we ship it. Then we rest.".to_string(),
            ..TranscriptionAnswer::default()
        });
        let (name, data) = next_event(&mut reader);
        assert_eq!(name, "final");
        assert!(
            data.contains(r#""text":"So we ship it. Then we rest.""#),
            "{data}"
        );
        for other in &mut others {
            assert_eq!(next_event(other).0, "partial");
            assert_eq!(next_event(other).0, "final");
        }
        // A GET after the end gets the answer at once.
        let (_, mut late) = open_live(addr, id);
        assert_eq!(next_event(&mut late).0, "final");
    }

    #[test]
    fn config_refuses_any_polish_model_while_the_env_sets_it() {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _) =
            super::HostAuth::resolve(Some("secret".to_string()), None, None, None).unwrap();
        let mut runtime = updater_runtime(dir.path().join("host-config.json"));
        runtime.live.set_auth(auth);
        runtime.polish = Arc::new(super::HostPolish::new(
            Arc::new(crate::local_models::LocalModels::new(
                dir.path().join("polish"),
            )),
            Arc::clone(&runtime.live),
            Default::default(),
            true,
        ));
        let runtime = Arc::new(runtime);
        let addr = serve_test_host(Arc::clone(&runtime));
        let post = |body: &str| {
            exchange(
                addr,
                &format!(
                    "POST /v1/config HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer secret\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
        };
        // Even an id that does not exist answers 409, since the value is not
        // checked while the env var decides.
        for body in [
            r#"{"polishModel":null}"#,
            r#"{"polishModel":"no-such-model"}"#,
            r#"{"voiceActivityDetection":false,"polishModel":"qwen3.5-0.8b"}"#,
        ] {
            let (status, answer) = post(body);
            assert_eq!(status, 409, "{body}: {answer}");
            assert!(answer.contains("FAIRSPOKEN_HOST_POLISH_MODEL"), "{answer}");
        }
        assert!(runtime.live.voice_activity_detection());

        let (status, answer) = post(r#"{"voiceActivityDetection":false}"#);
        assert_eq!(status, 200, "{answer}");
        assert!(
            answer.contains(r#""voiceActivityDetection":false"#),
            "{answer}"
        );
        assert!(answer.contains(r#""polishModel":null"#), "{answer}");
        let saved = super::load_persisted_config(&runtime.config_path)
            .unwrap()
            .unwrap();
        assert!(!saved.voice_activity_detection);
    }

    #[test]
    fn config_refuses_pairing_password_edits_while_the_env_sets_it() {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _) = super::HostAuth::resolve(
            Some("secret".to_string()),
            None,
            Some("env-password".to_string()),
            None,
        )
        .unwrap();
        let runtime = token_runtime(dir.path().join("host-config.json"), auth);
        let addr = serve_test_host(Arc::clone(&runtime));
        let post = |body: &str| {
            exchange(
                addr,
                &format!(
                    "POST /v1/config HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer secret\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
        };

        for body in [
            r#"{"pairingPassword":"another-one"}"#,
            r#"{"pairingPassword":null}"#,
            r#"{"maxActiveStreams":3,"pairingPassword":""}"#,
        ] {
            let (status, answer) = post(body);
            assert_eq!(status, 409, "{body}: {answer}");
            assert!(answer.contains("FAIRSPOKEN_HOST_PAIRING_PASSWORD"));
            assert!(!answer.contains("env-password"));
        }
        // Nothing applied, nothing saved.
        assert_eq!(
            runtime.live.auth().pairing_password.as_deref(),
            Some("env-password")
        );
        assert_eq!(runtime.live.max_active_streams(), 1);
        assert!(!runtime.config_path.exists());

        let (status, _) = post(r#"{"maxActiveStreams":3}"#);
        assert_eq!(status, 200, "other fields still apply");
        let (status, stats) = exchange(
            addr,
            "GET /v1/stats?token=secret HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(status, 200);
        let stats: serde_json::Value = serde_json::from_str(&stats).expect("stats json");
        assert_eq!(stats["pairingPasswordSource"], "env");
        assert_eq!(stats["pairingEnabled"], true);
        assert_eq!(stats["maxActiveStreams"], 3);
    }

    #[test]
    fn pairing_rate_limit_keys_on_the_last_forwarded_hop_and_stays_quiet_when_limited() {
        let dir = tempfile::tempdir().unwrap();
        let (auth, _) = super::HostAuth::resolve(
            Some("secret".to_string()),
            None,
            Some("right-password".to_string()),
            None,
        )
        .unwrap();
        let runtime = token_runtime(dir.path().join("host-config.json"), auth);
        let subscription = runtime
            .metrics
            .lock()
            .unwrap()
            .events
            .subscribe()
            .expect("subscribe");
        let addr = serve_test_host(Arc::clone(&runtime));
        let pair = |forwarded: &str, password: &str| {
            let body = format!(r#"{{"password":"{password}"}}"#);
            exchange(
                addr,
                &format!(
                    "POST /v1/pair HTTP/1.1\r\nHost: test\r\nX-Forwarded-For: {forwarded}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
            .0
        };

        // A client that rotates the address it claims, behind a proxy that
        // appends the one it saw, is still one client.
        for guess in 0..5 {
            assert_eq!(
                pair(&format!("10.9.0.{guess}, 100.64.0.7"), "wrong-guess"),
                401
            );
        }
        assert_eq!(pair("10.9.0.99, 100.64.0.7", "wrong-guess"), 429);
        assert_eq!(pair("10.9.0.98, 100.64.0.7", "right-password"), 429);
        assert_eq!(pair("100.64.0.8", "right-password"), 200);

        let events: Vec<_> = std::iter::from_fn(|| subscription.try_next())
            .filter(|frame| frame.starts_with("event: pairing\n"))
            .collect();
        // Five refusals and the success; nothing for the rate-limited tries.
        assert_eq!(events.len(), 6, "{events:?}");
        // Displayed as before: the first forwarded address.
        assert!(
            events[0].contains("\"client\":\"10.9.0.0\""),
            "{}",
            events[0]
        );
        assert!(events[5].contains("\"ok\":true"));
    }

    #[test]
    fn wav_header_checks_the_rate_and_claimed_length_before_decoding() {
        use super::check_wav_header;
        use tiny_http::StatusCode;
        let wav = |sample_rate: u32, frames: usize| {
            let mut bytes = Cursor::new(Vec::new());
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
            for _ in 0..frames {
                writer.write_sample(0_i16).unwrap();
            }
            writer.finalize().unwrap();
            bytes.into_inner()
        };

        assert!(check_wav_header(&wav(16_000, 16_000 * 10), 10).is_ok());
        assert!(check_wav_header(&wav(192_000, 10), 10).is_ok());
        assert_eq!(
            check_wav_header(&wav(384_000, 10), 10).unwrap_err().0,
            StatusCode(400)
        );
        let (status, message) = check_wav_header(&wav(16_000, 16_000 * 10 + 1), 10).unwrap_err();
        assert_eq!(status, StatusCode(413));
        assert!(message.contains("exceeds host maximum of 10 seconds"));
        // Not a WAV at all: decode_wav reports that.
        assert!(check_wav_header(b"garbage", 10).is_ok());
    }
}
