import "./appearance"; // the pill follows the app's light or dark choice
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { drawBarkMarks } from "./barkMark";
import { resetMeterBars, setMeterLevel, startMeter, stopMeter } from "./pillMeter";
import { initPillShortcuts, loadShortcutSettings, registerGlobalShortcuts, type ShortcutSettings } from "./pillShortcuts";
import { copyOriginalTranscript, dropPolishUndoOffer, offerPolishUndo, polishUndoOffered } from "./polishUndo";
import { addEvent, addEventWithId, eventSeverity, type EventLevel } from "./events";
import { required } from "./dom";
import { errorMessage } from "./errors";
import { deliveryNotice, type DictationDelivery, type DictationOutcome } from "./delivery";
import { holdAction, toggleAction, type TriggerAction } from "./dictationTriggers";

// The pill window: the recording state machine and its capsule layout. The
// wave meter, global shortcuts and the AI polish undo offer live in
// pillMeter.ts, pillShortcuts.ts and polishUndo.ts. While the server polishes
// a finishing dictation, the pill offers Skip, which inserts the text without
// the polish instead of waiting for it.

// "starting" covers the window between the start request and the backend
// confirming native capture — visible when the model or device is slow.
type AppState = "idle" | "starting" | "recording" | "transcribing" | "error";

interface BackendStatus {
  state: AppState;
  message: string;
  dictationId?: number | null;
}

// The backend numbers each dictation from its confirmed start; cancels and
// events carry that number so late ones for an earlier dictation are ignored.
interface RecordingStarted {
  maxRecordingSeconds: number;
  dictationId: number;
}

interface DictationTimedOutEvent {
  dictationId: number;
  message: string;
}

// The server sent a finishing dictation's text without polish, and is
// polishing it now (lib.rs, on_live_event), or no longer is.
interface DictationPolishingEvent {
  dictationId: number;
  active: boolean;
}

interface BackendLogEvent {
  id: string;
  level: EventLevel;
  message: string;
}

// The pill only reacts to history events (the polish undo offer); the copied
// messages themselves are listed by the transcript-shelf window.
interface TranscriptHistoryItem {
  id: string;
  polished?: boolean;
  rawText?: string | null;
}

interface TranscriptHistoryUpdatedEvent {
  item: TranscriptHistoryItem;
}

type PillLayout = "idle" | "hover" | "starting" | "recording" | "transcribing" | "polishing" | "copied" | "notice" | "polished" | "error";


interface AudioLevelEvent {
  peak: number;
  rms: number;
}

interface RecordingAutoStoppedEvent {
  dictationId: number;
  committed: boolean;
  message: string;
  delivery: DictationDelivery | null;
  fellBack: boolean;
  polishFailed: boolean;
}

const recordBtn = required<HTMLButtonElement>("recordBtn");
const undoPolishBtn = required<HTMLButtonElement>("undoPolishBtn");
const skipPolishBtn = required<HTMLButtonElement>("skipPolishBtn");
const settingsBtn = required<HTMLButtonElement>("settingsBtn");
const settingsEventBadge = required<HTMLElement>("settingsEventBadge");
const pillHint = required<HTMLElement>("pillHint");
const statusLabel = required<HTMLElement>("statusLabel");
const timerEl = required<HTMLElement>("timer");

let appState: AppState = "idle";
let timerInterval: ReturnType<typeof setInterval> | null = null;
let maxRecordingTimer: ReturnType<typeof setTimeout> | null = null;
let copiedStatusTimer: ReturnType<typeof setTimeout> | null = null;
let copiedShowing = false;
// The flash is a longer notice the user has to act on ("press ⌘V"), in the wider layout.
let copiedNotice = false;
let pillHovering = false;
let appliedPillLayout: PillLayout | null = null;
let recordingSeconds = 0;
let startRecordingRequestPending = false;
let stopRecordingRequestPending = false;
let cancelTranscriptionRequestPending = false;
// A stop that arrived while the recording was still starting; honoured as
// soon as capture is confirmed, so no stop is ever dropped.
let stopAfterStart = false;
// Bumped whenever a dictation starts or the pill ends one itself (cancel,
// deadline, backend auto-stop). Work begun for an earlier value finds it
// changed and leaves the pill alone, so a late result for one dictation can
// never overwrite the next one's state.
let dictationToken = 0;
let backendDictationId: number | null = null;
let cancelGraceTimer: ReturnType<typeof setTimeout> | null = null;
// How long a cancelled dictation may take to unwind before the pill stops
// waiting for it; anything it returns later is dropped.
const CANCEL_GRACE_MS = 3000;
// Skip appears only once the polish has run this long, so a quick pass, or a
// server with no polish model, never flashes it.
const SKIP_AFTER_MS = 300;
// Whether the pill shows "Polishing" with Skip, and the timer that shows it.
let polishingShown = false;
let polishingTimer: ReturnType<typeof setTimeout> | null = null;

