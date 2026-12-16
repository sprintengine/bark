// Shape validators for /v1/stats, /v1/events payloads and the transcription
// answer, written from PROTOCOL.md. Each returns a list of problems (empty
// when valid).

export const WORKER_STATES = ['idle', 'loading', 'transcribing', 'model-unavailable'];
export const SOURCES = ['stream', 'batch'];
export const DOWNLOAD_STAGES = ['starting', 'downloading', 'validating', 'ready', 'error'];
export const BACKENDS = ['parakeet', 'whisper'];

const t = {
  string: (v) => (typeof v === 'string' ? null : 'a string'),
  nestring: (v) => (typeof v === 'string' && v.length > 0 ? null : 'a non-empty string'),
  stringOrNull: (v) => (v === null || typeof v === 'string' ? null : 'a string or null'),
  bool: (v) => (typeof v === 'boolean' ? null : 'a boolean'),
  uint: (v) => (Number.isInteger(v) && v >= 0 ? null : 'a non-negative integer'),
  uintOrNull: (v) => (v === null || (Number.isInteger(v) && v >= 0) ? null : 'a non-negative integer or null'),
  number: (v) => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? null : 'a non-negative number'),
  epochMs: (v) => (Number.isInteger(v) && v > 1.5e12 && v < Date.now() + 86400000 ? null : 'epoch milliseconds (integer)'),
  range: (lo, hi) => (v) => (Number.isInteger(v) && v >= lo && v <= hi ? null : `an integer in ${lo}..${hi}`),
  oneOf: (values) => (v) => (values.includes(v) ? null : `one of ${values.join('/')}`),
  array: (item) => (v, path, problems) => {
    if (!Array.isArray(v)) return 'an array';
    v.forEach((entry, i) => item(entry, `${path}[${i}]`, problems));
    return null;
  },
  object: (spec, opts) => (v, path, problems) => {
    if (!v || typeof v !== 'object' || Array.isArray(v)) return 'an object';
    shape(v, spec, path, problems, opts);
    return null;
  },
  nullOr: (inner) => (v, path, problems) => (v === null ? null : inner(v, path, problems)),
};

/** Checks `obj` against `spec` ({field: validator}); `exact` also flags extra fields. */
export function shape(obj, spec, path, problems, { exact = false } = {}) {
  for (const [key, validate] of Object.entries(spec)) {
    if (!(key in obj)) {
      problems.push(`${path}.${key} is missing`);
      continue;
    }
    const want = validate(obj[key], `${path}.${key}`, problems);
    if (want) problems.push(`${path}.${key} should be ${want}, got ${JSON.stringify(obj[key])}`);
  }
  if (exact) {
    for (const key of Object.keys(obj)) {
      if (!(key in spec)) problems.push(`${path} has unexpected field ${key}`);
    }
  }
  return problems;
}

const itemOf = (spec) => (v, path, problems) => {
  const want = t.object(spec)(v, path, problems);
  if (want) problems.push(`${path} should be ${want}`);
};

const MODEL = { id: t.nestring, name: t.nestring, publisher: t.string, sizeBytes: t.uint, installed: t.bool, assignedWorkers: t.array((v, p, pr) => { const w = t.uint(v); if (w) pr.push(`${p} should be ${w}`); }) };
const DOWNLOAD = { model: t.nestring, stage: t.oneOf(DOWNLOAD_STAGES), percentage: t.range(0, 100), error: t.stringOrNull };
const JOB = { id: t.uint, model: t.nestring, source: t.oneOf(SOURCES), client: t.stringOrNull, audioSeconds: t.number, elapsedMs: t.uint };
const WORKER = {
  index: t.uint,
  state: t.oneOf(WORKER_STATES),
  assignedModel: t.nestring,
  modelAvailable: t.bool,
  loadedModel: t.stringOrNull,
  completedJobs: t.uint,
  lastError: t.stringOrNull,
  job: t.nullOr(t.object(JOB)),
};
const QUEUED = { id: t.uint, model: t.nestring, source: t.oneOf(SOURCES), client: t.stringOrNull, audioSeconds: t.number, waitingMs: t.uint };
const STREAM = { id: t.uint, client: t.stringOrNull, elapsedMs: t.uint };
const CLIENT = { address: t.nestring, requests: t.uint, completed: t.uint, rejected: t.uint, failed: t.uint, totalAudioSeconds: t.number, lastSeenMs: t.epochMs, lastModel: t.stringOrNull };
const RECENT = { id: t.uint, completedAtMs: t.epochMs, durationSeconds: t.number, backend: t.nestring, model: t.nestring, source: t.oneOf(SOURCES), client: t.stringOrNull, queueWaitMs: t.uint, processingMs: t.uint };

