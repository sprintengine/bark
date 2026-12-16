// `transcribe` and `polish`: what goes to the host, and what BuildDog gets back.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { MAX_HINTS } from '../extension/src/protocol'
import { manifest } from './manifest'
import { startFakeHost, type FakeHost } from './fake-host'
import { audioOf, success, wavFile, world } from './world'

const hosts: FakeHost[] = []
const start = async (...args: Parameters<typeof startFakeHost>) => {
  const host = await startFakeHost(...args)
  hosts.push(host)
  return host
}
after(() => Promise.all(hosts.map((host) => host.close())))

test('the recording is streamed to /v1/transcriptions with its length, language and vocabulary', async () => {
  const host = await start()
  const bark = world({ loopback: [host.port] })
  const file = wavFile(2_000)
  const vocabulary = ['Railway', 'kubectl', 'railway', '  ', ...Array.from({ length: 80 }, (_, i) => `term ${i}`)]

  const answer = success(await bark.transcribe({ audio: audioOf(file), language: 'de-CH', vocabulary }))
  assert.deepEqual(answer, { text: 'um hello there', cleaned: false })

  const [sent] = host.to('/v1/transcriptions')
  assert.ok(sent)
  assert.equal(sent.bytes, file.size)
  assert.equal(sent.headers['content-length'], String(file.size))
  assert.equal(sent.headers['transfer-encoding'], undefined)
  assert.equal(sent.headers['content-type'], 'audio/wav')
  assert.equal(sent.headers['x-fairspoken-language'], 'de')
  const hints = JSON.parse(decodeURIComponent(String(sent.headers['x-fairspoken-vocabulary-hints']))) as string[]
  assert.equal(hints.length, MAX_HINTS)
  assert.deepEqual(hints.slice(0, 3), ['Railway', 'kubectl', 'term 0'])
  // Without the polish route, BuildDog's own cleanup does all of the tidying.
  assert.equal(host.to('/v1/polish').length, 0)
})

test('without a language, the host detects it', async () => {
  const host = await start()
  const bark = world({ loopback: [host.port] })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(host.to('/v1/transcriptions')[0]?.headers['x-fairspoken-language'], 'auto')
  assert.equal(host.to('/v1/transcriptions')[0]?.headers['x-fairspoken-vocabulary-hints'], undefined)
})

test("a host with the polish route tidies the text, with no model, and BuildDog's cleanup still runs", async () => {
  const host = await start({ features: ['polish'] })
  const bark = world({ loopback: [host.port] })

  const answer = success(await bark.transcribe({ audio: audioOf(wavFile()), language: 'en', vocabulary: ['Railway'] }))
  assert.deepEqual(answer, { text: 'Hello there.', cleaned: false })
  assert.deepEqual(host.to('/v1/polish')[0]?.json, {
    text: 'um hello there',
    language: 'en',
    vocabulary: ['Railway'],
    format: 'code',
    appContext: { appName: 'BuildDog', tone: 'off' },
  })
})

test('a tidy that fails leaves the words as the engine heard them', async () => {
  const host = await start({ features: ['polish'], polish: () => ({ status: 500, body: { error: 'broken' } }) })
  const bark = world({ loopback: [host.port] })
  assert.deepEqual(success(await bark.transcribe({ audio: audioOf(wavFile()) })), { text: 'um hello there', cleaned: false })
})

test('polish sends the text around the cursor, and the language of the dictation', async () => {
  const host = await start({
    features: ['polish'],
    polish: (body) => ({ status: 200, body: { text: `${String(body.text)} (polished)`, polished: true, steps: ['tidy', 'model'] } }),
  })
  const bark = world({ loopback: [host.port] })
  success(await bark.transcribe({ audio: audioOf(wavFile()), language: 'en-GB' }))

  const answer = success(
    await bark.polish({ text: 'so we ship it', before: 'Hi Sam,', after: 'Thanks', vocabulary: ['Railway'] }),
  )
  assert.equal(answer.text, 'so we ship it (polished)')
  assert.deepEqual(host.to('/v1/polish').at(-1)?.json, {
    text: 'so we ship it',
    language: 'en-GB',
    vocabulary: ['Railway'],
    format: 'code',
    appContext: { appName: 'BuildDog' },
    surroundingText: 'Hi Sam,',
    afterText: 'Thanks',
  })
})

test('polish on a host without the route answers the text as it was', async () => {
  const host = await start()
  const bark = world({ loopback: [host.port] })
  assert.deepEqual(success(await bark.polish({ text: 'so we ship it', before: 'Hi' })), { text: 'so we ship it' })
  assert.equal(host.to('/v1/polish').length, 0)
})

test('extension.json names the methods that the worker serves', () => {
  const bark = world({ loopback: [] })
  const declared = bark.fake.methods.declared()
  const [provider] = manifest.contributes.speechProviders ?? []
  assert.ok(provider)
  for (const name of [provider.transcribe, provider.polish])
    assert.deepEqual(
      declared.find((method) => method.name === name),
      { name, access: 'read' },
    )
  assert.deepEqual(bark.fake.undeclared, [], 'everything it uses is declared in extension.json')
})
