//! The app's client of the transcription host protocol (`host/PROTOCOL.md`).
//! The app talks to the server that it runs in its own process exactly as it
//! talks to a server on the tailnet: it streams a dictation's audio with
//! request frames, follows its live text on a second connection, and reads
//! the answer. It sends a complete recording to `POST /v1/transcriptions`
//! when it has to transcribe on this computer after a tailnet server failed,
//! and it changes its own server's settings with `POST /v1/config`.

use crate::audio::{AudioFrame, Downsampler, Recording, STREAM_SAMPLE_RATE};
use crate::host_protocol::{
    encode_audio_frame, encode_request_frame, encode_wav, Health, LiveEvent, TranscriptionAnswer,
    TranscriptionOptions, PROTOCOL_VERSION, TRANSCRIPTION_CONTENT_TYPE,
};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::CONTENT_TYPE;
use reqwest::Url;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Cursor, Read};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How many captured frames may wait for the upload relay. The relay moves
/// them on at once, so this only absorbs a scheduling hiccup.
const CAPTURE_CHANNEL_DEPTH: usize = 12;
/// How often a wait for an answer checks whether its dictation was cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(100);
/// The quick questions (hello, health, config) get an answer this fast, or
/// the server counts as not answering.
const QUICK_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a tailnet server has to answer `GET /v1/hello` when a dictation
/// starts. A server that cannot answer that in time will not transcribe it.
const START_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Connecting to this computer's own server is immediate.
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The error that a cancelled wait returns; the commit path's own message,
/// so that callers treat both alike.
pub const CANCELLED: &str = "Transcription was cancelled";

/// A server that the app talks to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerTarget {
    base_url: Url,
    token: String,
    /// A server on another machine, rather than the app's own.
    pub remote: bool,
    /// How long a connection to it may take.
    connect_timeout: Duration,
}

impl ServerTarget {
    /// The app's own server, at the address and with the token that it has
    /// now.
    pub fn this_computer(base_url: &str, token: &str) -> Result<Self, String> {
        Ok(Self {
            base_url: base_url_of(base_url)?,
            token: token.to_string(),
            remote: false,
            connect_timeout: LOCAL_CONNECT_TIMEOUT,
        })
    }

    /// The server on the tailnet that the person chose.
    pub fn tailnet(url: &str, token: &str, timeout_seconds: u16) -> Result<Self, String> {
        Ok(Self {
            base_url: validate_remote_base_url(url)?,
            token: token.trim().to_string(),
            remote: true,
            connect_timeout: Duration::from_secs(u64::from(timeout_seconds)),
        })
    }

    /// How the server is named in messages.
    pub fn display_name(&self) -> &'static str {
        if self.remote {
            "Your Bark server"
        } else {
            "This computer's server"
        }
    }

    fn url(&self, path: &str) -> Result<Url, String> {
        self.base_url
            .join(path)
            .map_err(|err| format!("Invalid server address: {err}"))
    }

    fn authorized(&self, request: RequestBuilder) -> RequestBuilder {
        if self.token.is_empty() {
            request
        } else {
            request.bearer_auth(&self.token)
        }
    }

    fn client(&self, timeout: Option<Duration>) -> Result<Client, String> {
        Client::builder()
            .connect_timeout(self.connect_timeout.min(timeout.unwrap_or(Duration::MAX)))
            .timeout(timeout)
            .build()
            .map_err(|err| format!("Failed to create the server client: {err}"))
    }

    fn unreachable(&self, err: reqwest::Error) -> String {
        format!("{} is unreachable: {err}", self.display_name())
    }

    /// The message for an answer that is not a success, with the server's
    /// own `{"error": …}` when it sent one.
    fn refused(&self, response: Response) -> String {
        let status = response.status();
        let message = response
            .json::<serde_json::Value>()
            .ok()
            .and_then(|body| body.get("error")?.as_str().map(str::to_string))
            .filter(|message| !message.trim().is_empty());
        match message {
            Some(message) => format!(
                "{} returned an error ({status}): {message}",
                self.display_name()
            ),
            None => format!("{} returned an error: {status}", self.display_name()),
        }
    }
}

/// `GET /v1/hello`, as far as a client needs it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub service: String,
    #[serde(default)]
    pub protocol: u32,
    #[serde(default)]
    pub name: String,
}

