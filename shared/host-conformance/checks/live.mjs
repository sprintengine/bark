// Live text (PROTOCOL.md "GET /v1/transcriptions/live"): the text of a stream
// as it is heard, on a second connection, with `partial`, `cleaned`, `final`
// and `error` events. Checks that transcribe need the served model; the error, limit and
// id checks run without one.

import { canonical, check, describe, eq, excerpt, expectError, fail, poll, skip } from '../lib/assert.mjs';
import { concat, framesFor, tone } from '../lib/audio.mjs';
import { sleep } from '../lib/http.mjs';
import { validatePartial } from '../lib/schema.mjs';
import { encodeRequestFrame, newLiveId, streamChunks } from '../lib/request.mjs';
import { checkTranscription } from './batch.mjs';
import { noResponse } from './stream.mjs';

const GETS_PER_ID = 4;
const WAIT_SECONDS = 30;
const NOT_FOUND = { status: 404, error: 'No stream with this id' };
/** Speech shorter than this may finish before the host sends any partial. */
const MIN_LIVE_SECONDS = 2;

/** Opens live text for `liveId` and requires a 200 event stream. */
async function openLive(ctx, liveId, label = 'GET /v1/transcriptions/live') {
  const sub = await ctx.host.subscribeLive(liveId);
  if (sub.status !== 200) {
    await sub.bodyDone;
    fail(`${label}: expected 200, got ${sub.status} ${excerpt(sub.body)}`);
  }
  return sub;
}

/** The headers that live text shares with /v1/events. */
function checkSseHeaders(sub, label) {
  const h = sub.headers;
  check(/^text\/event-stream\b/i.test(h['content-type'] || ''), `${label}: content-type is ${JSON.stringify(h['content-type'])}`);
  check((h['cache-control'] || '').toLowerCase() === 'no-cache', `${label}: cache-control is ${JSON.stringify(h['cache-control'])}`);
  check((h['x-accel-buffering'] || '').toLowerCase() === 'no', `${label}: x-accel-buffering is ${JSON.stringify(h['x-accel-buffering'])}`);
}

/**
 * The live events in order: every frame well formed, every `partial` exactly
 * `{revision, committed, tentative}` with revisions counting up, one
 * `final` or `error` at the end and nothing after it. Returns the last event.
 */
function checkLiveEvents(sub, label, { firstRevision = null } = {}) {
  const invalid = sub.frames.filter((f) => f.kind === 'invalid');
  check(invalid.length === 0, () => `${label}: malformed frame ${JSON.stringify(invalid[0].raw.slice(0, 120))}`);
  const known = sub.events.filter((e) => ['partial', 'final', 'error'].includes(e.type));
  const partials = known.filter((e) => e.type === 'partial');
  let last = 0;
  for (const p of partials) {
    const problems = validatePartial(p.data, `${label} partial`);
    check(problems.length === 0, () => problems.join('; '));
    check(p.data.revision > last, `${label}: partial revision ${p.data.revision} follows ${last}; revisions must count up`);
    last = p.data.revision;
  }
  if (firstRevision !== null && partials.length) eq(partials[0].data.revision, firstRevision, `${label}: the first partial's revision`);
  const ends = known.filter((e) => e.type !== 'partial');
  check(ends.length === 1, `${label}: expected exactly one final or error event, got ${ends.map((e) => e.type).join(', ') || 'none'}`);
  const end = ends[0];
  check(end === known.at(-1), `${label}: an event follows the ${end.type}`);
  return end;
}

/** Waits for the final or error event and for the host to end the answer. */
async function awaitEnd(sub, label, timeoutMs = 30000) {
  const end = await sub.waitFor((e) => e.type === 'final' || e.type === 'error', timeoutMs, 0, `${label}: final or error`);
  check(await sub.waitForEnd(5000), `${label}: the host did not end the answer within 5 s of the ${end.type} event`);
  return end;
}

/** A stream that fails with 413 (its sample rate changes), carrying `liveId`. */
function failingChunks(liveId) {
  return [encodeRequestFrame({ liveId }), ...framesFor(tone(0.3), 16000), ...framesFor(tone(0.3, 48000), 48000)];
}

