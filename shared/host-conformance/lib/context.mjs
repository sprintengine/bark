// Shared state and helpers handed to every check.

import { Host, sleep } from './http.mjs';
import { check, describe, fail, poll, skip } from './assert.mjs';
import { makeSpeech } from './audio.mjs';
import { REQUEST_CONTENT_TYPE, batchBody, streamChunks } from './request.mjs';

export class Context {
  constructor({ url, token, pairingPassword, slow, transcriptCheck }) {
    this.host = new Host(url, token);
    this.restoreHost = new Host(url, token); // still usable after a timed-out check aborts `host`
    this.token = token || null;
    this.pairingPassword = pairingPassword || null;
    this.pairingSecrets = []; // every pairing password the run used, for the leak checks
    this.slow = !!slow;
    this.transcriptCheck = transcriptCheck !== false;
    this.notes = [];
    this.cleanupFailures = [];
    this.shared = {};
    this.transcripts = []; // every text the host returned (answers and live text), for the leak audit
    this.originalConfig = null;
    this.configDirty = false;
    this.originalPairingPassword = undefined;
    this.pairingDirty = false;
    this.originalPolishModel = undefined;
    this.polishModelDirty = false;
    this.nextTag = 1;
    this._speech = null;
  }

  note(message) {
    this.notes.push(message);
  }

  /**
   * Runs a cleanup step from a `finally` block. A failure is noted instead of
   * thrown, so it cannot replace the check's own error; call
   * `assertCleanedUp()` after the try to fail a check that otherwise passed.
   * Resolves with the step's value, or undefined when it failed.
   */
  async cleanup(label, fn) {
    try {
      return await fn();
    } catch (err) {
      const message = `cleanup failed: ${label}: ${err.message}`;
      this.cleanupFailures.push(message);
      this.note(message);
      return undefined;
    }
  }

  assertCleanedUp() {
    const failures = this.cleanupFailures.splice(0);
    check(failures.length === 0, () => failures.join('; '));
  }

  async stats() {
    const res = await this.host.get('/v1/stats');
    check(res.status === 200 && res.json, () => `GET /v1/stats: ${describe(res)}`);
    return res.json;
  }

  /**
   * Remembers the live configuration so it can be restored at the end. The
   * pairing password is known when pairing is off (null) or was passed with
   * --pairing-password; otherwise it is undefined and never restored.
   */
  async captureConfig() {
    const s = await this.stats();
    this.initialStats = s;
    this.originalConfig = {
      maxActiveStreams: s.maxActiveStreams,
      maxRecordingSeconds: s.maxRecordingSeconds,
      useGpu: s.useGpu,
      workerModels: s.workers.map((w) => w.assignedModel),
      voiceActivityDetection: s.voiceActivityDetection,
    };
    // Posted back only when the run changed it: an environment variable may
    // set it, and then any polishModel answers 409.
    this.originalPolishModel = s.polishModel;
    // A password the environment sets is not the run's to restore (edits answer 409).
    this.originalPairingPassword =
      s.pairingPasswordSource === 'env' ? undefined
        : s.pairingEnabled === false ? null
        : s.pairingEnabled === true && this.pairingPassword ? this.pairingPassword
        : undefined;
  }

  /** POST /v1/config, marking the configuration as changed. */
  async postConfig(body, opts) {
    this.configDirty = true;
    if (body && typeof body === 'object' && 'pairingPassword' in body) this.pairingDirty = true;
    const res = await this.host.post('/v1/config', body, opts);
    // Only a change that the host took needs undoing: a refused polishModel
    // (400, or 409 while the environment sets it) changed nothing.
    if (res.status === 200 && body && typeof body === 'object' && 'polishModel' in body) this.polishModelDirty = true;
    return res;
  }

  async setConfig(body) {
    const res = await this.postConfig(body);
    check(res.status === 200, () => `POST /v1/config ${JSON.stringify(body)}: ${describe(res)}`);
    return res.json;
  }

  /** Posts the captured configuration back; the pairing password only when the run changed it and it is known. */
  async restoreConfig() {
    if (!this.configDirty || !this.originalConfig) return null;
    const body = { ...this.originalConfig };
    if (this.pairingDirty && this.originalPairingPassword !== undefined) body.pairingPassword = this.originalPairingPassword;
    if (this.polishModelDirty && this.originalPolishModel !== undefined) body.polishModel = this.originalPolishModel;
    const res = await this.restoreHost.post('/v1/config', body);
    if (res.status === 200) {
      this.configDirty = false;
      if ('pairingPassword' in body) this.pairingDirty = false;
      if ('polishModel' in body) this.polishModelDirty = false;
    }
    return res;
  }