export const STATS_SPEC = {
  serverVersion: t.nestring,
  bindAddr: t.string,
  uptimeSeconds: t.uint,
  activeSessions: t.uint,
  activeStreams: t.uint,
  queuedJobs: t.uint,
  runningJobs: t.uint,
  workerCount: t.range(1, 1024),
  queueCapacity: t.range(1, 1 << 20),
  maxActiveStreams: t.range(1, 32),
  maxRecordingSeconds: t.range(10, 600),
  useGpu: t.bool,
  pairingEnabled: t.bool,
  voiceActivityDetection: t.bool,
  polishModel: t.stringOrNull,
  cleanupTagger: t.stringOrNull,
  model: t.nestring,
  models: t.array(itemOf(MODEL)),
  modelDownload: t.nullOr(t.object(DOWNLOAD)),
  rejectedJobs: t.uint,
  failedJobs: t.uint,
  totalTranscriptions: t.uint,
  totalAudioSeconds: t.number,
  averageQueueMs: t.uint,
  averageProcessingMs: t.uint,
  workers: t.array(itemOf(WORKER)),
  queue: t.array(itemOf(QUEUED)),
  streams: t.array(itemOf(STREAM)),
  clients: t.array(itemOf(CLIENT)),
  recent: t.array(itemOf(RECENT)),
};

/** Field types plus the cross-field rules PROTOCOL.md implies. */
export function validateStats(stats, path = 'stats') {
  const problems = [];
  if (!stats || typeof stats !== 'object' || Array.isArray(stats)) return [`${path} is not a JSON object`];
  shape(stats, STATS_SPEC, path, problems);
  if (problems.length) return problems;

  const ids = stats.models.map((m) => m.id);
  if (new Set(ids).size !== ids.length) problems.push(`${path}.models has duplicate ids`);
  if (stats.workers.length !== stats.workerCount) problems.push(`${path}.workers has ${stats.workers.length} entries but workerCount is ${stats.workerCount}`);
  stats.workers.forEach((w, i) => {
    if (w.index !== i) problems.push(`${path}.workers[${i}].index is ${w.index}`);
    if (!ids.includes(w.assignedModel)) problems.push(`${path}.workers[${i}].assignedModel ${w.assignedModel} is not in models[]`);
    const model = stats.models.find((m) => m.id === w.assignedModel);
    if (model && model.installed !== w.modelAvailable) problems.push(`${path}.workers[${i}].modelAvailable (${w.modelAvailable}) disagrees with models[${w.assignedModel}].installed (${model.installed})`);
  });
  const assigned = stats.workers.map((w) => w.assignedModel);
  const uniform = assigned.every((m) => m === assigned[0]);
  const expectedModel = uniform ? assigned[0] : 'mixed';
  if (stats.model !== expectedModel) problems.push(`${path}.model is ${JSON.stringify(stats.model)}, expected ${JSON.stringify(expectedModel)} from workers[].assignedModel`);
  for (const m of stats.models) {
    const expected = assigned.flatMap((id, i) => (id === m.id ? [i] : []));
    if (JSON.stringify([...m.assignedWorkers].sort((a, b) => a - b)) !== JSON.stringify(expected)) {
      problems.push(`${path}.models[${m.id}].assignedWorkers is ${JSON.stringify(m.assignedWorkers)}, expected ${JSON.stringify(expected)}`);
    }
  }
  if (stats.activeStreams !== stats.streams.length) problems.push(`${path}.activeStreams (${stats.activeStreams}) != streams.length (${stats.streams.length})`);
  if (stats.queuedJobs !== stats.queue.length) problems.push(`${path}.queuedJobs (${stats.queuedJobs}) != queue.length (${stats.queue.length})`);
  const running = stats.workers.filter((w) => w.job !== null).length;
  if (stats.runningJobs !== running) problems.push(`${path}.runningJobs (${stats.runningJobs}) != workers with a job (${running})`);
  return problems;
}

