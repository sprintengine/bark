// The extension against a real transcription host built from this
// repository, with a real speech model and real speech. It is skipped, with
// the reason, when this machine lacks any of them:
//
// - the host: target/release/transcription-host, from
//   `cargo build --release --manifest-path src-tauri/Cargo.toml --bin transcription-host`,
//   or the binary that BARK_HOST_BIN names;
// - the Parakeet model, in the folder that the host reads (FAIRSPOKEN_MODEL_DIR,
//   else ~/.local/share/fairspoken/models);
// - macOS's `say`, which speaks the sentence that the test dictates.

import assert from 'node:assert/strict'
import { spawn, spawnSync, type ChildProcess } from 'node:child_process'
import { existsSync, mkdtempSync, rmSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, test } from 'node:test'
import { fileURLToPath } from 'node:url'

import { hello } from '../extension/src/protocol'
import { closedPort } from './fake-host'
import { failure, success, world } from './world'

const MODEL = 'parakeet-tdt-0.6b-v3'
const repo = fileURLToPath(new URL('../../..', import.meta.url))
const binary = process.env.BARK_HOST_BIN ?? join(repo, 'target', 'release', 'transcription-host')
const models = process.env.FAIRSPOKEN_MODEL_DIR ?? join(homedir(), '.local', 'share', 'fairspoken', 'models')

function skipReason(): string | false {
  if (!existsSync(binary))
    return `no host at ${binary}: build it with cargo build --release --manifest-path src-tauri/Cargo.toml --bin transcription-host`
  if (!existsSync(join(models, MODEL))) return `no ${MODEL} model in ${models}`
  if (spawnSync('which', ['say']).status !== 0) return "no `say` to speak the test's sentence (macOS only)"
  return false
}

const skip = skipReason()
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
  const child = spawn(binary, [], {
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

test('a real host pairs, transcribes spoken words and tidies them', { skip, timeout: 180_000 }, async (t) => {
  const port = await startHost({ FAIRSPOKEN_HOST_PAIRING_PASSWORD: 'sesame-42' })
  const bark = world({ loopback: [port] })

  const before = success(await bark.read())
  assert.equal(before.needs, 'password')
  assert.equal(before.host?.polish, true)
  assert.equal(success(await bark.pair('sesame-42')).needs, null)

  const file = speak('Please deploy the staging branch tomorrow morning.')
  const audio = { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
  const answer = success(await bark.transcribe({ audio, language: 'en', vocabulary: ['staging'] }))
  t.diagnostic(`transcribe answered ${JSON.stringify(answer)}`)
  assert.match(answer.text.toLowerCase(), /deploy the staging branch tomorrow morning/)
  assert.equal(answer.cleaned, false)

  const polished = success(await bark.polish({ text: 'so um we ship it', before: 'Hi Sam,' }))
  t.diagnostic(`polish answered ${JSON.stringify(polished)}`)
  assert.doesNotMatch(polished.text, /\bum\b/)
})

test('a real host without its speech model says so', { skip, timeout: 60_000 }, async () => {
  const port = await startHost({ FAIRSPOKEN_MODEL_DIR: mkdtempSync(join(folder, 'models-')) })
  const bark = world({ loopback: [port] })
  const file = speak('Hello.')
  const audio = { path: file.path, format: 'wav', sampleRate: 16_000, channels: 1, bitsPerSample: 16, durationMs: file.durationMs }
  assert.equal(failure(await bark.transcribe({ audio })), 'Bark needs its speech model. Open Bark to download it.')
})