/// Asks the server who it is, and refuses one that does not speak this
/// app's protocol.
pub fn hello(target: &ServerTarget, timeout: Duration) -> Result<Hello, String> {
    let response = target
        .client(Some(timeout))?
        .get(target.url("v1/hello")?)
        .send()
        .map_err(|err| target.unreachable(err))?;
    if !response.status().is_success() {
        return Err(target.refused(response));
    }
    let hello: Hello = response.json().map_err(|_| {
        format!(
            "{} did not answer like a Bark server",
            target.display_name()
        )
    })?;
    if hello.service != "fairspoken-host" {
        return Err(format!(
            "{} did not answer like a Bark server",
            target.display_name()
        ));
    }
    if hello.protocol != PROTOCOL_VERSION {
        let name = Some(hello.name.trim())
            .filter(|name| !name.is_empty())
            .unwrap_or("This server");
        return Err(crate::tailnet_discovery::needs_updating(name));
    }
    Ok(hello)
}

/// Checks that the server speaks this app's protocol and accepts its token.
pub fn check(target: &ServerTarget) -> Result<Health, String> {
    hello(target, QUICK_TIMEOUT)?;
    let response = target
        .authorized(
            target
                .client(Some(QUICK_TIMEOUT))?
                .get(target.url("v1/health")?),
        )
        .send()
        .map_err(|err| target.unreachable(err))?;
    if !response.status().is_success() {
        return Err(target.refused(response));
    }
    response
        .json::<Health>()
        .map_err(|err| format!("The server's health answer was invalid: {err}"))
}

/// `POST /v1/config`: changes the settings that belong to the server.
pub fn post_config(
    target: &ServerTarget,
    body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let response = target
        .authorized(
            target
                .client(Some(QUICK_TIMEOUT))?
                .post(target.url("v1/config")?)
                .json(body),
        )
        .send()
        .map_err(|err| target.unreachable(err))?;
    if !response.status().is_success() {
        return Err(target.refused(response));
    }
    response
        .json()
        .map_err(|err| format!("The server's settings answer was invalid: {err}"))
}

/// `GET /v1/stats`.
pub fn stats(target: &ServerTarget) -> Result<serde_json::Value, String> {
    let response = target
        .authorized(
            target
                .client(Some(QUICK_TIMEOUT))?
                .get(target.url("v1/stats")?),
        )
        .send()
        .map_err(|err| target.unreachable(err))?;
    if !response.status().is_success() {
        return Err(target.refused(response));
    }
    response
        .json()
        .map_err(|err| format!("The server's stats were invalid: {err}"))
}

/// Reads a transcription answer, or the error that the server sent instead.
fn read_answer(target: &ServerTarget, response: Response) -> Result<TranscriptionAnswer, String> {
    if !response.status().is_success() {
        return Err(target.refused(response));
    }
    response
        .json::<TranscriptionAnswer>()
        .map_err(|err| format!("{}'s answer was invalid: {err}", target.display_name()))
}

/// How a streamed dictation ended.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamFinish {
    /// The server's answer, boxed because it is much larger than the text.
    Answer(Box<TranscriptionAnswer>),
    /// The person skipped the polish, so this is the stream's `cleaned`
    /// text, and the answer was not waited for.
    Skipped(String),
}

/// Waits for a worker's answer until it comes, `cancel` is set or `wait`
/// has passed, or until `skipped` has the text to use instead. The worker is
/// left to finish on its own after a cancel, a skip or a timeout, so that a
/// server that stopped answering cannot hold the app.
fn wait_for_answer(
    target: &ServerTarget,
    answers: &Receiver<Result<TranscriptionAnswer, String>>,
    cancel: &AtomicBool,
    wait: Option<Duration>,
    skipped: impl Fn() -> Option<String>,
) -> Result<StreamFinish, String> {
    let deadline = wait.map(|wait| Instant::now() + wait);
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED.to_string());
        }
        if let Some(text) = skipped() {
            return Ok(StreamFinish::Skipped(text));
        }
        match answers.recv_timeout(CANCEL_POLL) {
            Ok(answer) => return answer.map(|answer| StreamFinish::Answer(Box::new(answer))),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(format!(
                        "{} did not answer within {}s of the recording ending",
                        target.display_name(),
                        wait.unwrap_or_default().as_secs()
                    ));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(format!(
                    "The upload to {} stopped without an answer",
                    target.display_name()
                ))
            }
        }
    }
}

