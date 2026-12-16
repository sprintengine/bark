// Finding a Bark host, as the "Client discovery" section of PROTOCOL.md
// describes it: hosts on this computer at 127.0.0.1, then the machines on the
// person's tailnet, which the Tailscale CLI lists. Each candidate is asked
// for `GET /v1/hello`, and the first one in order that answers as a Bark
// host that speaks this extension's protocol wins.

import { spawn } from 'node:child_process'
import { existsSync, readFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { delimiter, join } from 'node:path'

import { DEFAULT_PORT, hello, speaksProtocol, type Hello } from './protocol'

/** One machine to ask, with its base URLs in the order to try them. */
export type Candidate = {
  /** The machine's name, as the person knows it. */
  machine: string
  urls: string[]
  /** The machine is this computer. */
  local: boolean
}

/** A host that answered. */
export type Found = {
  url: string
  machine: string
  local: boolean
  hello: Hello
}

/** A machine in `tailscale status --json`. */
export type TailscaleNode = {
  HostName?: string
  DNSName?: string
  TailscaleIPs?: string[] | null
  Online?: boolean
  OS?: string
  UserID?: number
  Tags?: string[] | null
  /** A machine that another tailnet shared with this one. */
  ShareeNode?: boolean
}

export type TailscaleStatus = {
  BackendState?: string
  Self?: TailscaleNode | null
  Peer?: Record<string, TailscaleNode> | null
}

/** What discovery reads from the world, so that tests can stand in for it. */
export type DiscoveryEnvironment = {
  /** The ports to ask on 127.0.0.1, in order. */
  loopbackPorts(): number[]
  /** The tailnet as the Tailscale CLI reports it. Rejects with a sentence when Tailscale can't be used. */
  tailscaleStatus(): Promise<TailscaleStatus>
  /** The base URLs to try for a machine on the tailnet, in order. */
  urlsFor(node: TailscaleNode): string[]
  /** How long one probe waits for an answer while searching. */
  probeTimeoutMs: number
  /** How long a probe of a host that was chosen before waits: it may be across the tailnet. */
  knownHostTimeoutMs: number
}

const MAX_PARALLEL_PROBES = 32

// ── Hosts on this computer ──────────────────────────────────────────────────

/**
 * The ports to ask on 127.0.0.1: the default port first, then the port that
 * Bark Server on macOS saved in its host-config.json, for a release and a
 * development build.
 */
export function defaultLoopbackPorts(): number[] {
  const ports = [DEFAULT_PORT]
  if (process.platform === 'darwin') {
    for (const bundle of ['ie.fairspoken.server', 'ie.fairspoken.server.dev']) {
      const path = join(homedir(), 'Library', 'Application Support', bundle, 'host-config.json')
      try {
        const config = JSON.parse(readFileSync(path, 'utf8')) as { port?: unknown }
        const port = config.port
        if (typeof port === 'number' && Number.isInteger(port) && port > 0 && port < 65_536) ports.push(port)
      } catch {
        // No Bark Server here, or its file is unreadable: the default port still stands.
      }
    }
  }
  return [...new Set(ports)]
}

export function loopbackCandidates(ports: readonly number[]): Candidate[] {
  return ports.map((port) => ({ machine: 'this computer', urls: [`http://127.0.0.1:${port}`], local: true }))
}

// ── The tailnet ─────────────────────────────────────────────────────────────

const PHONES_AND_TVS = new Set(['ios', 'android', 'tvos'])

function dnsName(node: TailscaleNode): string | null {
  const name = (node.DNSName ?? '').replace(/\.$/, '')
  return name || null
}

function ipv4(node: TailscaleNode): string | null {
  return (node.TailscaleIPs ?? []).find((ip) => /^\d{1,3}(?:\.\d{1,3}){3}$/.test(ip)) ?? null
}

/** The human name of a machine, else the first label of its MagicDNS name. */
export function machineName(node: TailscaleNode): string {
  const name = (node.HostName ?? '').trim()
  if (name) return name
  return (dnsName(node) ?? '').split('.')[0] ?? ''
}

/**
 * Whether a peer may be chosen without the person naming it. Automatic sends
 * the person's voice to the machine that it picks, so it keeps to machines
 * that the person owns and the tailnet's own tagged servers. A machine that
 * another tailnet shared in, or one that belongs to a colleague, is used only
 * when the person types its address.
 */
function isOwnPeer(peer: TailscaleNode, self: TailscaleNode | null | undefined): boolean {
  if (peer.ShareeNode) return false
  if ((peer.Tags ?? []).length > 0) return true
  if (self?.UserID === undefined || peer.UserID === undefined) return true
  return peer.UserID === self.UserID
}

/**
 * A machine's MagicDNS name over HTTPS and plain HTTP (a host published with
 * `tailscale serve`), then its IPv4 address on the default port (a host bound
 * to its tailnet address).
 */
export function nodeUrls(node: TailscaleNode): string[] {
  const urls: string[] = []
  const dns = dnsName(node)
  if (dns) urls.push(`https://${dns}`, `http://${dns}`)
  const ip = ipv4(node)
  if (ip) urls.push(`http://${ip}:${DEFAULT_PORT}`)
  return urls
}

/**
 * This computer's own tailnet entry, then each online peer that is not a
 * phone or a TV, by name, each with the URLs that `urlsFor` gives it.
 */
export function tailnetCandidates(
  status: TailscaleStatus,
  urlsFor: (node: TailscaleNode) => string[] = nodeUrls,
): Candidate[] {
  const candidates: Candidate[] = []
  const self = status.Self
  if (self) {
    const urls = urlsFor(self)
    if (urls.length > 0) candidates.push({ machine: machineName(self), urls, local: true })
  }
  const peers = Object.values(status.Peer ?? {})
    .filter((peer) => peer.Online === true && !PHONES_AND_TVS.has((peer.OS ?? '').toLowerCase()))
    .filter((peer) => isOwnPeer(peer, self))
    .sort((a, b) => machineName(a).toLowerCase().localeCompare(machineName(b).toLowerCase()))
  for (const peer of peers) {
    const urls = urlsFor(peer)
    if (urls.length > 0) candidates.push({ machine: machineName(peer), urls, local: false })
  }
  return candidates
}

/** The machines on the tailnet that are this computer, for when only a host here may be used. */
export function selfCandidates(
  status: TailscaleStatus,
  urlsFor: (node: TailscaleNode) => string[] = nodeUrls,
): Candidate[] {
  return tailnetCandidates({ ...status, Peer: null }, urlsFor)
}

const NOT_INSTALLED = "Tailscale isn't installed on this computer."
const NOT_RUNNING = "Tailscale isn't running on this computer."

/** `tailscale` on PATH, then where the desktop apps install it. A worker's PATH is often short. */
export function findTailscale(): string | null {
  const file = process.platform === 'win32' ? 'tailscale.exe' : 'tailscale'
  const onPath = (process.env.PATH ?? '')
    .split(delimiter)
    .filter(Boolean)
    .map((dir) => join(dir, file))
  const fixed =
    process.platform === 'darwin'
      ? ['/Applications/Tailscale.app/Contents/MacOS/Tailscale', '/usr/local/bin/tailscale', '/opt/homebrew/bin/tailscale']
      : process.platform === 'win32'
        ? [join(process.env.ProgramFiles ?? 'C:\\Program Files', 'Tailscale', 'tailscale.exe')]
        : ['/usr/bin/tailscale', '/usr/local/bin/tailscale']
  return [...onPath, ...fixed].find((path) => existsSync(path)) ?? null
}

/** Reads what `tailscale status --json` printed. It prints JSON even when it is not connected. */
export function interpretStatus(stdout: string, stderr: string): TailscaleStatus {
  let status: TailscaleStatus
  try {
    status = JSON.parse(stdout) as TailscaleStatus
  } catch {
    throw new Error(stderr.trim() ? `${NOT_RUNNING} (${stderr.trim()})` : NOT_RUNNING)
  }
  switch (status.BackendState) {
    case 'Running':
      return status
    case 'NeedsLogin':
      throw new Error('Tailscale is signed out on this computer.')
    case 'NeedsMachineAuth':
      throw new Error("This computer is waiting for approval in your tailnet's admin console.")
    case 'Stopped':
      throw new Error('Tailscale is turned off on this computer.')
    case 'Starting':
    case 'NoState':
      throw new Error('Tailscale is still starting on this computer.')
    default:
      throw new Error(NOT_RUNNING)
  }
}

/** Runs `tailscale status --json`, giving up after five seconds so that a stuck service never stalls dictation. */
export function readTailscaleStatus(timeoutMs = 5_000): Promise<TailscaleStatus> {
  const cli = findTailscale()
  if (!cli) return Promise.reject(new Error(NOT_INSTALLED))
  return new Promise<TailscaleStatus>((resolve, reject) => {
    const child = spawn(cli, ['status', '--json'], { stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true })
    let stdout = ''
    let stderr = ''
    child.stdout.setEncoding('utf8').on('data', (chunk: string) => (stdout += chunk))
    child.stderr.setEncoding('utf8').on('data', (chunk: string) => (stderr += chunk))
    const timer = setTimeout(() => {
      child.kill()
      reject(new Error("Tailscale didn't answer in time."))
    }, timeoutMs)
    child.on('error', () => {
      clearTimeout(timer)
      reject(new Error(NOT_INSTALLED))
    })
    child.on('close', () => {
      clearTimeout(timer)
      try {
        resolve(interpretStatus(stdout, stderr))
      } catch (error) {
        reject(error as Error)
      }
    })
  })
}

// ── A typed address ─────────────────────────────────────────────────────────

export type TypedAddress = { kind: 'url'; url: string } | { kind: 'name'; host: string; port: number | null }

/** Reads what the person typed: a URL, a machine name, or `name:port`. Throws a sentence when it is none of them. */
export function parseTypedAddress(input: string): TypedAddress {
  const typed = input.trim().replace(/\/+$/, '')
  if (!typed) throw new Error("Type the host's machine name, or name:port.")
  if (/^https?:\/\//i.test(typed)) {
    let url: URL
    try {
      url = new URL(typed)
    } catch {
      throw new Error(`${typed} isn't a valid address.`)
    }
    if (!url.hostname) throw new Error(`${typed} has no host name.`)
    return { kind: 'url', url: typed }
  }
  let host = typed
  let port: number | null = null
  const colon = typed.lastIndexOf(':')
  if (colon > 0 && !typed.slice(0, colon).includes(':')) {
    const digits = typed.slice(colon + 1)
    const parsed = Number(digits)
    if (!/^\d+$/.test(digits) || parsed < 1 || parsed > 65_535) throw new Error(`${digits} isn't a port number.`)
    host = typed.slice(0, colon)
    port = parsed
  }
  host = host.replace(/\.$/, '')
  if (!host || !/^[A-Za-z0-9._-]+$/.test(host))
    throw new Error(`${typed} isn't a machine name. Type a name such as mac-mini, or mac-mini:8080.`)
  return { kind: 'name', host, port }
}

const LOOPBACK_HOSTS = /^(?:localhost|127(?:\.\d{1,3}){3}|\[::1\]|::1)$/i

/** Whether an address names this computer. */
export function isLoopbackHost(hostname: string): boolean {
  return LOOPBACK_HOSTS.test(hostname)
}

/** The full MagicDNS name of a machine that the person typed by its short name, when the CLI knows it. */
export function magicDnsName(status: TailscaleStatus, name: string): string | null {
  const wanted = name.toLowerCase()
  for (const node of [status.Self, ...Object.values(status.Peer ?? {})]) {
    if (!node) continue
    const dns = dnsName(node)
    if ((node.HostName ?? '').toLowerCase() === wanted || dns?.split('.')[0]?.toLowerCase() === wanted) return dns
  }
  return null
}

/**
 * The URLs to try for a typed address, the way a scan tries a peer. A bare
 * name is tried over HTTPS only under its full MagicDNS name, because the
 * certificate that `tailscale serve` gets names only that.
 */
export function typedCandidate(address: TypedAddress, fullName: string | null, port = DEFAULT_PORT): Candidate {
  if (address.kind === 'url') {
    const hostname = new URL(address.url).hostname
    return { machine: hostname, urls: [address.url], local: isLoopbackHost(hostname) }
  }
  const httpsHost = fullName ?? (address.host.includes('.') ? address.host : null)
  const urls: string[] = []
  if (address.port !== null) {
    if (httpsHost) urls.push(`https://${httpsHost}:${address.port}`)
    urls.push(`http://${address.host}:${address.port}`)
  } else {
    if (httpsHost) urls.push(`https://${httpsHost}`)
    urls.push(`http://${address.host}`, `http://${address.host}:${port}`)
  }
  return { machine: address.host, urls, local: isLoopbackHost(address.host) }
}

// ── Probing ─────────────────────────────────────────────────────────────────

/** Tries a candidate's URLs in order and answers the first that is a Bark host. */
async function probeCandidate(candidate: Candidate, timeoutMs: number): Promise<Found | null> {
  for (const url of candidate.urls) {
    const answer = await hello(url, timeoutMs)
    if (answer) return { url, machine: candidate.machine, local: candidate.local, hello: answer }
  }
  return null
}

/**
 * Asks every candidate at once (at most 32 at a time) and answers the first
 * one in the list's order that is a Bark host that speaks this extension's
 * protocol. It answers as soon as that is known, without waiting for the
 * candidates after it. When no host speaks the protocol, it answers the first
 * host that speaks another one, so that the caller can say that it needs an
 * update.
 */
export async function firstAnswering(candidates: readonly Candidate[], timeoutMs: number): Promise<Found | null> {
  const results: Array<Promise<Found | null>> = []
  const slots: Array<() => void> = []
  let running = 0
  const acquire = (): Promise<void> => {
    if (running < MAX_PARALLEL_PROBES) {
      running += 1
      return Promise.resolve()
    }
    return new Promise<void>((resolve) =>
      slots.push(() => {
        running += 1
        resolve()
      }),
    )
  }
  const release = () => {
    running -= 1
    slots.shift()?.()
  }
  for (const candidate of candidates) {
    results.push(
      acquire().then(async () => {
        try {
          return await probeCandidate(candidate, timeoutMs)
        } finally {
          release()
        }
      }),
    )
  }
  let other: Found | null = null
  for (const result of results) {
    const found = await result
    if (found && speaksProtocol(found.hello)) return found
    other ??= found
  }
  return other
}

/** The environment that BuildDog's worker runs in. */
export function defaultEnvironment(): DiscoveryEnvironment {
  return {
    loopbackPorts: defaultLoopbackPorts,
    tailscaleStatus: () => readTailscaleStatus(),
    urlsFor: nodeUrls,
    probeTimeoutMs: 1_500,
    knownHostTimeoutMs: 4_000,
  }
}
