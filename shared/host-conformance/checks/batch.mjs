// POST /v1/transcriptions: a complete WAV, with or without a request frame.

import { check, describe, expectError, is4xx } from '../lib/assert.mjs';
import { validateAnswer } from '../lib/schema.mjs';
import { concat, silence, tone, toStereo, upsample, wav16, wav8, wavFloat32, wordHitRate } from '../lib/audio.mjs';
import { REQUEST_CONTENT_TYPE, encodeRequestFrame } from '../lib/request.mjs';

/**
 * Checks a 200 transcription answer: every field of PROTOCOL.md "The answer"
 * for the `request` that was sent, `durationSeconds`, the served model and,
 * with real speech, the words of `rawText`. Returns the body.
 */
export async function checkTranscription(ctx, res, { seconds, label, speech, request }) {
  check(res.status === 200, `${label}: expected 200, got ${describe(res)}`);
  check(/^application\/json\b/i.test(res.headers?.['content-type'] || ''), `${label}: content-type is ${res.headers?.['content-type']}, expected application/json`);
  const body = res.json;
  const problems = validateAnswer(body, request, label);
  check(problems.length === 0, () => problems.join('; '));
  check(Math.abs(body.durationSeconds - seconds) <= Math.max(0.05, seconds * 0.01), `${label}: durationSeconds ${body.durationSeconds}, expected about ${seconds.toFixed(3)}`);
  const served = ctx.servedModels(await ctx.stats());
  check(served.includes(body.model), `${label}: model ${JSON.stringify(body.model)} is not a served model (${served.join(', ')})`);
  if (speech && speech.real && ctx.transcriptCheck) {
    const rate = wordHitRate(body.rawText, speech.words);
    check(rate >= 0.6, `${label}: rawText ${JSON.stringify(body.rawText)} has only ${Math.round(rate * 100)}% of the expected words (${speech.words.join(' ')})`);
  }
  return body;
}

export default [
  {
    name: 'batch.speech',
    description: 'a request frame and a 16 kHz mono 16-bit WAV transcribe: the full answer, durationSeconds, served model, transcript words',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      const seconds = speech.samples.length / speech.sampleRate;
      const request = { language: 'en' };
      const res = await ctx.batch(wav16(speech.samples, speech.sampleRate), { request });
      const body = await checkTranscription(ctx, res, { seconds, label: 'POST /v1/transcriptions', speech, request });
      ctx.note(speech.real ? `text ${JSON.stringify(body.text)}, rawText ${JSON.stringify(body.rawText)}` : 'no `say` or `afconvert`: used a tone and checked the answer shape only');
    },
  },
  {
    name: 'batch.no-request-frame',
    description: 'a WAV without a request frame (Content-Type audio/wav) transcribes with every option at its default',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      const res = await ctx.batch(wav16(speech.samples, speech.sampleRate));
      await checkTranscription(ctx, res, { seconds: speech.samples.length / speech.sampleRate, label: 'POST /v1/transcriptions without a request frame', speech });
    },
  },
  {
    name: 'batch.48k-stereo',
    description: 'a 48 kHz stereo 16-bit WAV is accepted (downmixed and resampled) and transcribes',
    async run(ctx) {
      await ctx.requireModel();
      const speech = ctx.speech;
      const hi = upsample(speech.samples, 3);
      const request = {};
      const res = await ctx.batch(wav16(toStereo(hi), 48000, 2), { request });
      await checkTranscription(ctx, res, { seconds: hi.length / 48000, label: 'POST /v1/transcriptions (48 kHz stereo)', speech, request });
    },
  },
  {
    name: 'batch.not-16-bit',
    description: '8-bit and 32-bit float WAVs answer 400',
    async run(ctx) {
      const audio = tone(1);
      expectError(await ctx.batch(wav8(audio, 16000)), 400, 'POST /v1/transcriptions with an 8-bit WAV');
      expectError(await ctx.batch(wavFloat32(audio, 16000)), 400, 'POST /v1/transcriptions with a float32 WAV');
    },
  },
  {
    name: 'batch.garbage',
    description: 'a body that is not a WAV, or an empty body, answers 400',
    async run(ctx) {
      expectError(await ctx.batch(Buffer.from('definitely not a wav file, just some bytes '.repeat(40))), 400, 'POST /v1/transcriptions with a non-WAV body');
      expectError(await ctx.batch(Buffer.alloc(0)), 400, 'POST /v1/transcriptions with an empty body');
    },
  },
  {
    name: 'batch.request-frame-rules',
    description: 'only one request frame, and only at the start: two frames, a frame with no WAV after it, or a frame and then a body that is not a WAV answer 400, and a truncated frame a 4xx',
    async run(ctx) {
      const wav = wav16(tone(1), 16000);
      expectError(await ctx.batch(wav, { request: [{ language: 'en' }, { language: 'en' }] }), 400, 'POST /v1/transcriptions with two request frames before the WAV');
      expectError(await ctx.batch(Buffer.alloc(0), { request: { language: 'en' } }), 400, 'POST /v1/transcriptions with a request frame and no WAV');
      expectError(await ctx.batch(Buffer.from('not a wav file at all, only words '.repeat(20)), { request: {} }), 400, 'POST /v1/transcriptions with a request frame and then a body that is not a WAV');
      const truncated = encodeRequestFrame({ language: 'en' }, { byteCount: 4096 });
      const res = await ctx.host.post('/v1/transcriptions', truncated, { headers: { 'Content-Type': REQUEST_CONTENT_TYPE } });
      expectError(res, is4xx, 'POST /v1/transcriptions whose request frame announces more bytes than the body has');
    },
  },
  {
    name: 'batch.over-duration',
    description: 'a WAV longer than maxRecordingSeconds answers 413, with or without a request frame',
    async run(ctx) {
      await ctx.setConfig({ maxRecordingSeconds: 10 });
      try {
        const audio = concat(tone(1), silence(10));
        expectError(await ctx.batch(wav16(audio, 16000)), 413, 'POST /v1/transcriptions with 11 s of audio (maxRecordingSeconds 10)');
        expectError(await ctx.batch(wav16(audio, 16000), { request: { language: 'en' } }), 413, 'POST /v1/transcriptions with a request frame and 11 s of audio (maxRecordingSeconds 10)');
      } finally {
        await ctx.cleanup('restore maxRecordingSeconds', () => ctx.setConfig({ maxRecordingSeconds: ctx.originalConfig.maxRecordingSeconds }));
      }
      ctx.assertCleanedUp();
    },
  },
];
