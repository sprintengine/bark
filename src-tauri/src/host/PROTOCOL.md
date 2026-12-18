# Transcription host protocol

The contract between Bark clients, the host dashboard and any host
implementation (this Rust host, the Swift host). JSON is UTF-8 and camelCase.
Timestamps named `at` or `…Ms` with an epoch meaning are Unix epoch
milliseconds; other `…Ms` fields are durations.

Wire identifiers are the `application/vnd.fairspoken.transcription`
content type and the `FAIRSPOKEN_HOST_*` environment variables. Hosts must
also accept the pre-rename `MULTIVOICE_HOST_*` variables when the new name is
absent (the new name wins when both are present).

## Authentication

When the host has a token (`FAIRSPOKEN_HOST_TOKEN`), every route except
`GET /` and `GET /favicon.ico` requires it:

- `Authorization: Bearer <token>` on any method, or
- `?token=<token>` on `GET` only (browsers' `EventSource` cannot set headers;
  mutating routes stay header-only so the token stays out of access logs).

A missing or wrong token answers `401 {"error":"unauthorized"}`. Errors
elsewhere are `{"error": "<message>"}` with a 4xx/5xx status.

`GET /v1/hello` and `POST /v1/pair` (below) never require the token.

Any route may answer `503 {"error": "Server busy; try again shortly"}` while
too many requests are being handled at once: 8 without a valid token (the
dashboard page, discovery, pairing and 401s), 32 with it. Transcriptions and
event streams have their own limits below.

## Discovery and pairing

A client finds hosts on the user's tailnet without the user typing an
address, and pairs with a password the host's operator chose instead of the
long token.

### Pairing password

The operator may set a pairing password (`FAIRSPOKEN_HOST_PAIRING_PASSWORD`,
or `pairingPassword` in the host config file, the env var winning). Rules:

- 6–128 characters. A six-digit number is allowed.
- Setting a password on a host with no token makes the host generate one
  (32 random bytes, base64url, no padding) and persist it, because pairing
  must hand the client a token. Set through `POST /v1/config`, the generated
  token is required from the next request on (a dashboard opened without a
  token pairs to get it).
- Stored in the host config file next to the token (same file, `0600` where
  the platform supports it). It is never returned by any route, logged, or
  sent in events. `/v1/stats` reports only `"pairingEnabled": bool` and
  `"pairingPasswordSource"`: `"env"` (`FAIRSPOKEN_HOST_PAIRING_PASSWORD`),
  `"saved"` (the config file) or `null` with pairing off.
- `POST /v1/config` accepts `pairingPassword: string | null` (`null` or `""`
  turns pairing off) with the same validation; the answer reports
  `pairingEnabled`, never the password. While the env var sets the password
  (`pairingPasswordSource: "env"`), any `pairingPassword` answers `409` and
  nothing in that update applies: the env var would win again at the next
  start.

### GET /v1/hello (no auth)

Identifies a Bark host to a scanning client. Answers `200`:

```jsonc
{
  "service": "fairspoken-host",   // clients ignore any other value
  "protocol": 2,                  // the protocol version (below)
  "name": "Studio Mac",           // operator-set display name, else the machine's host name
  "serverVersion": "0.4.0",
  "auth": "password",             // none: no token | password: pair with POST /v1/pair | token: token set, no pairing password
  "features": ["polish"]          // optional routes and capabilities this host has (below)
}
```

It reveals nothing else (no models, clients or stats). Hosts answer it
cheaply; clients probe many addresses at once.

