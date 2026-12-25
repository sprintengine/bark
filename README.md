<p align="center">
  <img src="design/brand/logo/bark/readme-header.webp" width="720" alt="Bark: a painting of a blue dog howling at the moon, with its voice running across the night sky as arcs of light">
</p>

# Bark

Fast, private, local-first desktop dictation. Press a shortcut, speak, and the
text lands in whatever app you're typing in.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/home-dark.png">
    <img src="docs/images/home-light.png" width="800" alt="Bark's Home window: how to dictate, a box to try it in and the week's numbers, over a painting of a blue dog calling across the water, with the dictation history down the left">
  </picture>
</p>

Bark transcribes **on your machine** by default with NVIDIA's Parakeet
TDT model: no account, no network, and no audio ever leaves your computer. On
Apple Silicon a typical dictation is transcribed in a few hundred milliseconds.

The app does this through a small transcription server that it runs inside
itself, on this computer only. The app records, shows the words as you speak
and inserts the text; the server turns the audio into text. If you would rather
not spend this computer's CPU and memory, you can choose a Bark Server on
another machine on your tailnet instead.

## Features

- **Local transcription** with Parakeet TDT 0.6B v3 (ONNX Runtime, in-process).
  The Models screen lists every Parakeet and Whisper model in one library,
  with v3 recommended by default and English-only Parakeet v2 also available.
  Search Hugging Face for other speech models; results indicate which have a
  supported local format. Whisper (whisper.cpp) is also included.
- **Insert anywhere**: text goes straight into the focused app (Accessibility
  insert → ⌘V → AppleScript fallback), with your clipboard as a backup. When it
  can't be inserted, the pill says it is on the clipboard to paste yourself.
- **Dictionary and snippets**: custom corrections and trigger phrases
  ("my email" → your address), applied after transcription.
- **History and notes**: recent transcripts, copy-again, and a notes view.
- **AI polish**: a small local model removes fillers and false starts, with
  a tone for each kind of app and one-click "Undo AI edit". Polish and context
  awareness are off unless you turn them on.
- **Bark Server**: run the bundled `transcription-host` on another machine
  (for example a Mac mini) and stream audio to it over your own tailnet. If it
  does not answer, the dictation is transcribed on this computer instead, and
  the pill says so.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/pill-dark.png">
    <img src="docs/images/pill-light.png" width="600" alt="The pill while you dictate: the words so far, the voice level and the time">
  </picture>
</p>

### First run and models

A setup window walks through permissions, a microphone check, a speech model
and a first dictation. Models is a library of every speech and polish model,
with ratings, sizes and one-click downloads.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/setup-dark.png">
    <img src="docs/images/setup-light.png" width="480" alt="The setup guide's speech model step, with Parakeet v3 recommended and ready">
  </picture>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/models-dark.png">
    <img src="docs/images/models-light.png" width="800" alt="The Models library: every Parakeet and Whisper model with its engine, speed, accuracy and size, one in use and one downloading">
  </picture>
</p>

## Install

