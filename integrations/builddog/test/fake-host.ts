// A fake Bark transcription host for the tests: a real HTTP server on
// 127.0.0.1 that answers the routes of PROTOCOL.md that the extension calls,
// the way the Rust host answers them, and records every request it gets.

import { createServer, type IncomingHttpHeaders, type IncomingMessage, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'

export type Reply = { status: number; body: unknown }

export type FakeHostOptions = {
  name?: string
  /** The host's token. With one, every route but hello and pair needs it. */
  token?: string
  /** The pairing password. With a token and no password, `auth` is `token`. */
  password?: string
  features?: string[]
  /** How long `/v1/hello` waits before it answers. */
  helloDelayMs?: number
  /** The answer to `/v1/transcriptions`, once the upload is read. */
  transcription?: (request: Recorded) => Reply
  /** An answer sent before the upload is read, as the host does when it is at capacity. */
  earlyTranscription?: Reply
  /** The answer to `/v1/polish`. */
  polish?: (body: Record<string, unknown>) => Reply
  /** Every pairing attempt answers 429, as the host's rate limit does. */
  pairingLimited?: boolean
}

export type Recorded = {
  method: string
  path: string
  headers: IncomingHttpHeaders
  /** How many bytes of body arrived. */
  bytes: number
  /** The body as JSON, when it was JSON. */
  json?: Record<string, unknown>
}

export type FakeHost = {
  url: string
  port: number
  requests: Recorded[]
  /** The requests to one route. */
  to(path: string): Recorded[]
  options: FakeHostOptions
  close(): Promise<void>
}

/** A tidy as the host's does it, enough for the tests: fillers out, a capital and a full stop. */
export function fakeTidy(text: string): string {
  const words = text.split(/\s+/).filter((word) => word && !/^(?:um|uh)$/i.test(word))
  const joined = words.join(' ')
  return joined ? `${joined[0]!.toUpperCase()}${joined.slice(1)}.` : ''
}

function json(response: ServerResponse, reply: Reply): void {
  const body = JSON.stringify(reply.body)
  response.writeHead(reply.status, { 'content-type': 'application/json', 'content-length': Buffer.byteLength(body) })
  response.end(body)
}

function readBody(request: IncomingMessage): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = []
    request.on('data', (chunk: Buffer) => chunks.push(chunk))
    request.on('end', () => resolve(Buffer.concat(chunks)))
    request.on('error', reject)
  })
}

export async function startFakeHost(options: FakeHostOptions = {}): Promise<FakeHost> {
  const requests: Recorded[] = []
  const server = createServer(async (request, response) => {
    const path = new URL(request.url ?? '/', 'http://fake').pathname
    const record: Recorded = { method: request.method ?? 'GET', path, headers: request.headers, bytes: 0 }
    requests.push(record)
    const o = host.options

    if (path === '/v1/transcriptions' && o.earlyTranscription) {
      // Answer first, then close the connection under the upload.
      response.setHeader('connection', 'close')
      json(response, o.earlyTranscription)
      request.socket.end()
      return
    }

    const body = await readBody(request)
    record.bytes = body.byteLength
    if (request.headers['content-type'] === 'application/json') {
      try {
        record.json = JSON.parse(body.toString('utf8')) as Record<string, unknown>
      } catch {
        // Left out of the record; the route answers 400 below.
      }
    }

    if (path === '/v1/hello' && request.method === 'GET') {
      if (o.helloDelayMs) await new Promise((resolve) => setTimeout(resolve, o.helloDelayMs))
      const auth = !o.token ? 'none' : o.password ? 'password' : 'token'
      return json(response, {
        status: 200,
        body: { service: 'fairspoken-host', protocol: 1, name: o.name ?? 'Fake', serverVersion: '0.0.0', auth, features: o.features ?? [] },
      })
    }
    if (path === '/v1/pair' && request.method === 'POST') {
      if (o.pairingLimited)
        return json(response, { status: 429, body: { error: 'too many attempts', retryAfterSeconds: 290 } })
      if (!o.token) return json(response, { status: 200, body: { token: null, name: o.name ?? 'Fake' } })
      if (!o.password) return json(response, { status: 404, body: { error: 'pairing disabled' } })
      if (record.json?.password !== o.password) return json(response, { status: 401, body: { error: 'wrong password' } })
      return json(response, { status: 200, body: { token: o.token, name: o.name ?? 'Fake' } })
    }

    if (o.token && request.headers.authorization !== `Bearer ${o.token}`)
      return json(response, { status: 401, body: { error: 'unauthorized' } })

    if (path === '/v1/health' && request.method === 'GET')
      return json(response, { status: 200, body: { ok: true, mode: 'standalone-host', backend: 'parakeet' } })
    if (path === '/v1/transcriptions' && request.method === 'POST')
      return json(response, o.transcription?.(record) ?? { status: 200, body: { text: 'um hello there', durationSeconds: 1 } })
    if (path === '/v1/polish' && request.method === 'POST') {
      if (!(o.features ?? []).includes('polish')) return json(response, { status: 404, body: { error: 'not found' } })
      if (!record.json || typeof record.json.text !== 'string')
        return json(response, { status: 400, body: { error: 'Invalid polish request' } })
      return json(
        response,
        o.polish?.(record.json) ?? { status: 200, body: { text: fakeTidy(record.json.text), polished: false, steps: ['tidy'] } },
      )
    }
    json(response, { status: 404, body: { error: 'not found' } })
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const port = (server.address() as AddressInfo).port
  const host: FakeHost = {
    url: `http://127.0.0.1:${port}`,
    port,
    requests,
    to: (path) => requests.filter((request) => request.path === path),
    options,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections()
        server.close(() => resolve())
      }),
  }
  return host
}

/** A port on 127.0.0.1 where nothing listens. */
export async function closedPort(): Promise<number> {
  const server = createServer()
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const port = (server.address() as AddressInfo).port
  await new Promise<void>((resolve) => server.close(() => resolve()))
  return port
}