/// Transcribes a complete recording with `POST /v1/transcriptions`.
pub fn transcribe(
    target: &ServerTarget,
    options: &TranscriptionOptions,
    recording: &Recording,
    cancel: &AtomicBool,
) -> Result<TranscriptionAnswer, String> {
    let mut body = encode_request_frame(options);
    body.extend(encode_wav(&at_stream_rate(recording))?);
    let client = target.client(None)?;
    let request = target.authorized(
        client
            .post(target.url("v1/transcriptions")?)
            .header(CONTENT_TYPE, TRANSCRIPTION_CONTENT_TYPE)
            .body(body),
    );
    let (answer_tx, answer_rx) = mpsc::channel();
    let worker_target = target.clone();
    thread::Builder::new()
        .name("server-transcription".to_string())
        .spawn(move || {
            let answer = request
                .send()
                .map_err(|err| worker_target.unreachable(err))
                .and_then(|response| read_answer(&worker_target, response));
            let _ = answer_tx.send(answer);
        })
        .map_err(|err| format!("Failed to start the transcription upload: {err}"))?;
    match wait_for_answer(target, &answer_rx, cancel, None, || None)? {
        StreamFinish::Answer(answer) => Ok(*answer),
        StreamFinish::Skipped(_) => Err(CANCELLED.to_string()),
    }
}

/// The recording brought down to 16 kHz, the rate that servers transcribe
/// at, so that the upload is a third of the size of 48 kHz capture.
fn at_stream_rate(recording: &Recording) -> Recording {
    match Downsampler::new(recording.sample_rate) {
        Some(mut downsampler) => {
            let mut pcm_i16 = downsampler.process(&recording.pcm_i16);
            pcm_i16.extend(downsampler.flush());
            Recording {
                pcm_i16,
                sample_rate: STREAM_SAMPLE_RATE,
                dropped_stream_frames: 0,
            }
        }
        None => recording.clone(),
    }
}

/// What the streaming body carries next.
enum Upload {
    Audio(AudioFrame),
    Options(Box<TranscriptionOptions>),
}

/// The state of a tailnet server's quick check at the start of a dictation.
const PROBE_PENDING: u8 = 0;
const PROBE_ANSWERED: u8 = 1;
const PROBE_FAILED: u8 = 2;

/// A dictation streaming to a server: audio frames as they are captured,
/// request frames as the app learns more, and the answer once the body ends.
pub struct StreamSession {
    target: ServerTarget,
    /// Taken at the finish, so that the body can end even while a
    /// `StreamUpdater` is still held somewhere.
    uploads: Arc<Mutex<Option<Sender<Upload>>>>,
    /// The request frame that the body ends with, set at release.
    closing: Arc<Mutex<Option<TranscriptionOptions>>>,
    /// Set to make the body fail, so that the server drops the stream.
    abort: Arc<AtomicBool>,
    answers: Receiver<Result<TranscriptionAnswer, String>>,
    /// For a tailnet server: whether it answered `GET /v1/hello`.
    probe: Arc<AtomicU8>,
    /// Ends the live text follower.
    live_stop: Arc<AtomicBool>,
    /// The stream's `cleaned` text, once the live text has brought it.
    cleaned: Arc<Mutex<Option<String>>>,
}