  /** Served models are the workers' assigned models. */
  servedModels(stats = this.initialStats) {
    return [...new Set(stats.workers.map((w) => w.assignedModel))];
  }

  /** Skips unless every worker's assigned model is installed, then waits for the workers to settle. */
  async requireModel() {
    const s = await this.stats();
    const missing = s.workers.filter((w) => !w.modelAvailable).map((w) => `worker ${w.index}: ${w.assignedModel}`);
    if (missing.length) skip(`needs the served model installed (${missing.join(', ')} not installed)`);
    await this.waitForIdle(180000);
  }

  /** Waits until nothing is streaming, queued or running and every worker is idle with its model loaded. */
  async waitForIdle(timeoutMs = 60000) {
    return poll(async () => {
      const s = await this.stats();
      const ready = s.workers.every((w) => w.job === null && (w.state === 'idle' || w.state === 'model-unavailable') && (!w.modelAvailable || w.loadedModel === w.assignedModel));
      return ready && s.activeStreams === 0 && s.queuedJobs === 0 && s.runningJobs === 0 ? s : null;
    }, timeoutMs, 'the host to be idle (workers idle with their model loaded, no streams or jobs)', 200);
  }

  /** Waits until no stream, queued job or running job is left (model or not). */
  async waitForQuiet(timeoutMs = 60000) {
    return poll(async () => {
      const s = await this.stats();
      return s.activeStreams === 0 && s.queuedJobs === 0 && s.runningJobs === 0 ? s : null;
    }, timeoutMs, 'the host to finish its streams and jobs', 100);
  }

  requireToken() {
    if (!this.token) skip('run with --token against a host that has a token');
  }

  requireLoopback() {
    if (!this.host.isLoopback) skip('forwarding headers are only trusted from loopback; run against 127.0.0.1');
  }

  /**
   * A forwarding header naming a unique client so a check can pick its own
   * events out of the feed. Empty (and `client: null`) when the host is not on
   * loopback; checks then match the first event after they started.
   */
  tag() {
    if (!this.host.isLoopback) return { headers: {}, client: null };
    const n = this.nextTag++;
    const client = `100.64.${200 + Math.floor(n / 250)}.${(n % 250) + 1}`;
    return { headers: { 'X-Forwarded-For': client }, client };
  }

  get speech() {
    if (!this._speech) this._speech = makeSpeech();
    return this._speech;
  }

  /** Sends a stream that the host rejects (empty body): cheap way to produce events. */
  async poke() {
    const upload = this.host.openStream();
    return upload.end();
  }

  /** Opens /v1/events, retrying a 503 while slots held by closed connections are reclaimed. */
  async subscribe(opts) {
    const deadline = Date.now() + 20000;
    for (;;) {
      const sub = await this.host.subscribe(opts);
      if (sub.status !== 503 || Date.now() > deadline) {
        check(sub.status === 200, () => `GET /v1/events answered ${sub.status}`);
        await sub.snapshot();
        return sub;
      }
      await sub.bodyDone;
      sub.close();
      await this.poke();
      await sleep(250);
    }
  }

  /** Remembers every text of a transcription answer, so the audit can look for it in the event feed. */
  recordAnswer(res) {
    const body = res && res.status === 200 ? res.json : null;
    if (!body || typeof body !== 'object') return;
    for (const key of ['text', 'rawText', 'cleanedText', 'polishedText', 'html']) {
      if (typeof body[key] === 'string') this.transcripts.push(body[key]);
    }
  }

  /** Remembers the texts of live-text events (`partial` and `final`). */
  recordLive(sub) {
    for (const e of sub.events) {
      if (e.type === 'partial' && e.data) this.transcripts.push(String(e.data.committed ?? ''), String(e.data.tentative ?? ''), `${e.data.committed ?? ''}${e.data.tentative ?? ''}`);
      if (e.type === 'cleaned' && e.data) this.transcripts.push(String(e.data.text ?? ''));
      if (e.type === 'final') this.recordAnswer({ status: 200, json: e.data });
    }
  }

