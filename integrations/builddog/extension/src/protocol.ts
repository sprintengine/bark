// The calls that this extension makes to a Bark transcription host, as
// src-tauri/src/host/PROTOCOL.md describes them: `GET /v1/hello`,
// `POST /v1/pair`, `GET /v1/health`, `POST /v1/transcriptions` and
// `POST /v1/polish`.
//
// The calls use node:http and node:https rather than fetch, so that a
// recording goes from the disk to the socket as a stream, with its length in
// Content-Length, and is never read into memory whole.

import { createReadStream } from 'node:fs'
import { stat } from 'node:fs/promises'
import { request as httpRequest, type IncomingMessage, type OutgoingHttpHeaders } from 'node:http'
import { request as httpsRequest } from 'node:https'

/** What a Bark host answers in `service`. A client ignores any other value. */
export const HOST_SERVICE = 'fairspoken-host'

/** The version of the host protocol that this extension speaks, as `GET /v1/hello` reports it. */
export const HOST_PROTOCOL = 2

/** The content type of a transcription body that starts with a request frame. */
export const TRANSCRIPTION_CONTENT_TYPE = 'application/vnd.fairspoken.transcription'

/** The port that a Bark host listens on unless its operator chose another. */
export const DEFAULT_PORT = 48_173

/** The most characters of `text`, `surroundingText` or `afterText` that `/v1/polish` takes. */
export const POLISH_MAX_CHARS = 8_000

/** The most bytes of an answer that are read. A host's answers are small JSON. */
const MAX_ANSWER_BYTES = 1 << 20

export type HostAuth = 'none' | 'password' | 'token'

/** What `GET /v1/hello` says about a host. */
export type Hello = {
  /** The operator's name for the host, else its machine's name. */
  name: string
  auth: HostAuth
  /** The optional routes that the host serves, such as `polish`. */
  features: string[]
  serverVersion?: string
  /** The protocol version that the host speaks, or null when its hello names none. */
  protocol: number | null
}

/** Whether this extension can talk to a host: it speaks the same protocol version. */
export function speaksProtocol(hello: Hello): boolean {
  return hello.protocol === HOST_PROTOCOL
}

/** The host could not be reached: nothing listens there, the network failed, or it did not answer in time. */
export class Unreachable extends Error {
  readonly timedOut: boolean
  constructor(message: string, timedOut: boolean) {
    super(message)
    this.name = 'Unreachable'
    this.timedOut = timedOut
  }
}

/** The host answered with an error status. `detail` is its `error` text, when it gave one. */
export class Refused extends Error {
  readonly status: number
  readonly detail: string
  readonly body: Record<string, unknown>
  constructor(status: number, detail: string, body: Record<string, unknown>) {
    super(detail ? `${status}: ${detail}` : String(status))
    this.name = 'Refused'
    this.status = status
    this.detail = detail
    this.body = body
  }
}

type Answer = { status: number; body: unknown }

type SendInit = {
  method: 'GET' | 'POST'
  headers?: OutgoingHttpHeaders
  /** JSON to send, or a request frame followed by a file to stream. */
  body?: { json: unknown } | { frame: Buffer; file: string; size: number }
  timeoutMs: number
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

/** Joins a host's base URL and a route, keeping any path that the base has. */
export function routeUrl(base: string, route: string): URL {
  const url = new URL(base)
  url.pathname = `${url.pathname.replace(/\/+$/, '')}${route}`
  url.search = ''
  url.hash = ''
  return url
}

/**
 * Sends one request and reads the answer. It rejects with `Unreachable` when
 * no answer came, and resolves with any status that did come, error or not.
 */
function send(url: URL, init: SendInit): Promise<Answer> {
  return new Promise<Answer>((resolve, reject) => {
    const headers: OutgoingHttpHeaders = { accept: 'application/json', ...init.headers }
    let payload: Buffer | undefined
    if (init.body && 'json' in init.body) {
      payload = Buffer.from(JSON.stringify(init.body.json), 'utf8')
      headers['content-type'] = 'application/json'
      headers['content-length'] = payload.byteLength
    } else if (init.body && 'file' in init.body) {
      headers['content-type'] = TRANSCRIPTION_CONTENT_TYPE
      headers['content-length'] = init.body.frame.byteLength + init.body.size
    }

    let settled = false
    let answered = false
    const finish = (outcome: { answer: Answer } | { error: Error }) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      if ('answer' in outcome) resolve(outcome.answer)
      else reject(outcome.error)
    }
    const timer = setTimeout(() => {
      finish({ error: new Unreachable(`No answer within ${Math.round(init.timeoutMs / 1000)} s.`, true) })
      request.destroy()
    }, init.timeoutMs)

    const open = url.protocol === 'https:' ? httpsRequest : httpRequest
    const request = open(url, { method: init.method, headers })
    request.on('response', (response: IncomingMessage) => {
      answered = true
      const chunks: Buffer[] = []
      let size = 0
      response.on('data', (chunk: Buffer) => {
        size += chunk.byteLength
        if (size <= MAX_ANSWER_BYTES) chunks.push(chunk)
      })
      const done = () => {
        const text = Buffer.concat(chunks).toString('utf8')
        let body: unknown = null
        try {
          body = text ? JSON.parse(text) : null
        } catch {
          body = null
        }
        finish({ answer: { status: response.statusCode ?? 0, body } })
      }
      response.on('end', done)
      // A host that answers early (a 429 before it reads the upload) may close
      // the connection under the rest of the upload. The status still stands.
      response.on('error', done)
      response.on('aborted', done)
    })
    request.on('error', (error: Error) => {
      // Once the host has answered, a broken upload is the host closing the
      // connection on purpose, and the answer above carries the reason.
      if (answered) return
      finish({ error: new Unreachable(error.message, false) })
    })

    if (init.body && 'file' in init.body) {
      const file = createReadStream(init.body.file)
      file.on('error', (error) => {
        finish({ error })
        request.destroy()
      })
      request.write(init.body.frame)
      file.pipe(request)
    } else {
      request.end(payload)
    }
  })
}

