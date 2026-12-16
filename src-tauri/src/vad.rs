//! Voice activity detection with the Silero VAD model.
//!
//! Bark used to tell speech from silence by loudness alone, which background
//! noise such as a fan, a keyboard or other voices fools, and which mistakes
//! quiet speech for silence. Silero VAD is a small model (about 2 MB, MIT
//! licensed) that scores each 32 ms of audio for how likely it is to be
//! speech. It runs on the ONNX Runtime that already runs Parakeet.
//!
//! The model is always optional. Every caller treats "no classifier" as "use
//! the energy threshold", so a missing file, a failed load or a failure
//! partway through a recording falls back to the old behaviour and loses no
//! audio. A failed load is remembered for a few minutes, or until the file
//! changes, so a broken model is not reloaded on every recording.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// The only rate the model is used at. Audio at other rates is resampled
/// frame by frame.
const MODEL_SAMPLE_RATE: u64 = 16_000;
/// Samples in one frame at 16 kHz, which is 32 ms. The 16 kHz model accepts
/// no other frame size.
const FRAME_SAMPLES: usize = 512;
/// Samples from the end of the previous frame that the model reads in front
/// of each new one. The reference wrapper does the same, and the v5 and later
/// models score worse without it.
const CONTEXT_SAMPLES: usize = 64;
/// The recurrent state that the model carries from frame to frame.
const STATE_SHAPE: [usize; 3] = [2, 1, 128];
const STATE_LEN: usize = 2 * 128;

/// A frame that scores at least this much is speech. It is the model's own
/// default, which its authors tuned for the general case.
pub const ONSET_THRESHOLD: f32 = 0.5;
/// Once speech has started, a frame must score below this to count as a
/// pause. The gap between the two thresholds is the hysteresis: a score that
/// wavers around 0.5 inside a word does not switch speech off and on again.
/// The value is the reference implementation's (the threshold less 0.15).
pub const OFFSET_THRESHOLD: f32 = 0.35;
/// Speech starts after two frames in a row (64 ms) score above the onset
/// threshold. One frame can be a click or the peak of a cough, but 64 ms is
/// still shorter than any syllable, so even a one-word answer starts speech.
pub const ONSET_FRAMES: usize = 2;
/// Speech ends after 13 frames in a row (416 ms) score below the offset
/// threshold. Pauses inside a sentence, such as a breath, a comma or a
/// hesitation, mostly last 150 to 300 ms, so the tail rides over them and a
/// chunk usually holds a whole clause, which gives the speech model context.
/// It is shorter than the 500 ms that the energy threshold waits, because the
/// model does not mistake a quiet consonant for silence.
pub const TAIL_FRAMES: usize = 13;
/// Audio that is kept on each side of the speech when silence is trimmed: 10
/// frames, or 320 ms. Speech that starts or ends softly, such as a breathy
/// "h" or a trailing "s", can score below both thresholds, and trimming it
/// would cut off a sound. Decoding a little silence costs far less, so the
/// pad errs on the long side.
pub const PAD_FRAMES: usize = 10;
/// The shortest pause that a chunk may be cut at when speech runs past the
/// longest chunk: four frames, or 128 ms. The closure before a "p" or a "t"
/// inside a word lasts up to about 100 ms, so a shorter dip could split a
/// word, while a pause between words or phrases is usually longer than this.
pub const PAUSE_FRAMES: usize = 4;
/// How long a model that failed is left alone before it is loaded again,
/// unless its file changes first.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// When the end of a whole recording is searched for speech, it is read
/// backwards in blocks of this many frames (about 3 s)...
const TRAIL_BLOCK_FRAMES: usize = 94;
/// ...each one read after this many frames (about 0.5 s) of the audio in
/// front of it, which are not judged, so that the model's state has settled.
const TRAIL_WARMUP_FRAMES: usize = 16;

/// Scores frames of 16 kHz audio for speech, carrying its state from one
/// frame to the next. The chunker and its tests share this seam: tests feed it
/// made-up probabilities.
pub trait FrameClassifier: Send {
    /// The probability, from 0 to 1, that `frame` (512 samples at 16 kHz,
    /// scaled to -1..1) holds speech.
    fn classify(&mut self, frame: &[f32]) -> Result<f32, String>;
    /// Forgets the audio so far, so the next frame starts a new stream.
    fn reset(&mut self);
}

/// What one frame did to the speech state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    None,
    /// Speech started. It began `ONSET_FRAMES` frames ago, counting this one.
    Started,
    /// Speech ended. The last frame of it was `TAIL_FRAMES` frames ago.
    Ended,
}

/// Turns per-frame probabilities into speech that starts and stops, with
/// separate thresholds and run lengths for starting and stopping.
#[derive(Clone, Debug, Default)]
pub struct Hysteresis {
    speaking: bool,
    /// Frames in a row that point toward the other state.
    run: usize,
}

