// Which Bark host dictation goes to, and the token that it needs.
//
// The person picks Automatic (the default) or types an address in Settings.
// Automatic asks 127.0.0.1 first, then the machines on the tailnet, and
// remembers the first host that answers. From then on that host is used.
//
// The voice only ever moves towards this computer. When a remembered host on
// another machine goes away, Automatic may switch to a host on this computer,
// but never to a different machine: the person is told that the host didn't
// answer, and "Search again" in Settings is how they move to another one.
//
// Tokens are kept in the extension's own storage, keyed by the host's URL.
// BuildDog's secret broker would keep a token out of the extension's reach,
// but it sends a secret only to an https origin and only with a text body. A
// host on this computer is at http://127.0.0.1, and a recording is a stream
// of bytes, so the broker can carry neither. The token guards a host that
// keeps the same token in its own config file in the same person's account.
// It never goes into a Settings value, a log line, or an answer to a window.
//
// A host must speak the protocol version that this extension speaks. Automatic
// passes over a host that speaks another one while it looks for a host that
// does, and when it finds none, it says which host needs an update. A host
// that the person typed, or the one that was remembered, is never passed over:
// the person is told that it needs an update.

import { getModuleStorage, type MainHost } from '@builddog/extension-sdk'

import {
  firstAnswering,
  loopbackCandidates,
  magicDnsName,
  parseTypedAddress,
  selfCandidates,
  tailnetCandidates,
  typedCandidate,
  type DiscoveryEnvironment,
  type Found,
} from './discovery'
import { explainPairing, words, type HostLabel } from './messages'
import { accepts, hello, pair, speaksProtocol, type Hello } from './protocol'
import type { ConnectionView } from './view'

/** The extension's own key-value store. */
export type Store = {
  get(key: string): Promise<unknown>
  set(key: string, value: unknown): Promise<void>
  delete(key: string): Promise<void>
}

/** BuildDog's storage for this extension (`storage:own`). */
export function moduleStore(studio: MainHost): Store {
  const storage = getModuleStorage(studio)
  const failed = (message: string) => new Error(`BuildDog couldn't read or save Bark's settings: ${message}`)
  return {
    async get(key) {
      const answer = await storage.get({ key })
      if (!answer.ok) throw failed(answer.message)
      return answer.found ? answer.value : undefined
    },
    async set(key, value) {
      const answer = await storage.set({ key, value })
      if (!answer.ok) throw failed(answer.message)
    },
    async delete(key) {
      const answer = await storage.delete({ key })
      if (!answer.ok) throw failed(answer.message)
    },
  }
}

/** The host that was chosen, as it is kept. */
type Remembered = {
  url: string
  machine: string
  name: string
  local: boolean
  /** The address it was found for, or null for Automatic. A change of address forgets it. */
  foundFor: string | null
}

/** The host that a call goes to. */
export type Using = HostLabel & {
  url: string
  hello: Hello
  /** The token to send, or null when the host needs none or none is saved. */
  token: string | null
}

const ADDRESS = 'address'
const HOST = 'host'
const TOKENS = 'tokens'

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

function asRemembered(value: unknown): Remembered | null {
  if (!isRecord(value)) return null
  const { url, machine, name, local, foundFor } = value
  if (typeof url !== 'string' || typeof machine !== 'string' || typeof name !== 'string') return null
  if (typeof local !== 'boolean' || (foundFor !== null && typeof foundFor !== 'string')) return null
  return { url, machine, name, local, foundFor }
}

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error))

export class Connection {
  readonly #store: Store
  readonly #env: DiscoveryEnvironment
  readonly #clientName: string

  constructor(store: Store, env: DiscoveryEnvironment, clientName: string) {
    this.#store = store
    this.#env = env
    this.#clientName = clientName
  }

  /** The address that the person typed, or null for Automatic. */
  async address(): Promise<string | null> {
    const value = await this.#store.get(ADDRESS)
    return typeof value === 'string' && value.trim() ? value.trim() : null
  }