const EVENT_COMMON = { at: t.epochMs };
export const EVENT_SPECS = {
  stream_started: { ...EVENT_COMMON, streamId: t.uint, client: t.stringOrNull },
  stream_finished: { ...EVENT_COMMON, streamId: t.uint, client: t.stringOrNull, audioSeconds: t.number },
  job_queued: { ...EVENT_COMMON, jobId: t.uint, client: t.stringOrNull, source: t.oneOf(SOURCES), model: t.nestring, audioSeconds: t.number },
  job_started: { ...EVENT_COMMON, jobId: t.uint, worker: t.uint, model: t.nestring, client: t.stringOrNull, queueWaitMs: t.uint },
  job_completed: { ...EVENT_COMMON, jobId: t.uint, worker: t.uint, model: t.nestring, client: t.stringOrNull, audioSeconds: t.number, processingMs: t.uint },
  job_failed: { ...EVENT_COMMON, jobId: t.uint, worker: t.uintOrNull, client: t.stringOrNull, error: t.nestring },
  worker_state: { ...EVENT_COMMON, worker: t.uint, state: t.oneOf(WORKER_STATES), model: t.stringOrNull },
  model_download: { ...EVENT_COMMON, model: t.nestring, stage: t.oneOf(DOWNLOAD_STAGES), percentage: t.range(0, 100) },
  pairing: { ...EVENT_COMMON, client: t.stringOrNull, clientName: t.stringOrNull, ok: t.bool },
};

/** Exactly the fields PROTOCOL.md lists for the event type (unknown types pass). */
export function validateEvent(type, data) {
  const problems = [];
  const path = `${type}`;
  if (type === 'snapshot') return validateStats(data, 'snapshot');
  const spec = EVENT_SPECS[type];
  if (!spec) return problems;
  if (!data || typeof data !== 'object' || Array.isArray(data)) return [`${path} data is not a JSON object`];
  if (type === 'model_download') {
    shape(data, data.stage === 'error' ? { ...spec, error: t.nestring } : spec, path, problems, { exact: true });
    return problems;
  }
  shape(data, spec, path, problems, { exact: true });
  return problems;
}

export const TERMINAL = new Set(['job_completed', 'job_failed']);

export const EDIT_KINDS = ['filler', 'repetition', 'restart', 'selfCorrection', 'spokenCommand', 'punctuation', 'formatting', 'vocabulary'];
export const SUPER_MODE_OUTCOMES = ['used', 'shed', 'unavailable', 'off'];
export const ANSWER_KEYS = ['text', 'rawText', 'cleanedText', 'polishedText', 'html', 'edits', 'steps', 'polishFailed', 'timings', 'durationSeconds', 'backend', 'model', 'serverVersion'];
const TIMINGS = { queueMs: t.uint, transcribeMs: t.uint, cleanupMs: t.uint, polishMs: t.uint, totalMs: t.uint };
const EDIT = { kind: t.oneOf(EDIT_KINDS), removed: t.string, inserted: t.string };

/** `text` with the edges that the cursor fit may change taken off: the first letter's case and one final period. */
export function withoutEdges(text) {
  let out = String(text).trim();
  if (out.endsWith('.') && !out.endsWith('..')) out = out.slice(0, -1);
  return out.charAt(0).toLowerCase() + out.slice(1);
}

/**
 * The transcription answer of PROTOCOL.md "The answer", for a request with
 * `request` options (an object, or undefined for a body without a request
 * frame). Checks every field and type, the `superMode` fields only when the
 * request asked for super mode, the order of `steps`, and how `text` follows
 * from `polishedText`, `cleanedText` and the edges.
 */