impl Hysteresis {
    pub fn push(&mut self, probability: f32) -> Transition {
        if self.speaking {
            if probability < OFFSET_THRESHOLD {
                self.run += 1;
                if self.run >= TAIL_FRAMES {
                    self.speaking = false;
                    self.run = 0;
                    return Transition::Ended;
                }
            } else {
                self.run = 0;
            }
        } else if probability >= ONSET_THRESHOLD {
            self.run += 1;
            if self.run >= ONSET_FRAMES {
                self.speaking = true;
                self.run = 0;
                return Transition::Started;
            }
        } else {
            self.run = 0;
        }
        Transition::None
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// True when the last frames scored as speech but not yet for long enough
    /// to start it. A recording that ends here may end on a short word.
    pub fn onset_pending(&self) -> bool {
        !self.speaking && self.run > 0
    }
}

/// Source samples in one model frame at `sample_rate`: 32 ms of audio.
pub fn frame_len(sample_rate: u32) -> usize {
    ((FRAME_SAMPLES as u64 * u64::from(sample_rate) + MODEL_SAMPLE_RATE / 2) / MODEL_SAMPLE_RATE)
        .max(1) as usize
}

/// Scores 32 ms of audio at any rate, resampling it to the model's 512
/// samples. Downsampling averages the source samples that fall in each output
/// sample, which also filters out most of what would alias.
pub fn classify_source(
    classifier: &mut dyn FrameClassifier,
    samples: &[i16],
    scratch: &mut Vec<f32>,
) -> Result<f32, String> {
    scratch.clear();
    let len = samples.len();
    if len == FRAME_SAMPLES {
        scratch.extend(samples.iter().map(|&s| f32::from(s) / 32768.0));
    } else if len > FRAME_SAMPLES {
        for index in 0..FRAME_SAMPLES {
            let from = index * len / FRAME_SAMPLES;
            let to = ((index + 1) * len / FRAME_SAMPLES).max(from + 1);
            let sum: f32 = samples[from..to].iter().map(|&s| f32::from(s)).sum();
            scratch.push(sum / (to - from) as f32 / 32768.0);
        }
    } else {
        let last = len.saturating_sub(1);
        for index in 0..FRAME_SAMPLES {
            let position = index as f32 * len as f32 / FRAME_SAMPLES as f32;
            let lower = (position.floor() as usize).min(last);
            let upper = (lower + 1).min(last);
            let weight = position - lower as f32;
            let a = f32::from(samples.get(lower).copied().unwrap_or(0));
            let b = f32::from(samples.get(upper).copied().unwrap_or(0));
            scratch.push((a + (b - a) * weight) / 32768.0);
        }
    }
    let probability = classifier.classify(scratch)?;
    if !probability.is_finite() {
        return Err(format!("the model returned {probability} for a frame"));
    }
    Ok(probability.clamp(0.0, 1.0))
}

/// One classified frame of a stream, placed in the caller's buffer.
#[derive(Clone, Copy, Debug)]
struct Mark {
    /// Where the frame starts in the buffer.
    start: usize,
    probability: f32,
    /// Whether the frame is part of speech: from its onset to the end of the
    /// tail that follows it.
    speech: bool,
}

/// Follows the speech in a live stream that the chunker buffers and cuts.
/// It classifies each new 32 ms of the buffer once, keeps a mark for every
/// frame that is still in the buffer, and says where a chunk may end.
pub struct StreamTracker {
    classifier: Box<dyn FrameClassifier>,
    frame_len: usize,
    /// How far into the buffer frames have been classified.
    scanned: usize,
    marks: Vec<Mark>,
    hysteresis: Hysteresis,
    /// The buffer holds voiced speech that no chunk has carried yet.
    new_speech: bool,
    /// Speech has started at least once in this stream.
    heard: bool,
    scratch: Vec<f32>,
}

impl StreamTracker {
    pub fn new(mut classifier: Box<dyn FrameClassifier>, sample_rate: u32) -> Self {
        classifier.reset();
        Self {
            classifier,
            frame_len: frame_len(sample_rate),
            scanned: 0,
            marks: Vec::new(),
            hysteresis: Hysteresis::default(),
            new_speech: false,
            heard: false,
            scratch: Vec::with_capacity(FRAME_SAMPLES),
        }
    }

    /// Classifies the frames that have arrived since the last scan. An error
    /// means the model failed, and the caller should stop using this tracker.
    pub fn scan(&mut self, buffer: &[i16]) -> Result<(), String> {
        while self.scanned + self.frame_len <= buffer.len() {
            let frame = &buffer[self.scanned..self.scanned + self.frame_len];
            let probability = classify_source(&mut *self.classifier, frame, &mut self.scratch)?;
            let transition = self.hysteresis.push(probability);
            let speaking = self.hysteresis.speaking();
            self.marks.push(Mark {
                start: self.scanned,
                probability,
                speech: speaking,
            });
            if transition == Transition::Started {
                self.heard = true;
                let from = self.marks.len().saturating_sub(ONSET_FRAMES);
                for mark in &mut self.marks[from..] {
                    mark.speech = true;
                }
            }
            // The tail after speech is marked as speech too, but only voiced
            // frames are new speech: a chunk that would carry nothing but a
            // tail must not be cut on its own.
            if speaking && probability >= OFFSET_THRESHOLD {
                self.new_speech = true;
            }
            self.scanned += self.frame_len;
        }
        Ok(())
    }

    /// Where a chunk may end because speech has stopped: at the end of the
    /// classified audio, once the buffer holds speech that has ended and is at
    /// least `min_len` samples long.
    pub fn gap_cut(&self, min_len: usize) -> Option<usize> {
        (self.new_speech && !self.hysteresis.speaking() && self.scanned >= min_len)
            .then_some(self.scanned)
    }

