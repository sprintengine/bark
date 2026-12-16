#!/usr/bin/env python3
"""Read kept dictations into the tagger's row format, without labels.

    python3 -I import_dictations.py <training-data folder> [<folder> ...] --out <file outside the repository>

Each folder is the on-device training-data layout (docs/training-data.md):
one `<id>/meta.json` (and `<id>/audio.wav`) per dictation. Every meta.json is
read; `index.jsonl` is not needed. Each output row has the speech model's raw
transcript as `words` and `source`, plus `id`, `created_at`, `app_category`
and `speech_model`, and the rows are sorted by `created_at`. A transcript
that another dictation already said word for word is written once. There are no `action`,
`punctuation` or `case` labels yet, so train.py and eval.py refuse these rows
until they have been labelled.

`finalText` is not read. It is only what Bark's own cleanup produced, so it
is not a right answer to learn from or to score against.

The output is personal data. The command refuses to write inside the
repository; keep the file on the device and never commit it, upload it or
anything derived from it.
"""
import argparse
import json
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]


def entries(folder):
    """(id, meta) for each dictation's meta.json. A file that cannot be read is skipped."""
    for path in sorted(folder.glob("*/meta.json")):
        try:
            meta = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if isinstance(meta, dict):
            yield meta.get("id", path.parent.name), meta


def plain_id(value):
    """The same rule as the apps: one plain name, no separators or dots."""
    return isinstance(value, str) and value and re.fullmatch(r"[^/\\:]+", value) and ".." not in value


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("folders", type=Path, nargs="+")
    ap.add_argument("--out", required=True, type=Path)
    args = ap.parse_args()
    out = args.out.resolve()
    if out == REPO or REPO in out.parents:
        sys.exit("--out must be outside the repository: the file holds personal dictation text")
    counts = {"read": 0, "empty": 0, "bad or repeated id": 0, "duplicate": 0, "written": 0}
    seen_ids, seen_text, rows = set(), set(), []
    for folder in args.folders:
        for ident, meta in entries(folder):
            counts["read"] += 1
            if not plain_id(ident) or ident in seen_ids:
                counts["bad or repeated id"] += 1
                continue
            seen_ids.add(ident)
            raw = meta.get("rawText")
            words = raw.split() if isinstance(raw, str) else []
            if not words:
                counts["empty"] += 1
                continue
            rows.append({"id": ident, "created_at": meta.get("createdAt") or 0, "words": words,
                         "source": " ".join(words), "app_category": meta.get("appCategory"),
                         "speech_model": meta.get("speechModel")})
    rows.sort(key=lambda r: (r["created_at"], r["id"]))
    out.parent.mkdir(parents=True, exist_ok=True)
    with open(out, "w", encoding="utf-8") as f:
        for row in rows:
            if row["source"] in seen_text:
                counts["duplicate"] += 1
                continue
            seen_text.add(row["source"])
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
            counts["written"] += 1
    print(", ".join(f"{k}: {v}" for k, v in counts.items()))


if __name__ == "__main__":
    main()
