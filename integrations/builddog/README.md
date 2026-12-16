# Bark for BuildDog

This folder is a BuildDog extension that makes Bark the speech engine for
BuildDog's dictation. BuildDog records your voice in a chat's message box, on
this computer, on a paired machine or on your phone. It hands each recording
to this extension, which sends it to a Bark transcription host and gives the
text back to BuildDog.

The host can run on the computer that runs BuildDog, or on another of your
machines on your tailnet. The recording goes only to the host that the
extension picked or that you named, and nowhere else.

## What it needs

- **A Bark transcription host with a speech model.** Any of these works:
  - Bark Server on a Mac;
  - the standalone `transcription-host`, built from this repository with
    `cargo build --release --manifest-path src-tauri/Cargo.toml --bin transcription-host`;
  - the Bark desktop app, once it serves its host on 127.0.0.1.

  The host must have a speech model installed. A host on this computer that
  has none makes dictation fail with "Bark needs its speech model. Open Bark
  to download it."
- **Tailscale**, only to reach a host on another machine. Hosts on this
  computer are found without it.
- **A BuildDog that has speech providers**: one built from the
  `feat/speech-providers` branch, or a release that includes it. Its
  Settings has a Dictation page.
- **Node 22.15 or newer**, to install and test the extension.

## Installing it

The SDK version with speech providers is not published yet, so the project
uses the SDK from a BuildDog checkout through a link. When the SDK is
published, the `file:builddog-sdk` dependency in package.json changes to the
published version, and the link is no longer needed.

1. Link the SDK from your BuildDog checkout, and install:

   ```sh
   cd integrations/builddog
   ln -s /path/to/builddog/packages/extension-sdk builddog-sdk
   npm install
   ```

   The SDK must be built in the BuildDog checkout (its `dist` folder must
   exist). If it is not, run `npm run build` in `packages/extension-sdk`
   there first.

2. Check the extension:

   ```sh
   npm run check
   ```

3. Install it in BuildDog. Open Settings, then Extensions, then Install, and
   choose the folder `integrations/builddog/extension`. BuildDog copies it and
   asks you to approve it, because it runs code on your computer. While you
   work on the extension, install it "As a development folder" instead, or
   run `npm run dev`. BuildDog then loads it from where it is and reloads it
   on every save, with no approval.

4. Open the Bark section in Settings. It looks for a host and says where
   dictation goes. If the host has a pairing password, enter it there once.
   If the host has only a token, paste the token there.

5. Open Settings, then Dictation. If Bark is the only speech provider,
   BuildDog already uses it. Otherwise choose "Bark" as the speech provider.
   A microphone then shows in the message box of every chat.

## How it finds a host

The Bark section in Settings has one address field. While it is empty, the
extension is on Automatic. You can type an address instead: a machine name
such as `mac-mini`, a name and port such as `mac-mini:9000`, or a URL such as
`https://mac-mini.tail1234.ts.net`.

Automatic looks in this order and uses the first Bark host that answers:

1. `http://127.0.0.1:48173`, and on a Mac the port that Bark Server saved in
   its `host-config.json`.
2. The machines on your tailnet, from `tailscale status --json`: this
   computer's own tailnet entry first, then each online machine by name. Each
   one is asked at `https://<name>.tail1234.ts.net`, then
   `http://<name>.tail1234.ts.net`, then `http://<its address>:48173`.
   Phones and TVs are skipped. So are machines that another tailnet shared
   with yours and machines that belong to another person on your tailnet,
   because Automatic would otherwise send your voice to them without asking.
   Tagged servers are included. To use a machine that Automatic skips, type
   its address.

The extension remembers the host that it found and uses it from then on.

It never moves your dictation from one machine to another on its own. When
the remembered host is on another machine and stops answering, dictation
fails with "The Bark host on mac-mini didn't answer." It does not switch to a
different machine. The one exception is a host on this computer: if one
answers, the extension switches to it, because your voice then stays here.
When the remembered host is on this computer and stops, dictation fails with
"Bark isn't running on this computer." To move to another machine, press
"Search again" in the Bark section.