export function validateAnswer(body, request = {}, path = 'answer') {
  if (!body || typeof body !== 'object' || Array.isArray(body)) return [`${path} is not a JSON object`];
  const problems = [];
  const askedSuper = request?.superMode === true;
  const spec = {
    text: t.string,
    rawText: t.string,
    cleanedText: t.string,
    polishedText: t.stringOrNull,
    html: t.stringOrNull,
    edits: t.array(itemOf(EDIT)),
    steps: t.array((v, p, pr) => { if (typeof v !== 'string') pr.push(`${p} should be a string`); }),
    polishFailed: t.bool,
    timings: t.object(TIMINGS, { exact: true }),
    durationSeconds: t.number,
    backend: t.oneOf(BACKENDS),
    model: t.nestring,
    serverVersion: t.nestring,
  };
  if (askedSuper) spec.superMode = t.oneOf(SUPER_MODE_OUTCOMES);
  if (askedSuper && body.superMode === 'used') spec.secondaryModel = t.nestring;
  shape(body, spec, path, problems, { exact: true });
  for (const edit of Array.isArray(body.edits) ? body.edits : []) {
    if (edit && typeof edit === 'object') {
      for (const key of Object.keys(edit)) if (!(key in EDIT)) problems.push(`${path}.edits[] has unexpected field ${key}`);
    }
  }
  if (problems.length) return problems;

  const edges = typeof request?.textBefore === 'string' || typeof request?.textAfter === 'string';
  const heardNothing = body.rawText.trim() === '';
  if (heardNothing) {
    if (JSON.stringify(body.steps) !== '["transcribe"]') problems.push(`${path}.steps is ${JSON.stringify(body.steps)}, expected ["transcribe"] when the speech model heard nothing`);
    for (const key of ['text', 'cleanedText']) if (body[key] !== '') problems.push(`${path}.${key} is ${JSON.stringify(body[key])}, expected "" when the speech model heard nothing`);
    if (body.polishedText !== null && body.polishedText !== '') problems.push(`${path}.polishedText is ${JSON.stringify(body.polishedText)} when the speech model heard nothing`);
    return problems;
  }
  const expectedSteps = ['transcribe', 'cleanup', ...(body.polishedText !== null ? ['polish'] : []), ...(edges ? ['edges'] : [])];
  if (JSON.stringify(body.steps) !== JSON.stringify(expectedSteps)) {
    problems.push(`${path}.steps is ${JSON.stringify(body.steps)}, expected ${JSON.stringify(expectedSteps)} (polishedText ${body.polishedText === null ? 'null' : 'set'}, ${edges ? 'with' : 'without'} textBefore or textAfter)`);
  }
  const base = body.polishedText ?? body.cleanedText;
  if (!edges && body.text !== base) {
    problems.push(`${path}.text ${JSON.stringify(body.text)} should equal ${body.polishedText !== null ? 'polishedText' : 'cleanedText'} ${JSON.stringify(base)} when the request has no textBefore or textAfter`);
  }
  if (edges && withoutEdges(body.text) !== withoutEdges(base)) {
    problems.push(`${path}.text ${JSON.stringify(body.text)} should differ from ${body.polishedText !== null ? 'polishedText' : 'cleanedText'} ${JSON.stringify(base)} only in its first capital and its final period`);
  }
  if (request?.richText !== true && body.html !== null) problems.push(`${path}.html should be null when the request does not ask for richText, got ${JSON.stringify(body.html)}`);
  if (request?.polish !== true && body.polishedText !== null) problems.push(`${path}.polishedText should be null when the request does not ask for polish`);
  if (request?.style === 'verbatim' && body.polishedText !== null) problems.push(`${path}.polishedText should be null for the verbatim style`);
  if (request?.polish !== true && body.polishFailed) problems.push(`${path}.polishFailed should be false when the request does not ask for polish`);
  if (request?.style === 'verbatim' && body.polishFailed) problems.push(`${path}.polishFailed should be false for the verbatim style`);
  if (body.timings.polishMs > 0 && body.polishedText === null && request?.polish !== true) problems.push(`${path}.timings.polishMs is ${body.timings.polishMs} without a polish request`);
  return problems;
}

/** A live-text `partial` event: exactly `{revision, committed, tentative}`. */
export function validatePartial(data, path = 'partial') {
  if (!data || typeof data !== 'object' || Array.isArray(data)) return [`${path} data is not a JSON object`];
  return shape(data, { revision: t.range(1, 2 ** 31), committed: t.string, tentative: t.string }, path, [], { exact: true });
}
