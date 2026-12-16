#!/usr/bin/env python3
"""Compare the cleanup tagger with the deterministic rules that ship.

    python3 -I eval.py tune    --export <dir> --data <data dir> --tidy <bin> --swift <bin>
    python3 -I eval.py test    --export <dir> --data <data dir> --tidy <bin> --swift <bin> [--model <file>]
                               [--corpus <conformance file>] [--extra-test <jsonl>] [--only-extra]
                               [--tagger NAME=<export dir>] [--system NAME=<command>]
    python3 -I eval.py latency --export <dir>

`tune` picks the thresholds on the validation split and writes
<export>/thresholds.json. The delete threshold is the lowest one at which
the tagger deletes no more kept words wrongly than the better of the two rule
sets; the punctuation and case thresholds maximise accuracy.

`test` scores the held-out split, fixtures/challenge.txt, the English
deletion cases of any --corpus file and any --extra-test file (such as real
dictations labelled by label_dictations.py). --tagger adds another exported
model with its own thresholds, and --system adds any program that reads one
transcript per line and writes one cleaned line per transcript. Each system's
output is aligned with the heard words, so a word that is missing from the
output counts as deleted, whichever system removed it. It reports:

* deletion precision and recall over words, and the wrong deletions per
  1,000 words that should stay (the number that matters most), with the
  wrongly deleted negations and numbers counted on their own;
* punctuation accuracy over the words that should stay and did, and the F1
  of the marks themselves (commas, full stops and the rest, without "none");
* case accuracy, and the share of transcripts that come out exactly right.

`latency` times the int8 model on the CPU with ONNX Runtime.

The rules are the desktop app's `tidy` (rules/tidy.rs) and the macOS app's
`TranscriptCleanup.clean` (rules/swift) with spoken symbols off, since those
rewrite words rather than remove them.
"""
import argparse
import json
import re
import shlex
import statistics
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import contract  # noqa: E402
import runtime as R  # noqa: E402
from align import align, rows_from_pairs  # noqa: E402


def load_rows(path):
    return contract.load_labelled(path)


def load_challenge(path):
    """fixtures/challenge.txt: one "heard ||| target" pair per line."""
    pairs = []
    for line in Path(path).read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        heard, target = (x.strip() for x in line.split("|||"))
        pairs.append((heard, target.replace("\\n", "\n")))
    rows, skipped = rows_from_pairs(pairs, "challenge")
    assert not skipped, "every challenge case must be expressible as labels"
    return rows


def load_corpus(path, language="en"):
    """Deletion cases from a cleanup conformance file (`cases[].input`,
    `expected`, `options.language`), in one language."""
    cases = json.loads(Path(path).read_text(encoding="utf-8"))["cases"]
    pairs = [(c["input"], c["expected"]) for c in cases
             if c.get("stage") == "deletions" and c.get("options", {}).get("language", "en") == language]
    return rows_from_pairs(pairs, "corpus")


def run_rules(command, texts):
    """One cleaned text per input, from a program reading one per line on stdin."""
    for t in texts:
        assert "\n" not in t, "the harnesses read one transcript per line"
    argv = [str(command)] if isinstance(command, Path) else shlex.split(command)
    out = subprocess.run(argv, input="\n".join(texts) + "\n", capture_output=True, text=True, check=True)
    lines = out.stdout.split("\n")[: len(texts)]
    assert len(lines) == len(texts), f"{command} returned {len(lines)} lines for {len(texts)} inputs"
    return [re.sub(r"\\(\\|n)", lambda m: "\n" if m.group(1) == "n" else "\\", line) for line in lines]


# Words whose wrong deletion flips or changes the meaning, counted on their own.
NEGATIONS = {"no", "not", "never", "nothing", "none", "nobody", "nowhere", "neither", "nor", "cannot", "without",
             "don't", "doesn't", "didn't", "won't", "wouldn't", "can't", "couldn't", "shouldn't", "isn't", "aren't",
             "wasn't", "weren't", "haven't", "hasn't", "hadn't", "mustn't", "needn't", "dont", "cant", "wont"}
NUMBER_WORDS = {"zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
                "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
                "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety", "hundred",
                "thousand", "million", "billion", "half", "quarter"}


def word_class(word):
    core = contract.split_word(word)[1].lower().replace("’", "'")
    if core in NEGATIONS or core.endswith("n't"):
        return "negation"
    if core in NUMBER_WORDS or re.search(r"\d", core):
        return "number"
    return None


