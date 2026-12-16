# Cleanup tagger

A small model that labels each word of a transcript instead of rewriting it.
It sits between Bark's two cleanup tiers. The deterministic rules run on every
dictation and are fast, but they only act on patterns that they can be sure
of. The generative polish model can do much more, but it is slow and off by
default. The tagger is a fine-tuned encoder with three small classification
heads. It runs on the CPU in a few tens of milliseconds, and because it can
only keep, drop, punctuate or recase words that were heard, it cannot invent
text.

This folder trains the model, exports it and measures it against the rules.
The apps run it through bark-core when a model is on the computer (see
[In the apps](#in-the-apps)).

## Results

These numbers come from `eval.py test` and `eval.py latency`. "Wrong/1k" is
the number of words that should have stayed but were deleted, per 1,000
such words; it is the number that matters most. "Neg/num" counts the wrongly
deleted words that were negations or numbers. The rules are the desktop
app's `tidy` and the macOS app's cleanup. "Fine-tuned" is the generated-data
model after fine-tuning on the owner's labelled dictations with 30%
generated rows mixed in, at the thresholds that were tuned on the newest
validation dictations (delete 0.95, punctuation 0.9, case 0.7).

On the held-out generated test split (3,000 transcripts, templates that
training never saw):

| system | del P | del R | wrong/1k | neg/num | punct acc | mark F1 | exact |
|---|---|---|---|---|---|---|---|
| rules: desktop tidy | 0.931 | 0.394 | 2.86 | 7/9 | 0.945 | 0.724 | 24.6% |
| rules: macOS cleanup | 0.954 | 0.404 | 1.90 | 4/9 | 0.948 | 0.738 | 24.3% |
| ModernBERT-base, generated data only | 0.942 | 0.996 | 6.00 | 0/3 | 0.985 | 0.922 | 61.4% |
| Ettin-32m, generated data only | 0.894 | 0.991 | 11.51 | 3/5 | 0.983 | 0.922 | 50.2% |
| Ettin-32m, fine-tuned | 1.000 | 0.869 | 0.01 | 0/0 | 0.980 | 0.912 | 55.7% |

On the 121 English deletion cases of the shared cleanup conformance corpus
(`shared/cleanup-conformance/cases/deletion-safety.json`), which are built
around the hard cases ("Tuesday, no, Wednesday" that should stay, "the the"):

| system | del P | del R | wrong/1k | neg/num | rows with a wrong deletion |
|---|---|---|---|---|---|
| rules: desktop tidy | 0.643 | 0.276 | 40.5 | 2/1 | 14.9% |
| rules: macOS cleanup | 0.814 | 0.939 | 56.7 | 2/2 | 7.4% |
| Ettin-32m, generated data only | 0.673 | 0.908 | 116.7 | 4/8 | 27.3% |
| Ettin-32m, fine-tuned | 0.866 | 0.675 | 27.6 | 2/3 | 7.4% |

What these show:

- A model trained only on generated data looks perfect on its own
  validation split (deletion precision and recall above 0.999), because that
  split shares templates with training. On templates that it has never seen
  it deletes words such as "as" in "as quickly as possible" and "can you" at
  the start of a request, and on the owner's real dictations it wrongly
  deletes words in more than half of them. It cannot ship. ModernBERT-base
  generalises a little better but has the same problem.
- Fine-tuning on real dictations fixes that. On a held-out set of the
  owner's 500 newest dictations, labelled by a larger model and never
  trained on, the fine-tuned model deletes fewer kept words than the better
  rule set and finds about a third more of the words that should go. Its
  punctuation is about the same as the rules', because the recognizer
  already punctuates well. Those numbers are not kept in the repository,
  because they are measured on personal text.
- Mixing generated rows into the fine-tune keeps what the generator teaches
  (cues, negatives and stutters) without hurting real dictations: the same
  fine-tune without them finds less than half of the deletions in the
  generated test split and the challenge set.
- int8 quantization changes the top label on about 1% of words. The Core ML
  model matches PyTorch on every word in the export check.

CPU latency of the int8 ONNX model on an M4, for a whole transcript, model
and decoder together:

| words | p50, 1 thread | p50, 4 threads |
|---|---|---|
| 10 | 1.3 ms | 1.0 ms |
| 25 | 2.8 ms | 1.9 ms |
| 50 | 6.0 ms | 4.0 ms |
| 100 | 10.8 ms | 7.2 ms |
| 200 | 26.0 ms | 15.6 ms |
| 400 | 50.4 ms | 29.7 ms |

An existing open-source tagger was also measured privately on the same sets
as a reference point. Neither it nor its results are part of this folder.

## What the model predicts

For every word that the recognizer printed, the model predicts three labels.

The action says whether the word stays:

| label | meaning |
|---|---|
| `keep` | the word stays |
| `filler` | a hesitation ("um", "uh"), a filler phrase ("you know", "like") or a spoken line-break command ("new paragraph") |
| `restart` | a stutter, a cut-off fragment or an abandoned start ("I think we I think we should") |
| `corrected` | the words that a later self-correction replaces ("Tuesday" in "Tuesday, no wait, Wednesday", or a whole sentence before "scratch that") |
| `cue` | the words that announce a correction ("no wait", "sorry", "scratch that") |

The punctuation label is the mark that should follow the word: `none`,
`comma`, `period`, `question`, `exclamation`, `colon` or `newline`. It
replaces whatever mark the recognizer put there. A `newline` keeps a question
or exclamation mark that the recognizer wrote and adds a full stop otherwise.

The case label changes the word: `keep`, `upper` (capitalise the first
letter), `lower` (lower the first letter) or `allcaps`.

## How a transcript is decoded

`contract.py` holds the reference decoder. The Rust and Swift ports must
reproduce `fixtures/decode.json`, which `test_pipeline.py` writes and checks.

1. The transcript is split on whitespace. Each word is split into leading
   characters (an opening quote), the core, closers (a closing quote, a
   bracket, a percent sign) and a final mark (`. , ? ! : ;` or an ellipsis).
2. Each word is tokenized on its own with a space in front, so a word's
   tokens never depend on its neighbours. A word is cut to 16 tokens.
3. Words are packed into windows of at most 256 tokens, including `[CLS]`
   and `[SEP]`. Consecutive windows share about 64 tokens of context. Each
   word is owned by the window in which it sits furthest from an edge, and
   its labels are read from that window, at its first token.
4. Deletions are made a run at a time. A run is a stretch of consecutive
   words whose most likely action is not `keep`. The whole run goes only if
   every word in it has a probability of not being kept of at least the
   delete threshold. A corrected phrase also needs its cue after it in the
   same run, and a cue needs a corrected phrase before it. A run that would
   remove every word is kept. When a run is kept, its words, the word before
   it and the word after it keep the marks and case that they were heard
   with, because the predicted marks around the run assumed it would go.
5. A predicted mark or case change replaces what was heard only when its
   probability reaches its threshold.

## The runtime file

`runtime.json` travels with the model and tells an app everything above:
the label lists in order, the tokenizer file and its special token ids, the
word prefix, the window sizes, the three thresholds, and the model file's
name, size in bytes and SHA-256. `contract.validate_runtime` checks it
strictly: every key must be present and no other key may be, the label lists
must match the decoder's exactly, the thresholds must be numbers from 0.5 to
1, and file names must be plain names with no path. An app must refuse the
model if the file fails these checks or the model file's size or hash differ.

## The data

`generate_data.py` builds every example from clean text and then puts speech
back in. The clean sentences come from templates with slots (names, days,
times, amounts, file paths, product and drug names) and from a bank of near
misses, where a cue word, a filler word or a repeat is meant: "I like the new
layout", "it's 42, not 24", a quoted "scratch that", "we had had enough",
code and paths. Fillers, stutters, cut-off fragments, restarts, corrections
with a cue, retracted sentences and spoken line breaks are then inserted.
Finally the text is "heard" in one of three styles: punctuated and cased like
the default recognizer, with some commas missing and the occasional stray
full stop at a pause (65%); all lower case with no punctuation (20%); or run
on, with the sentence ends turned into commas or dropped (15%).

A third of the examples have nothing to remove, and a quarter of all
sentences are near misses. The test split uses only templates that the
training and validation splits never use. `fixtures/challenge.txt` is a
separate set of 72 hand-written cases, and `fixtures/sample.jsonl` shows what
the generator writes.

### Real dictations

Generated data alone is not enough. A model trained only on it deletes words
in real dictations far too often (see the results above), because about two
hundred templates cannot show it how varied real speech is. The model is
therefore fine-tuned on the owner's own dictations, which Bark keeps on the
device when training data is switched on (see `docs/training-data.md`). That
text is personal. It, the labels made from it and every model trained on it
stay outside the repository and are never published.

1. `import_dictations.py <folder> ... --out <file>` reads each dictation's
   `meta.json`, keeps only `rawText` (what the recognizer heard), drops
   repeats and sorts by time. The app's own cleaned text is not used as a
   label, because it was made by the rules that the tagger is meant to beat.
2. `label_dictations.py split` holds back the newest 500 dictations as the
   gold test set and the next newest 400 for validation, so that the model
   is always measured on dictations that are newer than the ones that it
   learned from.
3. `label_dictations.py clean` asks a small Claude model, through the
   `claude` command line in headless mode with no tools, for a clean version
   of each dictation. It may only delete words and change punctuation and
   capitals, under the same rules as the generator: drop fillers, restarts
   and corrections with their cues, and keep negations, numbers, "like" as a
   verb, meant repetition, code and paths exactly. It sends 40 dictations a
   call, at most two calls at a time, retries a failed batch once and
   records each finished batch, so that a stopped run picks up where it
   left off.
4. `label_dictations.py check` gives the gold set to a larger model, which
   accepts each clean text or corrects it. The gold labels use its version.
5. `label_dictations.py build` turns each pair into labels with `align.py`
   and drops the pairs that need more than deletions, marks and case.
6. `label_dictations.py mix` samples generated rows so that they make up
   30% of the fine-tuning rows, and `train.py --init <synthetic run>
   --extra-train <mix>` fine-tunes from the model trained on generated data.

Every one of these scripts refuses to write inside the repository.

## Run it

One command, on an Apple Silicon Mac:

```bash
training/cleanup-tagger/run.sh all
```

or step by step: `setup fetch data rules train export tune eval latency`.
Artefacts go to `$FAIRSPOKEN_TRAIN` (default
`/Volumes/workdrive/fairspoken-train`), never the repository. It needs
Python 3.12, a Rust compiler and Xcode's Swift toolchain (for the two rule
sets). The real-dictation steps above are run by hand.

The base encoder is `jhu-clsp/ettin-encoder-32m` (MIT licence), pinned by
revision in `run.sh`. It has the same architecture and tokenizer as
ModernBERT-base at a quarter of the size, so its int8 file is 32 MB instead
of 150 MB. ModernBERT-base did a little better on generated data alone, but
it was not fine-tuned on real dictations, so the two have not been compared
where it matters. `configs/base.json` still trains ModernBERT-base.

Training uses PyTorch, not the MLX setup of the polish model. The tagger is
an encoder with classification heads, which the MLX language-model tools do
not train, and both exporters read PyTorch models. `train.py` picks CUDA,
then Apple's MPS, then the CPU, and runs the forward pass in bfloat16. On an
8 GB NVIDIA card (an RTX 3070) the synthetic run takes under three minutes
and peaks under 1 GB. An M4 Mac takes about half as long again per step
(0.06 s against 0.04 s) and holds 2.2 GB on MPS, so either machine will do
for this model. ModernBERT-base took about 55 minutes on the Mac. The watchdog
stops the run when the process or the GPU passes `FAIRSPOKEN_TRAIN_MAX_GB`
(default 8).

To train on another machine, copy this folder, the generated data and the
base encoder there, and copy the run directory back to export it on the Mac.
Never copy unlabelled dictations to another machine. If the labelled
fine-tuning files go there, keep them in a folder that only you can read,
and delete them when the run is done.

## Files

| file | purpose |
|---|---|
| `contract.py` | labels, word splitting, windowing, the decoder and the runtime file's validation |
| `generate_data.py` | deterministic synthetic data |
| `model.py` | the encoder with three heads, and the batching code |
| `train.py`, `configs/` | training and fine-tuning with a memory ceiling, on CUDA, MPS or the CPU |
| `export.py` | int8 ONNX, Core ML and `runtime.json`, each checked against PyTorch |
| `runtime.py` | the reference runtime on the ONNX file, which the app integrations will follow |
| `eval.py` | thresholds, the comparison with the rules and other systems, and latency |
| `align.py` | turns a (heard, clean) pair into the three labels |
| `import_dictations.py`, `label_dictations.py` | the local, private steps for real dictations |
| `rules/` | small programs that run the desktop and macOS rules from the apps' own sources |
| `test_pipeline.py` | cheap checks of the above (`python3 -I test_pipeline.py`) |
| `fixtures/` | the decoder cases, the challenge set and a data sample |

## In the apps

bark-core runs the exported model (`crates/bark-core/src/tagger`). It ports
`contract.py` and `runtime.py` line by line and reproduces
`fixtures/decode.json`. The model runtime, ONNX Runtime with the
`tokenizers` crate, is behind bark-core's `tagger` feature. Both hosts have
it: the Rust host directly, and the Swift host in Bark and Bark Server
through `bark-core-ffi`, whose XCFramework links ONNX Runtime statically.

No model is downloaded. To use one, put a model directory, as `export.py`
writes it, in a folder called `cleanup-tagger` next to the host's config
file, or name the folder with `cleanupTagger` in the config file or
`FAIRSPOKEN_HOST_CLEANUP_TAGGER`. The host needs `runtime.json`,
`tokenizer.json` and the ONNX file that `runtime.json` names. The thresholds
are the ones in `runtime.json`; `thresholds.json` is only an input to
`export.py`, and the host ignores it. The host reports the model's id, the
start of its SHA-256, in `/v1/stats`, and lists `cleanupTagger` in the
features of `/v1/hello`. `src-tauri/src/host/PROTOCOL.md` ("The cleanup
tagger") has the details.

When a model is loaded, it makes the deletions of English dictations instead
of the rules, and the rest of the cleanup runs as before. A model that is
missing or broken is logged in one line, and the rules carry on.

`cargo run --release -p bark-core --features tagger --example cleanup_tagger
-- <model dir>` cleans JSON lines of `{"text": ...}` from standard input, for
comparing with `runtime.py`. With `--probabilities` it prints each word's
probabilities instead, and with `--latency` it times the model.

What was checked:

- With the same ONNX Runtime (1.24.2, the version that the `ort` crate
  links), the Rust runtime's probabilities are bit for bit those of
  `runtime.py`, and its text is identical on every transcript tried: the
  challenge set and the data sample here (112 transcripts), and the owner's
  held-out dictations, for both the generated-data model and the fine-tuned
  one.
- `runtime.py` on a newer ONNX Runtime (1.32) gives slightly different int8
  results. On the 112 public transcripts, 4 of the fine-tuned model's texts
  differ and none of the generated-data model's. Every difference is a word
  whose label or probability sits near its threshold. The float32 model
  differs by at most 0.00002 and changes no label, so the difference comes
  from the int8 kernels of the two versions, not from the port. Pin the same
  ONNX Runtime in Python when comparing.
- The thread count does not change the output.

Latency of the Rust runtime on an M4, for a whole transcript, model and
decoder together, int8 model:

| words | p50, 1 thread | p50, 2 threads | p50, 4 threads |
|---|---|---|---|
| 10 | 1.0 ms | 1.0 ms | 1.2 ms |
| 100 | 8.7 ms | 7.7 ms | 7.7 ms |
| 400 | 41.4 ms | 34.6 ms | 33.1 ms |

The hosts run it on two threads, which leaves the other cores to the speech
model.

## Publishing

Nothing is published yet, and the model files stay outside the repository.
Bark already pins every model that it downloads by Hugging Face repository,
revision, file name, size in bytes and SHA-256 (`ModelSpec` in
`src-tauri/src/local_models.rs` and `SpeechModelCatalog.swift`). The tagger
should follow the same pattern:

1. Create one Hugging Face model repository for the tagger under the
   project's own account, with the MIT licence of the base encoder.
2. Upload `cleanup-tagger.int8.onnx` (32 MB) and `tokenizer.json` for the
   desktop app, `CleanupTagger.mlpackage` as a zip (32 MB) for the macOS
   app, and `runtime.json`.
3. Pin the commit, each file's size and its SHA-256 in the apps, the same
   way as the speech and polish models. The app must check `runtime.json`
   with the same strict rules as `contract.validate_runtime`.

Both apps now run the ONNX file through bark-core. Linking ONNX Runtime adds
about 19 MB to each Mac app's stripped executable (7 MB compressed). Running
the Core ML package on the Mac instead would avoid that, but it would be a
second runtime with its own checks, so it is left for later.

Only a model trained on generated data alone could be published without
asking, and that model is not good enough. The model that is good enough was
fine-tuned on one person's dictations. A tagger outputs labels rather than
text, so it is much less able to repeat its training text than a generative
model, but publishing it is still the owner's decision, the same as for the
polish model trained on real dictations.
