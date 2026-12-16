# Host conformance suite

Checks a running transcription host against protocol 2 in
`src-tauri/src/host/PROTOCOL.md`. It talks plain HTTP to any URL, so the same
suite runs against the Rust host and the Swift host.

Requirements: Node 22 or newer. No npm dependencies. On macOS the suite
renders real speech with `say` and `afconvert`; elsewhere it falls back to a
synthetic tone and only checks the shape of transcription responses.

## Usage

```sh
node shared/host-conformance/run.mjs --url http://127.0.0.1:48970 --token secret
```

| Option | Meaning |
| --- | --- |
| `--url URL` | Host base URL (required). |
| `--token T` | The host's token. Without it the `auth.*` checks and `config.pairing-password` are skipped. |
| `--pairing-password P` | The host's pairing password. Without it `pair.correct-password` and `pair.password-not-revealed` are skipped, and `pair.rate-limit` / `pair.events` check only wrong passwords. |
| `--only a,b` | Run only these checks or groups (`stream` matches `stream.*`). |
| `--skip a,b` | Leave out these checks or groups. |
| `--slow` | Include checks that wait on timers: the 15 s heartbeat and the 30 s wait of `live.unknown-id`. |
| `--json` | Print results as JSON instead of one line per check. |
| `--no-transcript-check` | Don't check what the text says (for stub engines): the spoken words in `rawText`, corrections and snippets in `text`, the styles, and a `partial` before the upload ends. The shape of every answer is still checked. |
| `--list` | List every check with a one-line description. |

Each check prints `PASS`, `FAIL` (with the reason) or `SKIP` (with what it
needs). Exit status: `0` all passed or skipped, `1` at least one failure
or the host config could not be restored (also `summary.restoreFailed`
with `--json`), `2` the host could not be reached or rejected the token.
A check that runs past 15 minutes fails, its connections are closed, and
the run stops there (the rest are reported as `SKIP`, `summary.stoppedBy`
names the check) so it cannot overlap later checks.

