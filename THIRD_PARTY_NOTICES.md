# Third-party notices

Bark's source code is MIT-licensed (see `LICENSE`). The speech models it
downloads at runtime, and some of the native libraries it links, are the work
of others and are distributed under their own licenses. No model weights are
stored in this repository; they are downloaded on first use into the local
model cache.

## Speech models

### NVIDIA Parakeet TDT 0.6B v3 (default engine)

- Original model: [nvidia/parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3),
  © NVIDIA Corporation.
- License: [Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).
- Bark downloads the ONNX export published at
  [istupakov/parakeet-tdt-0.6b-v3-onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx)
  (a format conversion of the NVIDIA weights; no changes to the model itself).
- The native macOS apps (`apps/macos`) download the Core ML conversion
  [FluidInference/parakeet-tdt-0.6b-v3-coreml](https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml)
  through FluidAudio instead (a format conversion of the same NVIDIA weights,
  CC BY 4.0).

### NVIDIA Parakeet TDT 0.6B v2 (English alternative)

- Original model: [nvidia/parakeet-tdt-0.6b-v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2),
  © NVIDIA Corporation, licensed CC BY 4.0.
- The app downloads the unmodified ONNX conversion from
  [istupakov/parakeet-tdt-0.6b-v2-onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v2-onnx)
  at revision `0bbb45a3365852604aef28b538a8f066f4ccaa85`, with pinned file hashes.
- The native macOS apps download the Core ML conversion
  [FluidInference/parakeet-tdt-0.6b-v2-coreml](https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v2-coreml)
  through FluidAudio (CC BY 4.0).

### Moondream Parakeet Ultra (optional)

- Original model: [moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra),
  © Moondream, a post-trained version of
  [nvidia/parakeet-tdt-0.6b-v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) © NVIDIA Corporation.
