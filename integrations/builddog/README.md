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

- **A Bark transcription host with a speech model.** The host must speak
  version 2 of the host protocol. Any of these works:
  - the Bark desktop app on this computer. The app runs a host of its own,
    which the extension can use while the app's sharing switch is on. The
    host then listens on `127.0.0.1:48173`, and it needs the app's token or
    the pairing password that you can set in the app's settings;
  - a host on another of your machines on your tailnet, such as `mac-mini`:
    Bark Server on a Mac, or the standalone `transcription-host`, which is
    built from this repository with
    `cargo build --release --manifest-path src-tauri/Cargo.toml --bin transcription-host`.

  The host must have a speech model installed. A host on this computer that
  has none makes dictation fail with "Bark needs its speech model. Open Bark
  to download it." A host that speaks an older version of the protocol makes
  dictation fail with a sentence that says it needs an update.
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

1. `http://127.0.0.1:48173`, which is where the Bark desktop app's own host
   listens while its sharing switch is on, and on a Mac the port that Bark
   Server saved in its `host-config.json`.
2. The machines on your tailnet, from `tailscale status --json`: this
   computer's own tailnet entry first, then each online machine by name. Each
   one is asked at `https://<name>.tail1234.ts.net`, then
   `http://<name>.tail1234.ts.net`, then `http://<its address>:48173`.
   Phones and TVs are skipped. So are machines that another tailnet shared
   with yours and machines that belong to another person on your tailnet,
   because Automatic would otherwise send your voice to them without asking.
   Tagged servers are included. To use a machine that Automatic skips, type
   its address.

Automatic passes over a host that speaks another version of the host
protocol. When no other host answers, it says that the host needs an update.
A host that you typed is never passed over: the Bark section says that it
needs an update.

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

When a host has a pairing password, the Bark section asks for it once. For
the Bark desktop app's own host, that is the pairing password that you set in
the app's settings. The extension trades it for the host's token with
`POST /v1/pair` and keeps the token. The password itself is never kept. When
a host has a token and no pairing password, the section takes the token,
checks that the host accepts it, and keeps it.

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

`transcribe` sends the recording to `POST /v1/transcriptions`. The body starts
with a request frame, which carries the options as JSON, and the WAV file
follows it, streamed from the disk. The frame holds these options:

- `language`, the language of the dictation. A full language tag such as
  `de-CH` is sent as `de`. Without a language, the frame says `auto`, and the
  host detects it.
- `vocabulary`, the terms from your BuildDog dictionary. The host writes a
  term in where the text sounds like it.
- `vocabularyHints`, the first 50 of the same terms. They prime the speech
  model, so that it hears the terms in the first place. The host in Bark's
  Mac apps primes its speech model with the hints and not with `vocabulary`,
  so the extension sends both.

The host cleans the text itself: it takes out fillers, stutters and
self-corrections, writes the dictionary's terms and fixes the capitals. The
extension gives BuildDog the answer's `text`. It still answers
`cleaned: false`, so BuildDog's own cleanup runs after the host's. On text
that the host has cleaned, BuildDog's rules find little left to do.

The frame leaves the host's polish off. When you turn on "Polish the dictated
text" in Settings, then Dictation, BuildDog calls `polish` separately, with
the text that it has cleaned. When the host lists `polish` in its features,
the extension sends that text to `POST /v1/polish` with the text before and
after the cursor, so the host can run its polish model if one is set up. A
host without the polish route gives the text back unchanged.

## When something goes wrong

BuildDog shows the extension's message beside "Bark". The messages say what
happened and what to do, for example:

- "Bark isn't running on this computer."
- "The Bark host on mac-mini didn't answer."
- "Bark needs its speech model. Open Bark to download it."
- "The Bark host on mac-mini needs an update before BuildDog can use it."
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

`npm test` runs the tests against a fake host. The tests in
`test/real-host.test.ts` use a real host, and they run only when you ask for
them. Each one dictates a sentence that macOS's `say` speaks, and each is
skipped, with the reason, when what it needs is missing.

To test a host that is already running, such as the Bark desktop app's own
host, give its address in `BARK_HOST_URL` and its token in `BARK_HOST_TOKEN`.
The test checks that the host speaks version 2 of the protocol, and then
dictates to it:

```sh
BARK_HOST_URL=http://127.0.0.1:48173 BARK_HOST_TOKEN=<the token> npm test
```

A host on your tailnet works the same way, with an address such as
`https://mac-mini.tail1234.ts.net`. Leave out `BARK_HOST_TOKEN` for a host
that has no token.

To test a `transcription-host` binary, give its path in `BARK_HOST_BIN`. The
test starts it on a free port with a pairing password, pairs with it and
dictates to it. It needs the Parakeet model in the host's model folder.

The host protocol is described in `src-tauri/src/host/PROTOCOL.md`, and the
speech provider contract in the BuildDog SDK's guide, in the
`speech-providers` topic.