function setState(state: AppState, message?: string): void {
  // The main window's Home shows the same state in its dictation box.
  void emit("pill-state", { state }).catch(() => {});
  if (copiedStatusTimer !== null && state !== "idle") {
    clearTimeout(copiedStatusTimer);
    copiedStatusTimer = null;
    copiedShowing = false;
  }
  // Leaving idle (next recording, error, …) withdraws the undo affordance.
  if (state !== "idle") {
    dropPolishUndoOffer();
  }

  if (state !== "transcribing") {
    clearPolishing();
  }

  appState = state;
  recordBtn.setAttribute("aria-pressed", String(state === "recording"));
  recordBtn.setAttribute(
    "aria-label",
    state === "recording" ? "Stop recording" : state === "starting" ? "Starting recording" : state === "transcribing" ? "Cancel transcription" : state === "error" ? "Recording failed, click to retry" : "Start recording",
  );
  recordBtn.title = state === "recording" ? "Stop recording" : state === "transcribing" ? "Cancel transcription" : state === "error" ? "Click to retry" : "Click to record";
  recordBtn.disabled = false;
  showLabel(message ?? stateLabel(state));

  if (state === "recording") {
    startTimer();
    startMeter(() => appState === "recording");
    scheduleCantHearHint();
  } else {
    stopTimer();
    clearMaxRecordingTimer();
    stopMeter();
    clearCantHearHint();
  }

  updatePillLayout();
}

/* Live "we can't hear you": if no voice crosses the gate in the first
   seconds of a recording, say so now instead of rejecting the whole
   dictation as silence after the user finishes talking. */
const CANT_HEAR_AFTER_MS = 3000;
let voiceHeard = false;
let cantHearTimer: ReturnType<typeof setTimeout> | null = null;

function scheduleCantHearHint(): void {
  clearCantHearHint();
  voiceHeard = false;
  cantHearTimer = setTimeout(() => {
    cantHearTimer = null;
    if (appState === "recording" && !voiceHeard) {
      showLabel("Can't hear you");
    }
  }, CANT_HEAR_AFTER_MS);
}

function clearCantHearHint(): void {
  if (cantHearTimer !== null) {
    clearTimeout(cantHearTimer);
    cantHearTimer = null;
  }
}

function markVoiceHeard(): void {
  if (voiceHeard) return;
  voiceHeard = true;
  if (appState === "recording" && statusLabel.textContent === "Can't hear you") {
    showLabel(stateLabel("recording"));
  }
}

function computePillLayout(): PillLayout {
  if (appState === "starting") return "starting";
  if (appState === "recording") return "recording";
  if (appState === "transcribing") return polishingShown ? "polishing" : "transcribing";
  if (appState === "error") return "error";
  if (polishUndoOffered()) return "polished";
  if (copiedShowing) return copiedNotice ? "notice" : "copied";
  return pillHovering ? "hover" : "idle";
}

// The pill window is native-resized per layout state so the idle hit area
// stays tiny; the CSS visibility matrix in pill.css follows data-pill.
function updatePillLayout(): void {
  const layout = computePillLayout();
  if (layout === appliedPillLayout) return;
  appliedPillLayout = layout;
  document.body.dataset.pill = layout;
  void invoke("layout_pill_window", { state: layout }).catch((error) =>
    addEvent("warning", `Could not lay out pill window: ${errorMessage(error)}`),
  );
}

