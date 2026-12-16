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
  /** JSON to send, or a file to stream. */
  body?: { json: unknown } | { file: string; size: number }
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
      headers['content-type'] = 'audio/wav'
      headers['content-length'] = init.body.size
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

export type TranscriptionRequest = {
  /** The language for the engine: a primary language subtag such as `en`, or `auto`. */
  language: string
  /** The terms for `x-fairspoken-vocabulary-hints`, already capped. */
  hints: string[]
  timeoutMs: number
}

/** Sends a WAV file to `POST /v1/transcriptions`, streamed from the disk, and answers its text. */
export async function transcribe(
  base: string,
  token: string | null,
  path: string,
  request: TranscriptionRequest,
): Promise<string> {
  const { size } = await stat(path)
  const headers: OutgoingHttpHeaders = {
    ...bearer(token),
    'x-fairspoken-client': 'builddog',
    'x-fairspoken-language': request.language,
  }
  if (request.hints.length > 0) headers['x-fairspoken-vocabulary-hints'] = encodeHints(request.hints)
  const answer = await send(routeUrl(base, '/v1/transcriptions'), {
    method: 'POST',
    headers,
    body: { file: path, size },
    timeoutMs: request.timeoutMs,
  })
  if (answer.status !== 200) throw refusal(answer)
  const text = isRecord(answer.body) ? answer.body.text : undefined
  if (typeof text !== 'string') throw new Refused(answer.status, 'The answer had no text.', {})
  return text
}

/** The body of `POST /v1/polish`. */
export type PolishRequest = {
  text: string
  language?: string
  vocabulary?: string[]
  format: 'code'
  appContext: { appName: string; tone?: 'off' }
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

/** The most bytes of the vocabulary header, so that a long dictionary never makes the request too large. */
const MAX_HINTS_HEADER_BYTES = 8_192

/** The most terms that are sent as hints. The desktop app sends the same number. */
export const MAX_HINTS = 50

/** The dictionary terms that go to the engine as hints: trimmed, once each, and capped. */
export function vocabularyHints(vocabulary: readonly string[] | undefined): string[] {
  const hints: string[] = []
  const seen = new Set<string>()
  for (const raw of vocabulary ?? []) {
    const term = raw.trim()
    const key = term.toLowerCase()
    if (!term || seen.has(key)) continue
    if (hints.length >= MAX_HINTS) break
    if (encodeHints([...hints, term]).length > MAX_HINTS_HEADER_BYTES) break
    seen.add(key)
    hints.push(term)
  }
  return hints
}

/** `x-fairspoken-vocabulary-hints`: a JSON array of strings, percent-encoded. */
export function encodeHints(hints: readonly string[]): string {
  return encodeURIComponent(JSON.stringify(hints))
}
