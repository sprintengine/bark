import { hostname } from 'node:os'

import { speechProviderMethods, type MainHost, type ModuleMethodRegistration } from '@builddog/extension-sdk'

import { Connection, moduleStore } from './connection'
import { defaultEnvironment, type DiscoveryEnvironment } from './discovery'
import { createProvider } from './provider'

// The worker. BuildDog loads this file in Node, as written, on the machine
// that runs BuildDog's server, and calls `activate`.
//
// It serves two kinds of method:
//
// - `transcribe` and `polish`, the speech provider that extension.json
//   declares. Only BuildDog calls them, with a recording that it wrote to a
//   temporary file, or with text to polish.
// - `connection.*`, which the Settings section (src/settings.ts) calls to show
//   the host in use, to pick Automatic or an address, and to pair.

export function activate(studio: MainHost): void {
  registerBark(studio, defaultEnvironment())
}

/** Registers every method, with the discovery environment that tests replace. */
export function registerBark(studio: MainHost, environment: DiscoveryEnvironment): void {
  const connection = new Connection(moduleStore(studio), environment, `BuildDog on ${hostname()}`)
  const provider = createProvider(connection)
  studio.registerMethods({
    ...speechProviderMethods({ transcribe: provider.transcribe, polish: provider.polish }),
    ...connectionMethods(connection),
  })
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

/** An answer for the Settings section: the view, or the sentence that says what went wrong. */
async function answer<T>(run: () => Promise<T>) {
  try {
    return { ok: true as const, result: await run() }
  } catch (error) {
    return { ok: false as const, code: 'bark_failed', message: error instanceof Error ? error.message : String(error) }
  }
}

function connectionMethods(connection: Connection): Record<string, ModuleMethodRegistration> {
  return {
    'connection.read': {
      access: 'read',
      params: () => ({ ok: true, params: {} }),
      handler: () => answer(() => connection.view()),
    },
    'connection.use': {
      access: 'operate',
      params: (value) =>
        isRecord(value) && (value.address === null || (typeof value.address === 'string' && value.address.length <= 2048))
          ? { ok: true, params: { address: value.address } }
          : { ok: false, message: '"address" is an address, or null for Automatic.' },
      handler: (params) => answer(() => connection.use((params as { address: string | null }).address)),
    },
    'connection.pair': {
      access: 'operate',
      params: (value) =>
        isRecord(value) && typeof value.password === 'string' && value.password.length > 0 && value.password.length <= 128
          ? { ok: true, params: { password: value.password } }
          : { ok: false, message: '"password" is the host\'s pairing password.' },
      handler: (params) => answer(() => connection.pair((params as { password: string }).password)),
    },
    'connection.token': {
      access: 'operate',
      params: (value) =>
        isRecord(value) && typeof value.token === 'string' && value.token.trim().length > 0 && value.token.length <= 512
          ? { ok: true, params: { token: value.token } }
          : { ok: false, message: '"token" is the host\'s token.' },
      handler: (params) => answer(() => connection.setToken((params as { token: string }).token)),
    },
  }
}
