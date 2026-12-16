//! `GET /v1/transcriptions/live`: the text of a stream as it is heard, on a
//! second connection (PROTOCOL.md, "Live text").
//!
//! A stream and its `GET`s meet in the registry by the stream's `liveId`,
//! and they may arrive in either order. An id waits 30 s for the other side.
//! After the stream ends, its last event (`final` or `error`) is kept for
//! 30 s, so that a `GET` that comes late still gets it.

use super::events::{sse_frame, FrameWriter, SseWriter, HEARTBEAT_INTERVAL};
use super::*;
use crate::host_protocol::{
    is_live_id, LiveCleaned, LiveError, LiveEvent, LivePartial, TranscriptionAnswer,
};
use std::sync::atomic::AtomicBool;

/// How long an id waits for its stream, and how long a stream's end is kept.
pub(super) const LIVE_RETENTION: Duration = Duration::from_secs(30);
/// `GET`s that may follow one stream at once.
pub(super) const MAX_LIVE_SUBSCRIBERS: usize = 4;
/// Ids that the registry holds at once, waiting, running or ended. Each one
/// is small, but a client that kept making new ones should not grow the host
/// without limit.
const MAX_LIVE_IDS: usize = 256;
/// Frames buffered for one `GET`. A partial is sent every few seconds, so a
/// subscriber this far behind has gone, and it is dropped.
const LIVE_BUFFER: usize = 256;

const NO_STREAM: &str = "No stream with this id";

/// One frame for a subscriber, and whether it is the last.
type LiveFrame = (Arc<str>, bool);

#[derive(Default)]
pub(super) struct LiveRegistry {
    entries: Mutex<HashMap<String, LiveEntry>>,
    next_subscriber: AtomicU64,
}

struct LiveEntry {
    created: Instant,
    phase: Phase,
    subscribers: Vec<(u64, SyncSender<LiveFrame>)>,
    /// The newest partial, for a `GET` that joins a running stream.
    last_partial: Option<Arc<str>>,
    /// The `cleaned` event, once it has been sent. No partial follows it.
    cleaned: Option<Arc<str>>,
}

enum Phase {
    /// A `GET` came first, and the stream has not started.
    Waiting,
    Running,
    /// The stream ended with this frame.
    Ended {
        at: Instant,
        frame: Arc<str>,
    },
}

/// Why a stream may not take a `liveId`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ClaimError {
    /// Another stream is using the id, or used it in the last 30 s.
    InUse,
    /// The registry holds as many ids as it takes.
    Full,
}

impl LiveEntry {
    fn new(phase: Phase) -> Self {
        Self {
            created: Instant::now(),
            phase,
            subscribers: Vec::new(),
            last_partial: None,
            cleaned: None,
        }
    }

    /// Sends `frame` to every subscriber, dropping the ones that went away
    /// or fell too far behind.
    fn send(&mut self, frame: &Arc<str>, last: bool) {
        self.subscribers
            .retain(|(_, tx)| tx.try_send((Arc::clone(frame), last)).is_ok());
    }
}

