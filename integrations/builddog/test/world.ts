// The extension's worker, activated against the SDK's fake BuildDog, with a
// discovery environment that the test controls: which ports count as this
// computer, what `tailscale status --json` says, and the URL that each
// tailnet machine answers on.

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { getModuleStorage } from '@builddog/extension-sdk'
import { createFakeMainHost, type FakeMainHost } from '@builddog/extension-sdk/testing'

import { registerBark } from '../extension/src/main'
import type { TailscaleNode, TailscaleStatus } from '../extension/src/discovery'
import type { ConnectionView } from '../extension/src/view'
import { manifest } from './manifest'

const folder = mkdtempSync(join(tmpdir(), 'bark-builddog-test-'))
process.on('exit', () => rmSync(folder, { recursive: true, force: true }))

let files = 0

/** A WAV file of 16 kHz, mono, 16-bit PCM silence, as BuildDog writes one. */
export function wavFile(durationMs = 1_000): { path: string; size: number; durationMs: number } {
  const samples = Math.round((16_000 * durationMs) / 1_000)
  const data = samples * 2
  const header = Buffer.alloc(44)
  header.write('RIFF', 0)
  header.writeUInt32LE(36 + data, 4)
  header.write('WAVE', 8)
  header.write('fmt ', 12)
  header.writeUInt32LE(16, 16)
  header.writeUInt16LE(1, 20)
  header.writeUInt16LE(1, 22)
  header.writeUInt32LE(16_000, 24)
  header.writeUInt32LE(32_000, 28)
  header.writeUInt16LE(2, 32)
  header.writeUInt16LE(16, 34)
  header.write('data', 36)
  header.writeUInt32LE(data, 40)
  const path = join(folder, `recording-${(files += 1)}.wav`)
  writeFileSync(path, Buffer.concat([header, Buffer.alloc(data)]))
  return { path, size: 44 + data, durationMs }
}

/** The audio that `transcribe` is handed for a file. */
export function audioOf(file: { path: string; durationMs: number }) {
  return { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
}

/** A tailnet machine for `tailscale status --json`. */
export function node(name: string, extra: Partial<TailscaleNode> = {}): TailscaleNode {
  return { HostName: name, DNSName: '', TailscaleIPs: [], Online: true, OS: 'macOS', UserID: 1, ...extra }
}

export type WorldOptions = {
  /** The ports that count as this computer's 127.0.0.1. */
  loopback: number[]
  /** What `tailscale status --json` answers, or the sentence it fails with. */
  tailnet?: TailscaleStatus | Error
  /** The base URLs that each tailnet machine answers on, by its HostName. */
  urls?: Record<string, string[]>
}

type Answer<T> = { ok: true; result: T } | { ok: false; code: string; message: string }

export type World = {
  fake: FakeMainHost
  /** How many times the worker asked for the tailnet. */
  tailnetReads: number
  options: WorldOptions
  transcribe(params: Record<string, unknown>): Promise<Answer<{ text: string; cleaned?: boolean }>>
  polish(params: Record<string, unknown>): Promise<Answer<{ text: string }>>
  read(): Promise<Answer<ConnectionView>>
  use(address: string | null): Promise<Answer<ConnectionView>>
  pair(password: string): Promise<Answer<ConnectionView>>
  token(token: string): Promise<Answer<ConnectionView>>
  /** What the extension keeps in its storage. */
  stored(key: string): Promise<unknown>
}

export function world(options: WorldOptions): World {
  const fake = createFakeMainHost({ manifest })
  const state: World = {
    fake,
    tailnetReads: 0,
    options,
    transcribe: (params) => fake.methods.read('transcribe' as never, params as never) as never,
    polish: (params) => fake.methods.read('polish' as never, params as never) as never,
    read: () => fake.methods.read('connection.read' as never, {} as never) as never,
    use: (address) => fake.methods.operate('connection.use' as never, { address } as never) as never,
    pair: (password) => fake.methods.operate('connection.pair' as never, { password } as never) as never,
    token: (token) => fake.methods.operate('connection.token' as never, { token } as never) as never,
    stored: async (key) => {
      const answer = await getModuleStorage(fake.host).get({ key })
      return answer.ok && answer.found ? answer.value : undefined
    },
  }
  registerBark(fake.host, {
    loopbackPorts: () => state.options.loopback,
    tailscaleStatus: async () => {
      state.tailnetReads += 1
      const tailnet = state.options.tailnet ?? new Error("Tailscale isn't installed on this computer.")
      if (tailnet instanceof Error) throw tailnet
      return tailnet
    },
    urlsFor: (machine) => state.options.urls?.[machine.HostName ?? ''] ?? [],
    probeTimeoutMs: 500,
    knownHostTimeoutMs: 1_000,
  })
  return state
}

/** The message of a failed answer, or a failure of the test when it succeeded. */
export function failure(answer: Answer<unknown>): string {
  if (answer.ok) throw new Error(`expected a failure, got ${JSON.stringify(answer.result)}`)
  return answer.message
}

/** The result of a successful answer, or a failure of the test when it failed. */
export function success<T>(answer: Answer<T>): T {
  if (!answer.ok) throw new Error(`expected success, got ${answer.code}: ${answer.message}`)
  return answer.result
}