- License: [Creative Commons Attribution 4.0 International (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).
- The app downloads the ONNX conversion (no changes to the weights; Moondream's
  voice-activity head is not included) from the `parakeet-ultra` folder of
  [altunenes/parakeet-rs](https://huggingface.co/altunenes/parakeet-rs/tree/main/parakeet-ultra)
  at revision `4d2a8bc71f5c896ec40faa59732e6716295edaf2`, with pinned file hashes.

### OpenAI Whisper via whisper.cpp (included by default)

- Models: OpenAI Whisper, converted to ggml format and published at
  [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp).
- License: MIT (Whisper model weights and whisper.cpp).

### OpenAI Whisper via WhisperKit (native macOS client)

- Models: OpenAI Whisper (tiny, base, small and medium, with their English-only
  `.en` versions, large-v2, large-v3 and large-v3-turbo) and Hugging Face's
  Distil-Whisper large-v3, in the Core ML conversions published by Argmax at
  [argmaxinc/whisperkit-coreml](https://huggingface.co/argmaxinc/whisperkit-coreml)
  (MIT; the compressed variants where offered). Whisper's weights are MIT
  ([openai/whisper](https://github.com/openai/whisper)); Distil-Whisper is MIT
  ([distil-whisper/distil-large-v3](https://huggingface.co/distil-whisper/distil-large-v3)).
- Tokenizers: `tokenizer.json` and its config from the
  [openai/whisper-*](https://huggingface.co/openai) repositories, Apache License 2.0.
- Downloaded on demand from the app's Models library into
  `~/Library/Application Support/Fairspoken/Models/WhisperKit/`.

## Speech detection model

### Silero VAD v6.3 (desktop app and transcription-host)

- Model: [snakers4/silero-vad](https://github.com/snakers4/silero-vad),
  © Silero Team.
- License: MIT.
- The desktop app and `transcription-host` download the unmodified
  `silero_vad.onnx` from the repository at commit
  `63d4a2a7bfce8cd9bb39ed8fa0afcb5236d73e01` (the `v6.3` release tag), with a
  pinned SHA-256, together with the speech model. It tells speech from
  background noise; without it, Bark falls back to a volume threshold.

### Silero VAD v6.0.0 (native macOS apps)

- Original model: [snakers4/silero-vad](https://github.com/snakers4/silero-vad)
  v6.0.0, © Silero Team.
- License: MIT.
- The native macOS apps download the unmodified Core ML conversion
  `silero-vad-unified-v6.0.0.mlmodelc` from
  [FluidInference/silero-vad-coreml](https://huggingface.co/FluidInference/silero-vad-coreml)
  (MIT) at revision `b419383c55c110e2c9271fa6ee0ea83d03c70d96`, with pinned file
  hashes, into `~/Library/Application Support/Fairspoken/Models/silero-vad/`.

## Local polish (cleanup) models

Optional; downloaded on demand from Hugging Face at a pinned revision and
SHA-256, and run by a private llama.cpp `llama-server` (MIT, downloaded from
the [ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp) release `b10930`).

- **Qwen3.5 0.8B / 2B / 4B** — © Alibaba Cloud (Qwen), Apache License 2.0;
  GGUF conversions from `ggml-org`, `lmstudio-community` and `unsloth`.
- **SpeakoFlow Mini** — [SpeakoFlow/speakoflow-mini](https://huggingface.co/SpeakoFlow/speakoflow-mini),
  a fine-tune of Qwen/Qwen3.5-0.8B by Abhishek Barali, Apache License 2.0.
  The app downloads `SpeakoFlow-Mini-0.8B-Q8_0.gguf` at revision
  `835431771f72820251fe6c6b4b07f12b000e2647` and sends it the system prompt
  published on its model card.

## Runtimes and libraries

- **ONNX Runtime** (downloaded by the `ort` crate at build time) — MIT,
  © Microsoft Corporation. The native macOS apps link it too, inside
  bark-core, for the cleanup tagger.
- **tokenizers** ([huggingface/tokenizers](https://github.com/huggingface/tokenizers),
  the Rust crate, which reads the cleanup tagger's `tokenizer.json`) —
  Apache License 2.0, © Hugging Face, Inc. It uses Oniguruma (BSD-2-Clause).
- **whisper.cpp** (compiled in only with `--features whisper`) — MIT.
- **Tauri** — MIT OR Apache-2.0.
- **rphonetic** 4 ([Dalvany/rphonetic](https://github.com/Dalvany/rphonetic),
  a Rust port of Apache Commons Codec's phonetic encoders; only Double
  Metaphone is used, for vocabulary pack retrieval) — Apache License 2.0.
- **Inter** typeface (`@fontsource/inter`) — SIL Open Font License 1.1.
- **FluidAudio** 0.17.5 ([FluidInference/FluidAudio](https://github.com/FluidInference/FluidAudio),
  native macOS apps only) — Apache License 2.0, © FluidInference.
- **WhisperKit** 1.1.1 ([argmaxinc/WhisperKit](https://github.com/argmaxinc/WhisperKit),
  native macOS client only) — MIT, © Argmax, Inc. Its `ArgmaxCore` includes code
  derived from [huggingface/swift-transformers](https://github.com/huggingface/swift-transformers)
  (Hub download and tokenizers), Apache License 2.0, © Hugging Face SAS, as
  listed in WhisperKit's `NOTICES` file.
- **KeyboardShortcuts** 1.10.0 ([sindresorhus/KeyboardShortcuts](https://github.com/sindresorhus/KeyboardShortcuts),
  native macOS client only) — MIT, © Sindre Sorhus.

## Bundled assets

- **Fraunces** typeface ([undercasetype/Fraunces](https://github.com/undercasetype/Fraunces),
  from the [Google Fonts repository](https://github.com/google/fonts/tree/main/ofl/fraunces),
  the native macOS client and the desktop app's setup guide) — SIL Open Font
  License 1.1, © 2018 The Fraunces Project Authors. The Bark wordmark and
  Home's greeting are set in it.
  `apps/macos/Fairspoken/Resources/Fonts/Fraunces-SemiBold.ttf` is a modified
  version: a static instance of the variable font (weight 600, optical size 24,
  SOFT 0, WONK 0), subset to Latin, made with fontTools. The licence ships beside
  it as `Fraunces-OFL.txt`.

- **Interaction sounds** (`src/assets/sounds/*.wav`) are generated by
  `scripts/generate_recording_sounds.py` and are covered by the project's MIT
  license.
- **Vocabulary packs** (`src-tauri/packs/*.json`, embedded in the app):
  - `ie-general-practice.json` contains information from the Health Products
    Regulatory Authority (HPRA) "Human Medicines - Authorised Products" list,
    published on [data.gov.ie](https://data.gov.ie/dataset/medicines-authorised-or-transfer-pending-products)
    under the [Creative Commons Attribution 4.0 International licence (CC BY 4.0)](https://creativecommons.org/licenses/by/4.0/).
    Changed from the original: only brand names and active substances are
    kept, with strengths, forms, salts and pack sizes removed and duplicates
    merged. The HPRA does not endorse the pack. The pack file as a whole is
    distributed under CC BY 4.0. Medicine weights follow the order of the HSE
    PCRS "Top 100 Prescribing Products" list (names and ranks only). The Irish
    Medicines Formulary is not used. Regenerate with
    `node scripts/packs/build-ie-general-practice.mjs`.
  - `software-engineering.json` is curated by the project (MIT,
    `scripts/packs/build-software-engineering.mjs`). Product names are
    trademarks of their owners, used only to spell them.
- **Publisher marks** (`src/assets/publishers/openai.png`, `qwen.svg`): the
  OpenAI and Qwen marks are trademarks of OpenAI and Alibaba Cloud (Qwen)
  respectively. They are used nominatively, only to identify the publisher of
  a selectable model, and are not relicensed by this project. Sources, usage
  basis and the Qwen mark's upstream license are recorded in
  `src/assets/publishers/PROVENANCE.md`.

The full set of Rust dependency licenses is checked in CI with
[`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny) against the allow
list in `deny.toml`. Run `cargo deny check licenses`
to reproduce it locally.