    /// Where a chunk that has grown to `max_len` samples may end at a short
    /// pause: the middle of the longest run of at least `PAUSE_FRAMES` frames
    /// below the offset threshold that lies between `min_len` and `max_len`.
    /// The latest such pause wins a tie, so the chunk is as long as it can be.
    pub fn pause_cut(&self, min_len: usize, max_len: usize) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None;
        let mut run_start: Option<usize> = None;
        let close = |run_start: usize, end: usize, best: &mut Option<(usize, usize)>| {
            let len = end - run_start;
            if len >= PAUSE_FRAMES && best.is_none_or(|(_, best_len)| len >= best_len) {
                *best = Some((run_start, len));
            }
        };
        for (index, mark) in self.marks.iter().enumerate() {
            let inside = mark.start >= min_len && mark.start + self.frame_len <= max_len;
            if inside && mark.probability < OFFSET_THRESHOLD {
                run_start.get_or_insert(index);
            } else if let Some(start) = run_start.take() {
                close(start, index, &mut best);
            }
        }
        if let Some(start) = run_start {
            close(start, self.marks.len(), &mut best);
        }
        best.map(|(start, len)| self.marks[start + len / 2].start)
    }

    /// Whether `buffer[..end]` holds speech.
    pub fn holds_speech(&self, end: usize) -> bool {
        self.marks
            .iter()
            .take_while(|mark| mark.start < end)
            .any(|mark| mark.speech)
    }

    /// Whether the model has heard speech anywhere in the stream so far.
    pub fn heard_speech(&self) -> bool {
        self.heard
    }

    /// Whether the buffer ends on frames that sound like speech but are too
    /// short to have started it, as when the recording stops on a short word.
    pub fn onset_pending(&self) -> bool {
        self.hysteresis.onset_pending()
    }

    /// The part of `buffer[..end]` to decode: the speech in it with
    /// `PAD_FRAMES` of audio on each side. The start is trimmed only when
    /// `trim_lead` is set, because a chunk that repeats the end of the one
    /// before it must keep that overlap. A range without speech is returned
    /// whole, since the caller decides whether to decode it at all.
    pub fn trimmed(&self, end: usize, trim_lead: bool, trim_tail: bool) -> Range<usize> {
        let marks: Vec<&Mark> = self
            .marks
            .iter()
            .take_while(|mark| mark.start + self.frame_len <= end)
            .collect();
        let Some(first) = marks.iter().position(|mark| mark.speech) else {
            return 0..end;
        };
        let start = if trim_lead {
            // Soft sounds just before the onset count as part of the speech.
            let mut lead = first;
            while lead > 0 && marks[lead - 1].probability >= OFFSET_THRESHOLD {
                lead -= 1;
            }
            match lead.checked_sub(PAD_FRAMES) {
                Some(index) if index > 0 => marks[index].start,
                _ => 0,
            }
        } else {
            0
        };
        let stop = if trim_tail {
            let last = marks
                .iter()
                .rposition(|mark| mark.probability >= OFFSET_THRESHOLD)
                .unwrap_or(first)
                .max(first);
            marks
                .get(last + 1 + PAD_FRAMES)
                .map_or(end, |mark| mark.start)
        } else {
            end
        };
        start..stop.max(start)
    }

    /// The caller removed the first `len` samples of the buffer at a cut that
    /// left no overlap behind.
    pub fn drain(&mut self, len: usize) {
        self.shift(len);
        self.new_speech = self
            .marks
            .iter()
            .any(|mark| mark.speech && mark.probability >= OFFSET_THRESHOLD);
    }

    /// The caller removed the first `len` samples but kept an overlap that the
    /// last chunk already carried. As with the energy tracker, a new cut must
    /// wait for new speech, so no chunk carries only the overlap.
    pub fn drain_keeping_overlap(&mut self, len: usize) {
        self.shift(len);
        self.new_speech = false;
    }

    fn shift(&mut self, len: usize) {
        self.marks.retain(|mark| mark.start >= len);
        for mark in &mut self.marks {
            mark.start -= len;
        }
        self.scanned = self.scanned.saturating_sub(len);
    }
}

/// The part of a whole recording that holds speech, with `PAD_FRAMES` of
/// audio on each side, or `None` when the model hears no speech at all.
///
/// It reads from the front until speech starts, then from the back in blocks
/// of about 3 s until it finds the end of the speech. A recording that is
/// mostly speech therefore costs only its silent ends plus a few seconds,
/// rather than a pass over all of it.
pub fn speech_range(
    samples: &[i16],
    sample_rate: u32,
    classifier: &mut dyn FrameClassifier,
) -> Result<Option<Range<usize>>, String> {
    let Some(onset) = find_onset(samples, sample_rate, classifier)? else {
        return Ok(None);
    };
    let len = frame_len(sample_rate);
    let frames = samples.len() / len;
    let mut scratch = Vec::with_capacity(FRAME_SAMPLES);
    let mut high = frames;
    let last_voiced = loop {
        if high <= onset.end {
            break onset.end - 1;
        }
        let low = high.saturating_sub(TRAIL_BLOCK_FRAMES).max(onset.end);
        let warm = low.saturating_sub(TRAIL_WARMUP_FRAMES);
        classifier.reset();
        let mut found = None;
        for index in warm..high {
            let frame = &samples[index * len..(index + 1) * len];
            let probability = classify_source(classifier, frame, &mut scratch)?;
            if index >= low && probability >= OFFSET_THRESHOLD {
                found = Some(index);
            }
        }
        if let Some(index) = found {
            break index;
        }
        high = low;
    };
    let start = onset.start.saturating_sub(PAD_FRAMES) * len;
    let end_frame = last_voiced + 1 + PAD_FRAMES;
    let end = if end_frame >= frames {
        samples.len()
    } else {
        end_frame * len
    };
    Ok(Some(start..end))
}

