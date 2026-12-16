// Which host dictation goes to: the order of the search, remembering the
// choice, and never moving the voice from one machine to another on its own.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { closedPort, startFakeHost, type FakeHost } from './fake-host'
import { audioOf, failure, node, success, wavFile, world } from './world'

const hosts: FakeHost[] = []
const start = async (...args: Parameters<typeof startFakeHost>) => {
  const host = await startFakeHost(...args)
  hosts.push(host)
  return host
}
after(() => Promise.all(hosts.map((host) => host.close())))

const tailnet = (...peers: string[]) => ({
  BackendState: 'Running',
  Self: node('laptop'),
  Peer: Object.fromEntries(peers.map((name) => [name, node(name)])),
})

test('Automatic uses a host on this computer first, without asking the tailnet', async () => {
  const here = await start({ name: 'Here' })
  const remote = await start({ name: 'mac-mini' })
  const bark = world({ loopback: [here.port], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })

  const view = success(await bark.read())
  assert.deepEqual(view.host, { name: 'Here', local: true, url: here.url, polish: false })
  assert.equal(bark.tailnetReads, 0)
  assert.equal(remote.requests.length, 0)
})

test('with nothing on this computer, Automatic finds a host on the tailnet and remembers it', async () => {
  const remote = await start({ name: 'mac-mini' })
  const bark = world({ loopback: [await closedPort()], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })

  const answer = success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(answer.text, 'Hello there.')
  assert.equal((await bark.stored('host') as { url: string }).url, remote.url)

  // The next dictation goes straight to the remembered host.
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(bark.tailnetReads, 1)
  assert.equal(remote.to('/v1/transcriptions').length, 2)
})

test('a remembered host on another machine that went away is not swapped for another machine', async () => {
  const first = await start({ name: 'mac-mini' })
  const second = await start({ name: 'build-box' })
  const bark = world({
    loopback: [await closedPort()],
    tailnet: tailnet('mac-mini', 'studio'),
    urls: { 'mac-mini': [first.url], studio: [second.url] },
  })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  // The first search asked every machine at once; from now on only mac-mini is asked.
  const asked = second.requests.length
  await first.close()

  const message = failure(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(message, "The Bark host on mac-mini didn't answer.")
  assert.equal(second.requests.length, asked, 'the other machine is not asked again')
  assert.equal(second.to('/v1/transcriptions').length, 0)

  // Search again is the person's way to move to the other machine.
  const view = success(await bark.use(null))
  assert.equal(view.host?.name, 'build-box')
})

test('a host on this computer may take the place of a remembered host on another machine', async () => {
  const remote = await start({ name: 'mac-mini' })
  const herePort = await closedPort()
  const bark = world({ loopback: [herePort], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  await remote.close()

  const here = await start({ name: 'Here' })
  bark.options.loopback = [here.port]
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(here.to('/v1/transcriptions').length, 1)
  assert.equal((await bark.stored('host') as { local: boolean }).local, true)
})

test('when the host on this computer stops, dictation does not move to another machine', async () => {
  const here = await start({ name: 'Here' })
  const remote = await start({ name: 'mac-mini' })
  const bark = world({ loopback: [here.port], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  await here.close()

  assert.equal(failure(await bark.transcribe({ audio: audioOf(wavFile()) })), "Bark isn't running on this computer.")
  assert.equal(remote.requests.length, 0)
})

test('with no host anywhere, the person is told where BuildDog looked', async () => {
  const nowhere = world({ loopback: [await closedPort()], tailnet: tailnet() })
  assert.equal(
    failure(await nowhere.transcribe({ audio: audioOf(wavFile()) })),
    "Bark isn't running on this computer, and no Bark host answered on your tailnet.",
  )
  const noTailscale = world({ loopback: [await closedPort()] })
  assert.equal(
    failure(await noTailscale.transcribe({ audio: audioOf(wavFile()) })),
    "Bark isn't running on this computer. Tailscale isn't installed on this computer, so no other computer was searched.",
  )
})

test('an address that the person typed is the only host that is asked', async () => {
  const here = await start({ name: 'Here' })
  const typed = await start({ name: 'Typed' })
  const bark = world({ loopback: [here.port], tailnet: tailnet() })

  const view = success(await bark.use(typed.url))
  assert.equal(view.address, typed.url)
  assert.equal(view.host?.name, 'Typed')
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(here.requests.length, 0)
  assert.equal(typed.to('/v1/transcriptions').length, 1)

  const gone = `http://127.0.0.1:${await closedPort()}`
  const missing = success(await bark.use(gone))
  assert.equal(missing.problem, `No Bark host answered at ${gone}. Check the address in Settings, under Bark.`)

  assert.match(failure(await bark.use('not a name')), /isn't a machine name/)
})

test('a protocol 1 host is refused with a sentence that says it needs an update', async () => {
  // Found by Automatic on the tailnet, with no other host anywhere.
  const old = await start({ name: 'mac-mini', protocol: 1 })
  const bark = world({ loopback: [await closedPort()], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [old.url] } })
  const view = success(await bark.read())
  assert.equal(view.host, null)
  assert.equal(view.problem, 'The Bark host on mac-mini needs an update before BuildDog can use it.')
  assert.equal(
    failure(await bark.transcribe({ audio: audioOf(wavFile()) })),
    'The Bark host on mac-mini needs an update before BuildDog can use it.',
  )
  assert.equal(old.to('/v1/transcriptions').length, 0)
  assert.equal(await bark.stored('host'), undefined, 'a host that needs an update is not remembered')

  // Typed by hand, and one whose hello names no protocol at all.
  const unversioned = await start({ protocol: null })
  const typed = world({ loopback: [], tailnet: tailnet() })
  assert.equal(
    success(await typed.use(unversioned.url)).problem,
    'Bark on this computer needs an update before BuildDog can use it.',
  )
  assert.equal(unversioned.to('/v1/transcriptions').length, 0)

  // A host that is newer than the extension asks for the extension to be updated instead.
  const newer = await start({ protocol: 3 })
  assert.equal(
    success(await typed.use(newer.url)).problem,
    'Bark on this computer is newer than this Bark extension. Update the extension in BuildDog.',
  )
})

test('Automatic passes over a host that needs an update when another host answers', async () => {
  const here = await start({ name: 'Here', protocol: 1 })
  const remote = await start({ name: 'mac-mini' })
  const bark = world({ loopback: [here.port], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })

  success(await bark.transcribe({ audio: audioOf(wavFile()) }))
  assert.equal(remote.to('/v1/transcriptions').length, 1)
  assert.equal(here.to('/v1/transcriptions').length, 0)
})

test('a remembered host that now speaks another protocol says that it needs an update', async () => {
  const remote = await start({ name: 'mac-mini' })
  const bark = world({ loopback: [], tailnet: tailnet('mac-mini'), urls: { 'mac-mini': [remote.url] } })
  success(await bark.transcribe({ audio: audioOf(wavFile()) }))

  remote.options.protocol = 1
  assert.equal(
    failure(await bark.transcribe({ audio: audioOf(wavFile()) })),
    'The Bark host on mac-mini needs an update before BuildDog can use it.',
  )
})
