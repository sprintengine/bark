// The host's error answers, as the sentences that a person reads beside
// "Bark" in BuildDog.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { explainTranscription } from '../extension/src/messages'
import { Unreachable } from '../extension/src/protocol'
import { startFakeHost, type FakeHost, type Reply } from './fake-host'
import { audioOf, failure, node, wavFile, world } from './world'

const hosts: FakeHost[] = []
const start = async (...args: Parameters<typeof startFakeHost>) => {
  const host = await startFakeHost(...args)
  hosts.push(host)
  return host
}
after(() => Promise.all(hosts.map((host) => host.close())))

/** The message for an answer of the host on this computer, and of one on mac-mini. */
async function messages(reply: Reply): Promise<{ here: string; remote: string }> {
  const here = await start({ transcription: () => reply })
  const remote = await start({ name: 'mac-mini', transcription: () => reply })
  const local = world({ loopback: [here.port] })
  const tailnet = world({
    loopback: [],
    tailnet: { BackendState: 'Running', Self: node('laptop'), Peer: { m: node('mac-mini') } },
    urls: { 'mac-mini': [remote.url] },
  })
  return {
    here: failure(await local.transcribe({ audio: audioOf(wavFile()) })),
    remote: failure(await tailnet.transcribe({ audio: audioOf(wavFile()) })),
  }
}

test('401: the saved token is no longer taken', async () => {
  const { remote } = await messages({ status: 401, body: { error: 'unauthorized' } })
  assert.equal(remote, 'The Bark host on mac-mini no longer takes the saved token. Pair again in Settings, under Bark.')
})

test("413: the recording is longer than the host takes, with the host's limit", async () => {
  const { here, remote } = await messages({ status: 413, body: { error: 'Recording exceeds host maximum of 600 seconds' } })
  assert.equal(here, 'This recording is longer than the 600 seconds that Bark on this computer takes.')
  assert.equal(remote, 'This recording is longer than the 600 seconds that the Bark host on mac-mini takes.')
})

test('429 and 503: the host is busy', async () => {
  const busy = await messages({ status: 429, body: { error: 'Transcription queue is full' } })
  assert.equal(busy.remote, 'The Bark host on mac-mini is busy with other recordings. Try again in a moment.')
  const overloaded = await messages({ status: 503, body: { error: 'Server busy; try again shortly' } })
  assert.equal(overloaded.here, 'Bark on this computer is busy. Try again in a moment.')
})

test('500 without a model: Bark needs its speech model', async () => {
  const { here, remote } = await messages({
    status: 500,
    body: { error: 'Model files are missing: /Users/dev/.local/share/fairspoken/models/parakeet-tdt-0.6b-v3' },
  })
  assert.equal(here, 'Bark needs its speech model. Open Bark to download it.')
  assert.equal(remote, 'The Bark host on mac-mini has no speech model yet. Install one from its dashboard.')
})

test("another 500 passes on the host's reason", async () => {
  const { remote } = await messages({ status: 500, body: { error: 'Worker crashed.' } })
  assert.equal(remote, "The Bark host on mac-mini couldn't transcribe this recording: Worker crashed.")
})

test('a host that answers before it reads the upload is still understood', async () => {
  const host = await start({ earlyTranscription: { status: 429, body: { error: 'Server is at batch upload capacity' } } })
  const bark = world({ loopback: [host.port] })
  // Sixty seconds of audio is about 2 MB, more than the socket takes before the host closes it.
  assert.equal(
    failure(await bark.transcribe({ audio: audioOf(wavFile(60_000)) })),
    'Bark on this computer is busy with other recordings. Try again in a moment.',
  )
})

test('no answer in time, and no answer at all', () => {
  const remote = { name: 'mac-mini', local: false }
  assert.equal(explainTranscription(new Unreachable('No answer', true), remote), 'The Bark host on mac-mini took too long to answer.')
  assert.equal(explainTranscription(new Unreachable('ECONNREFUSED', false), remote), "The Bark host on mac-mini didn't answer.")
  assert.equal(
    explainTranscription(new Unreachable('ECONNREFUSED', false), { name: 'Here', local: true }),
    "Bark isn't running on this computer.",
  )
})