class Score:
    def __init__(self):
        self.c = Counter()
        self.by_action = Counter()
        self.by_action_found = Counter()
        self.marks = Counter()

    def add(self, row, text):
        heard = row["words"]
        kept, out = align(heard, text, [a == "keep" for a in row["action"]])
        wrong_here = 0
        for i, w in enumerate(heard):
            gold_del = row["action"][i] != "keep"
            deleted = kept[i] is None
            if gold_del:
                self.by_action[row["action"][i]] += 1
                self.by_action_found[row["action"][i]] += int(deleted)
                self.c["tp" if deleted else "fn"] += 1
                continue
            self.c["keep_words"] += 1
            if deleted:
                self.c["fp"] += 1
                wrong_here += 1
                kind = word_class(w)
                if kind:
                    self.c[f"fp_{kind}"] += 1
                continue
            ow, newline = out[kept[i]]
            got = "newline" if newline else contract.mark_label(contract.split_word(ow)[3])
            want = row["punctuation"][i]
            self.c["punct_n"] += 1
            self.c["punct_ok"] += int(got == want)
            if want != "none":
                self.marks["gold"] += 1
                self.marks["hit"] += int(got == want)
            if got != "none":
                self.marks["pred"] += 1
            core = contract.split_word(ow)[1]
            self.c["case_n"] += 1
            self.c["case_ok"] += int(core == contract.apply_case(contract.split_word(w)[1], row["case"][i]))
        self.c["rows"] += 1
        self.c["rows_wrong_delete"] += int(wrong_here > 0)
        squash = lambda s: re.sub(r"[ \t]+", " ", s).strip()
        self.c["exact"] += int(squash(text) == squash(row["target"]))

    def summary(self):
        c = self.c
        p = c["tp"] / max(1, c["tp"] + c["fp"])
        r = c["tp"] / max(1, c["tp"] + c["fn"])
        mp = self.marks["hit"] / max(1, self.marks["pred"])
        mr = self.marks["hit"] / max(1, self.marks["gold"])
        return {
            "delete_precision": p, "delete_recall": r, "wrong_deletes": c["fp"],
            "wrong_negations": c["fp_negation"], "wrong_numbers": c["fp_number"],
            "wrong_per_1000": 1000 * c["fp"] / max(1, c["keep_words"]),
            "rows_with_wrong_delete": c["rows_wrong_delete"] / max(1, c["rows"]),
            "punct_acc": c["punct_ok"] / max(1, c["punct_n"]),
            "mark_f1": 2 * mp * mr / max(1e-9, mp + mr),
            "case_acc": c["case_ok"] / max(1, c["case_n"]),
            "exact": c["exact"] / max(1, c["rows"]),
            "recall_by_action": {a: self.by_action_found[a] / max(1, self.by_action[a]) for a in sorted(self.by_action)},
        }


def score(rows, texts):
    s = Score()
    for row, text in zip(rows, texts):
        s.add(row, text)
    return s.summary()


def tagger_probs(tagger, rows):
    return [tagger.probabilities(row["words"]) for row in rows]


def tagger_texts(rows, probs, thresholds):
    return [contract.decode(row["words"], *p, thresholds)[0] for row, p in zip(rows, probs)]


def systems(args, rows, tagger, probs, thresholds):
    sources = [row["source"] for row in rows]
    out = {
        "heard (no cleanup)": sources,
        "rules: desktop tidy": run_rules(args.tidy, sources),
        "rules: macOS cleanup": run_rules(args.swift, sources),
    }
    for spec in args.system:
        name, command = spec.split("=", 1)
        out[name] = run_rules(command, sources)
    for spec in args.tagger:
        name, directory = spec.split("=", 1)
        other = R.OnnxTagger(Path(directory))
        out[name] = tagger_texts(rows, tagger_probs(other, rows), other.runtime["thresholds"])
    out[args.name] = tagger_texts(rows, probs, thresholds)
    return out


def table(results):
    head = ("system", "del P", "del R", "wrong/1k", "neg/num", "rows w/ wrong", "punct acc", "mark F1", "case acc",
            "exact")
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for name, m in results.items():
        lines.append(f"| {name} | {m['delete_precision']:.3f} | {m['delete_recall']:.3f} | {m['wrong_per_1000']:.2f} | "
                     f"{m['wrong_negations']}/{m['wrong_numbers']} | "
                     f"{m['rows_with_wrong_delete']:.1%} | {m['punct_acc']:.3f} | {m['mark_f1']:.3f} | "
                     f"{m['case_acc']:.3f} | {m['exact']:.1%} |")
    return "\n".join(lines)


def recall_table(results):
    actions = [a for a in contract.ACTIONS if a != "keep"]
    lines = ["| system | " + " | ".join(actions) + " |", "|" + "---|" * (len(actions) + 1)]
    for name, m in results.items():
        lines.append(f"| {name} | " + " | ".join(f"{m['recall_by_action'].get(a, 0):.3f}" for a in actions) + " |")
    return "\n".join(lines)


