# Contributing to Bark

Thanks for your interest in improving Bark. Bug reports, fixes, and
well-scoped features are all welcome.

## Before you start

- For anything larger than a small fix, open an issue first so we can agree on
  the approach before you spend time on it.
- Security problems: please **do not** open a public issue — see `SECURITY.md`.
- By participating you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Development setup

Prerequisites: Node 22+, a stable Rust toolchain, and the
[Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.
A `--features whisper` build also needs `cmake` and `libclang`.

```bash
npm install
npm run tauri dev
```

The first run downloads the Parakeet model (~2.5 GB) into the model cache. To
keep development data separate from your everyday install, point the app at
throwaway locations:

```bash
FAIRSPOKEN_MODEL_DIR=/tmp/fairspoken-models \
FAIRSPOKEN_SETTINGS_PATH=/tmp/fairspoken-settings.json \
npm run tauri dev
```

## Before you open a pull request

Run the same checks CI runs:

```bash
npm run build                                               # type-check + bundle the frontend
cargo test --manifest-path src-tauri/Cargo.toml             # backend tests
cargo test -p bark-core                                     # the text pipeline and the cleanup corpus
cargo build --manifest-path src-tauri/Cargo.toml --features whisper   # optional engine still compiles
cargo deny check licenses                                   # if you added a dependency
```

The text pipeline (the dictionary, cleanup, spoken forms, styles and the
polish model's input) lives once, in `crates/bark-core`. The desktop app, the
transcription host and the Mac apps all call it. If you change how text comes
out, change it there and run `apps/macos/scripts/test.sh` too, which builds the
library for the Mac apps.

Guidelines:

- Keep pull requests focused: one change per PR, with a description of what
  changed and how you verified it (screenshots for UI changes).
- Title the pull request as a Conventional Commit (`feat: …`, `fix(host): …`).
  Pull requests are merged with a merge commit that takes that title, so each
  commit on the branch is kept. The release workflow reads only the merge
  commits on `main` to pick the next version, so the title is what counts,
  but write each commit as a Conventional Commit too so that the history
  reads well.
- Add or update tests for behavior changes in the Rust backend.
- Transcription on this computer must keep working with no network and no
  account. Audio goes to another machine only when the person chooses a Bark
  Server, and a dictation on this computer never falls back to one.
- New dependencies need a license compatible with MIT (CI enforces the allow
  list in `deny.toml`).

## License

By contributing, you agree that your contributions are licensed under the
project's [MIT License](LICENSE).