impl LiveRegistry {
    /// Forgets the ids that nothing needs any more: ended streams after
    /// their 30 s, and ids that waited 30 s for a stream with nobody left
    /// listening.
    fn purge(entries: &mut HashMap<String, LiveEntry>, now: Instant) {
        entries.retain(|_, entry| match &entry.phase {
            Phase::Ended { at, .. } => now.duration_since(*at) < LIVE_RETENTION,
            Phase::Waiting => {
                !entry.subscribers.is_empty() || now.duration_since(entry.created) < LIVE_RETENTION
            }
            Phase::Running => true,
        });
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, LiveEntry>> {
        lock_unpoisoned(&self.entries)
    }

    /// A `GET` for `id`. `Err` is the message of a `503`.
    pub(super) fn subscribe(self: &Arc<Self>, id: &str) -> Result<LiveSubscription, String> {
        let mut entries = self.lock();
        let now = Instant::now();
        Self::purge(&mut entries, now);
        if !entries.contains_key(id) && entries.len() >= MAX_LIVE_IDS {
            return Err("Too many live streams; try again shortly".to_string());
        }
        let entry = entries
            .entry(id.to_string())
            .or_insert_with(|| LiveEntry::new(Phase::Waiting));
        let (tx, rx) = mpsc::sync_channel(LIVE_BUFFER);
        let mut subscription = LiveSubscription {
            registry: Arc::clone(self),
            id: id.to_string(),
            subscriber: None,
            rx,
            deadline: None,
        };
        match &entry.phase {
            // The stream has ended: its last event at once, and nothing more.
            Phase::Ended { frame, .. } => {
                let _ = tx.try_send((Arc::clone(frame), true));
                return Ok(subscription);
            }
            Phase::Waiting => subscription.deadline = Some(entry.created + LIVE_RETENTION),
            Phase::Running => {}
        }
        if entry.subscribers.len() >= MAX_LIVE_SUBSCRIBERS {
            return Err(format!(
                "Too many listeners for this stream (limit {MAX_LIVE_SUBSCRIBERS})"
            ));
        }
        for frame in [&entry.last_partial, &entry.cleaned].into_iter().flatten() {
            let _ = tx.try_send((Arc::clone(frame), false));
        }
        let subscriber = self.next_subscriber.fetch_add(1, Ordering::Relaxed);
        entry.subscribers.push((subscriber, tx));
        subscription.subscriber = Some(subscriber);
        Ok(subscription)
    }

    /// A stream that names `id` in its first request frame.
    pub(super) fn claim(self: &Arc<Self>, id: &str) -> Result<Arc<LiveHandle>, ClaimError> {
        let mut entries = self.lock();
        Self::purge(&mut entries, Instant::now());
        let full = entries.len() >= MAX_LIVE_IDS;
        match entries.get_mut(id) {
            Some(entry) => match entry.phase {
                Phase::Waiting => entry.phase = Phase::Running,
                Phase::Running | Phase::Ended { .. } => return Err(ClaimError::InUse),
            },
            None if full => return Err(ClaimError::Full),
            None => {
                entries.insert(id.to_string(), LiveEntry::new(Phase::Running));
            }
        }
        Ok(Arc::new(LiveHandle {
            registry: Arc::clone(self),
            id: id.to_string(),
            ended: AtomicBool::new(false),
        }))
    }

    fn unsubscribe(&self, id: &str, subscriber: u64) {
        if let Some(entry) = self.lock().get_mut(id) {
            entry.subscribers.retain(|(other, _)| *other != subscriber);
        }
    }

    /// Ends an id that waited its 30 s and still has no stream: its `GET`s
    /// get `error` 404.
    fn expire_if_waiting(&self, id: &str) {
        let mut entries = self.lock();
        let Some(entry) = entries.get_mut(id) else {
            return;
        };
        if matches!(entry.phase, Phase::Waiting) && entry.created.elapsed() >= LIVE_RETENTION {
            let frame = live_frame(&LiveEvent::Error(LiveError {
                status: 404,
                error: NO_STREAM.to_string(),
            }));
            entry.send(&frame, true);
            entries.remove(id);
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.lock().len()
    }
}

fn live_frame(event: &LiveEvent) -> Arc<str> {
    sse_frame(event.name(), &event.data()).into()
}

/// The stream's side of an id: it sends the partials and the end.
pub(super) struct LiveHandle {
    registry: Arc<LiveRegistry>,
    id: String,
    ended: AtomicBool,
}

impl LiveHandle {
    pub(super) fn partial(&self, partial: &LivePartial) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        let frame = live_frame(&LiveEvent::Partial(partial.clone()));
        if let Some(entry) = self.registry.lock().get_mut(&self.id) {
            // Checked under the registry's lock, so that a partial that
            // races the `cleaned` event can never follow it.
            if entry.cleaned.is_some() {
                return;
            }
            entry.send(&frame, false);
            entry.last_partial = Some(frame);
        }
    }

    /// The text without polish, once the upload has ended and the cleanup
    /// is done, before the polish step at release. It is sent once, and the
    /// partials stop with it.
    pub(super) fn cleaned(&self, text: &str) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        let frame = live_frame(&LiveEvent::Cleaned(LiveCleaned {
            text: text.to_string(),
        }));
        if let Some(entry) = self.registry.lock().get_mut(&self.id) {
            if entry.cleaned.is_none() {
                entry.send(&frame, false);
                entry.cleaned = Some(frame);
            }
        }
    }

    /// The stream answered `200` with `answer`.
    pub(super) fn finish(&self, answer: &TranscriptionAnswer) {
        self.end(live_frame(&LiveEvent::Final(Box::new(answer.clone()))));
    }

    /// The stream answered with an error.
    pub(super) fn fail(&self, status: u16, error: &str) {
        self.end(live_frame(&LiveEvent::Error(LiveError {
            status,
            error: error.to_string(),
        })));
    }

    fn end(&self, frame: Arc<str>) {
        if self.ended.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut entries = self.registry.lock();
        let entry = entries
            .entry(self.id.clone())
            .or_insert_with(|| LiveEntry::new(Phase::Running));
        entry.send(&frame, true);
        entry.subscribers.clear();
        entry.last_partial = None;
        entry.cleaned = None;
        entry.phase = Phase::Ended {
            at: Instant::now(),
            frame,
        };
    }
}

