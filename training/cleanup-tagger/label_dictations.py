#!/usr/bin/env python3
"""Label real dictations for the tagger with Claude, through the `claude` CLI.

    python3 -I label_dictations.py split --input <unlabelled.jsonl> --dir <work dir> [--gold 500] [--valid 400]
    python3 -I label_dictations.py clean --dir <work dir> [--model haiku] [--batch 40] [--jobs 2]
    python3 -I label_dictations.py check --dir <work dir> [--model opus] [--batch 20] [--jobs 2]
    python3 -I label_dictations.py build --dir <work dir>
    python3 -I label_dictations.py mix --dir <work dir> --synthetic <generated train.jsonl> [--share 0.3]

`split` takes import_dictations.py's output, which is sorted by time. The
newest `--gold` dictations are the gold test set and are never trained on;
the next newest `--valid` are the validation split; the rest are training.

`clean` sends batches of transcripts to a model in headless mode, with no
tools, and asks for a clean version of each that only deletes words and
changes punctuation and capitals. `check` gives a stronger model the gold
set's raw and clean texts and asks it to accept each clean text or correct
it. Both write one line per batch as they go, so a stopped run resumes
where it left off; a failed batch is retried once.

`build` aligns each (raw, clean) pair into the three labels (align.py),
drops the pairs that need more than deletions and punctuation and case
changes, and writes train.jsonl, valid.jsonl and gold.jsonl in the format
that train.py and eval.py read. For the gold set it uses the checked text.

`mix` samples generated rows so that they make up `--share` of the training
rows, and writes them to synthetic-mix.jsonl for train.py --extra-train. The
fine-tune keeps seeing the generator's cases, such as negatives and cues,
which real dictations rarely contain.

Everything here is personal data, so the work directory must be outside the
repository. Nothing in it may be committed or uploaded, apart from what the
labelling model itself receives.
"""
import argparse
import json
import random
import re
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import align  # noqa: E402
import contract  # noqa: E402

CLAUDE = str(Path.home() / ".local" / "bin" / "claude")

RULES = """You clean up dictation transcripts that a speech recognizer produced. You may do only three things:
delete words, change the punctuation mark after a word, and change capital letters (capitalise or lower a
word's first letter, or write a word in capitals). Never reword, never add a word, never fix spelling or
grammar, never join or split words, never add quotation marks, brackets or dashes, never expand or shorten
anything. Each word you keep must appear exactly as it was heard, apart from its first letter's case and the
punctuation mark at its end.

Delete:
- hesitation noises: um, uh, er, erm, hmm, mm, ah (and "mm-hmm" or "uh-huh" when they are only noise);
- filler phrases: "you know" and "like" when they are hedges ("it was, like, really slow"), and "I mean" or
  "so" or "well" only when they are empty openers;
- stutters and repeated words: "the the button" becomes "the button";
- restarts and abandoned starts: "I think we I think we should" becomes "I think we should", "can you can we
  move it" becomes "can we move it", "the m the actual mock-up" becomes "the actual mock-up";
- self-corrections, with their cue: "on Tuesday, no wait, Wednesday" becomes "on Wednesday", "send it to
  Sarah. Scratch that. Send it to John." becomes "Send it to John.", "blue, I mean green" becomes "green".

Keep:
- negations (no, not, never, nothing, don't and the like), unless they are only part of a correction cue
  such as "no wait";
- numbers and amounts, exactly as heard ("it's 42, not 24" stays);
- "like" as a verb or comparison ("I like it", "it looks like rain", "something like a progress bar") and
  quotative "like" ("she was like, no way");
- repetition that is meant ("very, very good", "no, no, no", "had had", "that that");
- code, file names, paths, commands, web addresses and names, exactly as heard;
- informal wording, slang and grammar that the speaker chose. When in doubt, keep the word.

Fix punctuation and capitals the way a careful writer would: full stops and question marks at sentence
ends, commas where a reader needs them, a capital at the start of each sentence, and no full stop or capital
in the middle of a sentence where the recognizer heard a pause. If nothing needs to change, return the
transcript unchanged.

You will get a JSON array of {"id", "raw"}. Reply with only a JSON array of {"id", "clean"}, one for every
input, in the same order, and nothing else."""

CHECK_RULES = RULES.replace(
    """You will get a JSON array of {"id", "raw"}. Reply with only a JSON array of {"id", "clean"}, one for every
input, in the same order, and nothing else.""",
    """You are checking another model's work. You will get a JSON array of {"id", "raw", "clean"}, where
"clean" is its proposed cleanup of "raw" under the rules above. For each item, accept the clean text if it
follows the rules and is what you would write, or give the corrected clean text. Reply with only a JSON
array of {"id", "verdict", "clean"}, one for every input, in the same order, where verdict is "accept" or
"fix" and clean is the accepted or corrected text. Nothing else.""")


