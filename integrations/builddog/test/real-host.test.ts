// The extension against a real Bark transcription host, with a real speech
// model and real speech. `npm test` runs none of it unless it is asked to:
//
// - BARK_HOST_URL names a host that is already running, such as the Bark
//   desktop app's own server at http://127.0.0.1:48173, or a host on the
//   tailnet. BARK_HOST_TOKEN is its token, when it has one. The test checks
//   that the host speaks protocol 2 and dictates a sentence to it.
// - BARK_HOST_BIN names a `transcription-host` binary, such as
//   target/release/transcription-host from
//   `cargo build --release --manifest-path src-tauri/Cargo.toml --bin transcription-host`.
//   The test starts it on a free port with a pairing password, pairs with it
//   and dictates to it. It needs the Parakeet model in the folder that the
//   host reads (FAIRSPOKEN_MODEL_DIR, else ~/.local/share/fairspoken/models).
//
// Both speak the sentence with macOS's `say`, and are skipped, with the
// reason, when it is missing.

import assert from 'node:assert/strict'
import { spawn, spawnSync, type ChildProcess } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'

import { HOST_PROTOCOL, hello, transcribe } from '../extension/src/protocol'
import { closedPort } from './fake-host'
import { failure, success, world } from './world'

const MODEL = 'parakeet-tdt-0.6b-v3'
const SENTENCE = 'Please deploy the staging branch tomorrow morning.'
const HEARD = /deploy the staging branch tomorrow morning/

const runningUrl = process.env.BARK_HOST_URL?.trim() || null
const runningToken = process.env.BARK_HOST_TOKEN?.trim() || null
const binary = process.env.BARK_HOST_BIN?.trim() || null
const models = process.env.FAIRSPOKEN_MODEL_DIR ?? join(homedir(), '.local', 'share', 'fairspoken', 'models')
const noSay =
  spawnSync('which', ['say']).status === 0 ? false : "no `say` to speak the test's sentence (macOS only)"

function runningSkip(): string | false {
  if (!runningUrl) return 'set BARK_HOST_URL (and BARK_HOST_TOKEN) to test a running host'
  return noSay
}

function binarySkip(): string | false {
  if (!binary) return 'set BARK_HOST_BIN to test a transcription-host binary'
  if (!existsSync(binary)) return `no host at ${binary}`
  if (!existsSync(join(models, MODEL))) return `no ${MODEL} model in ${models}`
  return noSay
}

const skip = binarySkip()
const folder = mkdtempSync(join(tmpdir(), 'bark-real-host-'))
const children: ChildProcess[] = []
after(() => {
  for (const child of children) child.kill('SIGTERM')
  rmSync(folder, { recursive: true, force: true })
})

/** Speaks a sentence into a WAV file of 16 kHz, mono, 16-bit PCM, as BuildDog writes one. */
function speak(sentence: string): { path: string; durationMs: number } {
  const path = join(folder, 'speech.wav')
  const said = spawnSync('say', ['-o', path, '--file-format=WAVE', '--data-format=LEI16@16000', sentence])
  assert.equal(said.status, 0, String(said.stderr))
  return { path, durationMs: 3_000 }
}

/** Starts the host on a free port, with a config file of its own, and answers its port. */
async function startHost(env: Record<string, string> = {}): Promise<number> {
  const port = await closedPort()
  const config = mkdtempSync(join(folder, 'config-'))
  const child = spawn(binary!, [], {
    env: {
      ...process.env,
      FAIRSPOKEN_HOST_ADDR: `127.0.0.1:${port}`,
      FAIRSPOKEN_HOST_CONFIG_PATH: join(config, 'host-config.json'),
      FAIRSPOKEN_HOST_WORKERS: '1',
      FAIRSPOKEN_HOST_MODEL: MODEL,
      FAIRSPOKEN_HOST_UPDATE_CHECKS: '0',
      FAIRSPOKEN_HOST_NAME: 'Test host',
      ...env,
    },
    stdio: 'ignore',
  })
  children.push(child)
  const deadline = Date.now() + 30_000
  while (Date.now() < deadline) {
    if (await hello(`http://127.0.0.1:${port}`, 1_000)) return port
    await new Promise((resolve) => setTimeout(resolve, 250))
  }
  throw new Error('The transcription host did not start within 30 seconds.')
}

test('a running host speaks protocol 2 and transcribes spoken words', { skip: runningSkip(), timeout: 120_000 }, async (t) => {
  const url = runningUrl!
  const answered = await hello(url, 5_000)
  assert.ok(answered, `no Bark host answered at ${url}`)
  t.diagnostic(`hello: ${answered.name}, protocol ${answered.protocol}, version ${answered.serverVersion ?? 'unknown'}`)
  assert.equal(answered.protocol, HOST_PROTOCOL)

  const bark = world({ loopback: [] })
  const view = success(await bark.use(url))
  assert.equal(view.problem, null)
  if (view.needs) {
    assert.ok(runningToken, `the host at ${url} needs its token: set BARK_HOST_TOKEN`)
    assert.equal(success(await bark.token(runningToken)).needs, null)
  }

  const file = speak(SENTENCE)
  const audio = { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
  const dictated = success(await bark.transcribe({ audio, language: 'en', vocabulary: ['staging'] }))
  t.diagnostic(`transcribe answered ${JSON.stringify(dictated)}`)
  assert.match(dictated.text.toLowerCase(), HEARD)

  // The same recording straight through the protocol, to see the whole answer.
  const token = answered.auth === 'none' ? null : runningToken
  const answer = await transcribe(url, token, file.path, { language: 'en', vocabulary: ['staging'] }, 60_000)
  t.diagnostic(`the host answered ${JSON.stringify(answer)}`)
  assert.match(answer.rawText.toLowerCase(), HEARD)
  assert.deepEqual(answer.steps.slice(0, 2), ['transcribe', 'cleanup'])
  assert.equal(answer.text, answer.polishedText ?? answer.cleanedText)
})

test('a host binary pairs, transcribes spoken words and cleans them', { skip, timeout: 180_000 }, async (t) => {
  const port = await startHost({ FAIRSPOKEN_HOST_PAIRING_PASSWORD: 'sesame-42' })
  const bark = world({ loopback: [port] })

  const before = success(await bark.read())
  assert.equal(before.needs, 'password')
  assert.equal(before.host?.polish, true)
  assert.equal(success(await bark.pair('sesame-42')).needs, null)

  const file = speak(SENTENCE)
  const audio = { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
  const answer = success(await bark.transcribe({ audio, language: 'en', vocabulary: ['staging'] }))
  t.diagnostic(`transcribe answered ${JSON.stringify(answer)}`)
  assert.match(answer.text.toLowerCase(), HEARD)
  assert.equal(answer.cleaned, false)

  const polished = success(await bark.polish({ text: 'so um we ship it', before: 'Hi Sam,' }))
  t.diagnostic(`polish answered ${JSON.stringify(polished)}`)
  assert.doesNotMatch(polished.text, /\bum\b/)
})

test('a host binary without its speech model says so', { skip, timeout: 60_000 }, async () => {
  const port = await startHost({ FAIRSPOKEN_MODEL_DIR: mkdtempSync(join(folder, 'models-')) })
  const bark = world({ loopback: [port] })
  const file = speak('Hello.')
  const audio = { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
  assert.equal(failure(await bark.transcribe({ audio })), 'Bark needs its speech model. Open Bark to download it.')
})