// A message reads as a title and, after a dash, a quieter detail ("Not
// copied — saved in History"), as on the Mac pill; "press Ctrl+V to paste"
// is drawn as a keycap. The text read aloud is the same words.
function showLabel(message: string): void {
  const dash = message.indexOf(" — ");
  const title = dash < 0 ? message : message.slice(0, dash);
  const detail = dash < 0 ? "" : message.slice(dash + 3);
  const part = (tag: "span" | "kbd", className: string, text: string) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    node.textContent = text;
    return node;
  };
  const parts: (Node | string)[] = [part("span", "label-title", title)];
  const paste = /^press (.+) to paste$/.exec(detail);
  if (paste) parts.push(" ", part("kbd", "", paste[1]), " ", part("span", "label-detail", "to paste"));
  else if (detail) parts.push(" ", part("span", "label-detail", detail));
  statusLabel.replaceChildren(...parts);
}

function stateLabel(state: AppState): string {
  if (state === "starting") return "Starting";
  if (state === "recording") return "Recording";
  if (state === "transcribing") return "Transcribing";
  if (state === "error") return "Error";
  return "Ready";
}

// Reduce a backend error to something the 268px error capsule can carry;
// the full message still lands in the Activity log.
function shortErrorMessage(message: string): string {
  const normalized = message.replace(/\s+/g, " ").trim();
  const lower = normalized.toLowerCase();
  if (lower.includes("microphone permission")) return "Microphone access is off";
  if (lower.includes("no default input device") || lower.includes("input device")) return "No microphone found";
  if (lower.includes("model files are missing")) return "Model not downloaded";
  if (lower.includes("took too long")) return "Took too long — try again";
  if (lower.includes("speech model is still busy")) return "Still finishing the last one";
  if (lower.includes("no speech")) return "Nothing heard — check the mic";
  if (!normalized) return "Something went wrong";
  return normalized.length <= 34 ? normalized : `${normalized.slice(0, 33)}…`;
}

function canStartRecording(): boolean {
  return (appState === "idle" || appState === "error")
    && !startRecordingRequestPending
    && !stopRecordingRequestPending;
}

function isRecoverableRecordingStopError(message: string): boolean {
  return (
    message === "Recording was too short"
    || message.startsWith("No speech detected")
    // The backend watchdog (or a stream failure) already stopped this
    // recording; the pill just returns to Ready.
    || message === "No recording in progress"
  );
}

function startTimer(): void {
  if (timerInterval !== null) return;
  recordingSeconds = 0;
  timerEl.textContent = "0:00";
  timerInterval = setInterval(() => {
    recordingSeconds += 1;
    timerEl.textContent = formatTime(recordingSeconds);
  }, 1000);
}

function stopTimer(): void {
  if (timerInterval !== null) {
    clearInterval(timerInterval);
    timerInterval = null;
  }
  timerEl.textContent = "";
}

function scheduleMaxRecordingStop(maxSeconds: number): void {
  clearMaxRecordingTimer();
  maxRecordingTimer = setTimeout(() => {
    if (appState === "recording") {
      addEvent("info", `Max recording time reached (${formatTime(maxSeconds)}); transcribing`);
      void stopAndTranscribe();
    }
  }, maxSeconds * 1000);
}

function clearMaxRecordingTimer(): void {
  if (maxRecordingTimer !== null) {
    clearTimeout(maxRecordingTimer);
    maxRecordingTimer = null;
  }
}

function formatTime(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const remainder = seconds % 60;
  return `${minutes}:${remainder.toString().padStart(2, "0")}`;
}

const COPIED_FLASH_MS = 1400;
const NOTICE_MS = 4000;
const PASTE_KEYS = navigator.userAgent.includes("Mac") ? "⌘V" : "Ctrl+V";