/// Starts a streaming dictation on `target`. `first` is the first request
/// frame, which sets the language, the hints, super mode and the live text's
/// id. When `first` has a `liveId`, `on_live` hears the live text's
/// `partial` events while the person speaks, and its `cleaned` event after
/// release. The returned sender takes the captured audio.
pub fn start_stream(
    target: &ServerTarget,
    first: TranscriptionOptions,
    on_live: impl FnMut(LiveEvent) + Send + 'static,
) -> Result<(StreamSession, SyncSender<AudioFrame>), String> {
    let (capture_tx, capture_rx) = mpsc::sync_channel::<AudioFrame>(CAPTURE_CHANNEL_DEPTH);
    // The capture callback drops frames when its bounded channel is full,
    // and a slow network write would fill it in about 130 ms. The relay
    // moves frames into an unbounded queue straight away, so that a stalled
    // link delays audio instead of losing it.
    let (uploads, upload_rx) = mpsc::channel::<Upload>();
    let relay = uploads.clone();
    thread::Builder::new()
        .name("server-stream-relay".to_string())
        .spawn(move || {
            for frame in capture_rx {
                if relay.send(Upload::Audio(frame)).is_err() {
                    break;
                }
            }
        })
        .map_err(|err| format!("Failed to start the audio relay: {err}"))?;

    let live_stop = Arc::new(AtomicBool::new(false));
    let cleaned = Arc::new(Mutex::new(None));
    if let Some(live_id) = first.live_id.clone() {
        follow_live(
            target,
            &live_id,
            Arc::clone(&live_stop),
            Arc::clone(&cleaned),
            on_live,
        );
    }

    let probe = Arc::new(AtomicU8::new(PROBE_ANSWERED));
    if target.remote {
        probe.store(PROBE_PENDING, Ordering::SeqCst);
        let probe = Arc::clone(&probe);
        let target = target.clone();
        thread::Builder::new()
            .name("server-start-probe".to_string())
            .spawn(move || {
                let answered = hello(&target, START_PROBE_TIMEOUT).is_ok();
                probe.store(
                    if answered {
                        PROBE_ANSWERED
                    } else {
                        PROBE_FAILED
                    },
                    Ordering::SeqCst,
                );
            })
            .map_err(|err| format!("Failed to check the server: {err}"))?;
    }

    let closing = Arc::new(Mutex::new(None));
    let abort = Arc::new(AtomicBool::new(false));
    let body = StreamBody::new(&first, upload_rx, Arc::clone(&closing), Arc::clone(&abort));
    // No total timeout: the body lasts as long as the recording. A server
    // that stops answering after the upload is the finish's to give up on.
    let client = target.client(None)?;
    let request = target.authorized(
        client
            .post(target.url("v1/transcriptions/stream")?)
            .header(CONTENT_TYPE, TRANSCRIPTION_CONTENT_TYPE)
            .body(reqwest::blocking::Body::new(body)),
    );
    let (answer_tx, answers) = mpsc::channel();
    let worker_target = target.clone();
    thread::Builder::new()
        .name("server-stream".to_string())
        .spawn(move || {
            let answer = request
                .send()
                .map_err(|err| worker_target.unreachable(err))
                .and_then(|response| read_answer(&worker_target, response));
            let _ = answer_tx.send(answer);
        })
        .map_err(|err| format!("Failed to start the transcription stream: {err}"))?;

    Ok((
        StreamSession {
            target: target.clone(),
            uploads: Arc::new(Mutex::new(Some(uploads))),
            closing,
            abort,
            answers,
            probe,
            live_stop,
            cleaned,
        },
        capture_tx,
    ))
}

impl StreamSession {
    pub fn target(&self) -> &ServerTarget {
        &self.target
    }

    /// What sends request frames between the audio frames, from any thread.
    pub fn updater(&self) -> StreamUpdater {
        StreamUpdater(Arc::clone(&self.uploads))
    }

    /// Ends the body with `last`, once the captured audio has gone, and
    /// waits for the answer: for at most `wait` (none for no limit), and
    /// only until `cancel` is set. Once `skip` is set and the stream's
    /// `cleaned` text has come, that text is returned without waiting for
    /// the answer. A tailnet server that did not answer its quick check at
    /// the start is not waited for at all.
    ///
    /// After a skip the request is dropped, but its connection stays open
    /// until the server answers, because the blocking client cannot abort a
    /// request that it is waiting on.
    pub fn finish(
        self,
        last: TranscriptionOptions,
        cancel: &AtomicBool,
        skip: &AtomicBool,
        wait: Option<Duration>,
    ) -> Result<StreamFinish, String> {
        if let Ok(mut closing) = self.closing.lock() {
            *closing = Some(last);
        }
        // The body ends once capture has stopped and this sender is gone.
        self.close_uploads();
        if self.target.remote {
            // The quick check had as long as the recording to answer; a
            // short one may still be waiting for it.
            let started = Instant::now();
            while self.probe.load(Ordering::SeqCst) == PROBE_PENDING
                && started.elapsed() < START_PROBE_TIMEOUT
                && !cancel.load(Ordering::SeqCst)
            {
                thread::sleep(Duration::from_millis(20));
            }
            if self.probe.load(Ordering::SeqCst) != PROBE_ANSWERED {
                self.abort.store(true, Ordering::SeqCst);
                return Err(format!(
                    "{} did not answer when the dictation started",
                    self.target.display_name()
                ));
            }
        }
        let skipped = || {
            if !skip.load(Ordering::SeqCst) {
                return None;
            }
            lock_cleaned(&self.cleaned).clone()
        };
        let answer = wait_for_answer(&self.target, &self.answers, cancel, wait, skipped);
        if answer.is_err() {
            self.abort.store(true, Ordering::SeqCst);
        }
        answer
    }

