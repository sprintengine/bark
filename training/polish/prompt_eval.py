#!/usr/bin/env python3
"""Evaluate the polish prompt on the cases that matter most, through the app's own path.

Each case in fixtures/prompt-eval-cases.json goes through what a dictation goes
through in the desktop app: the deterministic tidy, the model's own prompt and
reply format, the local runtime and the output checks. The run is done by the
ignored Rust test `benchmark_cases_through_the_app_path` (src-tauri/src/local_models.rs),
so this script never has a copy of the prompt that could drift from the app's.

    python3 -I training/polish/prompt_eval.py --out <dir>
        [--model qwen3.5-0.8b] [--model-dir <polish models folder>] [--cases <file>]
    python3 -I training/polish/prompt_eval.py --out <dir> --results <dir>/results.json

The first form runs the model, which needs an installed runtime and model (the
desktop app installs both into the `polish` folder of its model directory, which
is the default here). The second form only scores a run that already exists.

What is checked automatically, for every case:
  parses     the model's reply is what it was asked for. A JSON reply must be
             exactly {"text": "..."}. A model that replies in plain text passes
             when it replied at all.
  used       the app inserted the model's text rather than the unpolished text,
             and if not, why (a check rejected it, or the pass failed).

What a person judges: whether the inserted text keeps the meaning, against the
case's rubric. `review.md` in the output folder lists every case with its
rubric, what was dictated, what the model was given, its reply and what the
app would insert, and a verdict line to fill in. `results.json` keeps the raw
run and `summary.json` the automatic checks.

The script exits with status 1 when any reply fails to parse, so it can gate a
prompt change.
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
CASES = HERE / "fixtures" / "prompt-eval-cases.json"
TEST = "local_models::tests::benchmark_cases_through_the_app_path"


def default_model_dir():
    """The desktop app's polish folder (models::default_model_dir in src-tauri)."""
    if os.environ.get("FAIRSPOKEN_MODEL_DIR"):
        return Path(os.environ["FAIRSPOKEN_MODEL_DIR"]) / "polish"
    if os.environ.get("LOCALAPPDATA"):
        return Path(os.environ["LOCALAPPDATA"]) / "Fairspoken" / "models" / "polish"
    return Path.home() / ".local" / "share" / "fairspoken" / "models" / "polish"


def run_model(cases_file, model, model_dir, results_file):
    """Runs every case through the app's path and writes what each one would insert."""
    env = dict(os.environ,
               FAIRSPOKEN_POLISH_MODEL_DIR=str(model_dir),
               FAIRSPOKEN_POLISH_MODEL=model,
               FAIRSPOKEN_POLISH_BENCH_CASES=str(cases_file),
               FAIRSPOKEN_POLISH_BENCH_RESULTS=str(results_file))
    command = ["cargo", "test", "-p", "fairspoken", "--lib", TEST, "--", "--ignored", "--exact"]
    print(f"running {' '.join(command)}", file=sys.stderr)
    subprocess.run(command, cwd=REPO, env=env, check=True)


def reply_parses(result):
    """Whether the model's reply is the shape that it was asked for, and why not."""
    reply = result.get("reply")
    if reply is None:
        return False, "the model gave no reply (the pass failed before it answered)"
    if result.get("replyFormat") != "json":
        return True, "plain text reply"
    try:
        value = json.loads(reply)
    except ValueError:
        return False, "the reply is not JSON"
    if not isinstance(value, dict) or set(value) != {"text"} or not isinstance(value["text"], str):
        return False, 'the reply is JSON but not exactly {"text": "..."}'
    return True, "JSON with one text field"


def how_used(result):
    """What the app did with the reply: used it, or kept the unpolished text and why."""
    decision = result["decision"]
    if decision == "polished":
        return True, "the model's text was inserted"
    if decision.startswith("Unchanged"):
        return True, "the model returned the text unchanged"
    if decision.startswith("rejected: "):
        return False, "a check rejected the reply: " + decision[len("rejected: "):]
    if decision.startswith("failed: "):
        return False, "the pass failed: " + decision[len("failed: "):]
    return False, decision