  /**
   * The host to use now. Throws a sentence for the person when there is none:
   * nothing answered, or the remembered host on another machine went away.
   */
  async resolve(): Promise<Using> {
    const address = await this.address()
    const remembered = asRemembered(await this.#store.get(HOST))
    if (remembered && remembered.foundFor === address) {
      const timeout = remembered.local ? this.#env.probeTimeoutMs : this.#env.knownHostTimeoutMs
      const answer = await hello(remembered.url, timeout)
      if (answer && speaksProtocol(answer)) return this.#using({ ...remembered, hello: answer })
      // It went away, or it can't be used. Under Automatic, a host on this
      // computer may take its place, since the voice then stays here. No other
      // machine may.
      if (address === null) {
        const here = await this.#searchThisComputer()
        if (here && speaksProtocol(here.hello)) return this.#remember(here, null)
      }
      throw new Error(answer ? words.otherProtocol(remembered, answer.protocol) : words.didNotAnswer(remembered))
    }

    if (address !== null) {
      const found = await this.#probeAddress(address)
      if (!found) throw new Error(words.addressDidNotAnswer(address))
      return this.#remember(found, address)
    }

    const here = await firstAnswering(loopbackCandidates(this.#env.loopbackPorts()), this.#env.probeTimeoutMs)
    if (here && speaksProtocol(here.hello)) return this.#remember(here, null)
    let status
    try {
      status = await this.#env.tailscaleStatus()
    } catch (error) {
      if (here) return this.#remember(here, null)
      throw new Error(words.noTailnet(messageOf(error)))
    }
    const found = await firstAnswering(tailnetCandidates(status, this.#env.urlsFor), this.#env.probeTimeoutMs)
    // `#remember` says that a host which speaks another protocol needs an update.
    const best = found && speaksProtocol(found.hello) ? found : (here ?? found)
    if (!best) throw new Error(words.nothingOnTailnet())
    return this.#remember(best, null)
  }

  /** Throws the sentence that tells the person to pair, when the host needs a token that isn't saved. */
  requireAccess(using: Using): void {
    if (using.hello.auth === 'none' || using.token) return
    throw new Error(using.hello.auth === 'password' ? words.needsPassword(using) : words.needsToken(using))
  }

  /** What the Settings section shows. Never throws. */
  async view(): Promise<ConnectionView> {
    let address: string | null = null
    let using: Using
    try {
      address = await this.address()
      using = await this.resolve()
    } catch (error) {
      return { address, host: null, needs: null, problem: messageOf(error) }
    }
    const host = {
      name: using.name,
      local: using.local,
      url: using.url,
      polish: using.hello.features.includes('polish'),
    }
    const auth = using.hello.auth
    if (auth === 'none') return { address, host, needs: null, problem: null }
    if (!using.token) return { address, host, needs: auth, problem: null }
    let accepted = true
    try {
      accepted = await accepts(using.url, using.token)
    } catch {
      // A check that failed is no verdict on the token; the next dictation says what is wrong.
    }
    return accepted
      ? { address, host, needs: null, problem: null }
      : { address, host, needs: auth, problem: words.tokenRejected(using) }
  }

  /** Use Automatic (null) or an address, forget the host that was chosen, and look again. */
  async use(input: string | null): Promise<ConnectionView> {
    const address = input?.trim() || null
    if (address !== null) parseTypedAddress(address)
    if (address === null) await this.#store.delete(ADDRESS)
    else await this.#store.set(ADDRESS, address)
    await this.#store.delete(HOST)
    return this.view()
  }

  /** Trade the pairing password for the host's token, and keep the token. */
  async pair(password: string): Promise<ConnectionView> {
    const using = await this.resolve()
    if (using.hello.auth === 'token') throw new Error(words.takesToken())
    if (using.hello.auth === 'none') throw new Error(words.needsNothing())
    let token: string | null
    try {
      token = await pair(using.url, password, this.#clientName)
    } catch (error) {
      throw new Error(explainPairing(error, using))
    }
    if (token) await this.#saveToken(using.url, token)
    return this.view()
  }

  /** Keep a token that the person pasted, once the host has taken it. */
  async setToken(token: string): Promise<ConnectionView> {
    const using = await this.resolve()
    if (using.hello.auth === 'none') throw new Error(words.needsNothing())
    let taken: boolean
    try {
      taken = await accepts(using.url, token.trim())
    } catch (error) {
      throw new Error(explainPairing(error, using))
    }
    if (!taken) throw new Error(words.wrongToken())
    await this.#saveToken(using.url, token.trim())
    return this.view()
  }

  async #tokens(): Promise<Record<string, string>> {
    const value = await this.#store.get(TOKENS)
    if (!isRecord(value)) return {}
    return Object.fromEntries(
      Object.entries(value).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
    )
  }

  async #saveToken(url: string, token: string): Promise<void> {
    await this.#store.set(TOKENS, { ...(await this.#tokens()), [url]: token })
  }

  async #using(found: Found | (Remembered & { hello: Hello })): Promise<Using> {
    const token = found.hello.auth === 'none' ? null : ((await this.#tokens())[found.url] ?? null)
    return { url: found.url, name: found.hello.name || found.machine, local: found.local, hello: found.hello, token }
  }

  /** Remembers a host and answers it, or throws when it speaks another protocol. */
  async #remember(found: Found, foundFor: string | null): Promise<Using> {
    if (!speaksProtocol(found.hello))
      throw new Error(words.otherProtocol({ name: found.hello.name || found.machine, local: found.local }, found.hello.protocol))
    const using = await this.#using(found)
    const remembered: Remembered = { url: found.url, machine: found.machine, name: using.name, local: found.local, foundFor }
    await this.#store.set(HOST, remembered)
    return using
  }

  /** A host on this computer: on 127.0.0.1, or on this computer's own tailnet address. */
  async #searchThisComputer(): Promise<Found | null> {
    const here = await firstAnswering(loopbackCandidates(this.#env.loopbackPorts()), this.#env.probeTimeoutMs)
    if (here && speaksProtocol(here.hello)) return here
    try {
      const status = await this.#env.tailscaleStatus()
      return (await firstAnswering(selfCandidates(status, this.#env.urlsFor), this.#env.probeTimeoutMs)) ?? here
    } catch {
      return here
    }
  }

  async #probeAddress(address: string): Promise<Found | null> {
    const typed = parseTypedAddress(address)
    let fullName: string | null = null
    if (typed.kind === 'name' && !typed.host.includes('.')) {
      try {
        fullName = magicDnsName(await this.#env.tailscaleStatus(), typed.host)
      } catch {
        // Without Tailscale the name is tried over plain HTTP only.
      }
    }
    const candidate = typedCandidate(typed, fullName)
    return firstAnswering([candidate], this.#env.knownHostTimeoutMs)
  }
}
