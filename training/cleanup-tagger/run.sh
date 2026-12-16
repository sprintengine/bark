#!/usr/bin/env bash
# Train, export and evaluate the cleanup tagger end to end:
#
#   training/cleanup-tagger/run.sh all          # everything below, in order
#   training/cleanup-tagger/run.sh <step> ...   # one or more steps
#
# Steps: setup fetch data rules train export tune eval latency
#
# Everything large lives in $FAIRSPOKEN_TRAIN (default
# /Volumes/workdrive/fairspoken-train), never in the repo. The base encoder
# is pinned by revision and every file is checked against its SHA-256.
#
# train runs on CUDA, MPS or the CPU, whichever is there. On an 8 GB NVIDIA
# card it peaks under 1 GB; the watchdog stops it at FAIRSPOKEN_TRAIN_MAX_GB
# (default 8). The real-dictation steps are separate and manual; see the
# README.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
W="${FAIRSPOKEN_TRAIN:-/Volumes/workdrive/fairspoken-train}"
T="$W/cleanup-tagger"
VENV="${FAIRSPOKEN_TAGGER_VENV:-$W/venv-tagger}"
PY="${PYTHON:-python3.12}"
MAX_GB="${FAIRSPOKEN_TRAIN_MAX_GB:-8}"
BASE="$W/downloads/ettin-encoder-32m"
DATA="$W/data/cleanup-tagger"
RUN="$T/runs/ettin-32m-synthetic"
EXPORT="$T/export"
TIDY="$T/bin/tidy"
SWIFT="$T/swift-build/release/CleanLines"

BASE_REPO=jhu-clsp/ettin-encoder-32m
BASE_REV=1b8ba06455dd44f80fc9c1ca9e22806157a57379
BASE_FILES="
config.json 5efc494125d8f38bb5c6ffe7f9fda14e97b270edb747eda336fc755d51288ed2
pytorch_model.bin f1e9d0b3bd5f454154e267f8f7b00fbba54174a920241041197b6f3f367fa278
tokenizer.json 9fd55248d51d33976b324fc11592e28071da7d41e0e9401dfb7082e30574b7b1
tokenizer_config.json 3cd2017ff46d0a527e5d39cae39272eccfa1f19bb9f89b05d166aab2e38354e2
special_tokens_map.json ea97ecdbcc73713039d8d64dbb05e3689495c96657fbd9a18f5bed381be81049
"

tpy() { "$VENV/bin/python" -I "$@"; }

fetch_one() { # url dest sha256
  local url=$1 dest=$2 sha=$3
  mkdir -p "$(dirname "$dest")"
  if [ ! -f "$dest" ] || ! echo "$sha  $dest" | shasum -a 256 -c - >/dev/null 2>&1; then
    curl -fL --retry 3 -o "$dest.partial" "$url"
    echo "$sha  $dest.partial" | shasum -a 256 -c -
    mv "$dest.partial" "$dest"
  fi
}

step_setup() {
  [ -x "$VENV/bin/python" ] || "$PY" -m venv "$VENV"
  "$VENV/bin/pip" install -q -r "$HERE/requirements.txt"
}

step_fetch() {
  local f sha
  while read -r f sha; do
    [ -n "$f" ] || continue
    fetch_one "https://huggingface.co/$BASE_REPO/resolve/$BASE_REV/$f" "$BASE/$f" "$sha" </dev/null
  done <<<"$BASE_FILES"
}

step_data() {
  tpy "$HERE/generate_data.py" --out "$DATA"
}

step_rules() {
  # The two rule sets that ship, built from the app's own sources.
  mkdir -p "$T/bin"
  rustc --edition 2021 -O -o "$TIDY" "$HERE/rules/tidy.rs"
  swift build -c release --package-path "$HERE/rules/swift" --scratch-path "$T/swift-build"
}

step_train() {
  tpy "$HERE/train.py" --config "$HERE/configs/ettin-32m.json" --data "$DATA" --base "$BASE" --out "$RUN" \
    --max-memory-gb "$MAX_GB"
}

step_export() {
  local th=()
  [ -f "$EXPORT/thresholds.json" ] && th=(--thresholds "$EXPORT/thresholds.json")
  tpy "$HERE/export.py" --run "$RUN" --base "$BASE" --out "$EXPORT" --coreml ${th[@]+"${th[@]}"}
}

step_tune() {
  tpy "$HERE/eval.py" tune --export "$EXPORT" --data "$DATA" --tidy "$TIDY" --swift "$SWIFT"
  # Write the tuned thresholds into runtime.json (and re-check the files).
  step_export
}

step_eval() {
  local corpus=()
  [ -f "$T/deletion-safety.json" ] && corpus=(--corpus "$T/deletion-safety.json")
  tpy "$HERE/eval.py" test --export "$EXPORT" --data "$DATA" --tidy "$TIDY" --swift "$SWIFT" \
    --json "$EXPORT/eval.json" ${corpus[@]+"${corpus[@]}"}
}

step_latency() {
  tpy "$HERE/eval.py" latency --export "$EXPORT"
}

[ $# -gt 0 ] || { sed -n '2,16p' "$0"; exit 1; }
for s in "$@"; do
  if [ "$s" = all ]; then
    set -- setup fetch data rules train export tune eval latency
    for t in "$@"; do "step_$t"; done
    exit 0
  fi
  "step_$s"
done