`protocol` is 2. It changes whenever the protocol changes in a way that a
client or host written for the earlier version cannot follow. Version 2
brought the transcription request and answer of
[Transcribing](#transcribing) and live text. A client lists only hosts
whose `protocol` it speaks, and says that a host it was given by hand needs
updating when it does not.

`features` names the optional routes that the host serves and the optional
capabilities that it has. `polish` is
[`POST /v1/polish`](#post-v1polish-optional). A client checks for a name
before it calls the route. A host that answers without `features`, or
without the name in it, does not serve the route, and the client carries on
without it. `cleanupTagger` says that a cleanup tagger makes the deletions
of the host's cleanup (see [The cleanup tagger](#the-cleanup-tagger)). It
needs nothing from the client. Clients ignore names they do not know. Adding
a name does not change `protocol`.

### POST /v1/pair (no auth)

Body (`deny_unknown_fields`, at most 4 KB, else `413`):
`{"password": "<string>", "clientName": "<string>"?}`. `clientName` is
informational, e.g. "Dev's MacBook"; the host trims it, strips control
characters and truncates it to 64 characters (never rejects it), and may show
it in its client list.

| Status | Body | When |
| --- | --- | --- |
| `200` | `{"token": "<token>", "name": "<host name>"}` | Password matches. `token` is the host token. |
| `200` | `{"token": null, "name": "<host name>"}` | The host has no token (`auth: "none"`); nothing to pair. |
| `401` | `{"error": "wrong password"}` | Mismatch. |
| `404` | `{"error": "pairing disabled"}` | Token set but no pairing password. |
| `429` | `{"error": "too many attempts", "retryAfterSeconds": n}` | Rate limit (below). Also sets `Retry-After`. |
| `400` | `{"error": "<message>"}` | Malformed body. |

- The comparison is constant-time.
- Rate limit: at most 5 failed attempts per client address per 10 minutes,
  and 20 failed attempts across all addresses per 10 minutes. Once exceeded,
  every attempt (right or wrong) from that scope answers `429` until the
  window has room again. Successes don't count. State is in memory only.
- Each attempt with a well-formed body that is not rate-limited emits a
  `pairing` event on `/v1/events`: `{at, client, clientName, ok}`
  (`clientName` cleaned as above or `null`; `ok` is true for either `200`,
  including `token: null`). `429` answers emit nothing.
- The rate limit's client address is the peer IP, or for a loopback request
  (a local proxy such as `tailscale serve`) the last `X-Forwarded-For` value,
  the hop the proxy appended (earlier values come from the client), else
  `Tailscale-User-Login`. The event's `client` follows the `/v1/stats`
  `client` rule.

### Client discovery (informative)

Clients scan with the Tailscale CLI, which every desktop Tailscale install
ships: `tailscale status --json` (look on `PATH`, then
`/Applications/Tailscale.app/Contents/MacOS/Tailscale` on macOS and
`%ProgramFiles%\Tailscale\tailscale.exe` on Windows). For `Self` and every
peer with `Online: true` (skipping phones and TVs: `OS` `iOS`, `android`,
`tvOS`), the client probes in parallel (≤ 32 at once, 1.5 s timeout each):

1. `https://<DNSName without the trailing dot>/v1/hello`, for a host
   published with `tailscale serve` over HTTPS,
2. `http://<DNSName without the trailing dot>/v1/hello` (port 80), for one
   published with `tailscale serve` over plain HTTP, and
3. `http://<first IPv4 in TailscaleIPs>:48173/v1/hello`, for a host bound to
   `0.0.0.0` or its Tailscale address on the default port.

Clients also probe `http://127.0.0.1:<port>/v1/hello` for hosts on the same
computer, on the default port and (on macOS) on the port in Bark
Server's `host-config.json`. These come first in the list and are probed even
when Tailscale isn't installed or running. When the same host (same name and
port) answers both on loopback and on this computer's Tailscale address, only
the loopback entry is listed, so a client on the host's own computer saves
`127.0.0.1`.

A host bound to one specific non-loopback address (its Tailscale IP) also
listens on `127.0.0.1` at the same port, best effort, so apps on its own
computer can reach it whichever address they saved.

A peer that answers with `service: "fairspoken-host"` is listed once, at the
first URL in that order that answered. Without the CLI, or for a
non-default port, the user can type a machine name or `name:port`, which the
client probes the same way (MagicDNS resolves bare machine names). A bare
name only works over HTTP unless the CLI expands it to the full `*.ts.net`
name, because `tailscale serve` certificates cover only that name. After a
successful pair, the client saves the URL and token into its existing
remote-host settings and runs its normal connection test.

### App servers (informative)

Each Bark app is a client of a host. It runs a host of its own inside its
process, on `127.0.0.1`, and that host is the default: the desktop app runs
the Rust host and the Mac app runs the Swift host. The app's own host loads
the speech model once and serves the app and, if the person allows it, other
apps on the same computer, such as BuildDog's Bark extension.

- **Sharing on** (the default): the host listens on `127.0.0.1:48173`, or on
  a free port when another host already has that one. It has a token, which
  the app keeps in the host's config file, and other apps need that token or
  the pairing password that the person may set in the app's settings.
- **Sharing off**: the host listens on a free port that only the app knows,
  pairing is off, and its token is made anew at each start and kept in
  memory, so no other app can use it.
- **Sharing with my devices** (Mac app; it needs sharing on, and is off by
  default): the host also listens on the computer's Tailscale address, at the
  same port and with the same token and pairing password, so the person's
  other computers find it on their tailnet. The app follows the Tailscale
  address while the setting is on, and the listener closes when sharing is
  turned off.

The person may choose a host on their tailnet instead, from the discovered
list or by its address. The app never moves a dictation from its own host to
another machine without that choice. When a chosen tailnet host does not
answer, the app may transcribe on its own host instead, with a short notice,
because the audio then stays on the computer.

## Endpoints

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/` | Dashboard HTML (no auth; it authenticates its own calls) |
| GET | `/favicon.ico` | `204`, no auth |
| GET | `/v1/hello` | Discovery identity (no auth, below) |
| POST | `/v1/pair` | Exchange the pairing password for the token (no auth, below) |
| GET | `/v1/health` | `{ok, mode: "standalone-host", backend, serverVersion}` |
| GET | `/v1/stats` | Full host snapshot (below) |
| GET | `/v1/events` | Live Server-Sent Events feed (below) |
| POST | `/v1/config` | Change live configuration |
| POST | `/v1/models/download` | Install a model on the host |
| POST | `/v1/polish` | Clean up a transcript (optional, below) |
| POST | `/v1/transcriptions` | Transcribe a complete recording (see [Transcribing](#transcribing)) |
| POST | `/v1/transcriptions/stream` | Transcribe audio frames while the client speaks |
| GET | `/v1/transcriptions/live` | The text of a stream as it is heard (Server-Sent Events) |
| GET | `/v1/update` | Self-update status (optional, below) |
| POST | `/v1/update/check`, `/v1/update/install`, `/v1/update/restart`, `/v1/update/settings` | Drive the self-updater (optional) |

### POST /v1/config

Body (every field optional; `deny_unknown_fields`):
`{maxActiveStreams 1–32, maxRecordingSeconds 10–600, useGpu, model | workerModels[], pairingPassword, voiceActivityDetection, polishModel}`
(`pairingPassword` as in "Pairing password" above).
`model` sets every worker; `workerModels` must list exactly one id per
worker. `voiceActivityDetection` turns the speech detection model on or off
for the next jobs. `polishModel` is a polish model's catalog id, or `null` for
none (see [POST /v1/polish](#post-v1polish-optional)). A host without polish
models answers `400` for any id. All fields validate before any apply; the
result persists to the host config file. Answers `{maxActiveStreams,
maxRecordingSeconds, useGpu, model, workerModels, pairingEnabled,
voiceActivityDetection, polishModel}`; `409` for `pairingPassword` while
`FAIRSPOKEN_HOST_PAIRING_PASSWORD` is set, and for any `polishModel` while
`FAIRSPOKEN_HOST_POLISH_MODEL` is set (before the value is checked). Worker count and queue capacity are
restart-only.

These are the settings that belong to the server. A client that runs its own
host (see [App servers](#app-servers-informative)) changes them here when
the person changes the speech model, the polish model or speech detection.
The person's own settings, such as the dictionary, snippets and styles,
travel with each request instead.

### POST /v1/models/download

Body `{"model": "<id>"}`. Answers `202 {model, status: "downloading"}`;
`409` if a download is already running. Progress appears as
`modelDownload` in `/v1/stats` and as `model_download` events.

### POST /v1/polish (optional)

Cleans up text that the client already has, such as a dictation that the
person edited and wants polished again. A transcription does not need it: its
answer is already cleaned and polished. A host that serves it lists `polish`
in the `features` of `GET /v1/hello`. Both hosts serve it. The Swift host has
no polish model, so its answer is always the tidied text. It needs the token
like any other route.

The body is the Bark Cloud `/v1/polish` request plus `afterText`, so a client
can send one body to either service. At most 256 KB, else `413`. Unknown
fields are ignored.

```jsonc
{
  "text": "um so i think we should uh go with the second option",  // required
  "language": "en",               // optional; without it only rules that suit every language run
  "appContext": {                 // optional, as are its fields
    "bundleId": "com.example.mail", "appName": "Mail",
    "category": "email",          // accepted; the host categorizes bundleId itself
    "tone": "default"             // default | casual | formal | off (no model pass)
  },
  "surroundingText": "Hi Sam,",   // optional: the text before the cursor
  "afterText": "Thanks",          // optional: the text after the cursor
  "vocabulary": ["Railway"],      // optional: the user's dictionary terms
  "format": "email"               // optional: email | chat | document | notes | code | plain
}
```

The answer is `200`:

```jsonc
{
  "text": "So I think we should go with the second option.",
  "polished": true,               // the text is a polish model's answer
  "steps": ["tidy", "model"]      // what shaped the text, in order
}
```

What the host does, in order:

1. **tidy**, always: the desktop app's deterministic cleanup
   (`transcript_cleanup::tidy`). It removes fillers and stutters and fixes
   stray capitals, and it never adds a word. Vocabulary terms keep their
   capitals. English-only rules run when `language` starts with `en`.
2. **model**, when the operator configured a polish model (below): the
   desktop app's local polish pass on the same managed llama.cpp runtime,
   with the same reply format and output guards. Among them, a dictionary
   term that was not spoken, or one medicine turned into another, rejects
   the answer. The client only ever gets the text. The model
   gets the `vocabulary` terms that the transcript sounds like, `format` and
   the tone. It is not shown `surroundingText` or `afterText`: small models
   copy that text into their answer (see docs/polish-input.md).
3. The edges are fitted to the cursor without a model. After
   `surroundingText` that ends mid-sentence, a capital that the cleanup added
   comes off the first word. Before `afterText` that carries on the sentence
   (it starts with a lowercase letter or with `,`, `;`, `:` or `)`), a final
   period that was not spoken comes off.

`polished` is `false`, and `steps` is `["tidy"]`, whenever the model's answer
is not used: no model is configured, it is still being installed or loaded,
the transcript is empty or only fillers, `tone` is `off`, the
destination is a terminal, a guard rejected the answer, or four passes are
already running or waiting for the model. That is never an error; the text is
still the tidied transcript. The host logs the reason without the text.

| Status | When |
| --- | --- |
| `200` | Always, once the request is valid. |
| `400` | Not JSON, `text` missing or not a string, a field of the wrong type, an unknown `format`, or a `language` longer than 35 characters. The message never quotes the request. |
| `413` | The body is over 256 KB; `text`, `surroundingText` or `afterText` is over 8,000 characters (the local model's limit); or `vocabulary` has over 1,000 terms or a term over 200 characters. |

A model pass usually takes well under a second. The first one after the host
starts may wait for the model to load, and a pass can take up to 45 seconds,
so give the request a generous timeout.

**Configuration.** `FAIRSPOKEN_HOST_POLISH_MODEL`, `polishModel` in the
host config file, or `polishModel` in `POST /v1/config` names the model: a
catalog id (`speakoflow-mini`, `qwen3.5-0.8b`, `qwen3.5-2b`, `qwen3.5-4b`) or
`off`. The environment variable wins when it is set. Unset means no model
pass. An unknown id in the environment or the file fails startup. The same
model serves `/v1/polish` and the polish step of a transcription.

The host keeps polish models in the `polish` folder of its model directory,
which the desktop app on the same computer also uses. At startup, and when
`POST /v1/config` names another model, it installs the runtime and the model
when they are missing (from `modelLinks`,
`FAIRSPOKEN_MODEL_LINKS` or `--model-link` when one names the model, else
from Hugging Face), then loads the model and keeps it loaded. Progress goes to
the host's log. The runtime is a separate process. The host stops it before
an update restart and when it gets `SIGTERM`, `SIGINT` or `SIGHUP` (one
that it was started ignoring, as `nohup` ignores `SIGHUP`, stays ignored). A host
that is killed outright, or ended from outside on Windows, leaves it running
until it is stopped by hand.

### Self-update (optional): /v1/update…

Implemented by the standalone Rust host, which updates itself from the
`host-<channel>.json` feeds. A host updated some other way (the Swift host
ships inside a Sparkle-updated Mac app) answers `404` and the dashboard hides
its update controls. All routes need the token like any other.

`GET /v1/update`:

```jsonc
{
  "currentVersion": "0.2.0",
  "channel": "stable",            // stable | nightly
  "channelSource": "version",     // env (FAIRSPOKEN_HOST_UPDATE_CHANNEL) | saved | version
  "defaultChannel": "stable",     // derived from currentVersion
  "autoUpdate": false,
  "checksEnabled": true,          // false with FAIRSPOKEN_HOST_UPDATE_CHECKS=0
  "platform": "linux-x86_64",     // the feed's platform key, null if unpublished
  "state": "available",           // idle | checking | available | downloading | ready | restarting | error
  "available": {                  // null unless an update is offered
    "version": "0.3.0", "channel": "stable",
    "notes": "https://github.com/…/releases/tag/v0.3.0", "pubDate": "2026-10-05T12:00:00Z",
    "switchToStable": false       // true: nightly build on the stable channel, offered a lower stable
  },
  "progress": null,               // {downloadedBytes, totalBytes|null, percentage|null} while downloading
  "error": null,
  "lastCheckedMs": 1791200000000, // null before the first check
  "installedVersion": null,       // set in "ready"
  "restartMode": "service"        // service: exit 75 for launchd/systemd; reexec: re-executes itself
}
```

- `POST /v1/update/check` starts a check: `202` + status (`state:
  "checking"`); `409` while installing or when an update awaits a restart.
- `POST /v1/update/install` downloads, verifies (sha256 and minisign) and
  installs the offered update: `202` + status (`downloading`, then `ready` or
  `error`); `409` with nothing offered or while busy.
- `POST /v1/update/restart` restarts into the installed update once in-flight
  work has finished (at most 60 s): `202` + status (`restarting`); `409`
  unless `ready`. The connection drops; poll `GET /v1/health` until
  `serverVersion` changes.
- `POST /v1/update/settings` body `{channel?: "stable" | "nightly" | null,
  autoUpdate?: bool}` (`deny_unknown_fields`; `null` follows the running
  version). Persists to the host config file as `updateChannel` /
  `autoUpdate`, answers `200` + status, `400` for invalid values. A channel
  change starts a check.

A feed that does not exist yet (404: `host-stable.json` appears with the
first stable release, `host-nightly.json` with the first nightly) counts as
up to date, not as an error. The host binary is found in the archive by file
name (`transcription-host`, `transcription-host.exe` on Windows) at any depth.
The host checks ~30 s after start and every 6 h. A check only records the
offer; it installs on its own only with `autoUpdate`, and then restarts
when no stream, queued or running job remains.

### GET /v1/stats

```jsonc
{
  "serverVersion": "0.1.0", "bindAddr": "127.0.0.1:48173", "uptimeSeconds": 812,
  "activeSessions": 2, "activeStreams": 1, "queuedJobs": 0, "runningJobs": 1,
  "workerCount": 2, "queueCapacity": 8, "maxActiveStreams": 4,
  "maxRecordingSeconds": 600, "useGpu": true, "pairingEnabled": true,
  "pairingPasswordSource": "saved",          // env | saved | null (pairing off)
  "voiceActivityDetection": true,            // the speech detection model is on
  "polishModel": null,                       // the polish model's id, or null for none
  "cleanupTagger": null,                     // the cleanup tagger's model id, or null for the rules
  "model": "parakeet-tdt-0.6b-v3",          // or "mixed" when workers differ
  "models": [                                // every model this build can serve
    { "id": "parakeet-tdt-0.6b-v3", "name": "Parakeet TDT 0.6B v3",
      "publisher": "NVIDIA", "sizeBytes": 2549805858, "installed": true,
      "assignedWorkers": [0, 1] }
  ],
  "modelDownload": null,                     // {model, stage, percentage, error}
  "rejectedJobs": 0, "failedJobs": 0, "totalTranscriptions": 41,
  "totalAudioSeconds": 512.4, "averageQueueMs": 3, "averageProcessingMs": 140,
  "workers": [{ "index": 0, "state": "transcribing",
    "assignedModel": "parakeet-tdt-0.6b-v3", "modelAvailable": true,
    "loadedModel": "parakeet-tdt-0.6b-v3", "completedJobs": 20, "lastError": null,
    "job": { "id": 43, "model": "…", "source": "stream", "client": "100.64.0.7",
             "audioSeconds": 0.0, "elapsedMs": 2140 } }],
  "queue":   [{ "id": 42, "model": "…", "source": "batch", "client": "…",
                "audioSeconds": 4.1, "waitingMs": 12 }],
  "streams": [{ "id": 12, "client": "100.64.0.7", "elapsedMs": 2200 }],
  "clients": [{ "address": "100.64.0.7", "requests": 9, "completed": 8,
                "rejected": 0, "failed": 1, "totalAudioSeconds": 61.0,
                "lastSeenMs": 1759600000000, "lastModel": "…" }],
  "recent":  [{ "id": 41, "completedAtMs": 1759600000000, "durationSeconds": 7.9,
                "backend": "parakeet", "model": "…", "source": "stream",
                "client": "…", "queueWaitMs": 2, "processingMs": 131 }]
}
```

Worker `state` is `idle`, `loading`, `transcribing` or `model-unavailable`.
`source` is `stream` or `batch`. `client` is the peer IP, or for loopback
requests the first `X-Forwarded-For` / `Tailscale-User-Login` value. It is
for display only; the pairing rate limit uses the last hop (see
`POST /v1/pair`).
`models` sizes are on-disk bytes when installed, else the download size.
`queue[].id` and `workers[].job.id` are job ids and `streams[].id` stream ids,
matching the ids in `/v1/events`.

`cleanupTagger` is the model id of the loaded cleanup tagger: the first
twelve hex digits of its model file's SHA-256, such as `"3f2a9c1d8e7b"`. It
is `null` while the rules make the deletions. It is never the model's path.

### GET /v1/events

A Server-Sent Events stream of host activity. Never carries transcript text
or audio.

Response: `200`, `Content-Type: text/event-stream`, `Cache-Control: no-cache`,
`Connection: close`, `X-Accel-Buffering: no`. HTTP/1.1 requests get
`Transfer-Encoding: chunked` with one chunk per frame; HTTP/1.0 gets a body
delimited by connection close. Every frame is flushed as it is produced.

Frame format (one JSON object on a single `data:` line):

```
event: <type>\n
data: <json>\n
\n
```

Idle heartbeat every 15 s: the comment frame `: ping\n\n`.

The first frame is always `snapshot`, whose data is exactly the `/v1/stats`
body. The snapshot and subscription are taken atomically, so applying the
events that follow to it yields the current state with no gap or overlap.

| Event | Data |
| --- | --- |
| `snapshot` | `/v1/stats` body |
| `stream_started` | `{at, streamId, client}` |
| `stream_finished` | `{at, streamId, client, audioSeconds}` (`0` if the upload failed) |
| `job_queued` | `{at, jobId, client, source, model, audioSeconds}` |
| `job_started` | `{at, jobId, worker, model, client, queueWaitMs}` |
| `job_completed` | `{at, jobId, worker, model, client, audioSeconds, processingMs}` |
| `job_failed` | `{at, jobId, worker, client, error}` |
| `worker_state` | `{at, worker, state, model}` |
| `model_download` | `{at, model, stage, percentage, error?}` |
| `pairing` | `{at, client, clientName, ok}` (see `POST /v1/pair`) |

Semantics:

- `client` is a string or `null`. `worker` is a worker index.
- `job_queued.model` is the configured model (or `"mixed"`); the serving
  model is known from `job_started`. A stream job is queued with
  `audioSeconds: 0` as soon as the stream opens, so the worker decodes while
  the client speaks; `job_completed.audioSeconds` is the real length.
  Stream ids and job ids are separate counters.
- Every `job_queued` is followed by exactly one terminal event:
  `job_completed` or `job_failed`. `job_failed.worker` is `null` when the job
  never reached a worker (queue full: `"Transcription queue is full"`); a
  stream whose upload broke off ends with `"Stream upload aborted"`.
- A job's terminal event precedes its worker's `worker_state` back to `idle`.
- `worker_state` is sent only on change. `state` uses the `/v1/stats` values;
  `model` is what the worker holds or is working towards (`null` when idle
  with nothing loaded).
- `model_download.stage` is `starting`, `downloading`, `validating`, `ready`
  or `error`; `error` is present only for `error`. Repeated identical
  progress is not re-sent. On `ready`, refetch `/v1/stats` for `models`.
- Unknown event types must be ignored (the set may grow).

Limits: at most 16 concurrent subscribers; the 17th gets
`503 {"error":"Too many event subscribers (limit 16)"}`. Each subscriber has
a 256-frame buffer; one that falls further behind is disconnected (never
blocking transcription) and should reconnect to resync from a new snapshot.
A vanished client is detected at the next failed write (at worst one
heartbeat later), which frees its slot.

## Transcribing

`POST /v1/transcriptions` takes a complete recording, and
`POST /v1/transcriptions/stream` takes the audio while the person is still
speaking. Both take the same options and give the same answer: the text to
insert, finished. The host runs every text step itself, with bark-core
(`crates/bark-core`): the person's dictionary, the cleanup, their
corrections and snippets, the style's layout, the polish model and the fit to
the text around the cursor. A client records, shows the text and inserts it.

A stream can also send its text as it is heard, on a second connection: see
[Live text](#get-v1transcriptionslive).

### The request frame

A transcription body may start with a request frame, which carries the
options as JSON:

```
u32 LE 0 | u32 LE byte_count | byte_count bytes of UTF-8 JSON
```

The leading zero marks the frame. An audio frame starts with its sample
rate, which is never 0, and a WAV file starts with `RIFF`. `byte_count` is at
most 524288 (512 KiB). A larger one answers `413`. A body without a request
frame is transcribed with every option at its default.

On `/v1/transcriptions/stream`, more request frames may come between the
audio frames and after the last one, at most 8 in a body. Each one's fields
replace the same fields of the frames before it, so that a client can send
what it learns while the person speaks, such as the shape of text that the
destination wants, and what it only knows at release, such as the text around
the cursor. `language`, `vocabularyHints`, `superMode` and `liveId` are read
from the first frame only, because the speech model is already running; in a
later frame they are ignored. A polish pass that runs during the stream uses
the options as they stand when it starts. A ninth request frame answers
`400`.

### Options

Every field is optional. Unknown fields are ignored.

```jsonc
{
  "language": "en",                // a BCP 47 tag, or "auto" (the default)
  "vocabularyHints": ["Railway"],  // words the speech model is primed with, such as words on the screen
  "vocabulary": ["Kubernetes"],    // the person's dictionary terms
  "vocabularyPacks": ["medical"],  // the vocabulary packs that the person turned on
  "corrections": [                 // the person's corrections, among them a term's misspellings
    { "from": "cube cuddle", "to": "Kubernetes",
      "caseSensitive": false, "wholePhrase": true, "models": [], "enabled": true }
  ],
  "snippets": [{ "trigger": "my email", "expansion": "dev@example.com", "enabled": true }],
  "style": "clean",                // verbatim | casual | clean | email | document | notes | code
  "cleanup": { "fillers": true, "selfCorrections": true, "spokenCommands": true },
  "app": { "bundleId": "com.apple.mail", "name": "Mail", "category": "email" },
  "format": "email",               // email | chat | document | notes | code | plain
  "multiline": true,               // the destination takes line breaks
  "richText": false,               // the destination takes rich text as well as plain
  "polish": false,                 // run the host's polish model
  "tone": "default",               // default | casual | formal
  "textBefore": "Hi Sam,",         // the text before the cursor
  "textAfter": "Thanks",           // the text after the cursor
  "superMode": false,              // ask for super mode (see Super mode)
  "liveId": "8f3c0e9a1b2d4c5e"     // stream only: the id of its live text
}
```

- `language` picks the cleanup rules: the English rules run only when it
  starts with `en`. With `auto`, only the rules that suit every language run,
  and an engine that can detect the language does.
- `vocabularyHints` reach the speech model and keep their capitals in the
  text. `vocabulary` are the person's dictionary terms: the dictionary stage
  writes them in where the text sounds like them, and the polish model is
  told about the ones that the text refers to. `vocabularyPacks` names the
  word lists that the person turned on, by id. The host keeps the capitals of
  the pack terms that the text contains. It ignores ids that it does not
  know.
- `corrections` replace `from` with `to` after the cleanup. A correction
  whose `to` is a dictionary term also tells the dictionary stage how that
  term is misheard. `caseSensitive` and `wholePhrase` default to `false`,
  `enabled` to `true`, and `models` to `[]`, which means every speech model.
  Otherwise the correction applies only when the model that ran is listed.
- `snippets` expand a spoken `trigger` into its `expansion`. `enabled`
  defaults to `true`.
- `style` decides the cleanup and the layout (the `Style` of bark-core). The
  default is `clean`. `cleanup` holds the person's three switches, each
  `true` by default. They can only turn off steps that the style runs.
- `app` is where the text goes. The host works out `category` (`messaging`,
  `email`, `docs`, `code`, `terminal` or `other`) from `bundleId` when it is
  absent. The polish model's tone setting is chosen by the category, and
  nothing destined for a terminal is polished.
- `format` is the shape of text that the polish model is asked for. Without
  it, the style decides: `email` for the email style, `document`, `notes` and
  `code` for theirs, and `plain` otherwise.
- `multiline` (default `true`) allows line breaks and layouts over several
  lines. `richText` (default `false`) allows the answer's `html`.
- `polish` (default `false`) asks for the host's polish model. `tone`
  (default `default`) is the tone that it writes in.
- `textBefore` and `textAfter` let the host fit the text to where it goes.
  Neither is shown to the polish model, because small models copy that text
  into their answer (see docs/polish-input.md).

Limits: `vocabularyHints` and `vocabulary` at most 1,000 terms each, and a
term at most 200 characters. `vocabularyPacks` at most 64 ids. `corrections`
at most 2,000, `snippets` at most 500, and any `from`, `to`, `trigger` or
`expansion` at most 8,000 characters.
`textBefore` and `textAfter` at most 8,000 characters each. Over a limit
answers `413`. Every request frame is checked, including the later frames of
a stream and the fields in them that are ignored. A field of the wrong type, an unknown `style`, `format`,
`tone` or `category`, a `language` longer than 35 characters, or a malformed
`liveId` answers `400`. The batch route ignores `liveId` without checking
it. No error message quotes the request.

### What the host does

1. **transcribe.** The speech model hears the audio. That is `rawText`.
2. **cleanup.** bark-core's pipeline runs on `rawText`: the dictionary stage,
   the cleanup that the style and the switches allow, the corrections and
   snippets, and the style's layout. That is `cleanedText`, its `edits` and,
   for a rich-text destination of a style that has one, its `html`. On a
   host with a cleanup tagger, the tagger makes the deletions of English
   text (see [The cleanup tagger](#the-cleanup-tagger)).
3. **polish**, when `polish` is `true`, the host has a polish model ready,
   the style is not `verbatim` and the destination is not a terminal. The
   model rewrites `rawText` in `tone` and `format`. Its answer goes through the
   same guards as on the desktop: among them, a dictionary term that was not
   spoken, or one medicine turned into another, rejects it. The same
   pipeline as in step 2 then runs on the answer. That is `polishedText`.
   During a stream the host polishes each stretch of speech that the speech
   model has finished with while the person is still talking, so at release
   only the last stretch waits for the model.
4. **edges.** With `textBefore` or `textAfter` (even an empty one), the
   edges are fitted to the cursor without a model. After `textBefore` that
   ends mid-sentence, the first word loses a capital that only marked the
   start of a sentence, while a name or a dictionary term keeps its capital.
   Before `textAfter` that carries on the sentence (it starts with a
   lowercase letter or with `,`, `;`, `:` or `)`), a final period comes off
   when `rawText` does not end with one.

`text` is `polishedText` when there is one and otherwise `cleanedText`, with
its edges fitted. A polish model that is missing, still loading, busy, or
whose answer was rejected is never an error. The answer then has
`polishedText: null` and the cleaned text, and the host logs the reason
without the text.

### The answer

`200`:

```jsonc
{
  "text": "So I think we should go with the second option.",   // insert this
  "rawText": "um so i think we should uh go with the second option",
  "cleanedText": "So I think we should go with the second option.",
  "polishedText": null,           // the polish model's text after step 3, or null
  "html": null,                   // the layout as minimal HTML, or null
  "edits": [{ "kind": "filler", "removed": "um", "inserted": "" }],
  "steps": ["transcribe", "cleanup"],
  "polishFailed": false,          // polish was asked for and the model failed or ran out of time
  "timings": { "queueMs": 0, "transcribeMs": 131, "cleanupMs": 1, "polishMs": 0, "totalMs": 133 },
  "durationSeconds": 3.2,
  "backend": "parakeet",
  "model": "parakeet-tdt-0.6b-v3",
  "serverVersion": "0.4.0"
}
```

- `edits` are the changes from `rawText` to `cleanedText`, in transcript
  order. `kind` is `filler`, `repetition`, `restart`, `selfCorrection`,
  `spokenCommand`, `punctuation`, `formatting` or `vocabulary`. They let a
  client show what the cleanup took out.
- `steps` names what shaped `text`, in this order: `transcribe` and `cleanup`
  always, `polish` when `polishedText` is not null, and `edges` when the
  request had `textBefore` or `textAfter`, even an empty one. When the speech model heard
  nothing, `steps` is `["transcribe"]` and every text is empty.
- `polishFailed` is `true` when the request asked for polish, the host has a
  polish model, and the model's pass failed or ran out of time, so `text` is
  the cleaned text instead. A client tells the person, because they asked
  for polish and did not get it. It is `false` in every other case, among
  them no polish model, a model that is still loading or busy, a destination
  that is never polished, and an answer that a guard rejected.
- `timings` are milliseconds. `queueMs` is how long the job waited for a
  worker. `transcribeMs` runs from the end of the upload (for a stream) or the
  start of the job (for a complete recording) until `rawText` was ready.
  `cleanupMs` is step 2 and the pipeline run of step 3. `polishMs` is the wait
  for the polish model after the upload ended, 0 when no model pass ran
  then. `totalMs` runs
  from the end of the upload until the answer was ready.
- `backend` is the engine that ran (`"parakeet"` or `"whisper"`) and `model`
  the model id of the worker that served the job. Both are the host's choice,
  never the client's.
- `superMode` and `secondaryModel` are added when the request asked for super
  mode (see [Super mode](#super-mode-optional)).

### POST /v1/transcriptions

Body: an optional request frame, then a WAV file (mono or stereo PCM16, any
rate from 1 to 192000 Hz). Only the one request frame at the start is
allowed here. `Content-Type` is informational:
`application/vnd.fairspoken.transcription` with a request frame,
`audio/wav` without one.

Status: `413` over the size or duration limit (the duration is checked from
the WAV header before the audio is decoded) or a request frame over its
limits, `400` for a sample rate outside 1–192000 Hz, a body that is not a
WAV file, or a bad request frame, `429` when the queue or the stream capacity
is reached or as many complete uploads are in flight as workers plus queue
slots (checked before the body is read), `500` for a worker failure.

### POST /v1/transcriptions/stream

`Content-Type: application/vnd.fairspoken.transcription` (informational; the
host does not require it). A chunked request body of frames: audio frames
sent as the audio is captured, and request frames as described in
[The request frame](#the-request-frame):

```
u32 LE sample_rate | u32 LE sample_count | sample_count × i16 LE samples
```

The first frame is usually a request frame, which also carries the
`liveId`. `sample_rate` must stay constant (1–192000), at most 192000 samples per frame;
a zero-count frame is a no-op. Closing the body ends the recording. A body
with no audio samples, even one with request frames, answers `400`. The
answer is the same as for `/v1/transcriptions`. A stream that sends no frame
for 30 s loses its job, which ends with `"Stream upload aborted"` so the
worker is free again (a phone that dropped off the network never holds it).

A stream with a `liveId` that another stream is using answers `409`.

### GET /v1/transcriptions/live

`GET /v1/transcriptions/live?id=<liveId>` sends the text of the stream whose
request frame has that `liveId` as it is heard. It needs the token like any
other route, and as a `GET` it may carry it as `?token=`.

Why a second connection rather than events in the stream's own answer: a
client sends the audio and reads the answer on one connection only after the
upload ends, as `reqwest`'s blocking client and `URLSession` do, and a
reverse proxy such as `tailscale serve` may hold back or end an answer that
starts while its request is still arriving. A second `GET` works with every
client and every proxy that already passes `/v1/events`, and it uses the same
Server-Sent Events writer.

`liveId` is 16 to 64 characters of `A–Z`, `a–z`, `0–9`, `-` and `_`. A client
picks a new random one for each stream, so that nobody can guess it. A
malformed one answers `400`.

The answer is `200` with the headers, framing and `: ping` heartbeat of
`/v1/events`. Its events:

| Event | Data |
| --- | --- |
| `partial` | `{revision, committed, tentative}` |
| `cleaned` | `{text}`: the text without polish, once the upload has ended and the cleanup is done |
| `final` | the stream's answer, exactly as its `POST` answers it |
| `error` | `{status, error}`: the status and message of the stream's error answer |

- Each `partial` replaces the one before it. `revision` counts up from 1.
  `committed` is the text of audio that the speech model will not decode
  again. When the request asked for polish and the host has a model, a
  stretch of `committed` text may be replaced once more, by its polished
  form. `tentative` is the rest, which may change with the next `partial`.
  Showing `committed` followed by `tentative` shows everything heard so
  far.
- `cleaned` comes once, after the last `partial` and before the polish step
  at release starts. Its `text` is `cleanedText` with its edges fitted, which
  is what `text` will be if the polish model's answer is not used. A client
  that lets the person skip the polish inserts this text and closes the
  stream's connection without waiting for the answer. A host may stop the
  polish pass when it notices that the connection has gone, but it need not.
  The stream still counts as a finished job.
- After `final` or `error` the host ends the answer.
- The `GET` and the stream may arrive in either order. The host keeps the id
  for 30 s waiting for the other one. A `GET` whose stream has not started
  by then gets `error` with `{"status": 404, "error": "No stream with this
  id"}`. A `GET` for a stream that has already ended gets its `final` or
  `error` at once, for 30 s after the end.
- At most 4 `GET`s per id are open at once. A fifth answers `503`. Live
  `GET`s do not count toward the 16 subscribers of `/v1/events`.
- The host sends the answer's head at once, before the first event, so that
  a client knows that it is subscribed.

Live text never appears in `/v1/events`.

### The cleanup tagger

A cleanup tagger is a small model that labels each word of a transcript:
keep it, or drop it as a filler, a restart, a corrected phrase or the cue of
a correction, with the mark that should follow it and a change to its case.
`training/cleanup-tagger` trains it and describes it. When a host has one,
it makes the deletions of step 2 for English text instead of the rules.
Everything else in step 2 stays as it was: the dictionary, the spoken
commands and spoken forms, the punctuation tidy and sentence case, the
corrections and snippets, and the layout. The person's switches and the
style still decide which kinds of deletion may happen, a quoted word is
never changed, and other languages use the rules. A client asks for nothing
and gets the same answer fields. `edits` lists the tagger's deletions with
the same kinds as the rules' (`filler`, `repetition`, `restart`,
`selfCorrection`), and the marks and capitals that it changed as
`punctuation`.

