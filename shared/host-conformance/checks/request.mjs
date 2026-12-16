// The transcription request of protocol 2 (PROTOCOL.md "The request frame"
// and "Options"): what each option does to the answer, how a host validates
// the options, and how request frames later in a stream replace earlier ones.
//
// Every check that transcribes needs the served model. The content checks
// (does a correction show in `text`?) also need real speech and run only
// without --no-transcript-check; the shape of every answer is checked either
// way.

import { randomBytes } from 'node:crypto';
import { canonical, check, eq, excerpt, expectError } from '../lib/assert.mjs';
import { framesFor, tone, wav16, words } from '../lib/audio.mjs';
import { EDIT_KINDS } from '../lib/schema.mjs';
import { MAX_REQUEST_FRAMES, MAX_REQUEST_FRAME_BYTES, REQUEST_CONTENT_TYPE, encodeRequestFrame, newLiveId, streamChunks } from '../lib/request.mjs';
import { checkTranscription } from './batch.mjs';
import { noResponse, sendChunks } from './stream.mjs';

const MAX_CHARS = 8000;

/** A unique string to plant in a request, so a check can tell whether an error message quotes it. */
const marker = () => `private-${randomBytes(6).toString('hex')}`;

/** Transcribes the standard phrase with `request` on `route` ('batch' or 'stream') and checks the answer. */
async function transcribe(ctx, request, label, { route = 'batch' } = {}) {
  const speech = ctx.speech;
  const seconds = speech.samples.length / speech.sampleRate;
  let res;
  if (route === 'batch') {
    res = await ctx.batch(wav16(speech.samples, speech.sampleRate), { request });
  } else {
    res = await ctx.streamAudio(speech.samples, speech.sampleRate, { request, intervalMs: 0 });
    noResponse(res, label);
  }
  return checkTranscription(ctx, res, { seconds, label, speech, request });
}

/** True when `text` contains `phrase` as words, ignoring case and punctuation. */
const hasWords = (text, phrase) => ` ${words(text).join(' ')} `.includes(` ${words(phrase).join(' ')} `);

/**
 * True when the content of `body` may be checked: real speech, no
 * --no-transcript-check, and `rawText` holds every phrase that the check
 * builds on. Notes why not otherwise.
 */
function contentReady(ctx, body, phrases = []) {
  if (!ctx.speech.real) {
    ctx.note('no `say` or `afconvert`: checked the answer shape only');
    return false;
  }
  if (!ctx.transcriptCheck) {
    ctx.note('--no-transcript-check: checked the answer shape only');
    return false;
  }
  const missing = phrases.filter((p) => !hasWords(body.rawText, p));
  if (missing.length) {
    ctx.note(`rawText ${JSON.stringify(body.rawText)} lacks ${missing.map((p) => JSON.stringify(p)).join(' and ')}: checked the answer shape only`);
    return false;
  }
  return true;
}

/**
 * What `text` must be for a request with `textAfter` and no `textBefore`:
 * `cleanedText` (or `polishedText`), without a final period that `rawText`
 * did not have when `textAfter` carries on the sentence.
 */
function expectedWithTextAfter(body, textAfter) {
  const base = body.polishedText ?? body.cleanedText;
  const first = textAfter.trimStart().charAt(0);
  const continues = /\p{Ll}/u.test(first) || [',', ';', ':', ')'].includes(first);
  if (continues && base.endsWith('.') && !base.endsWith('..') && !body.rawText.trimEnd().endsWith('.')) return base.slice(0, -1);
  return base;
}

/** An error answer with `status` whose body quotes nothing of the request. */
function expectRejected(res, status, label, secret) {
  expectError(res, status, label);
  check(!res.text.includes(secret) && !res.text.includes('private words'), `${label}: the error quotes the request: ${excerpt(res.text)}`);
}

/** A tone WAV that the host never needs to transcribe: every request here is rejected first. */
const toneWav = () => wav16(tone(0.5), 16000);

