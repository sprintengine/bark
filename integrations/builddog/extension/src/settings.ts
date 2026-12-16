import type { ExtensionMount, ExtensionMountContext } from '@builddog/extension-sdk'

import type { ConnectionView } from './view'

// Bark's section in BuildDog's Settings. It runs in a sandboxed frame with no
// network, so everything it shows and does goes through the worker's
// `connection.*` methods (src/main.ts).
//
// From top to bottom: the address field, whose placeholder says that it is on
// Automatic while it is empty; a line that says where dictation goes, or what
// is wrong; and, when the host asks for one, a field for its pairing password
// or its token. Under Automatic, "Search again" forgets the host that was
// found and looks again, which is how dictation moves to another machine.

type Methods = {
  'connection.read': { access: 'read'; params: Record<string, never>; result: ConnectionView }
  'connection.use': { access: 'operate'; params: { address: string | null }; result: ConnectionView }
  'connection.pair': { access: 'operate'; params: { password: string }; result: ConnectionView }
  'connection.token': { access: 'operate'; params: { token: string }; result: ConnectionView }
}

export type Outcome = { ok: true; view: ConnectionView } | { ok: false; message: string }

const outcome = (answer: { ok: true; result: ConnectionView } | { ok: false; message: string }): Outcome =>
  answer.ok ? { ok: true, view: answer.result } : { ok: false, message: answer.message }

export async function readConnection(studio: ExtensionMountContext): Promise<Outcome> {
  return outcome(await studio.methods<Methods>().read('connection.read', {}))
}

export async function useAddress(studio: ExtensionMountContext, address: string): Promise<Outcome> {
  return outcome(await studio.methods<Methods>().operate('connection.use', { address: address.trim() || null }))
}

export async function pairWith(studio: ExtensionMountContext, password: string): Promise<Outcome> {
  return outcome(await studio.methods<Methods>().operate('connection.pair', { password }))
}

export async function saveToken(studio: ExtensionMountContext, token: string): Promise<Outcome> {
  return outcome(await studio.methods<Methods>().operate('connection.token', { token }))
}

/** The line under the address: where dictation goes, or what is wrong. */
export function describe(view: ConnectionView): string {
  if (view.problem) return view.problem
  if (!view.host) return ''
  const host = view.host.local ? 'Bark on this computer' : `the Bark host on ${view.host.name}`
  if (view.needs === 'password') return `Pair with ${host} to use it.`
  if (view.needs === 'token') return `Enter the token for ${host} to use it.`
  return `Dictation goes to ${host}.`
}

const STYLE = `
  .bark { display: flex; flex-direction: column; gap: 12px; padding: 16px; max-width: 560px; color: var(--text-default); }
  .bark-row { display: flex; gap: 8px; align-items: center; }
  .bark-row .se-input { flex: 1; }
  .bark-status.bark-problem { color: var(--tone-warn); }
  .bark [hidden] { display: none; }
`

export const mount: ExtensionMount = async (root, studio) => {
  const document = root.ownerDocument
  const style = document.createElement('style')
  style.textContent = STYLE

  const element = <K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text = '') => {
    const node = document.createElement(tag)
    node.className = className
    if (text) node.textContent = text
    return node
  }

  const panel = element('div', 'bark')
  const addressRow = element('div', 'bark-row')
  const address = element('input', 'se-input')
  address.placeholder = 'Automatic, or type an address such as mac-mini'
  address.spellcheck = false
  const search = element('button', 'se-button', 'Search again')
  addressRow.append(address, search)

  const status = element('div', 'bark-status', 'Looking for Bark…')

  const secretRow = element('form', 'bark-row')
  const secret = element('input', 'se-input')
  secret.type = 'password'
  secret.autocomplete = 'off'
  const submit = element('button', 'se-button se-button--primary')
  submit.type = 'submit'
  secretRow.append(secret, submit)

  panel.append(addressRow, status, secretRow)
  root.append(style, panel)

  let view: ConnectionView | null = null
  let busy = false

  const draw = (next: Outcome) => {
    if (!next.ok) {
      status.textContent = next.message
      status.classList.add('bark-problem')
      return
    }
    view = next.view
    if (document.activeElement !== address) address.value = view.address ?? ''
    search.hidden = view.address !== null
    status.textContent = describe(view)
    status.classList.toggle('bark-problem', view.problem !== null)
    secretRow.hidden = view.needs === null
    secret.value = ''
    secret.placeholder = view.needs === 'token' ? 'Token' : 'Pairing password'
    submit.textContent = view.needs === 'token' ? 'Save' : 'Pair'
  }

  const run = async (work: () => Promise<Outcome>, waiting: string) => {
    if (busy) return
    busy = true
    status.textContent = waiting
    status.classList.remove('bark-problem')
    try {
      draw(await work())
    } finally {
      busy = false
    }
  }

  address.addEventListener('change', () => {
    if ((view?.address ?? '') === address.value.trim()) return
    void run(() => useAddress(studio, address.value), 'Looking for Bark…')
  })
  search.addEventListener('click', () => void run(() => useAddress(studio, ''), 'Looking for Bark…'))
  secretRow.addEventListener('submit', (event) => {
    event.preventDefault()
    const value = secret.value
    if (!value) return
    void run(
      () => (view?.needs === 'token' ? saveToken(studio, value) : pairWith(studio, value)),
      view?.needs === 'token' ? 'Checking the token…' : 'Pairing…',
    )
  })

  secretRow.hidden = true
  search.hidden = true
  studio.ready()
  await run(() => readConnection(studio), 'Looking for Bark…')
  return () => {
    panel.remove()
    style.remove()
  }
}
