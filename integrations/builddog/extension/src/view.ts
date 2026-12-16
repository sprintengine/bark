// What the Settings section shows about the connection. The worker answers
// it, and the section draws it. This file has no imports, so that both the
// worker and the sandboxed section can read it.

export type ConnectionView = {
  /** The address that the person typed, or null for Automatic. */
  address: string | null
  /** The host in use, when one answered. */
  host: {
    /** The host's name, from its hello. */
    name: string
    /** The host runs on this computer. */
    local: boolean
    url: string
    /** The host serves `/v1/polish`, so it tidies and polishes the text. */
    polish: boolean
  } | null
  /** What the host needs from the person before it takes a recording. */
  needs: 'password' | 'token' | null
  /** Why no host can be used now, as a sentence. */
  problem: string | null
}
