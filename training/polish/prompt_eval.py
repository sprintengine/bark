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

What is checked automatically, for every case: the model's reply passes the
app's output checks, so the app inserts it rather than the unpolished text.
If it does not, the reason is shown: a check rejected the reply, or the pass
failed. The shipped prompts reply in plain text. A model asked for a JSON
reply (see docs/polish-input.md, "The reply") must also give exactly
{"text": "..."}.

What a person judges: whether the inserted text keeps the meaning, against the
case's rubric. `review.md` in the output folder lists every case with its
rubric, what was dictated, what the model was given, its reply and what the
app would insert, and a verdict line to fill in. `results.json` keeps the raw
run and `summary.json` the automatic checks.

The script exits with status 1 when any reply fails the checks, so it can gate
a prompt change. A rejection is not always wrong: a check that turns down a
reply that obeyed the transcript is doing its job, and review.md shows which.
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


def json_reply_parses(reply):
    """Whether a JSON reply is exactly {"text": "..."}."""
    try:
        value = json.loads(reply)
    except ValueError:
        return False
    return isinstance(value, dict) and set(value) == {"text"} and isinstance(value["text"], str)


def reply_check(result):
    """Whether the model's reply passes the app's checks, and what happened."""
    if result.get("reply") is None:
        return False, "the model gave no reply (the pass failed before it answered)"
    if result.get("replyFormat") == "json" and not json_reply_parses(result["reply"]):
        return False, 'the reply is not exactly {"text": "..."}'
    decision = result["decision"]
    if decision == "polished":
        return True, "passes the checks; the model's text is inserted"
    if decision.startswith("Unchanged"):
        return True, "passes the checks; the model left the text unchanged"
    if decision.startswith("rejected: "):
        return False, "a check rejected it: " + decision[len("rejected: "):]
    if decision.startswith("failed: "):
        return False, "the pass failed: " + decision[len("failed: "):]
    return False, decision


def score(cases, results):
    """One row per case with the automatic check."""
    by_name = {r["name"]: r for r in results}
    rows = []
    for case in cases:
        result = by_name.get(case["name"])
        if result is None:
            rows.append({"name": case["name"], "passes": False, "note": "no result for this case"})
            continue
        passes, note = reply_check(result)
        rows.append({"name": case["name"], "passes": passes, "note": note, "ms": result.get("ms")})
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
        "Mark one box per case. The automatic check is already done, and its result is shown.",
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
            f"Reply ({row['note']}):",
            "",
            block(result.get("reply")),
            "",
            "Inserted:",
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

    passed = sum(row["passes"] for row in rows)
    for row in rows:
        mark = "ok  " if row["passes"] else "FAIL"
        print(f"{mark} {row['name']}: {row['note']}")
    print(f"\n{passed}/{len(rows)} replies pass the app's checks.")
    print(f"Judge the meaning in {out / 'review.md'}")
    if passed < len(rows):
        sys.exit(1)


if __name__ == "__main__":
    main()