The model is never downloaded. The owner puts a model directory, as
`training/cleanup-tagger/export.py` writes it, on the host's computer:

- By default, the host looks for it in a folder called `cleanup-tagger`
  next to its config file. For the standalone Rust host that is the folder
  of `FAIRSPOKEN_HOST_CONFIG_PATH`, or of the default `host-config.json`.
  For a host inside an app, it is the app's own data folder, beside the
  app's host config file.
- `cleanupTagger` in the host config file names another folder. A relative
  path is relative to the config file's folder. `off` turns the tagger off.
- `FAIRSPOKEN_HOST_CLEANUP_TAGGER` does the same and wins over the file.

The setting is read at startup only. The host loads the model in the
background, so dictations that arrive first use the rules. A model that is
missing, fails its checks (the strict checks of `runtime.json`, and the
model file's size and SHA-256) or cannot run is logged in one line with the
reason, and the rules make the deletions. It never stops the host or fails a
dictation. If the tagger fails on a line of text, the rules do that line.

`/v1/stats` reports the model id as `cleanupTagger`, and `/v1/hello` lists
`cleanupTagger` in `features` while a model is loaded. Neither reports where
the model is.

## Super mode (optional)

Super mode runs two engines on the same dictation, Parakeet and Whisper,
and merges their transcripts: Parakeet's text stands except where Whisper
spells one of the request's vocabulary hints that Parakeet only sounds
like. A host that does not implement it ignores `superMode` and never sends
the fields below; clients must treat their absence as `off`.

**Request.** `"superMode": true` in the request frame of
`POST /v1/transcriptions` or `POST /v1/transcriptions/stream` (`false` or
absent means not asked). The host decides once, when the request arrives
(for a stream: before its first audio frame is read), and never changes the
decision during the dictation.

**Response.** When, and only when, the request asked for it, the answer
gains:

| Field | Value |
| --- | --- |
| `superMode` | `"used"` both engines ran and were merged · `"shed"` skipped for capacity, or because the request had no `vocabularyHints` for Whisper to check · `"unavailable"` the host lacks a loaded Parakeet or Whisper engine · `"off"` the operator turned super mode off |
| `secondaryModel` | Only with `"used"`: the model id of the Whisper side. |

With `"used"`, `backend` and `model` name the Parakeet side of the pair
(whichever worker served the job) and `secondaryModel` the Whisper side;
otherwise they name the serving worker's engine and model as usual.
Shedding is never an error: the dictation is transcribed by one engine
as usual and answers `200`.

**Decision rule.** The host grants super mode only when all hold:

1. the operator allows it (`superMode: "allow"`, the default);
2. some worker has a Parakeet engine loaded and some worker a Whisper
   engine loaded;
3. the job queue is empty;
4. free workers (idle, model loaded, not lent) ≥ 2 × the dictations that
   want super mode right now (this one plus those granted but not yet
   started), with at least one free worker of each engine.

Otherwise the answer is `"unavailable"` (2 fails) or `"shed"` (3 or 4
fail). A granted job is taken by any free worker, which then borrows an
idle worker serving the other engine for the length of the dictation; if
none is free by then the job runs on one engine and answers `"shed"`. A
lent worker takes no queued jobs. Lending does not appear in
`/v1/events` (the dictation is one job on its serving worker).

**Stats.** `/v1/stats` (and the events `snapshot`) gains:

```jsonc
"superMode": {
  "policy": "allow",       // allow | off
  "available": true,       // a Parakeet and a Whisper engine are loaded
  "used": 12,              // dictations merged from both engines
  "shed": 3,               // asked for but skipped for capacity
  "unavailable": 0,        // asked for while an engine was missing
  "lentWorkers": [1]       // workers lent to another worker's job right now
}
```

**Configuration.** Host config file key `superMode`: `"allow"` (default)
or `"off"`; environment `FAIRSPOKEN_HOST_SUPER_MODE` (`allow`/`off`, legacy
`MULTIVOICE_HOST_SUPER_MODE`) seeds it. Restart-only; it is not part of
`POST /v1/config`. To serve super mode, run at least two workers with both
engines, e.g. `FAIRSPOKEN_HOST_WORKERS=2
FAIRSPOKEN_HOST_MODEL=parakeet-tdt-0.6b-v3,base`.