// Where a finished dictation went: "Pasted" when it reached the cursor,
// "Copied" when it is on the clipboard as asked (or recopied from Home). A
// dictation that did not reach the cursor, whose polish failed, or that this
// computer transcribed because the chosen server did not, gets a longer
// notice instead. `delivery` is null for a recopy.
function showCopiedStatus(delivery: DictationDelivery | null = null, fellBack = false, polishFailed = false): void {
  const notice = deliveryNotice(delivery, PASTE_KEYS, fellBack, polishFailed);
  document.body.dataset.outcome = delivery ?? "copied";
  if (notice !== null) {
    // Telling the user where the text is, that its polish failed, or that
    // this computer transcribed it, matters more than the undo offer.
    dropPolishUndoOffer();
  } else if (polishUndoOffered()) {
    // The polished state carries the undo affordance instead of the Copied
    // flash — but this function is the success path's ONLY transition out of
    // "transcribing", and the history event that sets the offer arrives
    // BEFORE the stop invoke resolves. So the offer must still complete the
    // idle transition here, or the pill wedges in "Transcribing" forever.
    setState("idle", "AI polished");
    return;
  }
  if (copiedStatusTimer !== null) {
    clearTimeout(copiedStatusTimer);
  }
  copiedShowing = true;
  copiedNotice = notice !== null;
  setState("idle", notice ?? (delivery === "inserted" ? "Pasted" : "Copied"));
  copiedStatusTimer = setTimeout(() => {
    copiedStatusTimer = null;
    copiedShowing = false;
    copiedNotice = false;
    if (appState === "idle") {
      setState("idle", "Ready");
    } else {
      updatePillLayout();
    }
  }, notice !== null ? NOTICE_MS : COPIED_FLASH_MS);
}

// The AI polish undo offer (polishUndo.ts) takes over the Copied flash.
function showPolishUndo(id: string): void {
  if (copiedStatusTimer !== null) {
    clearTimeout(copiedStatusTimer);
    copiedStatusTimer = null;
    copiedShowing = false;
  }
  offerPolishUndo(id, () => {
    if (appState === "idle") setState("idle", "Ready");
  });
  if (appState === "idle") {
    setState("idle", "AI polished");
  } else {
    updatePillLayout();
  }
}

async function undoPolishedTranscript(): Promise<void> {
  const result = await copyOriginalTranscript();
  if (result === "none" || appState !== "idle") return;
  if (result === "failed") {
    setState("idle", "Ready");
    return;
  }
  copiedShowing = true;
  // "Original copied" needs the notice's wider capsule.
  copiedNotice = true;
  document.body.dataset.outcome = "copied";
  setState("idle", "Original copied");
  copiedStatusTimer = setTimeout(() => {
    copiedStatusTimer = null;
    copiedShowing = false;
    copiedNotice = false;
    if (appState === "idle") setState("idle", "Ready");
  }, 1400);
}

function updateSettingsEventBadge(): void {
  const severity = eventSeverity();
  settingsEventBadge.dataset.severity = severity ?? "none";
  settingsEventBadge.hidden = severity === null;
  settingsBtn.title = severity === "error" ? "Settings: errors recorded" : severity === "warning" ? "Settings: warnings recorded" : "Settings";
}

async function loadBackendStatus(): Promise<void> {
  const status = await invoke<BackendStatus>("get_app_status");
  backendDictationId = status.dictationId ?? null;
  setState(status.state, status.message);
}

function triggerState() {
  return {
    phase: appState,
    stopPending: stopRecordingRequestPending,
    cancelPending: cancelTranscriptionRequestPending,
  };
}

async function runTrigger(action: TriggerAction): Promise<void> {
  if (action === "start") await startRecording();
  else if (action === "stop") await stopAndTranscribe();
  else if (action === "cancel") await cancelTranscription();
  else if (action === "stopAfterStart") stopAfterStart = true;
}

async function toggleRecording(): Promise<void> {
  await runTrigger(toggleAction(triggerState()));
}

async function pushToTalk(pressed: boolean): Promise<void> {
  await runTrigger(holdAction(pressed, triggerState()));
}

// The pill has finished with the current dictation, ahead of the backend:
// whatever the backend still returns for it is dropped.
// The polish ended, or the dictation moved on: no more Skip.
function clearPolishing(): void {
  if (polishingTimer !== null) {
    clearTimeout(polishingTimer);
    polishingTimer = null;
  }
  polishingShown = false;
}