  /**
   * Streams `samples` as frames of `frameMs`, `intervalMs` apart, then ends
   * the body. `request` is the request frame at the start, `between` the
   * request frames between audio frames (`[{afterFrame, request}]`) and
   * `after` the ones after the last audio frame (see `streamChunks`).
   * Returns the response plus the release-to-text latency.
   */
  async streamAudio(samples, sampleRate, { request, between = [], after = [], headers = {}, frameMs = 100, intervalMs = 25, zeroFrames = false } = {}) {
    const upload = this.host.openStream({ headers });
    await upload.writeAll(streamChunks(samples, sampleRate, { request, between, after, frameMs, zeroFrames }), intervalMs);
    const res = await upload.end();
    this.recordAnswer(res);
    return { ...res, latencyMs: res.endedAt !== null ? res.doneAt - res.endedAt : null };
  }

  /**
   * POST /v1/transcriptions with the WAV, after a request frame when
   * `request` is given (an array puts several frames in front).
   */
  async batch(wav, { request, headers = {} } = {}) {
    const contentType = request === undefined ? 'audio/wav' : REQUEST_CONTENT_TYPE;
    const res = await this.host.post('/v1/transcriptions', batchBody(wav, request), { headers: { 'Content-Type': contentType, ...headers }, timeoutMs: 120000 });
    this.recordAnswer(res);
    return res;
  }

  /** A speech stream sent faster than real time, for checks that only need a stream to succeed. */
  async shortStream({ request, headers = {} } = {}) {
    return this.streamAudio(this.speech.samples, this.speech.sampleRate, { request, headers, intervalMs: 0 });
  }

  /** True when the content of a transcript may be checked: real speech and no --no-transcript-check. */
  get contentChecks() {
    return this.speech.real && this.transcriptCheck;
  }
}

/**
 * Finds one request's activity in an event feed: the stream (for stream
 * uploads), its job and the job's terminal event.
 */
export async function traceJob(sub, { from = 0, client = null, source, timeoutMs = 60000, needTerminal = true }) {
  const mine = (e) => client === null || e.data?.client === client;
  const trace = {};
  if (source === 'stream') {
    trace.streamStarted = await sub.waitFor((e) => e.type === 'stream_started' && mine(e), 10000, from, 'stream_started');
  }
  trace.jobQueued = await sub.waitFor(
    (e) => e.type === 'job_queued' && mine(e) && e.data.source === source,
    10000,
    trace.streamStarted ? trace.streamStarted.index : from,
    `job_queued (source ${source})`,
  );
  const jobId = trace.jobQueued.data.jobId;
  if (needTerminal) {
    trace.terminal = await sub.waitFor((e) => (e.type === 'job_completed' || e.type === 'job_failed') && e.data.jobId === jobId, timeoutMs, from, `terminal event for job ${jobId}`);
  }
  trace.jobStarted = sub.find((e) => e.type === 'job_started' && e.data.jobId === jobId, from);
  if (trace.streamStarted) {
    const streamId = trace.streamStarted.data.streamId;
    trace.streamFinished = await sub.waitFor((e) => e.type === 'stream_finished' && e.data.streamId === streamId, 10000, from, `stream_finished for stream ${streamId}`);
  }
  return trace;
}

/** Every job_queued in `events` must have exactly one terminal event, and no terminal event may repeat. */
export function terminalProblems(events, { knownJobs = new Set() } = {}) {
  const problems = [];
  const queued = new Set();
  const terminals = new Map();
  for (const e of events) {
    if (!e.data) continue;
    if (e.type === 'job_queued') queued.add(e.data.jobId);
    if (e.type === 'job_completed' || e.type === 'job_failed') {
      const id = e.data.jobId;
      terminals.set(id, (terminals.get(id) ?? 0) + 1);
      if (!queued.has(id) && !knownJobs.has(id)) problems.push(`${e.type} for job ${id} that was never queued`);
    }
  }
  for (const id of queued) {
    const n = terminals.get(id) ?? 0;
    if (n !== 1) problems.push(`job ${id} has ${n} terminal events (expected exactly 1)`);
  }
  for (const [id, n] of terminals) {
    if (n > 1 && !queued.has(id)) problems.push(`job ${id} has ${n} terminal events`);
  }
  return problems;
}

export function assertOrder(events, labels) {
  for (let i = 1; i < labels.length; i += 1) {
    const [a, an] = labels[i - 1];
    const [b, bn] = labels[i];
    if (!a || !b) fail(`missing ${!a ? an : bn}`);
    if (!(a.index < b.index)) fail(`${an} (#${a.index}) should come before ${bn} (#${b.index})`);
  }
}