def read_jsonl(path):
    if not Path(path).exists():
        return []
    return [json.loads(line) for line in Path(path).read_text(encoding="utf-8").splitlines() if line.strip()]


def guard(directory):
    d = Path(directory).resolve()
    if d == REPO or REPO in d.parents:
        sys.exit("--dir must be outside the repository: it holds personal dictation text")
    d.mkdir(parents=True, exist_ok=True)
    return d


def call_model(model, system, payload, timeout=300):
    """One headless call with no tools; returns the parsed JSON array."""
    with tempfile.TemporaryDirectory() as cwd:  # no project instructions are picked up
        out = subprocess.run(
            [CLAUDE, "-p", "--model", model, "--output-format", "json", "--max-turns", "1", "--tools", "",
             "--strict-mcp-config", "--no-session-persistence", "--system-prompt", system],
            input=json.dumps(payload, ensure_ascii=False), capture_output=True, text=True, timeout=timeout,
            cwd=cwd, check=False)
    if out.returncode != 0:
        raise RuntimeError(f"claude exited with {out.returncode}: {out.stderr[-300:]}")
    envelope = json.loads(out.stdout)
    if envelope.get("is_error"):
        raise RuntimeError(f"claude reported an error: {str(envelope.get('result'))[:300]}")
    text = envelope.get("result", "")
    m = re.search(r"\[.*\]", text, re.S)
    if not m:
        raise RuntimeError("no JSON array in the reply")
    return json.loads(m.group(0)), envelope.get("total_cost_usd")


def run_batches(directory, name, model, system, items, batch, jobs, make_payload, check_reply):
    """Send `items` in batches, `jobs` at a time, appending each finished
    batch to <name>.jsonl and each attempt to <name>-log.jsonl."""
    results_path = directory / f"{name}.jsonl"
    log_path = directory / f"{name}-log.jsonl"
    done = {r["id"] for r in read_jsonl(results_path)}
    todo = [it for it in items if it["id"] not in done]
    # At most `batch` items and about 2,000 words a batch, so that a batch of
    # long dictations still fits comfortably in one reply.
    batches, current, words = [], [], 0
    for it in todo:
        n = len(it["raw"].split())
        if current and (len(current) == batch or words + n > 2000):
            batches.append(current)
            current, words = [], 0
        current.append(it)
        words += n
    if current:
        batches.append(current)
    print(f"{name}: {len(done)} done, {len(todo)} to go in {len(batches)} batches", flush=True)
    lock = threading.Lock()
    stats = {"ok": 0, "failed": 0}

    def work(k_batch):
        k, chunk = k_batch
        for attempt in (1, 2):
            started = time.time()
            try:
                reply, cost = call_model(model, system, make_payload(chunk))
                rows = check_reply(chunk, reply)
                with lock:
                    with open(results_path, "a", encoding="utf-8") as f:
                        for row in rows:
                            f.write(json.dumps(row, ensure_ascii=False) + "\n")
                    with open(log_path, "a", encoding="utf-8") as f:
                        f.write(json.dumps({"batch": k, "attempt": attempt, "ok": True, "items": len(chunk),
                                            "seconds": round(time.time() - started), "cost_usd": cost}) + "\n")
                    stats["ok"] += 1
                    print(f"{name}: batch {k + 1}/{len(batches)} done ({stats['ok']} ok, {stats['failed']} failed)",
                          flush=True)
                return
            except Exception as e:  # noqa: BLE001 - logged and retried once
                with lock:
                    with open(log_path, "a", encoding="utf-8") as f:
                        f.write(json.dumps({"batch": k, "attempt": attempt, "ok": False,
                                            "error": str(e)[:300]}) + "\n")
        with lock:
            stats["failed"] += 1

    with ThreadPoolExecutor(max_workers=jobs) as pool:
        list(pool.map(work, enumerate(batches)))
    print(f"{name}: finished, {stats['ok']} batches ok, {stats['failed']} failed", flush=True)


def check_ids(chunk, reply, fields):
    """Rows from a reply whose ids and fields match the batch; others are left for a rerun."""
    want = {it["id"] for it in chunk}
    rows = []
    for r in reply:
        if isinstance(r, dict) and r.get("id") in want and all(isinstance(r.get(f), str) for f in fields):
            rows.append({"id": r["id"], **{f: r[f] for f in fields}})
            want.discard(r["id"])
    if len(rows) < len(chunk) // 2:
        raise RuntimeError(f"only {len(rows)} of {len(chunk)} items came back")
    return rows


def cmd_split(args):
    d = guard(args.dir)
    rows = read_jsonl(args.input)
    rows.sort(key=lambda r: (r["created_at"], r["id"]))
    gold = rows[-args.gold:]
    valid = rows[-args.gold - args.valid:-args.gold]
    train = rows[: -args.gold - args.valid]
    for name, part in (("train", train), ("valid", valid), ("gold", gold)):
        with open(d / f"raw-{name}.jsonl", "w", encoding="utf-8") as f:
            for r in part:
                f.write(json.dumps({"id": r["id"], "created_at": r["created_at"], "raw": r["source"]},
                                   ensure_ascii=False) + "\n")
        print(f"{name}: {len(part)} dictations, {sum(len(r['words']) for r in part)} words")