def cmd_tune(args):
    tagger = R.OnnxTagger(args.export, check_hash=False)
    rows = load_rows(args.data / "valid.jsonl")
    probs = tagger_probs(tagger, rows)
    sources = [row["source"] for row in rows]
    rule_fp = min(score(rows, run_rules(b, sources))["wrong_deletes"] for b in (args.tidy, args.swift))
    base = {"delete": 0.5, "punctuation": 0.5, "case": 0.5}
    print(f"rules: at best {rule_fp} wrong deletions on the validation split")
    chosen = None
    for t in [0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 0.98, 0.99]:
        m = score(rows, tagger_texts(rows, probs, {**base, "delete": t}))
        print(f"delete {t}: P {m['delete_precision']:.4f} R {m['delete_recall']:.4f} wrong {m['wrong_deletes']}")
        if chosen is None and m["wrong_deletes"] <= rule_fp:
            chosen = t
    base["delete"] = chosen if chosen is not None else 0.99
    for key, metric in (("punctuation", "punct_acc"), ("case", "case_acc")):
        best = max([0.5, 0.6, 0.7, 0.8, 0.9, 0.95],
                   key=lambda t: score(rows, tagger_texts(rows, probs, {**base, key: t}))[metric])
        base[key] = best
    print("chosen:", json.dumps(base))
    (Path(args.export) / "thresholds.json").write_text(json.dumps(base, indent=2) + "\n")


def cmd_test(args):
    tagger = R.OnnxTagger(args.export, model_file=args.model, check_hash=args.model is None)
    th = tagger.runtime["thresholds"]
    report = {}
    sets = [] if args.only_extra else [("held-out test split", load_rows(args.data / "test.jsonl")),
                                       ("challenge set", load_challenge(HERE / "fixtures" / "challenge.txt"))]
    sets += [(path.name, load_rows(path)) for path in args.extra_test]
    for path in args.corpus:
        rows, skipped = load_corpus(path)
        print(f"{path.name}: {len(rows)} English cases, {skipped} skipped (a line break or a rewritten word)")
        sets.append((path.name, rows))
    for name, rows in sets:
        probs = tagger_probs(tagger, rows)
        results = {k: score(rows, v) for k, v in systems(args, rows, tagger, probs, th).items()}
        report[name] = results
        print(f"\n### {name} ({len(rows)} transcripts, {sum(len(r['words']) for r in rows)} words)\n")
        print(table(results))
        print("\nDeletion recall by kind:\n")
        print(recall_table(results))
        if args.show_errors and name == "challenge set":
            texts = tagger_texts(rows, probs, th)
            for row, text in zip(rows, texts):
                if text != row["target"]:
                    print(f"\n  heard:  {row['source']}\n  want:   {row['target']}\n  tagger: {text}")
    if args.json:
        Path(args.json).write_text(json.dumps(report, indent=2))


def cmd_latency(args):
    import numpy as np
    rows = load_rows(HERE / "fixtures" / "sample.jsonl")
    pool = [w for r in rows for w in r["words"]]
    print("| words | tokens | threads | p50 ms | p95 ms |")
    print("|---|---|---|---|---|")
    for threads in (1, 4):
        tagger = R.OnnxTagger(args.export, threads=threads)
        for n in (10, 25, 50, 100, 200, 400):
            words = (pool * (n // len(pool) + 1))[:n]
            text = " ".join(words)
            tagger.clean(text)  # warm up
            times = []
            for _ in range(args.repeats):
                tagger.cache.clear()
                t0 = time.perf_counter()
                tagger.clean(text)
                times.append(1000 * (time.perf_counter() - t0))
            tokens = sum(len(x) for x in tagger.word_ids(words)) + 2
            print(f"| {n} | {tokens} | {threads} | {statistics.median(times):.1f} | "
                  f"{float(np.percentile(times, 95)):.1f} |")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("tune", "test", "latency"):
        p = sub.add_parser(name)
        p.add_argument("--export", required=True, type=Path)
        if name in ("tune", "test"):
            p.add_argument("--tidy", required=True, type=Path)
            p.add_argument("--swift", required=True, type=Path)
        if name in ("tune", "test"):
            p.add_argument("--data", required=True, type=Path)
        if name == "test":
            p.add_argument("--model", help="score another .onnx file in the export directory")
            p.add_argument("--json", help="also write the metrics here")
            p.add_argument("--show-errors", action="store_true")
            p.add_argument("--only-extra", action="store_true",
                           help="score only the --extra-test and --corpus sets, not the generated test split")
            p.add_argument("--name", default="tagger", help="the --export model's name in the tables")
            p.add_argument("--tagger", action="append", default=[], metavar="NAME=EXPORT_DIR",
                           help="another exported tagger to compare, with its own thresholds (repeatable)")
            p.add_argument("--corpus", type=Path, action="append", default=[],
                           help="a cleanup conformance case file to score its English deletion cases")
            p.add_argument("--extra-test", type=Path, action="append", default=[],
                           help="another JSONL of labelled rows to score (repeatable)")
            p.add_argument("--system", action="append", default=[], metavar="NAME=COMMAND",
                           help="another system to compare: a command that reads one transcript per line "
                                "on stdin and writes one cleaned line per transcript (repeatable)")
        if name == "latency":
            p.add_argument("--repeats", type=int, default=30)
    args = ap.parse_args()
    {"tune": cmd_tune, "test": cmd_test, "latency": cmd_latency}[args.cmd](args)


if __name__ == "__main__":
    main()