impl Drop for LiveHandle {
    /// A stream whose handler stopped without an answer (it panicked) still
    /// ends its live text.
    fn drop(&mut self) {
        self.fail(500, "The stream ended without an answer");
    }
}

/// One `GET`'s side of an id.
pub(super) struct LiveSubscription {
    registry: Arc<LiveRegistry>,
    id: String,
    /// `None` for a `GET` that came after the end, which holds no place.
    subscriber: Option<u64>,
    rx: Receiver<LiveFrame>,
    /// When a `GET` that came first stops waiting for its stream.
    deadline: Option<Instant>,
}

impl Drop for LiveSubscription {
    fn drop(&mut self) {
        if let Some(subscriber) = self.subscriber {
            self.registry.unsubscribe(&self.id, subscriber);
        }
    }
}

impl LiveSubscription {
    /// Writes the stream's events, and heartbeats while it is quiet, until
    /// its last event or until the client goes away.
    pub(super) fn pump(
        &mut self,
        writer: &mut impl FrameWriter,
        heartbeat: Duration,
    ) -> std::io::Result<()> {
        loop {
            let wait = match self.deadline {
                Some(deadline) => deadline
                    .saturating_duration_since(Instant::now())
                    .min(heartbeat),
                None => heartbeat,
            };
            match self.rx.recv_timeout(wait) {
                Ok((frame, last)) => {
                    writer.write_frame(frame.as_bytes())?;
                    if last {
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self
                        .deadline
                        .is_some_and(|deadline| Instant::now() >= deadline)
                    {
                        // The error frame, if the id is still waiting, comes
                        // through the channel like any other.
                        self.deadline = None;
                        self.registry.expire_if_waiting(&self.id);
                    } else {
                        writer.write_frame(b": ping\n\n")?;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}

/// `GET /v1/transcriptions/live?id=<liveId>`. The connection gets a thread
/// of its own, like `/v1/events`.
pub(super) fn spawn_live_text(request: Request, runtime: &HostRuntime) -> Result<(), String> {
    let id = query_param(request.url(), "id").unwrap_or_default();
    if !is_live_id(&id) {
        return respond_error(
            request,
            StatusCode(400),
            "id must be a liveId: 16 to 64 characters of A-Z, a-z, 0-9, - and _",
        );
    }
    let mut subscription = match runtime.live_streams.subscribe(&id) {
        Ok(subscription) => subscription,
        Err(message) => return respond_error(request, StatusCode(503), &message),
    };
    let chunked = *request.http_version() != HTTPVersion(1, 0);
    thread::Builder::new()
        .name("transcription-host-live".to_string())
        .spawn(move || {
            let streamed = SseWriter::start(request.into_writer(), chunked)
                .and_then(|mut writer| subscription.pump(&mut writer, HEARTBEAT_INTERVAL));
            // A client that went away surfaces as a write error, which is how
            // such a connection normally ends.
            drop(streamed);
        })
        .map(|_| ())
        .map_err(|err| format!("Failed to start live text worker: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Frames(Vec<String>);

    impl FrameWriter for Frames {
        fn write_frame(&mut self, frame: &[u8]) -> std::io::Result<()> {
            self.0.push(String::from_utf8_lossy(frame).into_owned());
            Ok(())
        }
    }

    fn pump(subscription: &mut LiveSubscription) -> Vec<String> {
        let mut frames = Frames(Vec::new());
        subscription
            .pump(&mut frames, Duration::from_secs(5))
            .unwrap();
        frames.0
    }

    fn partial(revision: u64, committed: &str) -> LivePartial {
        LivePartial {
            revision,
            committed: committed.to_string(),
            tentative: String::new(),
        }
    }

    const ID: &str = "8f3c0e9a1b2d4c5e";

    #[test]
    fn a_get_before_the_stream_hears_it_from_the_start() {
        let registry = Arc::new(LiveRegistry::default());
        let mut early = registry.subscribe(ID).unwrap();
        let stream = registry.claim(ID).unwrap();
        stream.partial(&partial(1, "So I think"));
        stream.finish(&TranscriptionAnswer {
            text: "So I think.".to_string(),
            ..TranscriptionAnswer::default()
        });
        let frames = pump(&mut early);
        assert_eq!(frames.len(), 2, "{frames:?}");
        assert!(frames[0].starts_with("event: partial\ndata: {\"revision\":1"));
        assert!(frames[1].starts_with("event: final\ndata: {\"text\":\"So I think.\""));
    }

    #[test]
    fn a_get_after_the_stream_started_gets_the_newest_partial_and_one_after_the_end_gets_the_end() {
        let registry = Arc::new(LiveRegistry::default());
        let stream = registry.claim(ID).unwrap();
        stream.partial(&partial(1, "one"));
        stream.partial(&partial(2, "one two"));
        let mut joined = registry.subscribe(ID).unwrap();
        stream.fail(429, "Server is at active stream capacity");
        let frames = pump(&mut joined);
        assert_eq!(frames.len(), 2, "{frames:?}");
        assert!(frames[0].contains("\"revision\":2"));
        assert_eq!(
            frames[1],
            "event: error\ndata: {\"status\":429,\"error\":\"Server is at active stream capacity\"}\n\n"
        );

        // Within the 30 s, a late GET gets the end at once.
        let mut late = registry.subscribe(ID).unwrap();
        assert_eq!(pump(&mut late), vec![frames[1].clone()]);
    }

    #[test]
    fn cleaned_comes_once_after_the_partials_and_a_late_get_hears_it_too() {
        let registry = Arc::new(LiveRegistry::default());
        let mut early = registry.subscribe(ID).unwrap();
        let stream = registry.claim(ID).unwrap();
        stream.partial(&partial(1, "so i think"));
        stream.cleaned("So I think.");
        // Neither a partial nor a second cleaned event follows it.
        stream.partial(&partial(2, "so i think we"));
        stream.cleaned("Something else.");
        let mut joined = registry.subscribe(ID).unwrap();
        stream.finish(&TranscriptionAnswer {
            text: "So, I think.".to_string(),
            ..TranscriptionAnswer::default()
        });
        for subscription in [&mut early, &mut joined] {
            let frames = pump(subscription);
            assert_eq!(frames.len(), 3, "{frames:?}");
            assert!(frames[0].contains("\"revision\":1"));
            assert_eq!(
                frames[1],
                "event: cleaned\ndata: {\"text\":\"So I think.\"}\n\n"
            );
            assert!(frames[2].starts_with("event: final\n"));
        }
    }

    #[test]
    fn an_id_in_use_is_refused_and_a_fifth_get_is_turned_away() {
        let registry = Arc::new(LiveRegistry::default());
        let stream = registry.claim(ID).unwrap();
        assert_eq!(registry.claim(ID).err(), Some(ClaimError::InUse));
        let held: Vec<_> = (0..MAX_LIVE_SUBSCRIBERS)
            .map(|_| registry.subscribe(ID).unwrap())
            .collect();
        let err = registry
            .subscribe(ID)
            .err()
            .expect("a fifth GET is refused");
        assert!(err.contains("limit 4"), "{err}");
        // A GET that goes away frees its place.
        drop(held);
        let _again = registry.subscribe(ID).unwrap();
        // An ended stream's id stays taken while its end is kept.
        stream.finish(&TranscriptionAnswer::default());
        assert_eq!(registry.claim(ID).err(), Some(ClaimError::InUse));
    }

    #[test]
    fn a_get_whose_stream_never_starts_gets_404_after_the_wait() {
        let registry = Arc::new(LiveRegistry::default());
        let mut waiting = registry.subscribe(ID).unwrap();
        // Waited out: move the deadline and the entry's start into the past.
        waiting.deadline = Some(Instant::now());
        registry.lock().get_mut(ID).unwrap().created = Instant::now() - LIVE_RETENTION;
        let frames = pump(&mut waiting);
        assert_eq!(
            frames,
            vec!["event: error\ndata: {\"status\":404,\"error\":\"No stream with this id\"}\n\n"]
        );
        assert_eq!(registry.len(), 0);
        // The id is free for a stream again.
        assert!(registry.claim(ID).is_ok());
    }

    #[test]
    fn ended_streams_are_forgotten_after_the_retention() {
        let registry = Arc::new(LiveRegistry::default());
        let stream = registry.claim(ID).unwrap();
        stream.finish(&TranscriptionAnswer::default());
        if let Some(entry) = registry.lock().get_mut(ID) {
            entry.phase = Phase::Ended {
                at: Instant::now() - LIVE_RETENTION,
                frame: "event: final\ndata: {}\n\n".into(),
            };
        }
        let second = registry.claim(ID).expect("the old end was forgotten");
        drop(second);
        // A handle dropped without an answer still ends the live text.
        let mut late = registry.subscribe(ID).unwrap();
        assert!(pump(&mut late)[0].contains("\"status\":500"));
    }
}
