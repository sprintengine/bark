// The Settings section's calls to the worker, against the SDK's fake frame,
// and the line that it shows. A frame has no DOM in a test.

import assert from 'node:assert/strict'
import { after, test } from 'node:test'

import { createFakeFrameHost } from '@builddog/extension-sdk/testing'

import { describe, pairWith, readConnection, useAddress } from '../extension/src/settings'
import { startFakeHost, type FakeHost } from './fake-host'
import { manifest } from './manifest'
import { world } from './world'

const surface = { point: 'settingsSections', id: 'connection' } as const
const hosts: FakeHost[] = []
after(() => Promise.all(hosts.map((host) => host.close())))

test('the section reads the host in use, picks an address, and pairs, through the worker', async () => {
  const here = await startFakeHost({ name: 'Here', token: 'tok', password: 'sesame-42' })
  hosts.push(here)
  const bark = world({ loopback: [here.port] })
  const frame = createFakeFrameHost({ manifest, main: bark.fake })
  const studio = frame.studio(surface)

  const first = await readConnection(studio)
  assert.ok(first.ok)
  assert.equal(describe(first.view), 'Pair with Bark on this computer to use it.')

  const paired = await pairWith(studio, 'sesame-42')
  assert.ok(paired.ok)
  assert.equal(describe(paired.view), 'Dictation goes to Bark on this computer.')

  const wrong = await useAddress(studio, 'not a name')
  assert.deepEqual(wrong, { ok: false, message: "not a name isn't a machine name. Type a name such as mac-mini, or mac-mini:8080." })
  assert.deepEqual(frame.undeclared, [])
})

test('the line says where dictation goes, or what is wrong', () => {
  const host = { name: 'mac-mini', local: false, url: 'http://100.64.0.7:48173', polish: true }
  assert.equal(describe({ address: null, host, needs: null, problem: null }), 'Dictation goes to the Bark host on mac-mini.')
  assert.equal(describe({ address: null, host, needs: 'token', problem: null }), 'Enter the token for the Bark host on mac-mini to use it.')
  assert.equal(
    describe({ address: null, host: null, needs: null, problem: "Bark isn't running on this computer." }),
    "Bark isn't running on this computer.",
  )
})