function refusal(answer: Answer): Refused {
  const body = isRecord(answer.body) ? answer.body : {}
  const detail = typeof body.error === 'string' ? body.error : ''
  return new Refused(answer.status, detail, body)
}

function bearer(token: string | null): OutgoingHttpHeaders {
  return token ? { authorization: `Bearer ${token}` } : {}
}

/**
 * Asks a base URL whether a Bark host answers there. Never throws: anything
 * but a host's own answer is null.
 */
export async function hello(base: string, timeoutMs: number): Promise<Hello | null> {
  let answer: Answer
  try {
    answer = await send(routeUrl(base, '/v1/hello'), { method: 'GET', timeoutMs })
  } catch {
    return null
  }
  const body = answer.body
  if (answer.status !== 200 || !isRecord(body) || body.service !== HOST_SERVICE) return null
  const auth: HostAuth = body.auth === 'password' || body.auth === 'token' ? body.auth : 'none'
  const features = Array.isArray(body.features)
    ? body.features.filter((feature): feature is string => typeof feature === 'string')
    : []
  return {
    name: typeof body.name === 'string' ? body.name.trim() : '',
    auth,
    features,
    ...(typeof body.serverVersion === 'string' ? { serverVersion: body.serverVersion } : {}),
    protocol: typeof body.protocol === 'number' && Number.isInteger(body.protocol) ? body.protocol : null,
  }
}

/**
 * Trades the pairing password for the host's token. Null means that the host
 * has no token, so there was nothing to pair.
 */
export async function pair(base: string, password: string, clientName: string): Promise<string | null> {
  const answer = await send(routeUrl(base, '/v1/pair'), {
    method: 'POST',
    body: { json: { password, clientName } },
    timeoutMs: 10_000,
  })
  if (answer.status !== 200) throw refusal(answer)
  const token = isRecord(answer.body) ? answer.body.token : undefined
  if (token === null) return null
  if (typeof token === 'string' && token.length > 0) return token
  throw new Refused(answer.status, 'The pairing answer had no token.', {})
}

/** Whether the host takes this token: `GET /v1/health` needs it like any other route. */
export async function accepts(base: string, token: string | null, timeoutMs = 5_000): Promise<boolean> {
  const answer = await send(routeUrl(base, '/v1/health'), { method: 'GET', headers: bearer(token), timeoutMs })
  if (answer.status === 401) return false
  if (answer.status !== 200) throw refusal(answer)
  return true
}

/**
 * The options of a transcription, as the request frame carries them. Every
 * field is optional, and the host takes the default of PROTOCOL.md for one
 * that is absent.
 */
export type TranscriptionOptions = {
  /** A primary language subtag such as `en`, or `auto` to detect it. */
  language?: string
  /** Words that the speech model is primed with. They keep their capitals in the text. */
  vocabularyHints?: string[]
  /** The person's dictionary terms, which the host writes in where the text sounds like them. */
  vocabulary?: string[]
}

/** How long each part of a transcription took, in milliseconds. */
export type Timings = {
  queueMs: number
  transcribeMs: number
  cleanupMs: number
  polishMs: number
  totalMs: number
}