Pre-built releases are published on the
[Releases page](https://github.com/sprintengine/bark/releases).
macOS is the primary platform. Bark was called Fairspoken until November
2026; a copy installed under the old name updates to Bark on its own.
Each release carries:

- **macOS** (Apple Silicon, macOS 26): the native app,
  `Bark-<version>-macos-arm64.dmg` (or `.zip`), and Bark Server,
  `Bark-Server-<version>-macos-arm64.dmg` (or `.zip`), for a Mac that
  transcribes for other devices. The desktop app built from this repository is
  not released for macOS.
- **Windows and Linux**: the desktop app (`-windows-x64-setup.exe`,
  `.AppImage`, `.deb`), produced by CI and less tested.
- **The standalone transcription host** for macOS (arm64 and x64), Windows and
  Linux (x64 and arm64), as `-transcription-host-<platform>` archives.

Installed Windows and Linux builds update themselves: stable builds follow
stable releases, and nightly builds (the prereleases) follow nightlies. Updates
download in the background and install when you choose **Restart to update** in
Settings → General → Updates. The macOS apps do not update themselves yet;
install each new release by hand. See [docs/releasing.md](docs/releasing.md).

On macOS, Bark needs **Microphone** access, and **Accessibility** access
to insert text into other apps.

## Bark on an Android phone

[`apps/android`](apps/android/README.md) puts a floating Bark button on top of
every app on the phone. Tap it, speak, and tap it again: your computer writes
the words into the box that you are typing in. The phone talks straight to
Bark on your computer, over Tailscale. It is not part of a release yet, so you
build it from source.

## Build from source

Prerequisites: Node 22+, a stable Rust toolchain, `cmake`, `libclang`, and the
[Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
npm install
npm run tauri dev      # run in development
npm run tauri build    # produce an installer in target/release/bundle
```

The first launch downloads the Parakeet model (~2.5 GB) into the model cache.
If your network blocks that download, host a zip of each model on your own
server and give the app its link: see
[Installing models from your own server](docs/model-sources.md).

Smaller Parakeet-only build (excludes the Whisper engine):

```bash
npm run tauri build -- --no-default-features
```

Useful environment variables:

| Variable | Purpose |
| --- | --- |
| `FAIRSPOKEN_MODEL_DIR` | Override the model cache directory |
| `FAIRSPOKEN_SETTINGS_PATH` | Override the settings file location. The config file of the app's own server then sits next to it, as `<name>-server.json`, so that a development run has its own server token |

Variables from before the rename (`MULTIVOICE_*`, `MULTIVOICE_TAURI_*`) are
still accepted when the `FAIRSPOKEN_*` name is unset.

## The server on this computer

The app starts its own transcription server when it opens and stops it when it
quits. It listens on `127.0.0.1`, so no other machine can reach it unless you
share it with your devices (below), and it shares the app's models, so nothing is downloaded or loaded twice. Every
dictation, the speed test and the voice accuracy test stream their audio to it
with the same protocol that a Bark Server speaks
([`src-tauri/src/host/PROTOCOL.md`](src-tauri/src/host/PROTOCOL.md)). Your
dictionary, corrections, snippets, style and tone travel with each dictation,
so the server keeps none of them.

Settings → Bark Server → **This computer** shows its address and token. With
**Share with other apps on this computer** on (the default), the server keeps
port `48173` and a saved token, so that other apps on this computer can use it
too, and you can give it a pairing password for them. If another server already
has that port, it takes a free one. With sharing off, it takes a free port and
a new token each time the app starts, and pairing is off.

**Share with my devices** (off by default, shown while sharing with other apps
is on) lets your other computers on Tailscale use this computer's server while
Bark is open, on macOS, Windows and Linux. The server then also listens on this
computer's Tailscale address, on the same port and with the same token or
pairing password, so the tailnet search on your other computers finds it. Bark
checks the Tailscale address every 15 seconds, so the server is shared once
Tailscale connects and follows the address if it changes. No other network can
reach it.

The first time you turn it on, Windows may ask whether to let Bark through
the firewall. Allow it, or your other devices can't connect. On Linux, a
firewall such as `ufw` that blocks incoming connections needs to allow port
48173 on the Tailscale interface (`sudo ufw allow in on tailscale0 to any port
48173 proto tcp`).

The speech model, GPU use, speech detection and the polish model that you
choose in Settings and Models are applied to this server. A Bark Server on
another machine keeps its own.

## Remote transcription host

Run the standalone host on the machine that should do the transcribing:

```bash
cargo run --manifest-path src-tauri/Cargo.toml --release --bin transcription-host
```

It listens on `127.0.0.1:48173` by default. To accept connections from other
machines, bind to all interfaces and require a token:

```bash
FAIRSPOKEN_HOST_ADDR=0.0.0.0:48173 FAIRSPOKEN_HOST_TOKEN=<choose-a-token> \
  cargo run --manifest-path src-tauri/Cargo.toml --release --bin transcription-host
```

Capacity settings (defaults shown):

```bash
FAIRSPOKEN_HOST_WORKERS=1
FAIRSPOKEN_HOST_QUEUE_CAPACITY=8
FAIRSPOKEN_HOST_MAX_ACTIVE_STREAMS=4
FAIRSPOKEN_HOST_MAX_RECORDING_SECONDS=600
```

The host uses a small speech detection model to tell speech from background
noise, and falls back to a volume threshold without it. Set
`FAIRSPOKEN_HOST_VAD=false` on the first start, or `"voiceActivityDetection":
false` in its config file, to turn it off.

To install a model from your own server instead, give the host its link with
`--model-link <model-id>=<link>`, `FAIRSPOKEN_MODEL_LINKS` or `modelLinks` in
its config file; see
[Installing models from your own server](docs/model-sources.md#transcription-hosts).

Other apps can ask the host to clean up a transcript with `POST /v1/polish`.
It always removes fillers and stutters. To also run a local polish model on
the host, name one of the Models screen's polish models (for example
`qwen3.5-2b`):

```bash
FAIRSPOKEN_HOST_POLISH_MODEL=qwen3.5-2b
```

The host installs the model and its runtime at startup if they are missing,
and keeps the model loaded.

In the app's settings, set **Transcribe on** to **Bark Server**, then choose
the host on the Bark Server page, or enter its URL and token there. The app
streams 16 kHz mono PCM while you record, shows the host's live text, and
inserts the text that the host returns. When the host does not answer, the
dictation is transcribed on this computer instead and the pill says
"Transcribed on this computer". Audio never goes the other way: a dictation
on this computer is never sent to another machine.

Open `http://<host>:48173/?token=<token>` for the live dashboard: connected
clients, the queue, workers and every model the host can serve, with requests
animated as they flow through, plus configuration, model downloads and recent
jobs. Add `&demo=1` (or open `/?demo=1`) for simulated data. The dashboard reads
`GET /v1/stats` and the Server-Sent Events feed `GET /v1/events`; the full host
protocol is in [`src-tauri/src/host/PROTOCOL.md`](src-tauri/src/host/PROTOCOL.md).

### Running the host on a Tailscale network

Keep the host bound to loopback and let `tailscale serve` publish it to your
tailnet over HTTPS with a real `*.ts.net` certificate:

```bash
cargo build --manifest-path src-tauri/Cargo.toml --release --bin transcription-host
FAIRSPOKEN_HOST_TOKEN=<choose-a-token> target/release/transcription-host
tailscale serve --bg --https=443 http://127.0.0.1:48173
```

Open `https://<machine>.<tailnet>.ts.net/?token=<token>` to reach the
dashboard and download a model. On each client, set the host URL to
`https://<machine>.<tailnet>.ts.net` and enter the token.

#### Pairing with a password

Instead of copying the token to every client, give the host a pairing
password (6 to 128 characters; a six-digit number works):

```bash
FAIRSPOKEN_HOST_PAIRING_PASSWORD=<password> target/release/transcription-host
# or save it in the host config:
transcription-host --set-pairing-password      # reads it from standard input
transcription-host --clear-pairing-password
```

The dashboard's **Pairing** card sets or clears it too. A host without a
token generates one when you set a password. On each client, open the Bark
Server page, find the host on your tailnet (or add the machine by name),
pick it and enter the password. The app saves the URL and token and tests
the connection. Five wrong passwords from one address lock it out for
10 minutes. `FAIRSPOKEN_HOST_NAME` sets the name clients see (default: the
machine's name).

Plain `http://` also works for tailnet addresses (`100.64.0.0/10`, MagicDNS
names and `*.ts.net`) because tailnet traffic is already encrypted. For that,
bind the host with `FAIRSPOKEN_HOST_ADDR=0.0.0.0:48173` instead of using
`tailscale serve`.

To keep the host running across logins and reboots:

- **macOS:** copy
  `packaging/host/ie.fairspoken.transcription-host.plist` to
  `~/Library/LaunchAgents/`, fill in the binary path, token and log directory,
  `chmod 600` it, then run
  `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/ie.fairspoken.transcription-host.plist`.
- **Linux:** copy the binary to `~/.local/bin/transcription-host`, put
  `FAIRSPOKEN_HOST_TOKEN=<token>` in `~/.config/fairspoken/host.env`,
  copy `packaging/host/fairspoken-transcription-host.service` to
  `~/.config/systemd/user/`, then run
  `systemctl --user enable --now fairspoken-transcription-host` (and
  `loginctl enable-linger $USER` to start it without logging in).

### Updating the host

A host installed from a release archive updates itself. About 30 seconds
after it starts, and every 6 hours, it reads the update feed for its channel
and records whether a newer build exists; it does not install anything on
its own unless you turn on **Install updates automatically**. The dashboard
shows an update button in its top bar and an **Updates** panel (version,
Stable/Nightly channel, last check, automatic install). From a shell:

```bash
transcription-host --check-update               # exit 0: up to date, 10: update available
transcription-host --update                     # asks before installing; --yes skips the question
transcription-host --update --channel nightly   # also saves the channel
transcription-host --set-update-channel stable
transcription-host --version
```

The channel defaults to the one the running build came from (nightly builds
follow nightlies). A saved choice overrides that, and
`FAIRSPOKEN_HOST_UPDATE_CHANNEL=stable|nightly` overrides both. A nightly
host switched to Stable is offered the latest stable release even though its
version number is lower. `FAIRSPOKEN_HOST_UPDATE_CHECKS=0` turns the
automatic checks off; `FAIRSPOKEN_HOST_UPDATE_FEED_URL` points them at a
mirror of the feeds.

Every update is checked against the sha256 in the feed and the release
signing key built into the host before anything changes. The new binary must
answer `--version` before it replaces the old one, the old one is kept next
to it as `transcription-host.previous`, and it is restored automatically if
the installed binary fails the same check. The host's folder must be writable
by the user it runs as. After installing, the host restarts once in-flight
dictations finish: under the packaged launchd agent or systemd unit it exits
with status 75 and the service manager starts the new version; otherwise it
restarts itself with the same arguments. An update installed with `--update`
takes effect the next time the host starts.

## Privacy

- **This computer** (the default): audio and text stay on your computer. The
  app's server listens on `127.0.0.1` only.
- **Bark Server**: audio, your dictionary and the text near your cursor go
  only to the host that you choose. If it fails, the dictation is transcribed
  on this computer.
- **Context awareness** (off by default) reads text near your cursor through
  the macOS Accessibility API to improve casing, spacing and vocabulary. It is
  sent with the dictation to the server that transcribes it. Password fields
  are never read.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Please report security issues
privately as described in [SECURITY.md](SECURITY.md).

## License

Bark is released under the [MIT License](LICENSE). The speech models it
downloads are licensed separately. Parakeet TDT is © NVIDIA and licensed
CC BY 4.0. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
