// Finding a host: which machines are asked, in what order, and at which URLs.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import {
  firstAnswering,
  interpretStatus,
  loopbackCandidates,
  nodeUrls,
  parseTypedAddress,
  tailnetCandidates,
  typedCandidate,
} from '../extension/src/discovery'
import { closedPort, startFakeHost, type FakeHost } from './fake-host'
import { node } from './world'

const hosts: FakeHost[] = []
after(() => Promise.all(hosts.map((host) => host.close())))

test('a tailnet machine is asked over HTTPS and HTTP by name, then on its address and the default port', () => {
  assert.deepEqual(
    nodeUrls(node('mac-mini', { DNSName: 'mac-mini.tail1234.ts.net.', TailscaleIPs: ['100.64.0.7', 'fd7a::7'] })),
    ['https://mac-mini.tail1234.ts.net', 'http://mac-mini.tail1234.ts.net', 'http://100.64.0.7:48173'],
  )
})

test('this computer comes first, then the online peers that the person owns, by name', () => {
  const urls = (machine: { HostName?: string }) => [`http://${machine.HostName}`]
  const candidates = tailnetCandidates(
    {
      BackendState: 'Running',
      Self: node('laptop', { UserID: 1 }),
      Peer: {
        a: node('studio', { UserID: 1 }),
        b: node('build-box', { UserID: 99, Tags: ['tag:server'] }),
        c: node('phone', { OS: 'iOS' }),
        d: node('asleep', { Online: false }),
        e: node('colleague', { UserID: 2 }),
        f: node('shared-in', { UserID: 1, ShareeNode: true }),
        g: node('mac-mini', { UserID: 1 }),
      },
    },
    urls,
  )
  assert.deepEqual(
    candidates.map((candidate) => [candidate.machine, candidate.local]),
    [
      ['laptop', true],
      ['build-box', false],
      ['mac-mini', false],
      ['studio', false],
    ],
  )
})

test('the hosts on this computer are on 127.0.0.1, at each port in order', () => {
  assert.deepEqual(
    loopbackCandidates([48173, 50000]).map((candidate) => candidate.urls[0]),
    ['http://127.0.0.1:48173', 'http://127.0.0.1:50000'],
  )
})

test('a typed address is tried the way a scan tries a machine', () => {
  assert.deepEqual(typedCandidate(parseTypedAddress('mac-mini'), 'mac-mini.tail1234.ts.net').urls, [
    'https://mac-mini.tail1234.ts.net',
    'http://mac-mini',
    'http://mac-mini:48173',
  ])
  assert.deepEqual(typedCandidate(parseTypedAddress('mac-mini:9000'), null).urls, ['http://mac-mini:9000'])
  assert.deepEqual(typedCandidate(parseTypedAddress('http://127.0.0.1:9000/'), null), {
    machine: '127.0.0.1',
    urls: ['http://127.0.0.1:9000'],
    local: true,
  })
  assert.throws(() => parseTypedAddress('mac mini'), /isn't a machine name/)
  assert.throws(() => parseTypedAddress('mac-mini:99999'), /isn't a port number/)
})

test("Tailscale's state becomes a sentence when it can't be used", () => {
  assert.equal(interpretStatus('{"BackendState":"Running"}', '').BackendState, 'Running')
  assert.throws(() => interpretStatus('{"BackendState":"Stopped"}', ''), /turned off/)
  assert.throws(() => interpretStatus('{"BackendState":"NeedsLogin"}', ''), /signed out/)
  assert.throws(() => interpretStatus('', 'failed to connect to local tailscaled'), /isn't running/)
})

test('the first candidate in order wins, even when a later one answers sooner', async () => {
  const slow = await startFakeHost({ name: 'Slow', helloDelayMs: 200 })
  const quick = await startFakeHost({ name: 'Quick' })
  const nothing = await closedPort()
  hosts.push(slow, quick)
  const found = await firstAnswering(
    [
      { machine: 'gone', urls: [`http://127.0.0.1:${nothing}`], local: false },
      { machine: 'slow', urls: [slow.url], local: false },
      { machine: 'quick', urls: [quick.url], local: false },
    ],
    1_000,
  )
  assert.equal(found?.hello.name, 'Slow')
})

test('a server that is not a Bark host does not count', async () => {
  const other = await startFakeHost()
  hosts.push(other)
  // The fake answers 404 at a path that it doesn't serve, as any other web server would.
  const found = await firstAnswering([{ machine: 'web', urls: [`${other.url}/elsewhere`], local: false }], 500)
  assert.equal(found, null)
})