// The server is polishing dictation `dictationId`, or no longer is. Skip shows
// once it has polished for SKIP_AFTER_MS, and only while the pill is still
// waiting for that dictation's text.
function onPolishing({ dictationId, active }: DictationPolishingEvent): void {
  if (dictationId !== backendDictationId) return;
  if (!active) {
    clearPolishing();
    if (appState === "transcribing" && !cancelTranscriptionRequestPending) showLabel(stateLabel("transcribing"));
    updatePillLayout();
    return;
  }
  if (appState !== "transcribing" || cancelTranscriptionRequestPending || polishingTimer !== null) return;
  const token = dictationToken;
  polishingTimer = setTimeout(() => {
    polishingTimer = null;
    if (token !== dictationToken || appState !== "transcribing" || cancelTranscriptionRequestPending) return;
    polishingShown = true;
    showLabel("Polishing");
    updatePillLayout();
  }, SKIP_AFTER_MS);
}

// Skip: the backend stops waiting for the polish, and the pending stop returns
// the text without it, so the usual outcome follows from there.
async function skipPolish(): Promise<void> {
  if (!polishingShown || backendDictationId === null) return;
  clearPolishing();
  showLabel("Skipping");
  updatePillLayout();
  try {
    await invoke("skip_polish", { dictationId: backendDictationId });
  } catch (error) {
    addEvent("warning", errorMessage(error));
  }
}

function endDictationInUi(): void {
  dictationToken += 1;
  clearPolishing();
  stopRecordingRequestPending = false;
  cancelTranscriptionRequestPending = false;
  stopAfterStart = false;
  if (cancelGraceTimer !== null) {
    clearTimeout(cancelGraceTimer);
    cancelGraceTimer = null;
  }
}

async function startRecording(): Promise<boolean> {
  if (!canStartRecording()) return false;
  const token = ++dictationToken;
  stopAfterStart = false;
  backendDictationId = null;

  try {
    startRecordingRequestPending = true;
    // The start click plays from the backend once capture is confirmed live.
    setState("starting");
    const started = await invoke<RecordingStarted>("start_recording");
    startRecordingRequestPending = false;
    if (token !== dictationToken) {
      // Nothing should end a dictation while it starts, but if something did,
      // the recording it opened must not be left running unseen.
      addEvent("warning", `Dictation ${started.dictationId} started after the pill had moved on; discarding it`);
      void invoke("cancel_transcription", { dictationId: started.dictationId }).catch((error) => addEvent("warning", errorMessage(error)));
      return false;
    }
    cancelTranscriptionRequestPending = false;
    backendDictationId = started.dictationId;
    setState("recording");
    scheduleMaxRecordingStop(started.maxRecordingSeconds);
    if (stopAfterStart) {
      stopAfterStart = false;
      addEvent("info", "The stop came while the recording was starting; stopping now");
      await stopAndTranscribe();
    }
    return true;
  } catch (error) {
    startRecordingRequestPending = false;
    if (token !== dictationToken) return false;
    stopRecordingRequestPending = false;
    stopAfterStart = false;
    const message = errorMessage(error);
    addEvent("error", message);
    await refreshStateAfterStartError(message);
    return false;
  }
}

async function refreshStateAfterStartError(message: string): Promise<void> {
  try {
    const status = await invoke<BackendStatus>("get_app_status");
    if (status.state === "recording") {
      backendDictationId = status.dictationId ?? null;
      setState("recording", status.message);
      addEvent("warning", "Recovered recording state after a UI error");
    } else {
      setState("error", shortErrorMessage(message));
    }
  } catch {
    setState("error", shortErrorMessage(message));
  }
}