async function sendStream(ctx, chunks, intervalMs = 10) {
  await ctx.waitForQuiet();
  const upload = ctx.host.openStream();
  await upload.writeAll(chunks, intervalMs);
  return upload.end();
}

const modelInstalled = async (ctx) => (await ctx.stats()).workers.every((w) => w.modelAvailable);

export default [
  {
    name: 'live.final',
    description: 'a GET opened before the stream gets partials ({revision, committed, tentative}, revisions counting up, one before the upload ends when the speech is real), then a final equal to the POST answer, then the end; none of it reaches /v1/events',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      // Real speech is sent twice in real time, so a host has time to send a partial before the upload ends.
      const samples = speech.real ? concat(speech.samples, speech.samples) : speech.samples;
      const seconds = samples.length / speech.sampleRate;
      const liveId = newLiveId();
      const request = { language: 'en', liveId };
      const events = await ctx.subscribe();
      const live = await openLive(ctx, liveId, 'GET /v1/transcriptions/live before the stream');
      try {
        checkSseHeaders(live, 'GET /v1/transcriptions/live');
        const res = await ctx.streamAudio(samples, speech.sampleRate, { request, frameMs: 100, intervalMs: 100 });
        noResponse(res, 'stream with a liveId');
        const body = await checkTranscription(ctx, res, { seconds, label: 'POST /v1/transcriptions/stream with a liveId', speech, request });
        const end = await awaitEnd(live, 'live text');
        ctx.recordLive(live);
        const last = checkLiveEvents(live, 'live text', { firstRevision: 1 });
        eq(last.type, 'final', 'the last live event');
        check(canonical(end.data) === canonical(body), () => `the live final differs from the POST answer: ${excerpt(end.dataText, 300)} vs ${excerpt(res.text, 300)}`);
        const partials = live.events.filter((e) => e.type === 'partial');
        const early = partials.filter((e) => e.at < res.endedAt);
        if (speech.real && ctx.transcriptCheck && seconds >= MIN_LIVE_SECONDS) {
          check(early.length > 0, `no partial arrived during the ${seconds.toFixed(1)} s upload (${partials.length} partial(s) in all)`);
        }
        ctx.note(`${partials.length} partial(s), ${early.length} before the upload ended`);

        // None of the live text reaches /v1/events.
        await sleep(300);
        const texts = new Set();
        for (const p of partials) for (const t of [p.data.committed, p.data.tentative, p.data.committed + p.data.tentative]) if (t.trim().length >= 8) texts.add(t.trim());
        for (const key of ['text', 'rawText', 'cleanedText']) if (body[key].trim().length >= 8) texts.add(body[key].trim());
        for (const t of texts) check(!events.frames.some((f) => f.raw.includes(t)), `live text ${JSON.stringify(t)} appears in /v1/events`);
        check(!events.events.some((e) => e.type === 'partial' || e.type === 'final'), 'a partial or final event appears in /v1/events');
      } finally {
        live.close();
        events.close();
      }
    },
  },
  {
    name: 'live.cleaned',
    description: 'a stream that asks for polish gets exactly one cleaned event {text}, after the last partial and before the final, and its text is the answer\'s text when polishedText is null',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      const liveId = newLiveId();
      const request = { language: 'en', liveId, polish: true };
      const live = await openLive(ctx, liveId);
      try {
        const res = await ctx.streamAudio(speech.samples, speech.sampleRate, { request, frameMs: 100, intervalMs: 25 });
        noResponse(res, 'stream with a liveId that asks for polish');
        const body = await checkTranscription(ctx, res, { seconds: speech.samples.length / speech.sampleRate, label: 'POST /v1/transcriptions/stream with polish', speech, request });
        await awaitEnd(live, 'live text');
        ctx.recordLive(live);
        const kinds = live.events.map((e) => e.type).filter((type) => ['partial', 'cleaned', 'final'].includes(type));
        const cleaned = live.events.filter((e) => e.type === 'cleaned');
        eq(cleaned.length, 1, 'cleaned events');
        const at = kinds.indexOf('cleaned');
        check(at === kinds.length - 2 && kinds.at(-1) === 'final', `the cleaned event should come after every partial and just before the final; the events were ${kinds.join(', ')}`);
        const data = cleaned[0].data;
        check(data && typeof data === 'object' && !Array.isArray(data) && Object.keys(data).join() === 'text' && typeof data.text === 'string', () => `the cleaned event should be exactly {text}, got ${excerpt(cleaned[0].dataText, 200)}`);
        if (body.polishedText === null) {
          eq(data.text, body.text, 'the cleaned text when polishedText is null');
        }
        ctx.note(body.polishedText === null ? `polishedText null${body.polishFailed ? ', polishFailed' : ''}` : 'polished, so the cleaned text may differ');
      } finally {
        live.close();
      }
    },
  },
  {
    name: 'live.error',
    description: 'a GET opened before a stream that fails gets an error event {status, error} with the status and message of the stream\'s answer, then the end',
    async run(ctx) {
      const liveId = newLiveId();
      const live = await openLive(ctx, liveId);
      try {
        const res = await sendStream(ctx, failingChunks(liveId));
        noResponse(res, 'failing stream');
        const message = expectError(res, 413, 'a stream with a liveId whose sample rate changes');
        const end = await awaitEnd(live, 'live text of a failing stream');
        const last = checkLiveEvents(live, 'live text of a failing stream');
        eq(last.type, 'error', 'the last live event');
        eq(end.data, { status: 413, error: message }, 'the error event');
      } finally {
        live.close();
      }
    },
  },
  {
    name: 'live.after-end',
    description: `a GET within ${WAIT_SECONDS} s after the stream ended gets its error, or its final, at once and then the end`,
    async run(ctx) {
      const failedId = newLiveId();
      const failed = await sendStream(ctx, failingChunks(failedId));
      noResponse(failed, 'failing stream');
      const message = expectError(failed, 413, 'a stream with a liveId whose sample rate changes');
      await sleep(1000);
      const late = await openLive(ctx, failedId, 'GET /v1/transcriptions/live after a failed stream');
      try {
        const end = await awaitEnd(late, 'live text after a failed stream', 3000);
        eq(end.type, 'error', 'the event after a failed stream');
        eq(end.data, { status: 413, error: message }, 'the error event after the stream ended');
      } finally {
        late.close();
      }
      if (!(await modelInstalled(ctx))) {
        ctx.note('the served model is not installed: checked a failed stream only');
        return;
      }
      await ctx.waitForIdle(180000);
      const liveId = newLiveId();
      const request = { language: 'en', liveId };
      const res = await ctx.shortStream({ request });
      noResponse(res, 'stream with a liveId');
      const body = await checkTranscription(ctx, res, { seconds: ctx.speech.samples.length / ctx.speech.sampleRate, label: 'POST /v1/transcriptions/stream with a liveId', speech: ctx.speech, request });
      await sleep(1000);
      const after = await openLive(ctx, liveId, 'GET /v1/transcriptions/live after the stream');
      try {
        const end = await awaitEnd(after, 'live text after the stream', 3000);
        ctx.recordLive(after);
        eq(end.type, 'final', 'the event after the stream ended');
        check(canonical(end.data) === canonical(body), 'the late final differs from the POST answer');
      } finally {
        after.close();
      }
    },
  },
  {
    name: 'live.duplicate-id',
    description: 'a stream whose liveId another open stream is using answers 409, and the first stream carries on',
    async run(ctx) {
      await ctx.waitForQuiet();
      const before = await ctx.stats();
      if (before.maxActiveStreams < 2) await ctx.setConfig({ maxActiveStreams: 2 });
      const liveId = newLiveId();
      const held = ctx.host.openStream({ request: { liveId } });
      let done;
      try {
        held.write(framesFor(tone(0.1), 16000)[0]);
        await poll(async () => (await ctx.stats()).activeStreams === 1, 10000, 'the first stream to show in activeStreams');
        const second = ctx.host.openStream({ request: { liveId } });
        await second.writeAll(framesFor(tone(0.3), 16000), 10);
        const res = await second.end();
        noResponse(res, 'second stream with the same liveId');
        expectError(res, 409, 'a second stream with a liveId that an open stream uses');
      } finally {
        done = await ctx.cleanup('end the first stream', async () => {
          await held.writeAll(framesFor(ctx.speech.samples, ctx.speech.sampleRate), 0);
          return held.end();
        });
        if (before.maxActiveStreams < 2) await ctx.cleanup('restore maxActiveStreams', () => ctx.setConfig({ maxActiveStreams: ctx.originalConfig.maxActiveStreams }));
      }
      ctx.assertCleanedUp();
      ctx.recordAnswer(done);
      check(done.status !== null, `the first stream got no answer after it ended (${done.error?.message})`);
      if (await modelInstalled(ctx)) check(done.status === 200, `the first stream should still succeed: ${describe(done)}`);
    },
  },
  {
    name: 'live.get-limit',
    description: `${GETS_PER_ID} GETs for one id are accepted and a fifth answers 503`,
    async run(ctx) {
      const liveId = newLiveId();
      const subs = [];
      try {
        for (let i = 0; i < GETS_PER_ID; i += 1) subs.push(await openLive(ctx, liveId, `GET ${i + 1} for one id`));
        const fifth = await ctx.host.subscribeLive(liveId);
        if (fifth.status === 200) {
          subs.push(fifth);
          fail(`GET ${GETS_PER_ID + 1} for one id: expected 503, got 200`);
        }
        await fifth.bodyDone;
        expectError({ status: fifth.status, text: fifth.body, json: fifth.json }, 503, `GET ${GETS_PER_ID + 1} for one id`);
      } finally {
        for (const sub of subs) sub.close();
      }
    },
  },
  {
    name: 'live.malformed-id',
    description: 'a liveId outside 16 to 64 characters of A–Z, a–z, 0–9, - and _ answers 400 on the GET and in a stream\'s request frame; the shortest and longest valid ids are accepted',
    async run(ctx) {
      const bad = [
        ['15 characters', 'a'.repeat(15)],
        ['65 characters', 'a'.repeat(65)],
        ['a space', 'abcdefgh ijklmnop'],
        ['a dot', 'abcdefgh.ijklmnop'],
        ['a non-ASCII letter', 'abcdefghéijklmnop'],
        ['nothing', ''],
      ];
      for (const [label, id] of bad) {
        const sub = await ctx.host.subscribeLive(id);
        if (sub.status === 200) {
          sub.close();
          fail(`GET /v1/transcriptions/live with an id of ${label}: expected 400, got 200`);
        }
        await sub.bodyDone;
        expectError({ status: sub.status, text: sub.body, json: sub.json }, 400, `GET /v1/transcriptions/live with an id of ${label}`);
      }
      const missing = await ctx.host.subscribe({ path: '/v1/transcriptions/live' });
      if (missing.status === 200) {
        missing.close();
        fail('GET /v1/transcriptions/live without an id: expected 400, got 200');
      }
      await missing.bodyDone;
      expectError({ status: missing.status, text: missing.body, json: missing.json }, 400, 'GET /v1/transcriptions/live without an id');
      for (const [label, id] of bad.slice(0, 3)) {
        const res = await sendStream(ctx, streamChunks(tone(0.3), 16000, { request: { liveId: id } }));
        noResponse(res, label);
        expectError(res, 400, `a stream whose request frame has a liveId of ${label}`);
      }
      for (const id of ['A-_z09'.padEnd(16, 'q'), 'Z_-a90'.padEnd(64, 'q')]) {
        const sub = await openLive(ctx, id, `GET /v1/transcriptions/live with a valid id of ${id.length} characters`);
        sub.close();
      }
    },
  },
  {
    name: 'live.unknown-id',
    description: `a GET whose stream never starts gets error ${JSON.stringify(NOT_FOUND)} after about ${WAIT_SECONDS} s, then the end (--slow)`,
    async run(ctx) {
      if (!ctx.slow) skip(`waits about ${WAIT_SECONDS} s; run with --slow`);
      const started = performance.now();
      const live = await openLive(ctx, newLiveId());
      try {
        const end = await awaitEnd(live, 'live text for an id with no stream', (WAIT_SECONDS + 10) * 1000);
        const waited = (end.at - started) / 1000;
        eq(end.type, 'error', 'the event for an id with no stream');
        eq(end.data, NOT_FOUND, 'the error event');
        check(waited >= WAIT_SECONDS - 5, `the error came after ${waited.toFixed(1)} s, expected about ${WAIT_SECONDS} s`);
        ctx.note(`error after ${waited.toFixed(1)} s`);
      } finally {
        live.close();
      }
    },
  },
];
