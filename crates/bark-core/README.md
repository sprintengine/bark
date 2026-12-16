# bark-core

bark-core is Bark's text pipeline: everything that turns what a speech model
heard into the text that is typed, except running the models. The desktop app
and the transcription host in `src-tauri` call it directly. The Mac apps call it
through `crates/bark-core-ffi` and the `BarkCore` Swift package in
`apps/macos/Packages/BarkCore`. Each text step therefore exists once.

The library is pure. It reads no settings, files, clock or network, and it
starts no processes. Model management (llama-server, the speech engines)
stays with the apps. The library builds the polish model's input and checks
what the model returns, and the caller runs the model in between.

## Modules

| Module | What it does |
| --- | --- |
| `dictionary_match` | The dictionary stage: `apply_dictionary`, `phonetic_key`, `DictionaryEntry`. |
| `transcript_cleanup` | Spoken commands, the deletions stage (`remove_disfluencies`), the punctuation tidy, sentence case, `clean` with edits, and `tidy` for the polish model and the host. |
| `spoken_forms` | The spoken forms stage: `write_spoken_forms` (addresses, file names, paths, email addresses, amounts and per cent). |
| `corrections` | The user's corrections and snippets, and the dictionary that they add to. |
| `style` | Dictation styles, destinations, the rules that pick a style for each app and site, and Bark's built-in defaults. |
| `layout` | A style's layout: email greetings and sign-offs, lists, headings and paragraphs, as plain text and minimal HTML. |
| `pipeline` | One dictation end to end: `process` runs the dictionary, the cleanup, the corrections and snippets, and the layout. |
| `note_edit` | The composer's edit commands ("change X to Y"). |
| `cursor` | Fitting text to where it goes: `repair_fragment_edges`, `fit_to_cursor`, `adjust_for_caret`. |
| `polish`, `polish_input` | The polish model's prompts and messages, the gate before it, the shape of its reply (plain text, with support for a `{"text": "…"}` reply kept for larger models) and the checks on what it returns. |
| `vocabulary` | Which dictionary terms a transcript refers to, and which term a model made up. |
| `app_categories` | The kind of app that a bundle id belongs to. |
| `phantom` | Text that a speech model made up from noise: lone fillers and stock phrases. The engines measure the voiced audio and pass the text here. |

The three stages follow the contract in `shared/cleanup-conformance/README.md`.
Each takes text and `StageOptions { language, format, dictionary }` and returns
text, and the English rules run only when the language starts with "en".

## Tests

- `tests/conformance.rs` runs the shared corpus in
  `shared/cleanup-conformance`. Cases for rules that are not built yet are
  listed in `tests/conformance-expected-failures.txt`: the joined and close
  dictionary matches, the deletion guard for dictionary terms, and the number
  grammar of the spoken forms stage. The test fails when any other case fails,
  and also when a listed case starts to pass, so the list always says what is
  left to build.
- `lexicon.rs` has a test that compares every list with
  `shared/cleanup-conformance/lexicon.json`.
- `tests/fixtures.rs` runs the realistic dictations in
  `tests/fixtures/cleanup-fixtures.jsonl`, which came from the Mac app: no
  content word may be lost or invented, every must-not-change case must pass,
  and at least 90 percent must match exactly.
- `tests/styles.rs` holds the layout, style rule and pipeline tests that came
  from the Mac app.

## Where the Rust and Swift versions differed

Before this crate, the desktop app (Rust) and the Mac app (Swift) each had a
cleanup. Where they disagreed, the shared corpus decided when it covers the
case, and otherwise the better behaviour was kept. These are the decisions.

- **Order.** The dictionary runs first, then spoken commands, the deletions,
  spoken forms, and the punctuation tidy and casing. Corrections and snippets
  run after the cleanup, and the layout runs last. Spoken commands run before
  the fillers are removed, because the deletion rules read the punctuation that
  commands write.
- **Languages.** The English word lists ("um", "er", "you know", cues and
  restarts) only run for English. For other languages, only the fillers that
  are not words in any language, backchannel sentences and repeats of three or
  more words are removed. The desktop app already did this. The Mac app did
  not, and it removed the German "Er".
- **Backchannels.** "Mm-hmm" and "uh-huh" are removed only when they are a
  sentence of their own, because "Uh-huh, that's right." is a reply. The Mac
  app removed them everywhere.
- **A line that would be emptied** ("Um.") is restored as it was. The Mac app
  returned an empty text.
- **Stutters.** A run of one short word from the stutter list keeps its last
  copy. Grammatical doubles ("is is", "had had", "that that") are never
  stutters. The Mac app tried to tell them apart with a word tagger. The
  desktop app's rule that removed any word said three times is gone, because
  "no no no" is emphasis.
- **Partial restarts** never delete a negation or a number unless one of the
  same kind follows: "We should not be, we should be there" stays.
- **Capitals at a seam.** A removed filler hands its capital to the next word
  only when the filler itself had one. The desktop app capitalised after any
  filler at the start, so the host now answers "um so we go" with "so we go".
- **"you know"** is removed when it is set off by a comma and the word before
  it is not a verb cue ("Do you know, I think it works" stays), as the corpus
  says. This merges the two apps' rules.
- **Stray full stops.** A full stop after a word that cannot end a sentence
  ("the.") always goes, as on the Mac. A full stop before a lowercase word also
  goes when that word never opens a sentence ("and", "of"), or when the same
  dictation shows that the speech model writes sentence starts with a capital.
  The desktop app dropped every full stop before a lowercase word, which broke
  "great, thanks. see you on Monday." when the model wrote no capitals at all.
- **Stray capitals.** The desktop app's rule now runs on the Mac too: a capital
  in the middle of a sentence goes from a word that usually continues a
  sentence, or from a word that the same dictation also writes in lowercase,
  unless it is a dictionary term or a given name that is also a word ("Will").
- **"I d like"** becomes "I'd like" on both, which only the desktop app did.
- **Dictionary casing.** The Mac app wrote every vocabulary term in its own
  case wherever it was heard, so "it" became "IT". Now a term shorter than four
  letters and digits is only written in through its listed misspellings.
- **Corrections** match letters in any case in any script. The desktop app
  only folded ASCII letters.
- **Snippets** now expand on the Mac too.
- **Noun-phrase corrections** ("the blue folder, sorry, the red folder") stay.
  The Mac app used the system word tagger to find them. This crate uses word
  lists and endings instead (`word_class.rs`), and it errs on the side of
  keeping words.
- **Unchanged lines** come back byte for byte, so the tidy does not re-space a
  line that no rule touched.
- **Phantom chunks** use one list of stock phrases for the chunk filter on
  both apps and for the desktop ensemble merge. The merge had its own copy,
  which added "please subscribe", so that phrase is now on the shared list,
  and the merge now refuses any lone filler from the second model, not only
  "hmm".

## The Swift bridge

`apps/macos/scripts/build-bark-core.sh` builds the static library of
`bark-core-ffi` for `aarch64-apple-darwin` in release, runs UniFFI's bindgen on
it to generate the Swift bindings, and wraps the library and its C header in
`apps/macos/Packages/BarkCore/BarkCoreFFI.xcframework`. The XCFramework and the
generated Swift file are build products and are not in git: the script makes
them again in a few seconds, and `build.sh`, `test.sh` and `release.sh` run it
first. CI installs Rust in the macOS app job for the same reason.