async function stopAndTranscribe(): Promise<void> {
  if (stopRecordingRequestPending) return;
  const token = dictationToken;
  stopRecordingRequestPending = true;
  cancelTranscriptionRequestPending = false;
  clearMaxRecordingTimer();
  // The stop click plays from the backend once capture actually stops. The
  // Transcribing state is set (and its pill layout requested) before the stop
  // is sent; the frame paints while the request is in flight rather than
  // delaying it by two animation frames.
  setState("transcribing");

  try {
    const { transcript, delivery, fellBack, polishFailed } = await invoke<DictationOutcome>("stop_and_transcribe");
    if (token !== dictationToken) {
      addEvent("info", "A dictation finished after the pill had ended it; its result was not shown");
      return;
    }
    if (cancelTranscriptionRequestPending) {
      setState("idle", "Ready");
      return;
    }
    if (transcript) {
      if (delivery !== "notCopied") addEvent("info", "Transcript copied to clipboard");
      showCopiedStatus(delivery, fellBack, polishFailed);
    } else {
      addEvent("warning", "No transcript returned");
      setState("idle", "Ready");
    }
  } catch (error) {
    const message = errorMessage(error);
    if (token !== dictationToken) return;
    if (message === "Transcription was cancelled") {
      addEvent("info", "Transcription cancelled");
      setState("idle", "Ready");
    } else if (isRecoverableRecordingStopError(message)) {
      addEvent("warning", message);
      setState("idle", "Ready");
    } else {
      addEvent("error", message);
      setState("error", shortErrorMessage(message));
    }
  } finally {
    if (token === dictationToken) {
      stopRecordingRequestPending = false;
      cancelTranscriptionRequestPending = false;
      if (cancelGraceTimer !== null) {
        clearTimeout(cancelGraceTimer);
        cancelGraceTimer = null;
      }
    }
  }
}

// Works for as long as the pill shows "Transcribing". The stop usually
// returns "cancelled" at once; if it does not within CANCEL_GRACE_MS, the
// pill ends the dictation itself and drops whatever arrives later.
async function cancelTranscription(): Promise<void> {
  if (appState !== "transcribing" || cancelTranscriptionRequestPending) return;
  cancelTranscriptionRequestPending = true;
  const token = dictationToken;
  clearPolishing();
  setState("transcribing", "Cancelling");
  cancelGraceTimer = setTimeout(() => {
    cancelGraceTimer = null;
    if (token !== dictationToken || appState !== "transcribing") return;
    addEvent("warning", "The cancelled dictation is still unwinding; the pill is ready again");
    endDictationInUi();
    setState("idle", "Ready");
  }, CANCEL_GRACE_MS);

  try {
    await invoke("cancel_transcription", { dictationId: backendDictationId });
  } catch (error) {
    addEvent("warning", errorMessage(error));
  }
}

async function toggleTranscriptStack(): Promise<void> {
  try {
    await emit("transcript-shelf-toggle");
  } catch (error) {
    addEvent("warning", errorMessage(error));
  }
}

// The idle capsule is nearly invisible; entering the (tiny) pill window
// expands it to the hover layout with the wordmark, shortcut hint, and gear.
function wirePillHover(): void {
  // Native resizes can move the capsule out from under a stationary cursor
  // without a mouseleave ever firing; reconcile while the hover layout is up,
  // and only then.
  let hoverPoll: ReturnType<typeof setInterval> | null = null;
  const endHover = () => {
    pillHovering = false;
    if (hoverPoll !== null) {
      clearInterval(hoverPoll);
      hoverPoll = null;
    }
    updatePillLayout();
  };
  document.body.addEventListener("mouseenter", () => {
    pillHovering = true;
    if (hoverPoll === null) {
      hoverPoll = setInterval(() => {
        if (!document.body.matches(":hover")) endHover();
      }, 1000);
    }
    updatePillLayout();
  });
  document.body.addEventListener("mouseleave", endHover);
}

recordBtn.addEventListener("click", () => {
  void toggleRecording();
});

undoPolishBtn.addEventListener("click", () => {
  void undoPolishedTranscript();
});

skipPolishBtn.addEventListener("click", () => {
  void skipPolish();
});

settingsBtn.addEventListener("click", () => {
  void invoke("open_home_window", { screen: "settings" });
});

window.addEventListener("fairspoken-events-updated", updateSettingsEventBadge);
window.addEventListener("storage", (event) => {
  if (event.key === "fairspoken-events") {
    updateSettingsEventBadge();
  }
});

void listen<BackendLogEvent>("backend-event", (event) => {
  addEventWithId(event.payload.id, event.payload.level, event.payload.message);
}).catch((error) => addEvent("warning", errorMessage(error)));

