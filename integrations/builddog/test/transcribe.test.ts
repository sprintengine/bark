// `transcribe` and `polish`: what goes to the host, and what BuildDog gets back.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { MAX_HINTS, encodeRequestFrame, readTranscriptionAnswer } from '../extension/src/protocol'
import { manifest } from './manifest'
import { fakeAnswer, startFakeHost, type FakeHost } from './fake-host'
import { audioOf, success, wavFile, world } from './world'

const hosts: FakeHost[] = []
const start = async (...args: Parameters<typeof startFakeHost>) => {
  const host = await startFakeHost(...args)
  hosts.push(host)
  return host
}
after(() => Promise.all(hosts.map((host) => host.close())))

test('the recording goes to /v1/transcriptions after a request frame with the language and the dictionary', async () => {
  const host = await start({ features: ['polish'] })
  const bark = world({ loopback: [host.port] })
  const file = wavFile(2_000)
  const terms = Array.from({ length: 80 }, (_, i) => `term ${i}`)
  const vocabulary = ['Railway', 'kubectl', 'railway', '  ', ...terms]

  const answer = success(await bark.transcribe({ audio: audioOf(file), language: 'de-CH', vocabulary }))
  assert.deepEqual(answer, { text: 'Hello there.', cleaned: false })

  const [sent] = host.to('/v1/transcriptions')
  assert.ok(sent?.frame, 'the body starts with a request frame')
  const dictionary = ['Railway', 'kubectl', ...terms]
  assert.deepEqual(sent.frame, {
    language: 'de',
    vocabulary: dictionary,
    vocabularyHints: dictionary.slice(0, MAX_HINTS),
  })
  assert.equal(sent.wavBytes, file.size, 'the whole WAV file follows the frame')
  assert.equal(sent.headers['content-length'], String(sent.bytes))
  assert.equal(sent.headers['transfer-encoding'], undefined)
  assert.equal(sent.headers['content-type'], 'application/vnd.fairspoken.transcription')
  assert.deepEqual(
    Object.keys(sent.headers).filter((name) => name.startsWith('x-fairspoken-')),
    [],
    'no protocol 1 headers',
  )
  // The host cleaned the text itself, so nothing else is asked of it.
  assert.equal(host.to('/v1/polish').length, 0)
})

test('the request frame is the first bytes of the body, as the host reads it', () => {
  const frame = encodeRequestFrame({ language: 'en', vocabulary: ['Café'] })
  const json = '{"language":"en","vocabulary":["Café"]}'
  assert.equal(frame.readUInt32LE(0), 0)
  assert.equal(frame.readUInt32LE(4), Buffer.byteLength(json, 'utf8'))
  assert.equal(frame.subarray(8).toString('utf8'), json)
})

test('without a language or a dictionary, the frame asks the host to detect the language', async () => {
  const host = await start()
  const bark = world({ loopback: [host.port] })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.deepEqual(host.to('/v1/transcriptions')[0]?.frame, { language: 'auto' })
})

test("the answer's text is what BuildDog gets, even when the host polished it", async () => {
  const host = await start({
    transcription: () => ({
      status: 200,
      body: { ...fakeAnswer('so um we ship it'), text: 'So we ship it today.', polishedText: 'So we ship it today.' },
    }),
  })
  const bark = world({ loopback: [host.port] })
  assert.deepEqual(success(await bark.transcribe({ audio: audioOf(wavFile()) })), { text: 'So we ship it today.', cleaned: false })
})

test('the answer is read with the fields of protocol 2', () => {
  const answer = readTranscriptionAnswer(fakeAnswer('um hello there'))
  assert.deepEqual(answer, {
    text: 'Hello there.',
    rawText: 'um hello there',
    cleanedText: 'Hello there.',
    polishedText: null,
    steps: ['transcribe', 'cleanup'],
    timings: { queueMs: 0, transcribeMs: 12, cleanupMs: 1, polishMs: 0, totalMs: 13 },
    durationSeconds: 1,
    backend: 'parakeet',
    model: 'parakeet-tdt-0.6b-v3',
    serverVersion: '0.0.0',
  })
  assert.equal(readTranscriptionAnswer({ rawText: 'no text' }), null)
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