/// Whether the model hears speech anywhere in a whole recording. It stops at
/// the first speech, so a recording that starts with speech costs little.
pub fn has_speech(
    samples: &[i16],
    sample_rate: u32,
    classifier: &mut dyn FrameClassifier,
) -> Result<bool, String> {
    Ok(find_onset(samples, sample_rate, classifier)?.is_some())
}

/// The first speech in a recording, in frames: from the start of the voiced
/// run that leads into the onset to the frame that completed the onset.
fn find_onset(
    samples: &[i16],
    sample_rate: u32,
    classifier: &mut dyn FrameClassifier,
) -> Result<Option<Range<usize>>, String> {
    classifier.reset();
    let len = frame_len(sample_rate);
    let mut scratch = Vec::with_capacity(FRAME_SAMPLES);
    let mut hysteresis = Hysteresis::default();
    let mut voiced_from: Option<usize> = None;
    for (index, frame) in samples.chunks_exact(len).enumerate() {
        let probability = classify_source(classifier, frame, &mut scratch)?;
        if probability >= OFFSET_THRESHOLD {
            voiced_from.get_or_insert(index);
        } else {
            voiced_from = None;
        }
        if hysteresis.push(probability) == Transition::Started {
            let start = voiced_from.unwrap_or(index + 1 - ONSET_FRAMES);
            return Ok(Some(start..index + 1));
        }
    }
    Ok(None)
}

/// Silero VAD running on ONNX Runtime. Its session goes back to a shared pool
/// when it is dropped, so the next recording does not load the model again.
pub struct Silero {
    session: Option<ort::session::Session>,
    path: PathBuf,
    state: Vec<f32>,
    context: [f32; CONTEXT_SAMPLES],
    input: Vec<f32>,
}

impl Silero {
    fn new(session: ort::session::Session, path: PathBuf) -> Self {
        Self {
            session: Some(session),
            path,
            state: vec![0.0; STATE_LEN],
            context: [0.0; CONTEXT_SAMPLES],
            input: Vec::with_capacity(CONTEXT_SAMPLES + FRAME_SAMPLES),
        }
    }

    fn run(&mut self, frame: &[f32]) -> Result<f32, String> {
        use ort::value::Tensor;
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| "the model failed earlier in this recording".to_string())?;
        if frame.len() != FRAME_SAMPLES {
            return Err(format!(
                "a frame has {} samples, not {FRAME_SAMPLES}",
                frame.len()
            ));
        }
        self.input.clear();
        self.input.extend_from_slice(&self.context);
        self.input.extend_from_slice(frame);
        let input = Tensor::from_array((
            [1usize, CONTEXT_SAMPLES + FRAME_SAMPLES],
            self.input.clone(),
        ))
        .map_err(|err| err.to_string())?;
        let state =
            Tensor::from_array((STATE_SHAPE, self.state.clone())).map_err(|err| err.to_string())?;
        let rate = Tensor::from_array(((), vec![MODEL_SAMPLE_RATE as i64]))
            .map_err(|err| err.to_string())?;
        let outputs = session
            .run(ort::inputs!["input" => input, "state" => state, "sr" => rate])
            .map_err(|err| err.to_string())?;
        let (_, probability) = outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|err| err.to_string())?;
        let probability = *probability
            .first()
            .ok_or_else(|| "the model returned no probability".to_string())?;
        let (_, state) = outputs["stateN"]
            .try_extract_tensor::<f32>()
            .map_err(|err| err.to_string())?;
        if state.len() != STATE_LEN {
            return Err(format!(
                "the model returned a state of {} values",
                state.len()
            ));
        }
        self.state.copy_from_slice(state);
        self.context
            .copy_from_slice(&frame[FRAME_SAMPLES - CONTEXT_SAMPLES..]);
        Ok(probability)
    }
}

impl FrameClassifier for Silero {
    fn classify(&mut self, frame: &[f32]) -> Result<f32, String> {
        let result = self.run(frame);
        if result.is_err() {
            // A session that failed is not reused, and the model is left
            // alone until it is due for a retry.
            self.session = None;
            note_failure(&self.path);
        }
        result
    }

    fn reset(&mut self) {
        self.state.iter_mut().for_each(|value| *value = 0.0);
        self.context = [0.0; CONTEXT_SAMPLES];
    }
}

impl Drop for Silero {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            if let Ok(mut pool) = POOL.lock() {
                if let Some(pool) = pool.as_mut().filter(|pool| pool.path == self.path) {
                    pool.idle.push(session);
                }
            }
        }
    }
}

