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
import { POLISH_MAX_CHARS, polish, transcribe, vocabularyHints, type PolishRequest } from './protocol'

/** BuildDog waits 120 s for `transcribe`. Everything here ends a little before that. */
const TRANSCRIBE_BUDGET_MS = 110_000
/** The tidy after a transcription runs no model, so it is quick. */
const TIDY_TIMEOUT_MS = 10_000
/** BuildDog waits 30 s for `polish`. */
const POLISH_TIMEOUT_MS = 28_000

/**
 * Whether BuildDog may skip its own cleanup after the host has tidied the
 * text. It may not. The host's tidy takes out fillers and stutters and fixes
 * the capitals that the speech model gets wrong, but it does not turn spoken
 * code into code ("dash dash force" into `--force`), which BuildDog's cleanup
 * does. On text that the host has tidied, BuildDog's other rules find nothing
 * left to do.
 */
const HOST_TIDY_REPLACES_BUILDDOG_CLEANUP = false

/** Where the text goes, for the host's cleanup and polish: BuildDog's chats and terminals are about code. */
const FORMAT = 'code'
const APP_NAME = 'BuildDog'

/**
 * The language for the engine. The host takes a plain language code such as
 * `en` or `de`, or `auto` to detect it, rather than a full BCP 47 tag.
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

      let text: string
      try {
        text = await transcribe(using.url, using.token, audio.path, {
          language: engineLanguage(language),
          hints: vocabularyHints(vocabulary),
          timeoutMs: remaining(),
        })
      } catch (error) {
        throw new Error(explainTranscription(error, using))
      }

      // Without the polish route, or with nothing to tidy, BuildDog's rules do it all.
      const canTidy = using.hello.features.includes('polish') && text.trim() !== '' && text.length <= POLISH_MAX_CHARS
      if (!canTidy) return { text, cleaned: false }
      const request: PolishRequest = {
        text,
        ...(language ? { language } : {}),
        ...(vocabulary && vocabulary.length > 0 ? { vocabulary } : {}),
        format: FORMAT,
        // `tone: "off"` runs the tidy and no model. The model is for `polish`,
        // which BuildDog calls only when the person turned polishing on.
        appContext: { appName: APP_NAME, tone: 'off' },
      }
      try {
        const tidied = await polish(using.url, using.token, request, Math.min(TIDY_TIMEOUT_MS, remaining()))
        return { text: tidied, cleaned: HOST_TIDY_REPLACES_BUILDDOG_CLEANUP }
      } catch {
        // The words were heard; a tidy that failed only leaves them as they came.
        return { text, cleaned: false }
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