/** What `POST /v1/transcriptions` answers, as far as this extension reads it. */
export type TranscriptionAnswer = {
  /** The finished text, to insert. */
  text: string
  /** What the speech model heard. */
  rawText: string
  /** The text after the host's cleanup. */
  cleanedText: string
  /** The polish model's text, or null when no polish ran. */
  polishedText: string | null
  /** What shaped `text`, in order, such as `transcribe` and `cleanup`. */
  steps: string[]
  timings: Timings | null
  durationSeconds: number | null
  backend: string
  model: string
  serverVersion: string | null
}

/**
 * The request frame that starts a transcription body: a u32 of 0, the JSON's
 * length in bytes as a u32, and then the JSON as UTF-8. Both numbers are
 * little-endian. The zero tells the host that a frame comes before the WAV
 * file, which starts with `RIFF`.
 */
export function encodeRequestFrame(options: TranscriptionOptions): Buffer {
  const json = Buffer.from(JSON.stringify(options), 'utf8')
  const head = Buffer.alloc(8)
  head.writeUInt32LE(0, 0)
  head.writeUInt32LE(json.byteLength, 4)
  return Buffer.concat([head, json])
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '')
const number = (value: unknown): number | null => (typeof value === 'number' && Number.isFinite(value) ? value : null)

function readTimings(value: unknown): Timings | null {
  if (!isRecord(value)) return null
  const [queueMs, transcribeMs, cleanupMs, polishMs, totalMs] = [
    value.queueMs,
    value.transcribeMs,
    value.cleanupMs,
    value.polishMs,
    value.totalMs,
  ].map((part) => number(part) ?? 0) as [number, number, number, number, number]
  return { queueMs, transcribeMs, cleanupMs, polishMs, totalMs }
}

/** Reads a transcription answer. Only `text` must be there, because it is what the extension inserts. */
export function readTranscriptionAnswer(body: unknown): TranscriptionAnswer | null {
  if (!isRecord(body) || typeof body.text !== 'string') return null
  return {
    text: body.text,
    rawText: text(body.rawText),
    cleanedText: text(body.cleanedText),
    polishedText: typeof body.polishedText === 'string' ? body.polishedText : null,
    steps: Array.isArray(body.steps) ? body.steps.filter((step): step is string => typeof step === 'string') : [],
    timings: readTimings(body.timings),
    durationSeconds: number(body.durationSeconds),
    backend: text(body.backend),
    model: text(body.model),
    serverVersion: typeof body.serverVersion === 'string' ? body.serverVersion : null,
  }
}

/**
 * Sends a WAV file to `POST /v1/transcriptions`, after a request frame with
 * the options. The file is streamed from the disk, and the host answers the
 * finished text.
 */
export async function transcribe(
  base: string,
  token: string | null,
  path: string,
  options: TranscriptionOptions,
  timeoutMs: number,
): Promise<TranscriptionAnswer> {
  const { size } = await stat(path)
  const answer = await send(routeUrl(base, '/v1/transcriptions'), {
    method: 'POST',
    headers: bearer(token),
    body: { frame: encodeRequestFrame(options), file: path, size },
    timeoutMs,
  })
  if (answer.status !== 200) throw refusal(answer)
  const read = readTranscriptionAnswer(answer.body)
  if (!read) throw new Refused(answer.status, 'The answer had no text.', {})
  return read
}

/** The body of `POST /v1/polish`. */
export type PolishRequest = {
  text: string
  language?: string
  vocabulary?: string[]
  format: 'code'
  appContext: { appName: string }
  surroundingText?: string
  afterText?: string
}

/** Sends text to `POST /v1/polish` and answers the host's version of it. */
export async function polish(
  base: string,
  token: string | null,
  body: PolishRequest,
  timeoutMs: number,
): Promise<string> {
  const answer = await send(routeUrl(base, '/v1/polish'), {
    method: 'POST',
    headers: bearer(token),
    body: { json: body },
    timeoutMs,
  })
  if (answer.status !== 200) throw refusal(answer)
  const text = isRecord(answer.body) ? answer.body.text : undefined
  if (typeof text !== 'string') throw new Refused(answer.status, 'The answer had no text.', {})
  return text
}

/** The most dictionary terms that prime the speech model. The desktop app primes it with the same number. */
export const MAX_HINTS = 50

/** The dictionary's terms: trimmed, and each once, whatever its capitals. */
export function dictionaryTerms(vocabulary: readonly string[] | undefined): string[] {
  const terms: string[] = []
  const seen = new Set<string>()
  for (const raw of vocabulary ?? []) {
    const term = raw.trim()
    const key = term.toLowerCase()
    if (!term || seen.has(key)) continue
    seen.add(key)
    terms.push(term)
  }
  return terms
}
