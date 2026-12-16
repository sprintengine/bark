// The transcription request of protocol 2 (PROTOCOL.md "The request frame"):
// request frames, batch bodies that start with one, stream bodies with request
// frames before, between and after the audio frames, and live ids.

import { randomBytes } from 'node:crypto';
import { framesFor } from './audio.mjs';

/** The content type of a body that carries request frames. */
export const REQUEST_CONTENT_TYPE = 'application/vnd.fairspoken.transcription';

/** The largest JSON payload that a request frame may announce. */
export const MAX_REQUEST_FRAME_BYTES = 524288;

/** The most request frames that one stream body may carry. */
export const MAX_REQUEST_FRAMES = 8;

/**
 * `u32 LE 0 | u32 LE byte_count | byte_count bytes of UTF-8 JSON`.
 * `options` is an object (sent as JSON), a string or a Buffer (sent as is,
 * for malformed payloads). `byteCount` overrides the announced length, so a
 * check can send a frame whose header does not match its payload.
 */
export function encodeRequestFrame(options, { byteCount } = {}) {
  const payload = Buffer.isBuffer(options) ? options : Buffer.from(typeof options === 'string' ? options : JSON.stringify(options), 'utf8');
  const head = Buffer.alloc(8);
  head.writeUInt32LE(0, 0);
  head.writeUInt32LE((byteCount ?? payload.length) >>> 0, 4);
  return Buffer.concat([head, payload]);
}

/**
 * The body of `POST /v1/transcriptions`: the WAV alone, or one request frame
 * and then the WAV. Pass an array to put several frames in front (which the
 * route rejects).
 */
export function batchBody(wav, request) {
  if (request === undefined) return wav;
  const frames = Array.isArray(request) ? request : [request];
  return Buffer.concat([...frames.map((r) => encodeRequestFrame(r)), wav]);
}

/**
 * The chunks of a `/v1/transcriptions/stream` body: an optional request frame
 * first, the audio frames, request frames between them (`between` is a list
 * of `{afterFrame, request}`, where `afterFrame` counts the audio frames
 * already sent), and request frames after the last audio frame (`after`).
 */
export function streamChunks(samples, sampleRate, { request, between = [], after = [], frameMs = 100, zeroFrames = false } = {}) {
  const audio = framesFor(samples, sampleRate, { frameMs, zeroFrames });
  const out = [];
  if (request !== undefined) out.push(encodeRequestFrame(request));
  let sent = 0;
  const insertDue = () => {
    for (const b of between) if (b.afterFrame === sent) out.push(encodeRequestFrame(b.request));
  };
  for (const frame of audio) {
    out.push(frame);
    // A zero-count frame between audio frames does not count as audio.
    if (frame.readUInt32LE(4) > 0) {
      sent += 1;
      insertDue();
    }
  }
  for (const r of after) out.push(encodeRequestFrame(r));
  return out;
}

/** A fresh live id: 32 characters of A–Z, a–z, 0–9, `-` and `_`. */
export function newLiveId() {
  return randomBytes(24).toString('base64url');
}