    /// Drops the dictation: the upload fails, so the server drops its job,
    /// and nothing waits for the threads that served it.
    pub fn cancel(self) {
        self.abort.store(true, Ordering::SeqCst);
        self.close_uploads();
    }

    fn close_uploads(&self) {
        if let Ok(mut uploads) = self.uploads.lock() {
            uploads.take();
        }
    }
}

/// Sends request frames into a stream while it lasts.
#[derive(Clone)]
pub struct StreamUpdater(Arc<Mutex<Option<Sender<Upload>>>>);

impl StreamUpdater {
    /// Sends a request frame between the audio frames. Its fields replace
    /// the same fields of the frames before it. False once the stream has
    /// ended.
    pub fn update(&self, options: TranscriptionOptions) -> bool {
        self.0
            .lock()
            .ok()
            .and_then(|uploads| {
                uploads
                    .as_ref()
                    .map(|uploads| uploads.send(Upload::Options(Box::new(options))).is_ok())
            })
            .unwrap_or(false)
    }
}

impl Drop for StreamSession {
    fn drop(&mut self) {
        self.live_stop.store(true, Ordering::SeqCst);
    }
}

/// The streaming request body: the first request frame, then the captured
/// audio brought down to 16 kHz (the rate that servers transcribe at, a
/// third of the bytes of 48 kHz capture) and the later request frames, in
/// the order that they came, then the closing request frame.
struct StreamBody {
    uploads: Receiver<Upload>,
    pending: Cursor<Vec<u8>>,
    downsampler: Option<Downsampler>,
    closing: Arc<Mutex<Option<TranscriptionOptions>>>,
    abort: Arc<AtomicBool>,
    ended: bool,
}

impl StreamBody {
    fn new(
        first: &TranscriptionOptions,
        uploads: Receiver<Upload>,
        closing: Arc<Mutex<Option<TranscriptionOptions>>>,
        abort: Arc<AtomicBool>,
    ) -> Self {
        Self {
            uploads,
            pending: Cursor::new(encode_request_frame(first)),
            downsampler: None,
            closing,
            abort,
            ended: false,
        }
    }

    fn resample_to_stream_rate(&mut self, frame: AudioFrame) -> AudioFrame {
        if self
            .downsampler
            .as_ref()
            .is_none_or(|downsampler| downsampler.input_rate() != frame.sample_rate)
        {
            self.downsampler = Downsampler::new(frame.sample_rate);
        }
        match &mut self.downsampler {
            Some(downsampler) => AudioFrame {
                pcm_i16: downsampler.process(&frame.pcm_i16),
                sample_rate: STREAM_SAMPLE_RATE,
            },
            None => frame,
        }
    }

    fn encode_audio(&mut self, frame: &AudioFrame) {
        let mut encoded = Vec::with_capacity(8 + frame.pcm_i16.len() * 2);
        encode_audio_frame(frame, &mut encoded);
        self.pending = Cursor::new(encoded);
    }

    /// The end of the body: the filter's last outputs and the closing frame.
    fn finish(&mut self) {
        self.ended = true;
        let mut tail = Vec::new();
        if let Some(samples) = self
            .downsampler
            .as_mut()
            .map(Downsampler::flush)
            .filter(|samples| !samples.is_empty())
        {
            encode_audio_frame(
                &AudioFrame {
                    pcm_i16: samples,
                    sample_rate: STREAM_SAMPLE_RATE,
                },
                &mut tail,
            );
        }
        if let Some(closing) = self.closing.lock().ok().and_then(|mut slot| slot.take()) {
            tail.extend(encode_request_frame(&closing));
        }
        self.pending = Cursor::new(tail);
    }
}

impl Read for StreamBody {
    fn read(&mut self, target: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.abort.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("the dictation was dropped"));
            }
            let read = self.pending.read(target)?;
            if read > 0 {
                return Ok(read);
            }
            if self.ended {
                return Ok(0);
            }
            match self.uploads.recv_timeout(CANCEL_POLL) {
                Ok(Upload::Audio(frame)) => {
                    let frame = self.resample_to_stream_rate(frame);
                    // A few capture samples may not complete an output yet.
                    if !frame.pcm_i16.is_empty() {
                        self.encode_audio(&frame);
                    }
                }
                Ok(Upload::Options(options)) => {
                    self.pending = Cursor::new(encode_request_frame(&options));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => self.finish(),
            }
        }
    }
}