void listen<TranscriptHistoryUpdatedEvent>("transcript-history-updated", (event) => {
  if (event.payload.item.polished && event.payload.item.rawText) {
    showPolishUndo(event.payload.item.id);
  }
}).catch((error) => addEvent("warning", errorMessage(error)));

void listen("transcript-copied", () => {
  // Recopies can arrive from the home window at any time; only flash the
  // Copied capsule when the pill is not busy recording or transcribing.
  if (appState === "idle") {
    showCopiedStatus();
  }
}).catch((error) => addEvent("warning", errorMessage(error)));

void listen<ShortcutSettings>("settings-updated", (event) => {
  void registerGlobalShortcuts(event.payload);
}).catch((error) => addEvent("warning", errorMessage(error)));

// The main window's Ctrl+K palette ("New dictation"): start one, as the
// record button does, unless a dictation is already under way.
void listen("pill-start-recording", () => {
  void startRecording();
}).catch((error) => addEvent("warning", errorMessage(error)));

// Home's dictate button: start a dictation, or stop the one under way.
void listen("pill-toggle-recording", () => {
  void toggleRecording();
}).catch((error) => addEvent("warning", errorMessage(error)));

// Emitted by the Rust CGEventTap when hold-Fn push-to-talk is enabled.
void listen<{ pressed: boolean }>("fn-push-to-talk", (event) => {
  void pushToTalk(event.payload.pressed);
}).catch((error) => addEvent("warning", errorMessage(error)));

// Real capture levels for the recording meter (~25 Hz while recording).
void listen<AudioLevelEvent>("audio-level", (event) => {
  if (setMeterLevel(event.payload.rms)) markVoiceHeard();
}).catch((error) => addEvent("warning", errorMessage(error)));

// The capture stream died mid-recording (e.g. microphone unplugged). Stop
// through the normal pipeline so whatever audio was captured is preserved.
void listen<string>("recording-stream-error", (event) => {
  addEvent("error", `Microphone stream failed: ${event.payload}`);
  if (appState === "recording") {
    void stopAndTranscribe();
  } else if (appState === "starting") {
    stopAfterStart = true;
  }
}).catch((error) => addEvent("warning", errorMessage(error)));

// The backend watchdog committed (or failed) a recording the webview never
// stopped; resync the pill instead of showing a stuck recording state.
void listen<RecordingAutoStoppedEvent>("recording-auto-stopped", (event) => {
  addEvent(event.payload.committed ? "info" : "warning", event.payload.message);
  if (event.payload.dictationId !== backendDictationId) return;
  if (appState !== "recording" && appState !== "transcribing") return;
  endDictationInUi();
  if (event.payload.committed) {
    showCopiedStatus(event.payload.delivery, event.payload.fellBack, event.payload.polishFailed);
  } else {
    setState("idle", "Ready");
  }
}).catch((error) => addEvent("warning", errorMessage(error)));

void listen<DictationPolishingEvent>("dictation-polishing", (event) => {
  onPolishing(event.payload);
}).catch((error) => addEvent("warning", errorMessage(error)));

// The backend's last resort for a finish that hung: end the dictation here
// too, even if its stop request never returns.
void listen<DictationTimedOutEvent>("dictation-timed-out", (event) => {
  if (event.payload.dictationId !== backendDictationId || appState !== "transcribing") return;
  addEvent("error", event.payload.message);
  endDictationInUi();
  setState("error", shortErrorMessage(event.payload.message));
}).catch((error) => addEvent("warning", errorMessage(error)));

void loadBackendStatus().catch((error) => {
  addEvent("error", errorMessage(error));
  setState("error", "Error");
});
initPillShortcuts(pillHint, {
  toggleRecording: () => void toggleRecording(),
  pushToTalk: (pressed) => void pushToTalk(pressed),
  toggleStack: () => void toggleTranscriptStack(),
});
void loadShortcutSettings()
  .then((settings) => registerGlobalShortcuts(settings))
  .catch((error) => addEvent("warning", errorMessage(error)));
drawBarkMarks();
wirePillHover();
updatePillLayout();
updateSettingsEventBadge();
resetMeterBars();
