// The sentences that a person reads when dictation can't go through Bark.
// BuildDog shows a thrown error's message beside the provider's name, so each
// one says what happened and, where there is something to do, what to do.

import { HOST_PROTOCOL, Refused, Unreachable } from './protocol'

/** The host that a message is about. */
export type HostLabel = { name: string; local: boolean }

export const NOT_RUNNING_HERE = "Bark isn't running on this computer."

/** "Bark on this computer", or "The Bark host on mac-mini". */
function subject(host: HostLabel): string {
  return host.local ? 'Bark on this computer' : `The Bark host on ${host.name}`
}

/** The same, in the middle of a sentence. */
function object(host: HostLabel): string {
  return host.local ? 'Bark on this computer' : `the Bark host on ${host.name}`
}

const sentence = (text: string) => text.trim().replace(/[.\s]+$/, '')

export const words = {
  didNotAnswer: (host: HostLabel) => (host.local ? NOT_RUNNING_HERE : `The Bark host on ${host.name} didn't answer.`),
  nothingOnTailnet: () => "Bark isn't running on this computer, and no Bark host answered on your tailnet.",
  noTailnet: (problem: string) => `${NOT_RUNNING_HERE} ${sentence(problem)}, so no other computer was searched.`,
  addressDidNotAnswer: (address: string) =>
    `No Bark host answered at ${address}. Check the address in Settings, under Bark.`,
  /** The host speaks another version of the protocol, or names none. */
  otherProtocol: (host: HostLabel, protocol: number | null) =>
    protocol !== null && protocol > HOST_PROTOCOL
      ? `${subject(host)} is newer than this Bark extension. Update the extension in BuildDog.`
      : `${subject(host)} needs an update before BuildDog can use it.`,
  needsPassword: (host: HostLabel) => `Enter the pairing password for ${object(host)} in Settings, under Bark.`,
  needsToken: (host: HostLabel) => `Enter the token for ${object(host)} in Settings, under Bark.`,
  tokenRejected: (host: HostLabel) => `${subject(host)} no longer takes the saved token. Pair again in Settings, under Bark.`,
  tooLong: (host: HostLabel, seconds: number | null) =>
    seconds === null
      ? `This recording is longer than ${object(host)} takes.`
      : `This recording is longer than the ${seconds} seconds that ${object(host)} takes.`,
  busyWithRecordings: (host: HostLabel) => `${subject(host)} is busy with other recordings. Try again in a moment.`,
  busy: (host: HostLabel) => `${subject(host)} is busy. Try again in a moment.`,
  noModel: (host: HostLabel) =>
    host.local
      ? 'Bark needs its speech model. Open Bark to download it.'
      : `The Bark host on ${host.name} has no speech model yet. Install one from its dashboard.`,
  tooSlow: (host: HostLabel) => `${subject(host)} took too long to answer.`,
  unreadable: (host: HostLabel) => `${subject(host)} couldn't read this recording.`,
  couldNotTranscribe: (host: HostLabel, detail: string) =>
    detail
      ? `${subject(host)} couldn't transcribe this recording: ${sentence(detail)}.`
      : `${subject(host)} couldn't transcribe this recording.`,
  answered: (host: HostLabel, status: number) => `${subject(host)} answered with an error (${status}).`,
  textTooLong: () => 'This text is longer than Bark can polish.',
  couldNotPolish: (host: HostLabel) => `${subject(host)} couldn't polish this text.`,
  wrongPassword: () => 'That password is wrong.',
  pairingDisabled: () => 'This host has no pairing password. Enter its token instead.',
  tooManyAttempts: (minutes: number) =>
    `Too many wrong passwords. Try again in ${minutes} minute${minutes === 1 ? '' : 's'}.`,
  wrongToken: () => 'That token is wrong.',
  takesToken: () => 'This host takes a token, not a password.',
  needsNothing: () => 'This host needs no password or token.',
}

/** The host's words for a missing model, from the worker or the engine. */
const MODEL_MISSING = /model files are missing|is not installed on this host|engine is unavailable/i

/** The sentence for a failed transcription. */
export function explainTranscription(error: unknown, host: HostLabel): string {
  if (error instanceof Unreachable) return error.timedOut ? words.tooSlow(host) : words.didNotAnswer(host)
  if (!(error instanceof Refused)) return words.couldNotTranscribe(host, error instanceof Error ? error.message : '')
  switch (error.status) {
    case 401:
      return words.tokenRejected(host)
    case 413: {
      const seconds = /maximum of (\d+) seconds/i.exec(error.detail)?.[1]
      return words.tooLong(host, seconds === undefined ? null : Number(seconds))
    }
    case 429:
      return words.busyWithRecordings(host)
    case 503:
      return words.busy(host)
    case 400:
      return words.unreadable(host)
    case 500:
      if (MODEL_MISSING.test(error.detail)) return words.noModel(host)
      return words.couldNotTranscribe(host, error.detail.slice(0, 160))
    default:
      return words.answered(host, error.status)
  }
}

/** The sentence for a failed polish. */
export function explainPolish(error: unknown, host: HostLabel): string {
  if (error instanceof Unreachable) return error.timedOut ? words.tooSlow(host) : words.didNotAnswer(host)
  if (!(error instanceof Refused)) return words.couldNotPolish(host)
  switch (error.status) {
    case 401:
      return words.tokenRejected(host)
    case 413:
      return words.textTooLong()
    case 429:
    case 503:
      return words.busy(host)
    default:
      return words.couldNotPolish(host)
  }
}

/** The sentence for a failed pairing. */
export function explainPairing(error: unknown, host: HostLabel): string {
  if (error instanceof Unreachable) return words.didNotAnswer(host)
  if (!(error instanceof Refused)) return error instanceof Error ? error.message : String(error)
  switch (error.status) {
    case 401:
      return words.wrongPassword()
    case 404:
      return words.pairingDisabled()
    case 429: {
      const seconds = typeof error.body.retryAfterSeconds === 'number' ? error.body.retryAfterSeconds : 600
      return words.tooManyAttempts(Math.max(1, Math.ceil(seconds / 60)))
    }
    case 503:
      return words.busy(host)
    default:
      return words.answered(host, error.status)
  }
}