/** Requests with a field of the wrong type or an unknown value; `s` is planted in each. */
function invalidRequests(s) {
  return [
    ['language is a number', { language: 5 }],
    ['language is 36 characters', { language: `en-${s}`.padEnd(36, 'x') }],
    ['vocabularyHints is a string', { vocabularyHints: s }],
    ['vocabularyHints holds a number', { vocabularyHints: [s, 1] }],
    ['vocabulary is a string', { vocabulary: s }],
    ['vocabulary holds null', { vocabulary: [s, null] }],
    ['vocabularyPacks is a string', { vocabularyPacks: s }],
    ['corrections is an object', { corrections: { from: s, to: 'x' } }],
    ['a correction\'s from is a number', { corrections: [{ from: 1, to: s }] }],
    ['a correction\'s caseSensitive is a string', { corrections: [{ from: s, to: 'x', caseSensitive: 'yes' }] }],
    ['a snippet\'s expansion is a number', { snippets: [{ trigger: s, expansion: 2 }] }],
    ['an unknown style', { style: `fancy-${s}` }],
    ['cleanup.fillers is a string', { cleanup: { fillers: s } }],
    ['app is a string', { app: s }],
    ['an unknown app.category', { app: { bundleId: 'com.example.app', category: `spaceship-${s}` } }],
    ['an unknown format', { format: `letter-${s}` }],
    ['multiline is a string', { multiline: s }],
    ['richText is a number', { richText: 1 }],
    ['polish is a string', { polish: 'true' }],
    ['an unknown tone', { tone: `loud-${s}` }],
    ['textBefore is a number', { textBefore: 42, textAfter: s }],
    ['textAfter is an array', { textAfter: [s] }],
    ['superMode is a string', { superMode: s }],
  ].map(([label, request]) => [label, 'textBefore' in request ? request : { ...request, textBefore: `private words ${s}` }]);
}

/** Requests over a limit of PROTOCOL.md "Options"; `s` is planted in each. */
function oversizedRequests(s) {
  const over = 'é'.repeat(MAX_CHARS + 1);
  const terms = (n) => Array.from({ length: n }, (_, i) => `${s}-${i}`);
  return [
    ['1,001 vocabularyHints', { vocabularyHints: terms(1001) }],
    ['a vocabularyHints term of 201 characters', { vocabularyHints: [`${s}`.padEnd(201, 'x')] }],
    ['1,001 vocabulary terms', { vocabulary: terms(1001) }],
    ['a vocabulary term of 201 characters', { vocabulary: [`${s}`.padEnd(201, 'x')] }],
    ['65 vocabularyPacks', { vocabularyPacks: terms(65) }],
    ['2,001 corrections', { corrections: terms(2001).map((t) => ({ from: t, to: 'x' })) }],
    ['501 snippets', { snippets: terms(501).map((t) => ({ trigger: t, expansion: 'x' })) }],
    ['a correction from of 8,001 characters', { corrections: [{ from: over, to: s }] }],
    ['a correction to of 8,001 characters', { corrections: [{ from: s, to: over }] }],
    ['a snippet trigger of 8,001 characters', { snippets: [{ trigger: over, expansion: s }] }],
    ['a snippet expansion of 8,001 characters', { snippets: [{ trigger: s, expansion: over }] }],
    ['textBefore of 8,001 characters', { textBefore: over, textAfter: s }],
    ['textAfter of 8,001 characters', { textAfter: over }],
  ].map(([label, request]) => [label, 'textBefore' in request ? request : { ...request, textBefore: `private words ${s}` }]);
}

/** A request frame whose JSON payload is exactly `bytes` long (padded with spaces, which JSON allows). */
function paddedFrame(bytes) {
  const json = JSON.stringify({ language: 'en' });
  return encodeRequestFrame(json + ' '.repeat(bytes - Buffer.byteLength(json)));
}

