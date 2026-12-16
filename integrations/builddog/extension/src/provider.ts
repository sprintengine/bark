// The speech provider itself: `transcribe` and `polish`, as BuildDog calls
// them (the SDK guide's speech-providers topic).

import type {
  SpeechPolishParams,
  SpeechPolishResult,
  SpeechTranscribeParams,
  SpeechTranscribeResult,
} from '@builddog/extension-sdk'

import type { Connection } from './connection'
import { explainPolish, explainTranscription, words } from './messages'
import {
  MAX_HINTS,
  POLISH_MAX_CHARS,
  dictionaryTerms,
  polish,
  transcribe,
  type PolishRequest,
  type TranscriptionOptions,
} from './protocol'

/** BuildDog waits 120 s for `transcribe`. Everything here ends a little before that. */
const TRANSCRIBE_BUDGET_MS = 110_000
/** BuildDog waits 30 s for `polish`. */
const POLISH_TIMEOUT_MS = 28_000

/**
 * Whether BuildDog may skip its own cleanup after the host has cleaned the
 * text. It may not. The host's cleanup is Bark's default style for prose,
 * while BuildDog's cleanup is tuned for its chats and terminals. On text that
 * the host has cleaned, BuildDog's rules find little left to do.
 */
const HOST_CLEANUP_REPLACES_BUILDDOG_CLEANUP = false

/** Where the text goes, for the host's polish: BuildDog's chats and terminals are about code. */
const FORMAT = 'code'
const APP_NAME = 'BuildDog'

/**
 * The language for the host. The host hands it to the speech model as it is,
 * and the speech models take a plain language code such as `en` or `de`, or
 * `auto` to detect it, rather than a full BCP 47 tag such as `de-CH`.
 */
export function engineLanguage(tag: string | undefined): string {
  const primary = tag?.split('-')[0]?.toLowerCase()
  return primary || 'auto'
}

export type Provider = {
  transcribe(params: SpeechTranscribeParams): Promise<SpeechTranscribeResult>
  polish(params: SpeechPolishParams): Promise<SpeechPolishResult>
}

export function createProvider(connection: Connection): Provider {
  // `polish` is not told the language, but BuildDog calls it straight after
  // `transcribe` for the same dictation, so the language from that call is
  // the one that was spoken.
  let lastLanguage: string | undefined

  return {
    async transcribe({ audio, language, vocabulary }) {
      const started = Date.now()
      const remaining = () => TRANSCRIBE_BUDGET_MS - (Date.now() - started)
      const using = await connection.resolve()
      connection.requireAccess(using)
      lastLanguage = language

      // The dictionary goes as `vocabulary`, which the host writes in where the
      // text sounds like a term. Its first terms also go as `vocabularyHints`,
      // which prime the speech model. The Swift host, which Bark's Mac apps
      // run, primes it with the hints only, so without them it would not hear
      // the terms.
      const terms = dictionaryTerms(vocabulary)
      const options: TranscriptionOptions = {
        language: engineLanguage(language),
        ...(terms.length > 0 ? { vocabulary: terms, vocabularyHints: terms.slice(0, MAX_HINTS) } : {}),
      }
      // The host cleans the text itself, so no `/v1/polish` call follows. The
      // request leaves `polish` off: BuildDog asks for polish separately,
      // through `polish` below, and only when the person turned it on.
      try {
        const answer = await transcribe(using.url, using.token, audio.path, options, remaining())
        return { text: answer.text, cleaned: HOST_CLEANUP_REPLACES_BUILDDOG_CLEANUP }
      } catch (error) {
        throw new Error(explainTranscription(error, using))
      }
    },

    async polish({ text, before, after, vocabulary }) {
      const using = await connection.resolve()
      connection.requireAccess(using)
      // A host without the polish route leaves the text as BuildDog cleaned it.
      if (!using.hello.features.includes('polish') || text.trim() === '') return { text }
      if (text.length > POLISH_MAX_CHARS) throw new Error(words.textTooLong())
      const request: PolishRequest = {
        text,
        ...(lastLanguage ? { language: lastLanguage } : {}),
        ...(vocabulary && vocabulary.length > 0 ? { vocabulary } : {}),
        format: FORMAT,
        appContext: { appName: APP_NAME },
        ...(before ? { surroundingText: before } : {}),
        ...(after ? { afterText: after } : {}),
      }
      try {
        return { text: await polish(using.url, using.token, request, POLISH_TIMEOUT_MS) }
      } catch (error) {
        throw new Error(explainPolish(error, using))
      }
    },
  }
}