## Pairing and the token

When a host has a pairing password, the Bark section asks for it once. The
extension trades it for the host's token with `POST /v1/pair` and keeps the
token. The password itself is never kept. When a host has a token and no
pairing password, the section takes the token, checks that the host accepts
it, and keeps it.

The token is kept in the extension's own storage in BuildDog, under the
host's address. It is never put in a Settings value, a log line or anything
that the Settings section is sent.

BuildDog also has a secret broker, which holds a secret so that an extension
never sees it. The extension does not use it, for two reasons. The broker
sends a secret only to an `https` address, and a host on this computer is at
`http://127.0.0.1`. The broker also sends only a text body, and a recording
is streamed as bytes. The host keeps the same token in its own config file in
your account, so a copy in the extension's storage, in the same account, adds
little exposure.

## What happens to the text

`transcribe` streams the WAV file from the disk to `POST /v1/transcriptions`,
with the language and up to 50 terms from your BuildDog dictionary as hints.
A full language tag such as `de-CH` is sent as `de`. Without a language, the
host detects it.

When the host lists `polish` in its features, the extension then sends the
words to `POST /v1/polish` with no model pass (`tone: "off"`). Bark's tidy
takes out fillers and stutters, and fixes the capitals that the speech model
gets wrong. The extension still answers `cleaned: false`, so BuildDog's own
cleanup runs after it. That cleanup turns spoken code into code: "dash dash
force" becomes `--force`, which Bark's tidy does not do. On a host without the
polish route, BuildDog's cleanup does all the tidying.

When you turn on "Polish the dictated text" in Settings, then Dictation,
BuildDog calls `polish` too. The extension sends the text to `POST /v1/polish`
with the text before and after the cursor, so the host can run its polish
model if its operator configured one. A host without the polish route gives
the text back unchanged.

## When something goes wrong

BuildDog shows the extension's message beside "Bark". The messages say what
happened and what to do, for example:

- "Bark isn't running on this computer."
- "The Bark host on mac-mini didn't answer."
- "Bark needs its speech model. Open Bark to download it."
- "Enter the pairing password for the Bark host on mac-mini in Settings, under Bark."
- "The Bark host on mac-mini no longer takes the saved token. Pair again in Settings, under Bark."
- "This recording is longer than the 600 seconds that Bark on this computer takes."
- "The Bark host on mac-mini is busy with other recordings. Try again in a moment."

## Working on it

| Path | What it is |
| --- | --- |
| `extension/extension.json` | The manifest: the speech provider, the Bark section in Settings, and the permissions `speech:provide` and `storage:own`. |
| `extension/src/main.ts` | The worker's entry. It registers the speech provider and the methods that the Settings section calls. |
| `extension/src/provider.ts` | `transcribe` and `polish`. |
| `extension/src/connection.ts` | Which host to use, remembering it, and the token. |
| `extension/src/discovery.ts` | Finding hosts on this computer and on the tailnet. |
| `extension/src/protocol.ts` | The calls to the host's HTTP routes. |
| `extension/src/messages.ts` | The sentences that a person reads when something goes wrong. |
| `extension/src/settings.ts` | The Bark section in Settings, a sandboxed frame. |
| `test/` | The tests, with a fake Bark host written in Node (`fake-host.ts`). |

`npm test` runs the tests. `test/real-host.test.ts` also starts a real
`transcription-host` from `target/release`, with the Parakeet model from the
host's model folder, and dictates a sentence spoken by macOS's `say`. It is
skipped, with the reason, when the host, the model or `say` is missing. Set
`BARK_HOST_BIN` to test another host binary.

The host protocol is described in `src-tauri/src/host/PROTOCOL.md`, and the
speech provider contract in the BuildDog SDK's guide, in the
`speech-providers` topic.