export default [
  {
    name: 'request.vocabulary',
    description: 'vocabularyHints, vocabulary and vocabularyPacks (with an id the host does not know) are accepted on both routes',
    async run(ctx) {
      await ctx.requireModel();
      const request = { language: 'en', vocabularyHints: ['Fairspoken', 'Parakeet', 'naïve café'], vocabulary: ['Kubernetes'], vocabularyPacks: ['medical', 'no-such-pack'] };
      await transcribe(ctx, request, 'POST /v1/transcriptions with vocabulary options');
      await transcribe(ctx, request, 'POST /v1/transcriptions/stream with vocabulary options', { route: 'stream' });
    },
  },
  {
    name: 'request.unknown-fields',
    description: 'unknown fields in the request frame are ignored: a "model" or "backend" there does not change the served model',
    async run(ctx) {
      await ctx.requireModel();
      const request = { model: 'no-such-model', backend: 'nonsense', aFieldFromTheFuture: { nested: [1, 2] } };
      await transcribe(ctx, request, 'POST /v1/transcriptions with unknown fields');
      await transcribe(ctx, request, 'POST /v1/transcriptions/stream with unknown fields', { route: 'stream' });
    },
  },
  {
    name: 'request.corrections-and-snippets',
    description: 'a correction and a snippet on words of the spoken phrase show in text and edits ("vocabulary") but not in rawText; disabled and other-model corrections do not apply',
    async run(ctx) {
      await ctx.requireModel();
      const request = {
        language: 'en',
        corrections: [
          { from: 'lazy dog', to: 'sleepy cat' },
          { from: 'jumps', to: 'leaps', enabled: false },
          { from: 'fox', to: 'wolf', models: ['no-such-model'] },
        ],
        snippets: [{ trigger: 'quick brown', expansion: 'slow green' }],
      };
      const body = await transcribe(ctx, request, 'POST /v1/transcriptions with corrections and snippets');
      if (!contentReady(ctx, body, ['lazy dog', 'quick brown', 'fox', 'jumps'])) return;
      check(hasWords(body.text, 'sleepy cat') && !hasWords(body.text, 'lazy dog'), `the correction "lazy dog" to "sleepy cat" is not in text ${JSON.stringify(body.text)}`);
      check(hasWords(body.text, 'slow green') && !hasWords(body.text, 'quick brown'), `the snippet "quick brown" to "slow green" is not in text ${JSON.stringify(body.text)}`);
      check(!hasWords(body.rawText, 'sleepy cat') && !hasWords(body.rawText, 'slow green'), `rawText ${JSON.stringify(body.rawText)} should be what the speech model heard, without corrections or snippets`);
      check(hasWords(body.text, 'jumps') && !hasWords(body.text, 'leaps'), `a correction with "enabled": false was applied: ${JSON.stringify(body.text)}`);
      check(hasWords(body.text, 'fox') && !hasWords(body.text, 'wolf'), `a correction for another speech model was applied: ${JSON.stringify(body.text)}`);
      check(body.edits.some((e) => e.kind === 'vocabulary'), `edits ${JSON.stringify(body.edits)} should include a "vocabulary" edit for the correction and the snippet`);
    },
  },
  {
    name: 'request.style',
    description: 'style "verbatim" keeps the heard words with no cleanup edits and is never polished; style "clean" gives a sentence with a capital and an end mark',
    async run(ctx) {
      await ctx.requireModel();
      const verbatim = await transcribe(ctx, { style: 'verbatim', polish: true }, 'POST /v1/transcriptions with style "verbatim" and polish');
      const clean = await transcribe(ctx, { style: 'clean' }, 'POST /v1/transcriptions with style "clean"');
      if (!contentReady(ctx, verbatim) || !contentReady(ctx, clean)) return;
      eq(words(verbatim.text), words(verbatim.rawText), 'the words of the verbatim text vs rawText');
      eq(verbatim.edits, [], 'edits for style "verbatim" with no vocabulary or corrections');
      check(/^\p{Lu}/u.test(clean.text) && /[.!?]$/.test(clean.text.trim()), `style "clean" should give a sentence with a capital and an end mark, got ${JSON.stringify(clean.text)}`);
      ctx.note(`verbatim ${JSON.stringify(verbatim.text)}, clean ${JSON.stringify(clean.text)}`);
    },
  },
  {
    name: 'request.edges',
    description: 'steps include "edges" only with textBefore or textAfter; textAfter that carries on the sentence drops a final period that rawText lacks; a finished textBefore keeps the capital',
    async run(ctx) {
      await ctx.requireModel();
      const plain = await transcribe(ctx, { language: 'en' }, 'POST /v1/transcriptions without textBefore or textAfter');
      const textAfter = ', and then';
      const after = await transcribe(ctx, { language: 'en', textAfter }, `POST /v1/transcriptions with textAfter ${JSON.stringify(textAfter)}`);
      const before = await transcribe(ctx, { language: 'en', textBefore: 'That was the plan. ' }, 'POST /v1/transcriptions with a finished textBefore');
      await transcribe(ctx, { language: 'en', textBefore: 'so I told her that', textAfter: 'Thanks' }, 'POST /v1/transcriptions with textBefore and textAfter', { route: 'stream' });
      if (plain.rawText.trim() === '') {
        ctx.note('the speech model heard nothing, so steps were ["transcribe"] throughout');
        return;
      }
      eq(after.text, expectedWithTextAfter(after, textAfter), `text with textAfter ${JSON.stringify(textAfter)} (cleanedText ${JSON.stringify(after.cleanedText)}, rawText ${JSON.stringify(after.rawText)})`);
      eq(before.text, before.cleanedText, 'text after a textBefore that ends a sentence');
      ctx.note(after.rawText.trimEnd().endsWith('.')
        ? 'the engine heard a final period, so textAfter kept it (the drop was not exercised)'
        : `textAfter dropped the final period: ${JSON.stringify(after.text)}`);
    },
  },
  {
    name: 'request.rich-text',
    description: 'html is set for style "email" with richText, and null for "email" without richText and for "clean" with it',
    async run(ctx) {
      await ctx.requireModel();
      const rich = await transcribe(ctx, { style: 'email', richText: true }, 'POST /v1/transcriptions with style "email" and richText');
      await transcribe(ctx, { style: 'email' }, 'POST /v1/transcriptions with style "email" without richText');
      const clean = await transcribe(ctx, { style: 'clean', richText: true }, 'POST /v1/transcriptions with style "clean" and richText');
      eq(clean.html, null, 'html for style "clean"');
      if (rich.rawText.trim() === '') {
        ctx.note('the speech model heard nothing, so html was not checked');
        return;
      }
      check(typeof rich.html === 'string' && rich.html.length > 0, `html for style "email" with richText should be a non-empty string, got ${JSON.stringify(rich.html)}`);
    },
  },
  {
    name: 'request.polish',
    description: 'polish: true answers polishedText or null (never an error); verbatim, a terminal category and a terminal bundleId are never polished',
    async run(ctx) {
      await ctx.requireModel();
      const polished = await transcribe(ctx, { language: 'en', polish: true, tone: 'formal', format: 'plain' }, 'POST /v1/transcriptions with polish');
      await transcribe(ctx, { polish: true, app: { name: 'Terminal', category: 'terminal' } }, 'POST /v1/transcriptions with polish for a terminal category');
      const terminal = await transcribe(ctx, { polish: true, app: { bundleId: 'com.apple.Terminal', name: 'Terminal' } }, 'POST /v1/transcriptions with polish for the Terminal bundle id');
      eq(terminal.polishedText, null, 'polishedText for a terminal found from its bundleId');
      ctx.note(polished.polishedText === null ? 'the host answered without a polish model' : `polishedText ${JSON.stringify(polished.polishedText)} in ${polished.timings.polishMs} ms`);
    },
  },
  {
    name: 'request.edits',
    description: 'every edit has exactly {kind, removed, inserted} with a documented kind (style "document" with the cleanup switches set)',
    async run(ctx) {
      await ctx.requireModel();
      const body = await transcribe(ctx, { style: 'document', cleanup: { fillers: true, selfCorrections: false, spokenCommands: true } }, 'POST /v1/transcriptions with style "document"');
      // checkTranscription already holds every edit to its fields and the documented kinds; this names the kinds seen.
      const kinds = [...new Set(body.edits.map((e) => e.kind))];
      check(kinds.every((k) => EDIT_KINDS.includes(k)), `unknown edit kinds ${JSON.stringify(kinds)}`);
      ctx.note(`edit kinds: ${kinds.join(', ') || 'none'}`);
    },
  },
  {
    name: 'request.invalid-values',
    description: 'a field of the wrong type, an unknown style, format, tone or category, or a language over 35 characters answers 400 on both routes, and the message quotes nothing of the request',
    async run(ctx) {
      const s = marker();
      const wav = toneWav();
      for (const [label, request] of invalidRequests(s)) {
        expectRejected(await ctx.batch(wav, { request }), 400, `POST /v1/transcriptions where ${label}`, s);
      }
      for (const [label, request] of invalidRequests(s).filter((_, i) => i % 4 === 0)) {
        const res = await sendChunks(ctx, [encodeRequestFrame(request), ...framesFor(tone(0.3), 16000)]);
        noResponse(res, label);
        expectRejected(res, 400, `POST /v1/transcriptions/stream where ${label}`, s);
      }
    },
  },
  {
    name: 'request.malformed-frame',
    description: 'a request frame that is not JSON, not UTF-8, or JSON but not an object answers 400 on both routes',
    async run(ctx) {
      const s = marker();
      const payloads = [
        ['not JSON', Buffer.from(`{"textBefore": "private words ${s}"`)],
        ['not UTF-8', Buffer.concat([Buffer.from('{"textBefore": "'), Buffer.from([0xff, 0xfe, 0xfd]), Buffer.from(`${s}"}`)])],
        ['a JSON array', Buffer.from(JSON.stringify([`private words ${s}`]))],
        ['a JSON string', Buffer.from(JSON.stringify(`private words ${s}`))],
      ];
      for (const [label, payload] of payloads) {
        const frame = encodeRequestFrame(payload);
        const batch = await ctx.host.post('/v1/transcriptions', Buffer.concat([frame, toneWav()]), { headers: { 'Content-Type': REQUEST_CONTENT_TYPE } });
        expectRejected(batch, 400, `POST /v1/transcriptions with a request frame that is ${label}`, s);
        const stream = await sendChunks(ctx, [frame, ...framesFor(tone(0.3), 16000)]);
        noResponse(stream, label);
        expectRejected(stream, 400, `POST /v1/transcriptions/stream with a request frame that is ${label}`, s);
      }
      // A zero sample rate after audio frames starts a request frame, so audio bytes there are not JSON.
      const late = await sendChunks(ctx, [...framesFor(tone(0.2), 16000), Buffer.concat([Buffer.alloc(4), framesFor(tone(0.1), 16000)[0].subarray(4)])]);
      noResponse(late, 'audio after a zero sample rate');
      expectError(late, 400, 'POST /v1/transcriptions/stream with audio samples in a frame whose sample rate is 0');
    },
  },
  {
    name: 'request.limits',
    description: 'every list and text over its limit answers 413 without quoting the request; 8,000 two-byte characters of textBefore and textAfter and 1,000 vocabulary terms are accepted',
    async run(ctx) {
      const s = marker();
      const wav = toneWav();
      for (const [label, request] of oversizedRequests(s)) {
        expectRejected(await ctx.batch(wav, { request }), 413, `POST /v1/transcriptions with ${label}`, s);
      }
      const [label, request] = oversizedRequests(s).at(-1);
      const res = await sendChunks(ctx, [encodeRequestFrame(request), ...framesFor(tone(0.3), 16000)]);
      noResponse(res, label);
      expectRejected(res, 413, `POST /v1/transcriptions/stream with ${label}`, s);
      const stats = await ctx.stats();
      if (!stats.workers.every((w) => w.modelAvailable)) {
        ctx.note('the served model is not installed: did not check that a request at the limits is accepted');
        return;
      }
      await ctx.waitForIdle(180000);
      const atLimit = { textAfter: 'é'.repeat(MAX_CHARS), textBefore: 'é'.repeat(MAX_CHARS), vocabulary: Array.from({ length: 1000 }, (_, i) => `term${i}`) };
      await transcribe(ctx, atLimit, 'POST /v1/transcriptions with 8,000 characters of textBefore and textAfter and 1,000 vocabulary terms');
    },
  },
  {
    name: 'request.frame-too-large',
    description: `a request frame announcing ${MAX_REQUEST_FRAME_BYTES + 1} bytes answers 413 on both routes; one of exactly ${MAX_REQUEST_FRAME_BYTES} bytes is accepted`,
    async run(ctx) {
      const big = paddedFrame(MAX_REQUEST_FRAME_BYTES + 1);
      const batch = await ctx.host.post('/v1/transcriptions', Buffer.concat([big, toneWav()]), { headers: { 'Content-Type': REQUEST_CONTENT_TYPE }, timeoutMs: 60000 });
      expectError(batch, 413, `POST /v1/transcriptions with a request frame of ${MAX_REQUEST_FRAME_BYTES + 1} bytes`);
      const stream = await sendChunks(ctx, [big, ...framesFor(tone(0.3), 16000)]);
      noResponse(stream, 'oversized request frame');
      expectError(stream, 413, `POST /v1/transcriptions/stream with a request frame of ${MAX_REQUEST_FRAME_BYTES + 1} bytes`);
      const stats = await ctx.stats();
      if (!stats.workers.every((w) => w.modelAvailable)) {
        ctx.note('the served model is not installed: did not check that a frame at the limit is accepted');
        return;
      }
      await ctx.waitForIdle(180000);
      const speech = ctx.speech;
      const res = await ctx.host.post('/v1/transcriptions', Buffer.concat([paddedFrame(MAX_REQUEST_FRAME_BYTES), wav16(speech.samples, speech.sampleRate)]), { headers: { 'Content-Type': REQUEST_CONTENT_TYPE }, timeoutMs: 120000 });
      ctx.recordAnswer(res);
      await checkTranscription(ctx, res, { seconds: speech.samples.length / speech.sampleRate, label: `POST /v1/transcriptions with a request frame of ${MAX_REQUEST_FRAME_BYTES} bytes`, speech, request: { language: 'en' } });
    },
  },
  {
    name: 'request.stream-frame-limit',
    description: `a stream may carry ${MAX_REQUEST_FRAMES} request frames; a ninth answers 400`,
    async run(ctx) {
      const speech = ctx.speech;
      const between = (n) => Array.from({ length: n }, (_, i) => ({ afterFrame: i + 1, request: { textAfter: `and ${i}` } }));
      const nine = await sendChunks(ctx, streamChunks(tone(1.5), 16000, { request: { language: 'en' }, between: between(MAX_REQUEST_FRAMES) }));
      noResponse(nine, 'nine request frames');
      expectError(nine, 400, `POST /v1/transcriptions/stream with ${MAX_REQUEST_FRAMES + 1} request frames`);
      const stats = await ctx.stats();
      if (!stats.workers.every((w) => w.modelAvailable)) {
        ctx.note(`the served model is not installed: did not check that ${MAX_REQUEST_FRAMES} frames are accepted`);
        return;
      }
      await ctx.waitForIdle(180000);
      const request = { language: 'en' };
      const res = await ctx.streamAudio(speech.samples, speech.sampleRate, { request, between: between(MAX_REQUEST_FRAMES - 1), intervalMs: 0 });
      noResponse(res, `${MAX_REQUEST_FRAMES} request frames`);
      await checkTranscription(ctx, res, { seconds: speech.samples.length / speech.sampleRate, label: `POST /v1/transcriptions/stream with ${MAX_REQUEST_FRAMES} request frames`, speech, request: { ...request, textAfter: `and ${MAX_REQUEST_FRAMES - 2}` } });
    },
  },
  {
    name: 'request.later-frames',
    description: 'in a stream, a later request frame replaces earlier fields (textAfter and corrections sent after the last audio frame take effect), while its language, vocabularyHints, superMode and liveId are ignored',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      const firstId = newLiveId();
      const laterId = newLiveId();
      const first = { language: 'en', liveId: firstId, corrections: [{ from: 'lazy dog', to: 'sleepy cat' }] };
      const middle = { language: 'de', vocabularyHints: ['Zebra'], superMode: true, liveId: laterId, style: 'clean' };
      const textAfter = ', and then';
      const last = { corrections: [{ from: 'lazy dog', to: 'happy cat' }], textAfter };
      const liveFirst = await ctx.host.subscribeLive(firstId);
      const liveLater = await ctx.host.subscribeLive(laterId);
      let res;
      try {
        check(liveFirst.status === 200 && liveLater.status === 200, `GET /v1/transcriptions/live answered ${liveFirst.status} and ${liveLater.status}`);
        res = await ctx.streamAudio(speech.samples, speech.sampleRate, { request: first, between: [{ afterFrame: 3, request: middle }], after: [last], intervalMs: 10 });
        noResponse(res, 'stream with later request frames');
        // The effective request: superMode and liveId come from the first frame only.
        const effective = { ...first, style: 'clean', ...last };
        const body = await checkTranscription(ctx, res, { seconds: speech.samples.length / speech.sampleRate, label: 'POST /v1/transcriptions/stream with later request frames', speech, request: effective });
        check(!('superMode' in body), `"superMode": true in a later frame was not ignored: the answer has superMode ${JSON.stringify(body.superMode)}`);
        const final = await liveFirst.waitFor((e) => e.type === 'final' || e.type === 'error', 15000, 0, 'final on the first frame\'s liveId');
        ctx.recordLive(liveFirst);
        eq(final.type, 'final', 'the event for the first frame\'s liveId');
        check(canonical(final.data) === canonical(body), 'the live final for the first frame\'s liveId differs from the POST answer');
        await new Promise((r) => setTimeout(r, 2000));
        check(liveLater.events.length === 0, `the liveId of a later frame got events: ${liveLater.events.map((e) => e.type).join(', ')}`);
        if (body.rawText.trim() !== '') eq(body.text, expectedWithTextAfter(body, textAfter), 'text with textAfter from the last request frame');
        if (!contentReady(ctx, body, ['lazy dog'])) return;
        check(hasWords(body.text, 'happy cat') && !hasWords(body.text, 'sleepy cat'), `the corrections of the last frame should replace the first frame's: ${JSON.stringify(body.text)}`);
      } finally {
        liveFirst.close();
        liveLater.close();
      }
    },
  },
];