def all_raw(d):
    return [r for name in ("train", "valid", "gold") for r in read_jsonl(d / f"raw-{name}.jsonl")]


def cmd_clean(args):
    d = guard(args.dir)
    items = all_raw(d)
    # The gold set first, so that the check can start early.
    gold = {r["id"] for r in read_jsonl(d / "raw-gold.jsonl")}
    items.sort(key=lambda r: r["id"] not in gold)
    run_batches(d, "clean", args.model, RULES, items, args.batch, args.jobs,
                lambda chunk: [{"id": it["id"], "raw": it["raw"]} for it in chunk],
                lambda chunk, reply: check_ids(chunk, reply, ["clean"]))


def cmd_check(args):
    d = guard(args.dir)
    clean = {r["id"]: r["clean"] for r in read_jsonl(d / "clean.jsonl")}
    items = [dict(r, clean=clean[r["id"]]) for r in read_jsonl(d / "raw-gold.jsonl") if r["id"] in clean]
    run_batches(d, "check", args.model, CHECK_RULES, items, args.batch, args.jobs,
                lambda chunk: [{"id": it["id"], "raw": it["raw"], "clean": it["clean"]} for it in chunk],
                lambda chunk, reply: check_ids(chunk, reply, ["verdict", "clean"]))


def cmd_build(args):
    d = guard(args.dir)
    clean = {r["id"]: r["clean"] for r in read_jsonl(d / "clean.jsonl")}
    checked = {r["id"]: r for r in read_jsonl(d / "check.jsonl")}
    report = {}
    for name in ("train", "valid", "gold"):
        raws = read_jsonl(d / f"raw-{name}.jsonl")
        rows, missing, dropped, changed = [], 0, 0, 0
        for r in raws:
            text = clean.get(r["id"])
            if name == "gold":
                c = checked.get(r["id"])
                if c is None:
                    text = None
                elif " ".join(c["clean"].split()) != " ".join((text or "").split()):
                    changed += 1
                    text = c["clean"]
            if text is None:
                missing += 1
                continue
            labels = align.label_pair(r["raw"], text)
            if labels is None:
                dropped += 1
                continue
            labels["target"] = contract.render_labels(labels["words"], labels["action"], labels["punctuation"],
                                                      labels["case"])
            labels.update(id=r["id"], source=r["raw"], kinds=["real"])
            rows.append(labels)
        with open(d / f"{name}.jsonl", "w", encoding="utf-8") as f:
            for row in rows:
                f.write(json.dumps(row, ensure_ascii=False) + "\n")
        report[name] = {"dictations": len(raws), "labelled": len(rows), "not cleaned": missing,
                        "dropped": dropped}
        if name == "gold":
            report[name]["checked"] = sum(1 for r in raws if r["id"] in checked)
            report[name]["changed by the check"] = changed
    print(json.dumps(report, indent=2))
    (d / "build-report.json").write_text(json.dumps(report, indent=2) + "\n")


def cmd_mix(args):
    d = guard(args.dir)
    real = len(read_jsonl(d / "train.jsonl"))
    synthetic = read_jsonl(args.synthetic)
    want = min(len(synthetic), round(real * args.share / (1 - args.share)))
    rng = random.Random(args.seed)
    picked = rng.sample(synthetic, want)
    with open(d / "synthetic-mix.jsonl", "w", encoding="utf-8") as f:
        for row in picked:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    print(f"{real} real and {want} generated training rows")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("split")
    p.add_argument("--input", required=True, type=Path)
    p.add_argument("--dir", required=True, type=Path)
    p.add_argument("--gold", type=int, default=500)
    p.add_argument("--valid", type=int, default=400)
    for name, model, batch in (("clean", "haiku", 40), ("check", "opus", 20)):
        p = sub.add_parser(name)
        p.add_argument("--dir", required=True, type=Path)
        p.add_argument("--model", default=model)
        p.add_argument("--batch", type=int, default=batch)
        p.add_argument("--jobs", type=int, default=2, choices=[1, 2])
    p = sub.add_parser("build")
    p.add_argument("--dir", required=True, type=Path)
    p = sub.add_parser("mix")
    p.add_argument("--dir", required=True, type=Path)
    p.add_argument("--synthetic", required=True, type=Path)
    p.add_argument("--share", type=float, default=0.3)
    p.add_argument("--seed", type=int, default=11)
    args = ap.parse_args()
    {"split": cmd_split, "clean": cmd_clean, "check": cmd_check, "build": cmd_build, "mix": cmd_mix}[args.cmd](args)


if __name__ == "__main__":
    main()