The suite changes host configuration while it runs (`POST /v1/config`
persists to the host's config file). It records the configuration at the
start and posts it back at the end, also on Ctrl-C. Run it against a test
host, not one serving users: it fills the event-subscriber limit and the
transcription queue on purpose.

## Starting a host for a run

Rust (release binary, throwaway config file, stops the host on exit):

```sh
shared/host-conformance/start-rust-host.sh 48970 secret
# with a pairing password, for the pair.* checks:
FAIRSPOKEN_HOST_PAIRING_PASSWORD=conformance-pw \
  shared/host-conformance/start-rust-host.sh 48970 secret
node shared/host-conformance/run.mjs --url http://127.0.0.1:48970 --token secret --pairing-password conformance-pw
# or with a small queue so capacity.queue-full can run:
FAIRSPOKEN_HOST_WORKERS=1 FAIRSPOKEN_HOST_QUEUE_CAPACITY=2 \
  shared/host-conformance/start-rust-host.sh 48970 secret
```

The one-liner it wraps:

```sh
FAIRSPOKEN_HOST_ADDR=127.0.0.1:48970 FAIRSPOKEN_HOST_TOKEN=secret \
FAIRSPOKEN_HOST_CONFIG_PATH=$(mktemp -d)/host-config.json \
FAIRSPOKEN_HOST_WORKERS=1 FAIRSPOKEN_HOST_QUEUE_CAPACITY=2 \
  target/release/transcription-host
```

Build the binary with `cd src-tauri && cargo build --release --bin transcription-host`.
The Rust host reads models from `~/.local/share/fairspoken/models`
(override with `FAIRSPOKEN_MODEL_DIR`).

Swift: `Bark Server.app/Contents/MacOS/Fairspoken Server --headless`
honours the same `FAIRSPOKEN_HOST_*` variables.

Host variables: `FAIRSPOKEN_HOST_ADDR`, `FAIRSPOKEN_HOST_TOKEN`,
`FAIRSPOKEN_HOST_CONFIG_PATH`, `FAIRSPOKEN_HOST_WORKERS`,
`FAIRSPOKEN_HOST_QUEUE_CAPACITY`, `FAIRSPOKEN_HOST_MODEL`,
`FAIRSPOKEN_HOST_MAX_ACTIVE_STREAMS`, `FAIRSPOKEN_HOST_MAX_RECORDING_SECONDS`,
`FAIRSPOKEN_HOST_USE_GPU`, `FAIRSPOKEN_HOST_PAIRING_PASSWORD`,
`FAIRSPOKEN_HOST_POLISH_MODEL`, `FAIRSPOKEN_HOST_CLEANUP_TAGGER`,
`FAIRSPOKEN_HOST_NAME`. A persisted config file overrides the env values
for the live settings, so use a fresh config path for each run. Both hosts
still accept the former `MULTIVOICE_HOST_*` names when the new ones are unset.

## What the groups cover

| Group | Covers |
| --- | --- |
| `root`, `health`, `stats` | `GET /` dashboard and `/favicon.ico` without auth; `/v1/health` body; every `/v1/stats` field and type, `cleanupTagger` agreeing with the `features` of `/v1/hello`, worker/model consistency (`model` is the uniform worker model or `mixed`, `assignedWorkers` matches `workers[].assignedModel`, counts match the arrays). |
| `auth`, `routes` | 401 `{"error":"unauthorized"}` on every route without, with a wrong, or with a near-miss token; Bearer on every method; `?token=` on GET only (also on `/v1/transcriptions/live`); 404 `{"error":"not_found"}` for unknown routes. |
| `http` | `Expect: 100-continue` POST; two requests on one keep-alive connection. |
| `hello`, `pair` | `GET /v1/hello` without a token (exact fields, `protocol` 2, an optional `features` list, `auth` consistent with the token and `/v1/stats` `pairingEnabled`); `POST /v1/pair`: 400 for malformed bodies, 404 `pairing disabled` / `token: null` without a password, the right password's token, 401 `wrong password`, 429 with `Retry-After` and `retryAfterSeconds` after 5 failures from one address (also for the right password), `pairing` events, and the password in no answer or event. `config.pairing-password` sets, validates and clears it through `POST /v1/config` and restores it. |
| `config` | Echo of `{}` with every field, `voiceActivityDetection` and `polishModel` among them; 400 for out-of-range values, unknown fields, `model` with `workerModels`, wrong `workerModels` length, unknown model ids and invalid bodies, each with the configuration unchanged afterwards (also when a valid field rides along); a valid change shows in `/v1/stats` and reverts. `config.voice-activity-detection` turns speech detection off and on again. `config.polish-model` sets `polishModel` to `null`, checks that an unknown polish model id answers 400, and puts the original model back; it skips when `FAIRSPOKEN_HOST_POLISH_MODEL` sets the model (409). |
| `events` | `/v1/events` headers, snapshot first frame, exact frame format and payload fields, one chunk per frame, HTTP/1.0 close-delimited body, heartbeat (`--slow`), the 16-subscriber limit and slot reuse, the event sequence of a stream and a batch job, snapshot plus events equal to `/v1/stats`. |
| `clients` | Attribution from `X-Forwarded-For` and `Tailscale-User-Login` on loopback requests. |
| `batch` | A request frame and a WAV, a WAV alone, 48 kHz stereo input, every field of the answer (`polishFailed` among them, which is false unless the request asked for polish); 400 for a non-16-bit WAV, a body that is not a WAV, two request frames, a request frame with no WAV after it, and a 4xx for a truncated request frame; 413 over `maxRecordingSeconds`. |
| `stream` | Streamed transcription with a request frame and zero-count frames, release-to-text latency (median of three real-time runs), 48 kHz frames, and the error statuses: rate change 413, a rate over 192000, an oversized frame or a body that ends inside an audio or request frame 4xx, an empty body or one with only request frames 400, over-duration 413, aborted upload (job ends with `Stream upload aborted`, host keeps serving). |
| `request` | The options of the request frame. A correction and a snippet on words of the spoken phrase show in `text` and `edits` but not in `rawText`, and disabled corrections and corrections for another model do not apply. Style `verbatim` keeps the heard words with no edits and is never polished, and style `clean` gives a full sentence. `steps` has `edges` only with `textBefore` or `textAfter`, and `textAfter` that carries on the sentence drops a final period that `rawText` lacks. `html` comes only with `richText` and a style that has a layout. `polish` is never an error, and nothing for a terminal is polished. Unknown fields are ignored. Validation: 400 for wrong types, unknown `style`, `format`, `tone` or `category`, a long `language` and frames that are not a JSON object; 413 over every list and text limit and for a frame over 512 KiB; 400 for a ninth request frame in a stream; and no error message quotes the request. In a stream, a later request frame replaces earlier fields, while its `language`, `vocabularyHints`, `superMode` and `liveId` are ignored. |
| `live` | `GET /v1/transcriptions/live`: partials with counting revisions (one before the upload ends, with real speech), a `final` equal to the stream's answer and then the end, with none of it in `/v1/events`; for a stream that asks for polish, exactly one `cleaned` event `{text}` after the last partial and just before the `final`, whose text is the answer's `text` when `polishedText` is null; an `error` event with the status and message of a failed stream; a GET after the stream ended gets its result at once; 409 for a `liveId` that an open stream uses; 503 for a fifth GET on one id; 400 for malformed ids; and the 404 `error` after 30 s for an id with no stream (`--slow`). |
| `capacity` | 429 past `maxActiveStreams`; 429 plus `job_failed` (worker `null`, `Transcription queue is full`) when every worker is busy and the queue is full, for a stream and a batch upload. |
| `super-mode` | Optional super mode (skipped when `/v1/stats` has no `superMode`), asked for with `"superMode": true` in the request frame: the stats shape; no super mode fields without it or with `false`; `"unavailable"`/`"off"` on a host without both engines; `"used"` with a `secondaryModel` for a stream and a batch upload on a host with a Parakeet and a Whisper worker (start it with `FAIRSPOKEN_HOST_WORKERS=2 FAIRSPOKEN_HOST_MODEL=parakeet-tdt-0.6b-v3,base`); `"shed"` while a held stream keeps a worker busy. |
| `polish` | Optional `POST /v1/polish` (skipped unless `/v1/hello` lists `polish` in `features`): the `{text, polished, steps}` answer with fillers removed, the Bark Cloud body with `afterText` and an unknown field, empty text, 400 for bad bodies without quoting the text back, and 413 over 8,000 characters in `text`, `surroundingText` or `afterText`. Passes with or without a polish model on the host. |
| `download` | 400 for unknown models and bad bodies; re-requesting an installed model answers 202 and ends in a `ready` event; 409 for a concurrent request when the first is still running. |
| `update` | Optional self-updater (`/v1/update…`; skipped when the host answers 404): 401 on every update route without a token or with `?token=` on POST, the status shape and its consistency with `/v1/health`, 4xx for bad settings with nothing changed, 409 for a restart with nothing installed. Never checks, installs or restarts. |
| `events.audit` | One subscriber held for the whole run: every frame well formed, every job has exactly one terminal event, `worker_state` only on change, no text from any answer (`text`, `rawText`, `cleanedText`, `polishedText`, `html`) or from live text, and the snapshot plus every event matches the final `/v1/stats`. |

## Checks that need a model

Transcription checks need every worker's assigned model installed and skip
otherwise: `batch.speech`, `batch.no-request-frame`, `batch.48k-stereo`,
`stream.speech`, `stream.latency`, `stream.48k`, `request.vocabulary`,
`request.unknown-fields`, `request.corrections-and-snippets`,
`request.style`, `request.edges`, `request.rich-text`, `request.polish`,
`request.edits`, `request.later-frames`, `live.final`, `live.cleaned`,
`events.stream-order`, `events.batch-job`, `capacity.queue-full`.
`stream.aborted-upload` runs either way but only checks the exact failure
event with a model. `request.limits`, `request.frame-too-large`,
`request.stream-frame-limit`, `live.after-end` and `live.duplicate-id` run
either way, and with a model they also check that a request at the limit,
or a stream that succeeds, is answered as documented. `download.installed` needs some installed model (it
prefers one no worker serves) and never downloads a missing one.

`capacity.queue-full` also needs a queue small enough to fill:
`queueCapacity` at most 4. Start the host with
`FAIRSPOKEN_HOST_QUEUE_CAPACITY=2` to run it.

Everything else (auth, config, pairing, events framing, error statuses,
request validation, live text errors and limits) runs without a model.

## Checks of what the text says

The content checks build on the spoken phrase "The quick brown fox jumps
over the lazy dog." They need real speech (macOS `say`) and run only without
`--no-transcript-check`. When the engine did not hear the words that a check
builds on (for example "lazy dog" for a correction), the check notes it and
checks the answer's shape only. With an engine that puts a final period in
`rawText`, `request.edges` checks that `textAfter` keeps the period, because
only a period that was not spoken comes off.

## Pairing rate limit

`pair.rate-limit` sends 5 wrong passwords from one forwarded address (it
needs a loopback URL), and a run spends about 7 of the host's 20 allowed
failures per 10 minutes overall. Run the suite at most twice per 10 minutes
against one host process, or restart the host between runs (the limit lives
in memory); otherwise the right-password checks answer 429.