def score(cases, results):
    """One row per case with the automatic checks."""
    by_name = {r["name"]: r for r in results}
    rows = []
    for case in cases:
        result = by_name.get(case["name"])
        if result is None:
            rows.append({"name": case["name"], "parses": False, "parse_note": "no result for this case",
                         "used": False, "use_note": "not run"})
            continue
        parses, parse_note = reply_parses(result)
        used, use_note = how_used(result)
        rows.append({"name": case["name"], "parses": parses, "parse_note": parse_note,
                     "used": used, "use_note": use_note, "ms": result.get("ms")})
    return rows


def block(text):
    """Text as an indented block, so line breaks in it stay visible."""
    if text is None:
        return "    (none)"
    return "\n".join("    " + line for line in str(text).split("\n"))


def review(cases, results, rows, model):
    """The review file: one section per case for a person to judge."""
    by_name = {r["name"]: r for r in results}
    lines = [
        f"# Polish prompt review: {model}",
        "",
        "Judge each case against its rubric: does the inserted text keep what the speaker meant?",
        "Mark one box per case. The parse check is already done, and its result is shown.",
        "",
    ]
    for number, (case, row) in enumerate(zip(cases, rows), start=1):
        result = by_name.get(case["name"], {})
        layout = ", ".join(f"{key} {case[key]}" for key in ("format", "tone") if case.get(key))
        lines += [
            f"## {number}. {case['name']}" + (f" ({layout})" if layout else ""),
            "",
            f"Rubric: {case['rubric']}",
            "",
            "Dictated:",
            "",
            block(case["raw"]),
            "",
            "Given to the model, after the tidy:",
            "",
            block(result.get("sent")),
            "",
            f"Reply ({'parses' if row['parses'] else 'does not parse'}: {row['parse_note']}):",
            "",
            block(result.get("reply")),
            "",
            f"Inserted ({row['use_note']}):",
            "",
            block(result.get("out")),
            "",
            "Verdict: [ ] keeps the meaning   [ ] changes the meaning",
            "",
            "Notes:",
            "",
        ]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--out", required=True, help="folder for results.json, summary.json and review.md")
    parser.add_argument("--model", default="qwen3.5-0.8b", help="catalog id of the polish model")
    parser.add_argument("--model-dir", type=Path, default=default_model_dir(),
                        help="folder that holds the runtime and the model")
    parser.add_argument("--cases", type=Path, default=CASES)
    parser.add_argument("--results", type=Path, help="score this run instead of running the model")
    args = parser.parse_args()

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    fixture = json.loads(args.cases.read_text())
    cases = fixture["cases"]
    results_file = args.results or out / "results.json"
    if not args.results:
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as handle:
            json.dump({"vocab": fixture.get("vocab", []), "cases": cases}, handle)
        try:
            run_model(handle.name, args.model, args.model_dir, results_file)
        finally:
            os.unlink(handle.name)
    results = json.loads(Path(results_file).read_text())
    rows = score(cases, results)
    (out / "summary.json").write_text(json.dumps({"model": args.model, "cases": rows}, indent=1))
    (out / "review.md").write_text(review(cases, results, rows, args.model))

    parsed = sum(row["parses"] for row in rows)
    used = sum(row["used"] for row in rows)
    for row in rows:
        mark = "ok  " if row["parses"] else "FAIL"
        print(f"{mark} {row['name']}: {row['parse_note']}; {row['use_note']}")
    print(f"\n{parsed}/{len(rows)} replies parse; the app used {used}/{len(rows)} of them.")
    print(f"Judge the meaning in {out / 'review.md'}")
    if parsed < len(rows):
        sys.exit(1)


if __name__ == "__main__":
    main()
