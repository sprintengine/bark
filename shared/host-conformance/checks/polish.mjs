// POST /v1/polish (PROTOCOL.md "POST /v1/polish"): an optional route that a
// host advertises with "polish" in the `features` of GET /v1/hello. Every
// check skips on a host that does not advertise it.

import { check, describe, eq, excerpt, expectError, skip } from '../lib/assert.mjs';

const MAX_CHARS = 8000;
const RESPONSE_KEYS = ['polished', 'steps', 'text'];
const STEPS = ['tidy', 'model'];
// A model pass may load the model first; the protocol allows it to take a while.
const MODEL_TIMEOUT_MS = 180000;

async function requirePolish(ctx) {
  const res = await ctx.host.get('/v1/hello', { auth: 'none' });
  const features = res.json && res.json.features;
  if (!Array.isArray(features) || !features.includes('polish')) skip('the host does not list "polish" in the features of /v1/hello');
}

function polish(ctx, body, opts = {}) {
  return ctx.host.post('/v1/polish', body, { timeoutMs: MODEL_TIMEOUT_MS, ...opts });
}

/** A 200 answer in the documented shape. Returns the body. */
function expectPolished(res, label) {
  check(res.status === 200, `${label}: expected 200, got ${describe(res)}`);
  check(/^application\/json\b/i.test(res.headers['content-type'] || ''), `${label}: content-type is ${res.headers['content-type']}, expected application/json`);
  const p = res.json;
  check(p && typeof p === 'object' && !Array.isArray(p), `${label}: body is not a JSON object: ${excerpt(res.text)}`);
  eq(Object.keys(p).sort(), RESPONSE_KEYS, `${label} fields`);
  check(typeof p.text === 'string', `${label}: text should be a string, got ${JSON.stringify(p.text)}`);
  check(typeof p.polished === 'boolean', `${label}: polished should be a boolean, got ${JSON.stringify(p.polished)}`);
  check(Array.isArray(p.steps) && p.steps.every((s) => STEPS.includes(s)), `${label}: steps should list only ${STEPS.join(' and ')}, got ${JSON.stringify(p.steps)}`);
  eq(p.steps[0], 'tidy', `${label} first step`);
  eq(p.polished, p.steps.includes('model'), `${label} polished vs steps`);
  return p;
}

export default [
  {
    name: 'polish.tidy',
    description: 'a transcript with fillers comes back without them, as {text, polished, steps} with "tidy" first',
    async run(ctx) {
      await requirePolish(ctx);
      const p = expectPolished(
        await polish(ctx, { text: 'um so we should uh go with the second option', language: 'en' }),
        'POST /v1/polish',
      );
      check(!/\b(um|uh)\b/i.test(p.text), `the fillers are still in the text: ${JSON.stringify(p.text)}`);
      check(/second option/i.test(p.text), `the words were lost: ${JSON.stringify(p.text)}`);
      ctx.note(p.polished ? 'the host ran a polish model' : 'the host answered with the deterministic cleanup only');
    },
  },
  {
    name: 'polish.cloud-body',
    description: 'the Bark Cloud request body, plus afterText and an unknown field, answers 200',
    async run(ctx) {
      await requirePolish(ctx);
      expectPolished(
        await polish(ctx, {
          text: 'can you send the deck to rail way',
          language: 'en',
          appContext: { bundleId: 'com.example.mail', appName: 'Mail', category: 'email', tone: 'default' },
          surroundingText: 'Hi Sam,',
          afterText: 'Thanks',
          vocabulary: ['Railway'],
          format: 'email',
          aFieldFromTheFuture: true,
        }),
        'POST /v1/polish with every field',
      );
    },
  },
  {
    name: 'polish.empty-text',
    description: 'an empty transcript answers 200 with empty text',
    async run(ctx) {
      await requirePolish(ctx);
      const p = expectPolished(await polish(ctx, { text: '' }), 'POST /v1/polish {"text":""}');
      eq(p.text, '', 'text');
    },
  },
  {
    name: 'polish.model-text',
    description: 'when a model polished the text, the answer is the text itself, never the model\'s JSON reply, and no assistant chatter',
    async run(ctx) {
      await requirePolish(ctx);
      const p = expectPolished(
        await polish(ctx, { text: 'what time does the office open on saturdays', language: 'en' }),
        'POST /v1/polish',
      );
      if (!p.polished) skip('the host answered without a polish model, so there is no model reply to check');
      check(!/^\s*[{[]/.test(p.text) && !/"text"\s*:/.test(p.text), `the model's structured reply leaked into the text: ${JSON.stringify(p.text)}`);
      check(!/^(sure|certainly|here is|here's)\b/i.test(p.text.trim()), `the text opens like a chat reply: ${JSON.stringify(p.text)}`);
      check(/office open on saturdays/i.test(p.text), `the question was not kept as dictated: ${JSON.stringify(p.text)}`);
    },
  },
  {
    name: 'polish.invalid-body',
    description: 'a missing or non-string text, a non-array vocabulary, an unknown format or a non-JSON body answers 400',
    async run(ctx) {
      await requirePolish(ctx);
      for (const [label, body] of [
        ['{}', {}],
        ['{"text":42}', { text: 42 }],
        ['{"text":"hi","vocabulary":"Railway"}', { text: 'hi', vocabulary: 'Railway' }],
        ['{"text":"hi","format":"letter"}', { text: 'hi', format: 'letter' }],
      ]) {
        expectError(await polish(ctx, body), 400, `POST /v1/polish ${label}`);
      }
      expectError(await polish(ctx, 'not json', { headers: { 'Content-Type': 'application/json' } }), 400, 'POST /v1/polish with a non-JSON body');
      const quoted = await polish(ctx, { text: ['private words'] });
      check(!quoted.text.includes('private words'), `the 400 quotes the request back: ${excerpt(quoted.text)}`);
    },
  },
  {
    name: 'polish.size-limits',
    description: `text, surroundingText and afterText over ${MAX_CHARS} characters answer 413; ${MAX_CHARS} answers 200`,
    async run(ctx) {
      await requirePolish(ctx);
      const over = 'a'.repeat(MAX_CHARS + 1);
      expectError(await polish(ctx, { text: over }), 413, `POST /v1/polish with ${MAX_CHARS + 1} characters of text`);
      expectError(await polish(ctx, { text: 'hi', surroundingText: over }), 413, `surroundingText of ${MAX_CHARS + 1} characters`);
      expectError(await polish(ctx, { text: 'hi', afterText: over }), 413, `afterText of ${MAX_CHARS + 1} characters`);
      // Counted in characters, not bytes. Tone "off" keeps a model out of it.
      const p = expectPolished(
        await polish(ctx, { text: 'é'.repeat(MAX_CHARS), appContext: { tone: 'off' } }),
        `POST /v1/polish with ${MAX_CHARS} two-byte characters`,
      );
      eq(p.polished, false, 'polished with tone "off"');
    },
  },
];
