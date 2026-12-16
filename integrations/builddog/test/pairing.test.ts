// Pairing with a host that has a password, and saving a token for one that
// has only a token.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { startFakeHost, type FakeHost } from './fake-host'
import { audioOf, failure, success, wavFile, world } from './world'

const hosts: FakeHost[] = []
const start = async (...args: Parameters<typeof startFakeHost>) => {
  const host = await startFakeHost(...args)
  hosts.push(host)
  return host
}
after(() => Promise.all(hosts.map((host) => host.close())))

test('a host with a pairing password asks for it once, and then takes the token', async () => {
  const host = await start({ name: 'Here', token: 'secret-token', password: 'sesame-42' })
  const bark = world({ loopback: [host.port] })

  assert.equal(
    failure(await bark.transcribe({ audio: audioOf(wavFile()) })),
    'Enter the pairing password for Bark on this computer in Settings, under Bark.',
  )
  assert.equal(host.to('/v1/transcriptions').length, 0, 'nothing is sent before pairing')
  assert.equal(success(await bark.read()).needs, 'password')

  assert.equal(failure(await bark.pair('wrong-one')), 'That password is wrong.')
  const paired = success(await bark.pair('sesame-42'))
  assert.equal(paired.needs, null)
  assert.equal(paired.problem, null)
  assert.match(String(host.to('/v1/pair').at(-1)?.json?.clientName), /^BuildDog on /)

  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(host.to('/v1/transcriptions')[0]?.headers.authorization, 'Bearer secret-token')

  // The token is kept in the extension's own storage, never in a Settings value.
  assert.deepEqual(await bark.stored('tokens'), { [host.url]: 'secret-token' })
  assert.deepEqual(bark.fake.appState(), {})
  assert.doesNotMatch(JSON.stringify(success(await bark.read())), /secret-token/)
})

test('a host with only a token takes one that the person pastes, once the host accepts it', async () => {
  const host = await start({ name: 'mac-mini', token: 'the-token' })
  const bark = world({ loopback: [host.port] })

  assert.equal(success(await bark.read()).needs, 'token')
  assert.equal(failure(await bark.pair('anything')), 'This host takes a token, not a password.')
  assert.equal(failure(await bark.token('not-it')), 'That token is wrong.')
  assert.equal(success(await bark.token('the-token')).needs, null)
  assert.equal(success(await bark.transcribe({ audio: audioOf(wavFile()) })).text, 'um hello there')
})

test('too many wrong passwords say how long to wait', async () => {
  const host = await start({ token: 't', password: 'sesame-42', pairingLimited: true })
  const bark = world({ loopback: [host.port] })
  assert.equal(failure(await bark.pair('sesame-42')), 'Too many wrong passwords. Try again in 5 minutes.')
})

test('a token that the host stopped taking asks the person to pair again', async () => {
  const host = await start({ name: 'Here', token: 'old', password: 'sesame-42' })
  const bark = world({ loopback: [host.port] })
  success(await bark.pair('sesame-42'))
  host.options.token = 'new'

  assert.equal(
    failure(await bark.transcribe({ audio: audioOf(wavFile()) })),
    'Bark on this computer no longer takes the saved token. Pair again in Settings, under Bark.',
  )
  const view = success(await bark.read())
  assert.equal(view.needs, 'password')
  assert.equal(view.problem, 'Bark on this computer no longer takes the saved token. Pair again in Settings, under Bark.')
})