fn lock_cleaned(cleaned: &Mutex<Option<String>>) -> std::sync::MutexGuard<'_, Option<String>> {
    cleaned
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Follows `GET /v1/transcriptions/live` for `live_id` on a thread of its
/// own, handing each `partial` and the `cleaned` event to `on_live`, until
/// the stream ends or `stop` is set. The `cleaned` text is kept in
/// `cleaned` before `on_live` hears of it, so that a skip can use it.
fn follow_live(
    target: &ServerTarget,
    live_id: &str,
    stop: Arc<AtomicBool>,
    cleaned: Arc<Mutex<Option<String>>>,
    mut on_live: impl FnMut(LiveEvent) + Send + 'static,
) {
    let target = target.clone();
    let live_id = live_id.to_string();
    let _ = thread::Builder::new()
        .name("server-live-text".to_string())
        .spawn(move || {
            let Ok(mut url) = target.url("v1/transcriptions/live") else {
                return;
            };
            url.query_pairs_mut().append_pair("id", &live_id);
            let Ok(client) = target.client(None) else {
                return;
            };
            let Ok(response) = target.authorized(client.get(url)).send() else {
                return;
            };
            if !response.status().is_success() {
                return;
            }
            read_live_events(BufReader::new(response), &stop, |event| match event {
                LiveEvent::Partial(_) => {
                    on_live(event);
                    true
                }
                LiveEvent::Cleaned(ref text) => {
                    *lock_cleaned(&cleaned) = Some(text.text.clone());
                    on_live(event);
                    true
                }
                LiveEvent::Final(_) | LiveEvent::Error(_) => false,
            });
        });
}

/// Reads Server-Sent Events until the stream ends, `stop` is set or
/// `on_event` returns false. Comments (the heartbeat) and events of a type
/// that this client does not know are skipped.
fn read_live_events(
    reader: impl BufRead,
    stop: &AtomicBool,
    mut on_event: impl FnMut(LiveEvent) -> bool,
) {
    let mut event = String::new();
    let mut data = String::new();
    for line in reader.lines() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(line) = line else {
            return;
        };
        if line.is_empty() {
            if !data.is_empty() {
                if let Ok(Some(parsed)) = LiveEvent::parse(&event, &data) {
                    if !on_event(parsed) {
                        return;
                    }
                }
            }
            event.clear();
            data.clear();
        } else if let Some(name) = line.strip_prefix("event:") {
            event = name.trim().to_string();
        } else if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.trim_start());
        }
    }
}

fn base_url_of(raw_url: &str) -> Result<Url, String> {
    Url::parse(&format!("{}/", raw_url.trim().trim_end_matches('/')))
        .map_err(|err| format!("Invalid server address: {err}"))
}

fn validate_remote_base_url(raw_url: &str) -> Result<Url, String> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Choose your Bark server in Settings first".to_string());
    }
    let url = Url::parse(trimmed).map_err(|err| format!("Invalid server address: {err}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("The server address must not contain a user name or password".to_string());
    }

    let scheme = url.scheme();
    let host = url
        .host_str()
        .ok_or_else(|| "The server address must include a host".to_string())?;
    if scheme != "https" && !(scheme == "http" && host_allows_plain_http(host)) {
        return Err(
            "This address must start with https:// because the server isn't on this computer, your home network or your Tailscale network."
                .to_string(),
        );
    }

    base_url_of(trimmed)
}