/// Sessions that are loaded and idle, and the last failure, for one model
/// file. Generic over the session so that tests can count loads.
struct Loader<T> {
    path: PathBuf,
    idle: Vec<T>,
    failure: Option<Failure>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Failure {
    at: Instant,
    mtime: Option<SystemTime>,
}

/// Why no session was handed out.
#[derive(Debug, PartialEq)]
enum Unavailable {
    /// The model failed recently and its file has not changed: nothing new to
    /// report.
    Waiting,
    /// Loading failed just now, for this reason.
    Failed(String),
}

impl<T> Loader<T> {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            idle: Vec::new(),
            failure: None,
        }
    }

    fn take(
        &mut self,
        now: Instant,
        mtime: Option<SystemTime>,
        load: impl FnOnce(&Path) -> Result<T, String>,
    ) -> Result<T, Unavailable> {
        if let Some(session) = self.idle.pop() {
            return Ok(session);
        }
        if let Some(failure) = self.failure {
            if failure.mtime == mtime && now.duration_since(failure.at) < RETRY_AFTER {
                return Err(Unavailable::Waiting);
            }
        }
        match load(&self.path) {
            Ok(session) => {
                self.failure = None;
                Ok(session)
            }
            Err(err) => {
                self.failure = Some(Failure { at: now, mtime });
                Err(Unavailable::Failed(err))
            }
        }
    }

    fn fail(&mut self, now: Instant, mtime: Option<SystemTime>) {
        self.idle.clear();
        self.failure = Some(Failure { at: now, mtime });
    }
}

static POOL: Mutex<Option<Loader<ort::session::Session>>> = Mutex::new(None);

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

fn load_session(path: &Path) -> Result<ort::session::Session, String> {
    if !path.is_file() {
        return Err(format!("{} is not downloaded yet", path.display()));
    }
    // The model is tiny and runs one frame at a time, so a single thread is
    // faster than waking a pool, and it leaves the cores to the speech model.
    let builder = ort::session::Session::builder().map_err(|err| err.to_string())?;
    let builder = builder
        .with_intra_threads(1)
        .map_err(|err| err.to_string())?;
    let mut builder = builder
        .with_inter_threads(1)
        .map_err(|err| err.to_string())?;
    builder
        .commit_from_file(path)
        .map_err(|err| err.to_string())
}

/// A classifier for the model at `path`, or `None` when the model cannot be
/// used now, in which case the caller uses the energy threshold. A load that
/// fails is logged once and not tried again for a few minutes, unless the
/// file changes.
pub fn classifier(path: &Path) -> Option<Silero> {
    let mut pool = POOL.lock().ok()?;
    if pool.as_ref().is_none_or(|pool| pool.path != path) {
        *pool = Some(Loader::new(path.to_path_buf()));
    }
    let loader = pool.as_mut()?;
    match loader.take(Instant::now(), file_mtime(path), load_session) {
        Ok(session) => Some(Silero::new(session, path.to_path_buf())),
        Err(Unavailable::Waiting) => None,
        Err(Unavailable::Failed(err)) => {
            eprintln!("Speech detection is using the volume threshold, because its model could not be loaded: {err}");
            None
        }
    }
}

fn note_failure(path: &Path) {
    if let Ok(mut pool) = POOL.lock() {
        if let Some(loader) = pool.as_mut().filter(|loader| loader.path == path) {
            loader.fail(Instant::now(), file_mtime(path));
        }
    }
}

/// `speech_range` with the model at `path`. The outer `None` means the model
/// could not be used, so the caller keeps the whole recording.
pub fn speech_range_with_model(
    samples: &[i16],
    sample_rate: u32,
    path: &Path,
) -> Option<Option<Range<usize>>> {
    let mut classifier = classifier(path)?;
    match speech_range(samples, sample_rate, &mut classifier) {
        Ok(range) => Some(range),
        Err(err) => {
            eprintln!("Speech detection failed on a recording, so all of it is decoded: {err}");
            None
        }
    }
}