fn host_allows_plain_http(host: &str) -> bool {
    if matches!(host, "localhost" | "localhost.") {
        return true;
    }

    let Ok(ip) = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    else {
        return host_is_private_name(host);
    };
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.octets()[0] == 169
                || is_tailscale_cgnat(ip)
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Tailscale assigns node addresses from the 100.64.0.0/10 CGNAT range, and
/// tailnet traffic is already WireGuard-encrypted end to end.
pub(crate) fn is_tailscale_cgnat(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

/// Names that can only resolve inside a private network: Tailscale MagicDNS
/// (`box` or `box.tailnet-name.ts.net`) and mDNS (`box.local`).
fn host_is_private_name(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !host.is_empty()
        && (!host.contains('.') || host.ends_with(".ts.net") || host.ends_with(".local"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_protocol::{read_body_frame, BodyFrame};

    /// Everything a body would carry for these uploads, decoded.
    fn streamed(
        first: TranscriptionOptions,
        uploads: Vec<Upload>,
        closing: Option<TranscriptionOptions>,
    ) -> Vec<BodyFrame> {
        let (tx, rx) = mpsc::channel();
        for upload in uploads {
            tx.send(upload).unwrap();
        }
        drop(tx);
        let mut body = Vec::new();
        StreamBody::new(
            &first,
            rx,
            Arc::new(Mutex::new(closing)),
            Arc::new(AtomicBool::new(false)),
        )
        .read_to_end(&mut body)
        .unwrap();
        let mut reader = body.as_slice();
        let mut frames = Vec::new();
        while let Some(frame) = read_body_frame(&mut reader).unwrap() {
            frames.push(frame);
        }
        frames
    }

    fn language(code: &str) -> TranscriptionOptions {
        TranscriptionOptions {
            language: Some(code.to_string()),
            ..TranscriptionOptions::default()
        }
    }

    #[test]
    fn the_body_starts_and_ends_with_request_frames_around_16_khz_audio() {
        // 100 callbacks of 10 ms at 48 kHz, with a frame for the format
        // halfway through.
        let mut uploads: Vec<Upload> = (0..100)
            .map(|_| {
                Upload::Audio(AudioFrame {
                    pcm_i16: vec![1_000; 480],
                    sample_rate: 48_000,
                })
            })
            .collect();
        uploads.insert(
            50,
            Upload::Options(Box::new(TranscriptionOptions {
                format: Some(bark_core::polish_input::Format::Email),
                ..TranscriptionOptions::default()
            })),
        );
        let closing = TranscriptionOptions {
            text_before: Some("Hi Sam,".to_string()),
            ..TranscriptionOptions::default()
        };
        let frames = streamed(language("en"), uploads, Some(closing));
        let BodyFrame::Request(first) = &frames[0] else {
            panic!("the body starts with a request frame");
        };
        assert_eq!(first.language.as_deref(), Some("en"));
        let BodyFrame::Request(last) = frames.last().unwrap() else {
            panic!("the body ends with the closing request frame");
        };
        assert_eq!(last.text_before.as_deref(), Some("Hi Sam,"));
        let requests = frames
            .iter()
            .filter(|frame| matches!(frame, BodyFrame::Request(_)))
            .count();
        assert_eq!(requests, 3);
        let samples: Vec<i16> = frames
            .into_iter()
            .filter_map(|frame| match frame {
                BodyFrame::Audio(frame) => {
                    assert_eq!(frame.sample_rate, 16_000);
                    Some(frame.pcm_i16)
                }
                BodyFrame::Request(_) => None,
            })
            .flatten()
            .collect();
        assert_eq!(samples.len(), 16_000);
        assert!(samples[1_000..15_000]
            .iter()
            .all(|s| (s - 1_000).abs() <= 1));
    }

    #[test]
    fn audio_already_at_16_khz_goes_as_it_is() {
        let native = AudioFrame {
            pcm_i16: vec![1, -2, 3],
            sample_rate: 16_000,
        };
        let frames = streamed(
            TranscriptionOptions::default(),
            vec![Upload::Audio(native.clone())],
            None,
        );
        assert_eq!(frames.len(), 2);
        let BodyFrame::Audio(sent) = &frames[1] else {
            panic!("the audio follows the first frame");
        };
        assert_eq!((sent.sample_rate, &sent.pcm_i16), (16_000, &native.pcm_i16));
    }

    #[test]
    fn an_aborted_body_fails_so_that_the_server_drops_the_stream() {
        let (_tx, rx) = mpsc::channel();
        let abort = Arc::new(AtomicBool::new(false));
        let mut body = StreamBody::new(
            &TranscriptionOptions::default(),
            rx,
            Arc::new(Mutex::new(None)),
            Arc::clone(&abort),
        );
        let mut buffer = [0u8; 4];
        assert!(body.read(&mut buffer).is_ok());
        abort.store(true, Ordering::SeqCst);
        assert!(body.read(&mut buffer).is_err());
    }

    #[test]
    fn live_events_are_read_until_the_stream_ends() {
        let stream = "event: partial\ndata: {\"revision\":1,\"committed\":\"Hello\",\"tentative\":\" wor\"}\n\n: ping\n\nevent: mystery\ndata: {}\n\nevent: partial\ndata: {\"revision\":2,\"committed\":\"Hello world\",\"tentative\":\"\"}\n\nevent: cleaned\ndata: {\"text\":\"Hello world.\"}\n\nevent: error\ndata: {\"status\":500,\"error\":\"boom\"}\n\nevent: partial\ndata: {\"revision\":3,\"committed\":\"never\",\"tentative\":\"\"}\n\n";
        let mut seen = Vec::new();
        read_live_events(stream.as_bytes(), &AtomicBool::new(false), |event| {
            let go_on = matches!(event, LiveEvent::Partial(_) | LiveEvent::Cleaned(_));
            seen.push(event);
            go_on
        });
        assert_eq!(seen.len(), 4);
        assert!(matches!(&seen[1], LiveEvent::Partial(p) if p.committed == "Hello world"));
        assert!(matches!(&seen[2], LiveEvent::Cleaned(c) if c.text == "Hello world."));
        assert!(matches!(&seen[3], LiveEvent::Error(e) if e.status == 500));
    }

    #[test]
    fn a_cancelled_wait_returns_at_once() {
        let target = ServerTarget::this_computer("http://127.0.0.1:9", "t").unwrap();
        let (_answer_tx, answers) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&cancel);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            setter.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let err = wait_for_answer(&target, &answers, &cancel, None, || None).unwrap_err();
        assert_eq!(err, CANCELLED);
        assert!(started.elapsed() < Duration::from_secs(2));
        let timed_out = wait_for_answer(
            &target,
            &answers,
            &AtomicBool::new(false),
            Some(Duration::from_millis(200)),
            || None,
        )
        .unwrap_err();
        assert!(timed_out.contains("did not answer"), "{timed_out}");
    }

    #[test]
    fn a_skip_returns_the_cleaned_text_once_it_has_come() {
        let target = ServerTarget::this_computer("http://127.0.0.1:9", "t").unwrap();
        let (answer_tx, answers) = mpsc::channel();
        let cleaned = Arc::new(Mutex::new(None::<String>));
        let skip = AtomicBool::new(true);
        let skipped = || {
            skip.load(Ordering::SeqCst)
                .then(|| lock_cleaned(&cleaned).clone())
                .flatten()
        };
        // Skip was pressed, but the cleaned text has not come: the answer wins.
        answer_tx
            .send(Ok(TranscriptionAnswer {
                text: "Polished.".to_string(),
                ..TranscriptionAnswer::default()
            }))
            .unwrap();
        let answered = wait_for_answer(&target, &answers, &AtomicBool::new(false), None, skipped);
        assert!(matches!(answered, Ok(StreamFinish::Answer(a)) if a.text == "Polished."));
        // Once it has come, the skip returns it without waiting.
        *lock_cleaned(&cleaned) = Some("Cleaned.".to_string());
        let started = Instant::now();
        let skipped = wait_for_answer(&target, &answers, &AtomicBool::new(false), None, skipped);
        assert_eq!(skipped, Ok(StreamFinish::Skipped("Cleaned.".to_string())));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_tailnet_server_that_does_not_answer_its_check_is_not_waited_for() {
        // Nothing listens on port 9.
        let target = ServerTarget::tailnet("http://127.0.0.1:9", "", 30).unwrap();
        let (session, audio) = start_stream(&target, TranscriptionOptions::default(), |_| {})
            .expect("the stream starts");
        drop(audio);
        let started = Instant::now();
        let err = session
            .finish(
                TranscriptionOptions::default(),
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                Some(Duration::from_secs(60)),
            )
            .unwrap_err();
        assert!(err.contains("did not answer"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn tailnet_addresses_need_https_unless_they_are_private() {
        for ok in [
            "http://192.168.0.35:48173",
            "http://10.0.0.2:48173",
            "http://localhost:48173",
            "http://100.101.102.103:48173",
            "http://mac-mini:48173",
            "http://mac-mini.tail1234.ts.net:48173",
            "http://build-box.local:48173",
            "http://[fd7a:115c:a1e0::1]:48173",
            "https://host.example.com",
        ] {
            assert!(validate_remote_base_url(ok).is_ok(), "{ok}");
        }
        for refused in [
            "http://100.128.0.1:48173",
            "http://evil.ts.net.example.com:48173",
            "http://example.com:48173",
            "",
        ] {
            assert!(validate_remote_base_url(refused).is_err(), "{refused}");
        }
        // The path is kept, so a server behind a prefix still works.
        let target = ServerTarget::tailnet("https://host.example.com/bark/", " t ", 30).unwrap();
        assert_eq!(
            target.url("v1/hello").unwrap().as_str(),
            "https://host.example.com/bark/v1/hello"
        );
        assert_eq!(target.token, "t");
    }
}