/// `has_speech` with the model at `path`. `None` means the model could not
/// be used, so the caller keeps the energy threshold's verdict.
pub fn has_speech_with_model(samples: &[i16], sample_rate: u32, path: &Path) -> Option<bool> {
    let mut classifier = classifier(path)?;
    match has_speech(samples, sample_rate, &mut classifier) {
        Ok(heard) => Some(heard),
        Err(err) => {
            eprintln!(
                "Speech detection failed on a recording, so the volume threshold decides: {err}"
            );
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Returns the probabilities it was given, one per frame, then fails or
    /// repeats the last one.
    pub(crate) struct Scripted {
        pub(crate) probabilities: Vec<f32>,
        pub(crate) next: usize,
        pub(crate) fail_at: Option<usize>,
    }

    impl Scripted {
        pub(crate) fn new(probabilities: Vec<f32>) -> Self {
            Self {
                probabilities,
                next: 0,
                fail_at: None,
            }
        }
    }

    impl FrameClassifier for Scripted {
        fn classify(&mut self, frame: &[f32]) -> Result<f32, String> {
            assert_eq!(frame.len(), FRAME_SAMPLES);
            if self.fail_at == Some(self.next) {
                return Err("scripted failure".to_string());
            }
            let probability = self
                .probabilities
                .get(self.next)
                .or(self.probabilities.last())
                .copied()
                .unwrap_or(0.0);
            self.next += 1;
            Ok(probability)
        }

        fn reset(&mut self) {}
    }

    /// Frames of probabilities: `(probability, frames)` runs.
    pub(crate) fn runs(runs: &[(f32, usize)]) -> Vec<f32> {
        runs.iter()
            .flat_map(|&(probability, frames)| std::iter::repeat_n(probability, frames))
            .collect()
    }

    fn transitions(probabilities: &[f32]) -> Vec<(usize, Transition)> {
        let mut hysteresis = Hysteresis::default();
        probabilities
            .iter()
            .enumerate()
            .filter_map(|(index, &p)| match hysteresis.push(p) {
                Transition::None => None,
                transition => Some((index, transition)),
            })
            .collect()
    }

    #[test]
    fn speech_starts_after_two_frames_above_the_onset_threshold() {
        assert_eq!(transitions(&runs(&[(0.1, 5), (0.9, 1), (0.1, 5)])), []);
        assert_eq!(
            transitions(&runs(&[(0.1, 5), (0.9, 2)])),
            [(6, Transition::Started)]
        );
        // A frame between the thresholds neither starts speech nor keeps an
        // onset going.
        assert_eq!(transitions(&runs(&[(0.6, 1), (0.4, 1), (0.6, 1)])), []);
    }

    #[test]
    fn speech_ends_only_after_a_full_tail_below_the_offset_threshold() {
        let mut probabilities = runs(&[(0.9, 10), (0.1, TAIL_FRAMES - 1), (0.9, 5)]);
        probabilities.extend(runs(&[(0.1, TAIL_FRAMES)]));
        assert_eq!(
            transitions(&probabilities),
            [
                (1, Transition::Started),
                (
                    10 + TAIL_FRAMES - 1 + 5 + TAIL_FRAMES - 1,
                    Transition::Ended
                )
            ]
        );
    }

    #[test]
    fn a_score_between_the_thresholds_keeps_speech_going() {
        // 0.4 is too low to start speech but too high to count as a pause.
        let probabilities = runs(&[(0.9, 3), (0.4, 40), (0.1, TAIL_FRAMES)]);
        assert_eq!(
            transitions(&probabilities),
            [
                (1, Transition::Started),
                (3 + 40 + TAIL_FRAMES - 1, Transition::Ended)
            ]
        );
    }

    #[test]
    fn a_recording_that_ends_on_a_short_sound_has_an_onset_pending() {
        let mut hysteresis = Hysteresis::default();
        hysteresis.push(0.1);
        hysteresis.push(0.8);
        assert!(hysteresis.onset_pending());
        assert!(!hysteresis.speaking());
    }

    #[test]
    fn frame_lengths_cover_32_ms_at_common_rates() {
        assert_eq!(frame_len(16_000), 512);
        assert_eq!(frame_len(48_000), 1536);
        assert_eq!(frame_len(44_100), 1411);
        assert_eq!(frame_len(8_000), 256);
    }

    #[test]
    fn source_frames_resample_to_the_model_frame() {
        let mut classifier = Scripted::new(vec![0.7]);
        let mut scratch = Vec::new();
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let frame = vec![16_384_i16; frame_len(rate)];
            let probability = classify_source(&mut classifier, &frame, &mut scratch).unwrap();
            assert_eq!(probability, 0.7);
            assert_eq!(scratch.len(), FRAME_SAMPLES);
            assert!(scratch.iter().all(|&s| (s - 0.5).abs() < 1e-6), "{rate}");
        }
    }

    fn tracker(probabilities: Vec<f32>) -> StreamTracker {
        StreamTracker::new(Box::new(Scripted::new(probabilities)), 16_000)
    }

    #[test]
    fn the_tracker_offers_a_gap_cut_once_speech_has_ended() {
        let frames = runs(&[(0.0, 20), (0.9, 40), (0.0, TAIL_FRAMES + 5)]);
        let total = frames.len();
        let mut tracker = tracker(frames);
        let buffer = vec![0_i16; total * 512 + 100];
        tracker
            .scan(&buffer[..(20 + 40 + TAIL_FRAMES - 1) * 512])
            .unwrap();
        assert_eq!(tracker.gap_cut(0), None, "the tail is not over yet");
        tracker.scan(&buffer).unwrap();
        assert_eq!(tracker.gap_cut(0), Some(total * 512));
        assert_eq!(
            tracker.gap_cut(total * 512 + 1),
            None,
            "shorter than the minimum"
        );

        // The chunk keeps the speech and the pad around it.
        let range = tracker.trimmed(total * 512, true, true);
        assert_eq!(range, (20 - PAD_FRAMES) * 512..(60 + PAD_FRAMES) * 512);
        assert_eq!(tracker.trimmed(total * 512, false, false), 0..total * 512);

        // After the cut, only the 100 unclassified samples remain.
        tracker.drain(total * 512);
        assert_eq!(tracker.gap_cut(0), None);
        assert!(!tracker.holds_speech(100));
    }

    #[test]
    fn soft_frames_before_the_onset_are_kept_as_speech() {
        let frames = runs(&[(0.0, 30), (0.4, 6), (0.9, 10), (0.0, TAIL_FRAMES)]);
        let total = frames.len();
        let mut tracker = tracker(frames);
        tracker.scan(&vec![0_i16; total * 512]).unwrap();
        let range = tracker.trimmed(total * 512, true, true);
        assert_eq!(range.start, (30 - PAD_FRAMES) * 512);
    }

    #[test]
    fn the_tracker_cuts_long_speech_at_its_longest_pause() {
        // 2 s of speech, a 96 ms dip, more speech, a 160 ms pause, speech.
        let frames = runs(&[(0.9, 70), (0.1, 3), (0.9, 30), (0.2, 5), (0.9, 50)]);
        let total = frames.len();
        let mut tracker = tracker(frames);
        tracker.scan(&vec![0_i16; total * 512]).unwrap();
        // The dip is too short to cut at; the pause is long enough.
        assert_eq!(
            tracker.pause_cut(0, total * 512),
            Some((70 + 3 + 30 + 2) * 512)
        );
        // A pause outside the allowed span does not count.
        assert_eq!(tracker.pause_cut(0, 100 * 512), None);
        assert_eq!(tracker.pause_cut(110 * 512, total * 512), None);
    }

    #[test]
    fn noise_without_an_onset_is_not_speech() {
        // Frames that flicker above the onset threshold one at a time.
        let frames: Vec<f32> = (0..200)
            .map(|i| if i % 3 == 0 { 0.7 } else { 0.2 })
            .collect();
        let mut tracker = tracker(frames);
        tracker.scan(&vec![0_i16; 200 * 512]).unwrap();
        assert!(!tracker.holds_speech(200 * 512));
        assert_eq!(tracker.gap_cut(0), None);
    }

    #[test]
    fn a_cut_that_keeps_an_overlap_waits_for_new_speech() {
        let frames = runs(&[(0.9, 50), (0.0, TAIL_FRAMES + 2)]);
        let total = frames.len();
        let mut tracker = tracker(frames);
        tracker.scan(&vec![0_i16; 40 * 512]).unwrap();
        tracker.drain_keeping_overlap(30 * 512);
        // The rest of the speech and its tail arrive, but the voiced frames
        // after the cut are new speech, so a gap cut is offered...
        tracker.scan(&vec![0_i16; (total - 30) * 512]).unwrap();
        assert!(tracker.gap_cut(0).is_some());

        // ...while a buffer that holds only the overlap and a tail is not cut.
        let frames = runs(&[(0.9, 50), (0.0, TAIL_FRAMES + 2)]);
        let mut tracker = StreamTracker::new(Box::new(Scripted::new(frames)), 16_000);
        tracker.scan(&vec![0_i16; 50 * 512]).unwrap();
        tracker.drain_keeping_overlap(20 * 512);
        tracker
            .scan(&vec![0_i16; (30 + TAIL_FRAMES + 2) * 512])
            .unwrap();
        assert_eq!(tracker.gap_cut(0), None);
    }

    #[test]
    fn whole_recording_bounds_keep_the_speech_and_its_pad() {
        let frames = runs(&[(0.0, 100), (0.9, 30), (0.0, 20), (0.9, 30), (0.0, 400)]);
        let total = frames.len();
        let samples = indexed_samples(total, 300);
        let range = speech_range(&samples, 16_000, &mut Positional::new(frames))
            .unwrap()
            .unwrap();
        assert_eq!(range, (100 - PAD_FRAMES) * 512..(180 + PAD_FRAMES) * 512);
    }

    #[test]
    fn whole_recording_bounds_keep_speech_that_runs_to_either_end() {
        let frames = runs(&[(0.9, 50)]);
        let samples = indexed_samples(50, 7);
        let range = speech_range(&samples, 16_000, &mut Positional::new(frames))
            .unwrap()
            .unwrap();
        assert_eq!(range, 0..samples.len());
    }

    #[test]
    fn a_recording_without_speech_has_no_bounds() {
        let frames = runs(&[(0.2, 300)]);
        let samples = indexed_samples(300, 0);
        assert_eq!(
            speech_range(&samples, 16_000, &mut Positional::new(frames.clone())).unwrap(),
            None
        );
        assert!(!has_speech(&samples, 16_000, &mut Positional::new(frames)).unwrap());
    }

    /// Scores each frame by where it sits in the recording, which it reads
    /// from the frame's first sample, so the backwards search gets the same
    /// answers as a forward pass.
    struct Positional {
        probabilities: Vec<f32>,
    }

    impl Positional {
        fn new(probabilities: Vec<f32>) -> Self {
            Self { probabilities }
        }
    }

    /// Audio at 16 kHz whose every sample in frame `i` is `i`, plus `extra`
    /// samples at the end.
    fn indexed_samples(frames: usize, extra: usize) -> Vec<i16> {
        let mut samples: Vec<i16> = (0..frames)
            .flat_map(|index| std::iter::repeat_n(index as i16, 512))
            .collect();
        samples.extend(std::iter::repeat_n(frames as i16, extra));
        samples
    }

    impl FrameClassifier for Positional {
        fn classify(&mut self, frame: &[f32]) -> Result<f32, String> {
            let index = (frame[0] * 32768.0).round() as usize;
            Ok(self.probabilities.get(index).copied().unwrap_or(0.0))
        }

        fn reset(&mut self) {}
    }

    #[test]
    fn a_failed_load_waits_before_it_is_tried_again() {
        let mut loader: Loader<u32> = Loader::new(PathBuf::from("/models/vad.onnx"));
        let start = Instant::now();
        let loads = std::cell::Cell::new(0);
        let failing = |_: &Path| {
            loads.set(loads.get() + 1);
            Err::<u32, _>("broken".to_string())
        };
        assert_eq!(
            loader.take(start, None, failing),
            Err(Unavailable::Failed("broken".to_string()))
        );
        // Every frame or recording soon after gets nothing, without a load.
        assert_eq!(
            loader.take(start + Duration::from_secs(1), None, failing),
            Err(Unavailable::Waiting)
        );
        assert_eq!(loads.get(), 1);
        // A new file is tried at once, and so is the old one after a while.
        let changed = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5));
        assert!(matches!(
            loader.take(start + Duration::from_secs(2), changed, failing),
            Err(Unavailable::Failed(_))
        ));
        assert!(matches!(
            loader.take(
                start + RETRY_AFTER + Duration::from_secs(3),
                changed,
                failing
            ),
            Err(Unavailable::Failed(_))
        ));
        assert_eq!(loads.get(), 3);
        // A model that loads clears the failure.
        let fixed = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(6));
        assert_eq!(
            loader.take(start + RETRY_AFTER + Duration::from_secs(4), fixed, |_| Ok(
                7
            )),
            Ok(7)
        );
        assert_eq!(loader.failure, None);
    }

    #[test]
    fn a_failure_while_running_drops_idle_sessions_and_waits() {
        let mut loader: Loader<u32> = Loader::new(PathBuf::from("/models/vad.onnx"));
        loader.idle.push(1);
        let now = Instant::now();
        loader.fail(now, None);
        assert_eq!(loader.take(now, None, |_| Ok(2)), Err(Unavailable::Waiting));
    }

    #[test]
    fn a_missing_model_gives_no_classifier() {
        let dir = tempfile::tempdir().unwrap();
        assert!(classifier(&dir.path().join("missing.onnx")).is_none());
        assert_eq!(
            speech_range_with_model(&[0; 16_000], 16_000, &dir.path().join("missing.onnx")),
            None
        );
    }

    /// The real model, when it is on this machine: `FAIRSPOKEN_VAD_MODEL`
    /// names the file, or the default model folder holds it.
    pub(crate) fn real_model() -> Option<PathBuf> {
        let path = crate::app_dirs::env_var_os("FAIRSPOKEN_VAD_MODEL")
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::models::ModelService::default().vad_model_path());
        if path.is_file() {
            Some(path)
        } else {
            eprintln!(
                "Skipped: the speech detection model is not at {}",
                path.display()
            );
            None
        }
    }

    /// A WAV file as mono 16-bit samples and its rate.
    fn wav(path: &str) -> (Vec<i16>, u32) {
        let mut reader = hound::WavReader::open(path).unwrap();
        let spec = reader.spec();
        let channels = usize::from(spec.channels);
        let samples: Vec<i16> = match spec.sample_format {
            hound::SampleFormat::Int if spec.bits_per_sample == 16 => {
                reader.samples::<i16>().map(Result::unwrap).collect()
            }
            hound::SampleFormat::Int => {
                let shift = spec.bits_per_sample.saturating_sub(16);
                reader
                    .samples::<i32>()
                    .map(|s| (s.unwrap() >> shift) as i16)
                    .collect()
            }
            hound::SampleFormat::Float => reader
                .samples::<f32>()
                .map(|s| (s.unwrap().clamp(-1.0, 1.0) * 32767.0) as i16)
                .collect(),
        };
        let mono = samples
            .chunks(channels)
            .map(|frame| {
                (frame.iter().map(|&s| i32::from(s)).sum::<i32>() / channels as i32) as i16
            })
            .collect();
        (mono, spec.sample_rate)
    }

    /// Runs with the real model when it is on this machine. The repository
    /// has no recording of speech, so `FAIRSPOKEN_VAD_SPEECH` may name a WAV
    /// file with about a second of background noise before and after the
    /// words; without it, only silence is checked.
    #[test]
    fn the_real_model_hears_speech_and_ignores_silence() {
        let Some(path) = real_model() else { return };
        assert_eq!(
            has_speech_with_model(&vec![0; 48_000], 48_000, &path),
            Some(false)
        );

        let Some(speech) = crate::app_dirs::env_var("FAIRSPOKEN_VAD_SPEECH") else {
            eprintln!("Skipped the speech check: FAIRSPOKEN_VAD_SPEECH is not set");
            return;
        };
        let (speech, rate) = wav(&speech);
        let range = speech_range_with_model(&speech, rate, &path)
            .expect("the model loads")
            .expect("the model hears the speech");
        assert!(
            range.start > 0 && range.end < speech.len(),
            "{range:?} of {}",
            speech.len()
        );
        assert!(range.len() > rate as usize, "{range:?}");

        // Streaming the same audio finds the same speech, and frees its
        // session for the next recording.
        let classifier = classifier(&path).expect("a pooled session");
        let mut tracker = StreamTracker::new(Box::new(classifier), rate);
        tracker.scan(&speech).unwrap();
        assert!(tracker.holds_speech(speech.len()));
        assert!(
            tracker.gap_cut(0).is_some(),
            "the speech has ended before the recording does"
        );
    }
}
