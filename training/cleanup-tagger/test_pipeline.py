#!/usr/bin/env python3
"""Cheap checks of the tagger's pure-Python parts (no model, no GPU).

    python3 -I test_pipeline.py                    # contract, decoder, generator, challenge set
    python3 -I test_pipeline.py --write-fixtures   # rewrite fixtures/decode.json and fixtures/sample.jsonl

fixtures/decode.json is for the Rust and Swift ports of the decoder: each
case gives words and per-word probabilities, and the text that the decoder
must produce from them.
"""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import contract  # noqa: E402

FIXTURES = HERE / "fixtures"


def probs(labels, chosen, p):
    """A probability vector that gives `chosen` probability p and shares the
    rest. For an action other than keep, the rest all goes to keep, so p is
    also the probability that the word is not kept."""
    if labels is contract.ACTIONS and chosen != "keep":
        return [round(1.0 - p, 6) if label == "keep" else (p if label == chosen else 0.0) for label in labels]
    rest = (1.0 - p) / (len(labels) - 1)
    return [round(p if label == chosen else rest, 6) for label in labels]


def case(name, spec, thresholds=None):
    """spec: one (word, action, p, punctuation, p, case, p) per word."""
    words = [s[0] for s in spec]
    a = [probs(contract.ACTIONS, s[1], s[2]) for s in spec]
    pu = [probs(contract.PUNCTUATION, s[3], s[4]) for s in spec]
    c = [probs(contract.CASES, s[5], s[6]) for s in spec]
    th = {**contract.DEFAULT_RUNTIME["thresholds"], **(thresholds or {})}
    text, removed = contract.decode(words, a, pu, c, th)
    return {"name": name, "words": words, "action_probs": a, "punctuation_probs": pu, "case_probs": c,
            "thresholds": th, "text": text, "removed": removed}


K = ("keep", 0.99)


def decode_cases():
    sure = 0.97
    return [
        case("a confident filler goes and the next word takes the capital", [
            ("um,", "filler", sure, "none", 0.9, "keep", 0.9),
            ("so", "keep", 0.99, "none", 0.9, "upper", 0.9),
            ("ship", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("it", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ]),
        case("an unsure filler stays, with the marks and case it was heard with", [
            ("Well,", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("um,", "filler", 0.6, "none", 0.9, "keep", 0.9),
            ("so", "keep", 0.99, "none", 0.9, "upper", 0.9),
            ("ship", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("it.", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ], {"delete": 0.9}),
        case("a correction with its cue goes", [
            ("meet", "keep", 0.99, "none", 0.9, "upper", 0.9),
            ("on", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("Tuesday,", "corrected", sure, "none", 0.9, "keep", 0.9),
            ("no", "cue", sure, "none", 0.9, "keep", 0.9),
            ("wait,", "cue", sure, "none", 0.9, "keep", 0.9),
            ("Wednesday", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ]),
        case("a corrected phrase without a cue stays", [
            ("on", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("Tuesday,", "corrected", sure, "none", 0.9, "keep", 0.9),
            ("Wednesday", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ]),
        case("a cue without a corrected phrase stays", [
            ("Sorry,", "cue", sure, "none", 0.9, "keep", 0.9),
            ("I'm", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("late.", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ]),
        case("a run that would remove everything stays", [
            ("um", "filler", sure, "none", 0.9, "keep", 0.9),
            ("uh", "filler", sure, "none", 0.9, "keep", 0.9),
        ]),
        case("a restart goes", [
            ("I", "restart", sure, "none", 0.9, "keep", 0.9),
            ("think", "restart", sure, "none", 0.9, "keep", 0.9),
            ("I", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("think", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("so", "keep", 0.99, "period", 0.9, "keep", 0.9),
        ]),
        case("an unsure mark leaves the heard one alone", [
            ("thanks", "keep", 0.99, "comma", 0.4, "upper", 0.9),
            ("sarah", "keep", 0.99, "comma", 0.9, "upper", 0.9),
            ("that's", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("great", "keep", 0.99, "exclamation", 0.9, "keep", 0.9),
        ], {"punctuation": 0.6}),
        case("a line break keeps a heard question mark and adds a full stop otherwise", [
            ("ready?", "keep", 0.99, "newline", 0.9, "keep", 0.9),
            ("new", "filler", sure, "none", 0.9, "keep", 0.9),
            ("line", "filler", sure, "none", 0.9, "keep", 0.9),
            ("yes", "keep", 0.99, "newline", 0.9, "upper", 0.9),
            ("new", "filler", sure, "none", 0.9, "keep", 0.9),
            ("paragraph", "filler", sure, "none", 0.9, "keep", 0.9),
            ("thanks", "keep", 0.99, "period", 0.9, "upper", 0.9),
        ]),
        case("quotes, closers and symbols stay; only the mark is replaced", [
            ("she", "keep", 0.99, "none", 0.9, "upper", 0.9),
            ("said", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("\"scratch", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("that\",", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("about", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("50%;", "keep", 0.99, "period", 0.9, "keep", 0.9),
            ("-", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("ok", "keep", 0.99, "none", 0.9, "allcaps", 0.9),
        ]),
        case("a word that is not plainly a filler blocks the whole run", [
            ("send", "keep", 0.99, "none", 0.9, "upper", 0.9),
            ("it", "keep", 0.99, "none", 0.9, "keep", 0.9),
            ("like,", "filler", sure, "none", 0.9, "keep", 0.9),
            ("you", "filler", 0.55, "none", 0.9, "keep", 0.9),  # not sure enough
            ("know,", "filler", sure, "none", 0.9, "keep", 0.9),
            ("Today", "keep", 0.99, "period", 0.9, "lower", 0.9),
        ], {"delete": 0.9}),
    ]


class Contract(unittest.TestCase):
    def test_split_word(self):
        self.assertEqual(contract.split_word("Tuesday,"), ("", "Tuesday", "", ","))
        self.assertEqual(contract.split_word("\"scratch"), ("\"", "scratch", "", ""))
        self.assertEqual(contract.split_word("that\","), ("", "that", "\"", ","))
        self.assertEqual(contract.split_word("src/lib.rs."), ("", "src/lib.rs", "", "."))
        self.assertEqual(contract.split_word("50%;"), ("", "50", "%", ";"))
        self.assertEqual(contract.split_word("-"), ("-", "", "", ""))
        self.assertEqual(contract.split_word("~/Downloads"), ("~/", "Downloads", "", ""))

    def test_case_labels(self):
        self.assertEqual(contract.case_label("sarah", "Sarah"), "upper")
        self.assertEqual(contract.case_label("The", "the"), "lower")
        self.assertEqual(contract.case_label("api", "API"), "allcaps")
        self.assertIsNone(contract.case_label("typescript", "TypeScript"))
        self.assertIsNone(contract.case_label("cat", "dog"))

    def test_windows_own_every_word_once(self):
        word_ids = [[1] * ((i % 3) + 1) for i in range(500)]
        spans = contract.windows(word_ids, 64, 16)
        owned = [w for _, _, s, e in spans for w in range(s, e)]
        self.assertEqual(owned, list(range(500)))
        for s, e, own_s, own_e in spans:
            self.assertLessEqual(sum(len(word_ids[w]) for w in range(s, e)), 62)
            self.assertTrue(s <= own_s <= own_e <= e)
        self.assertEqual(contract.windows([[1, 2]], 64, 16), [(0, 1, 0, 1)])
        self.assertEqual(contract.windows([], 64, 16), [])

    def test_decode_fixture(self):
        fixture = json.loads((FIXTURES / "decode.json").read_text())
        self.assertEqual(fixture["cases"], decode_cases(), "rerun with --write-fixtures if the change is meant")
        by_name = {c["name"]: c for c in fixture["cases"]}
        self.assertEqual(by_name["a confident filler goes and the next word takes the capital"]["text"], "So ship it.")
        self.assertEqual(by_name["a correction with its cue goes"]["text"], "Meet on Wednesday.")
        self.assertEqual(by_name["a corrected phrase without a cue stays"]["text"], "on Tuesday, Wednesday.")
        self.assertEqual(by_name["an unsure filler stays, with the marks and case it was heard with"]["text"],
                         "Well, um, so ship it.")
        self.assertEqual(by_name["a line break keeps a heard question mark and adds a full stop otherwise"]["text"],
                         "ready?\nYes.\nThanks.")

    def test_runtime_validation(self):
        good = json.loads(json.dumps(contract.DEFAULT_RUNTIME))
        good["model"].update(file="m.onnx", sha256="0" * 64, bytes=10)
        contract.validate_runtime(good)
        bad_cases = [
            lambda d: d.pop("thresholds"),
            lambda d: d.update(extra=1),
            lambda d: d["labels"]["action"].reverse(),
            lambda d: d["thresholds"].update(delete=0.3),
            lambda d: d["thresholds"].update(delete=True),
            lambda d: d["thresholds"].update(case=float("nan")),
            lambda d: d["windowing"].update(overlap_tokens=200),
            lambda d: d["windowing"].update(max_tokens=256.0),
            lambda d: d["model"].update(file="../m.onnx"),
            lambda d: d["model"].update(sha256="ABC"),
            lambda d: d["tokenizer"].update(word_prefix="_"),
            lambda d: d.update(version=2),
        ]
        for i, mutate in enumerate(bad_cases):
            doc = json.loads(json.dumps(good))
            mutate(doc)
            with self.assertRaises(ValueError, msg=f"bad case {i}"):
                contract.validate_runtime(doc)
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "runtime.json"
            p.write_text('{"format": "bark-cleanup-tagger", "format": "x"}')
            with self.assertRaises(ValueError):
                contract.load_runtime(p)

    def test_shipped_runtime_fixture_is_valid(self):
        path = FIXTURES / "runtime.json"
        if path.exists():
            contract.load_runtime(path)


class Generator(unittest.TestCase):
    def test_deterministic_held_out_and_consistent(self):
        with tempfile.TemporaryDirectory() as d:
            for out in ("a", "b"):
                subprocess.run([sys.executable, "-I", str(HERE / "generate_data.py"), "--out", str(Path(d) / out),
                                "--train", "300", "--valid", "20", "--test", "60"], check=True, capture_output=True)
            for split in ("train", "valid", "test"):
                a = (Path(d) / "a" / f"{split}.jsonl").read_text()
                self.assertEqual(a, (Path(d) / "b" / f"{split}.jsonl").read_text())
            rows = [json.loads(line) for line in (Path(d) / "a" / "train.jsonl").read_text().splitlines()]
            test = [json.loads(line) for line in (Path(d) / "a" / "test.jsonl").read_text().splitlines()]
        self.assertFalse({r["source"] for r in rows} & {r["source"] for r in test})
        for row in rows + test:
            n = len(row["words"])
            self.assertEqual([len(row[k]) for k in ("action", "punctuation", "case")], [n, n, n])
            self.assertEqual(row["target"], contract.render_labels(row["words"], row["action"], row["punctuation"],
                                                                   row["case"]))
        kinds = {k for r in rows for k in r["kinds"]}
        for k in ("filler", "restart", "correction", "near-miss", "clean"):
            self.assertIn(k, kinds)
        self.assertGreater(sum("clean" in r["kinds"] for r in rows) / len(rows), 0.2)

    def test_sample_fixture_matches_generator(self):
        with tempfile.TemporaryDirectory() as d:
            write_sample(Path(d) / "sample.jsonl")
            self.assertEqual((Path(d) / "sample.jsonl").read_text(), (FIXTURES / "sample.jsonl").read_text(),
                             "rerun with --write-fixtures if the generator change is meant")


class Challenge(unittest.TestCase):
    def test_challenge_rows_decode_to_their_targets(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("tagger_eval", HERE / "eval.py")
        ev = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ev)
        rows = ev.load_challenge(FIXTURES / "challenge.txt")
        self.assertGreater(len(rows), 50)
        for row in rows:
            self.assertEqual(contract.render_labels(row["words"], ["keep" if a == "keep" else "filler"
                                                                   for a in row["action"]],
                                                    row["punctuation"], row["case"]).replace(" \n", "\n"),
                             row["target"], row["source"])


class Align(unittest.TestCase):
    def setUp(self):
        sys.path.insert(0, str(HERE))
        import align
        self.align = align

    def test_label_pair_kinds(self):
        row = self.align.label_pair("um send it on Tuesday no wait Wednesday",
                                    "Send it on Wednesday.")
        self.assertEqual(row["action"], ["filler", "keep", "keep", "keep", "corrected", "cue", "cue", "keep"])
        self.assertEqual(row["case"][1], "upper")
        self.assertEqual(row["punctuation"][-1], "period")
        row = self.align.label_pair("I think we I think we should go", "I think we should go.")
        self.assertEqual(row["action"].count("restart"), 3)

    def test_label_pair_rejects_rewording(self):
        self.assertIsNone(self.align.label_pair("we gonna go", "We are going to go."))
        self.assertIsNone(self.align.label_pair("send it", "Send it now."))
        self.assertIsNone(self.align.label_pair("say hello", 'Say "hello".'))

    def test_labels_render_back_to_the_clean_text(self):
        heard = "so uh the the button is like broken you know"
        row = self.align.label_pair(heard, "The button is like broken.")
        self.assertEqual(contract.render_labels(row["words"], row["action"], row["punctuation"], row["case"]),
                         "The button is like broken.")


class PersonalData(unittest.TestCase):
    def test_scripts_refuse_to_write_inside_the_repository(self):
        inside = HERE / "should-not-exist"
        with tempfile.TemporaryDirectory() as d:
            out = subprocess.run([sys.executable, "-I", str(HERE / "import_dictations.py"), d,
                                  "--out", str(inside / "x.jsonl")], capture_output=True, text=True)
            self.assertNotEqual(out.returncode, 0)
            self.assertIn("outside the repository", out.stderr)
            out = subprocess.run([sys.executable, "-I", str(HERE / "label_dictations.py"), "build",
                                  "--dir", str(inside)], capture_output=True, text=True)
            self.assertNotEqual(out.returncode, 0)
            self.assertIn("outside the repository", out.stderr)
        self.assertFalse(inside.exists())

    def test_import_split_and_mix(self):
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            for i in range(12):
                (d / "src" / f"dictation-{i}").mkdir(parents=True)
                (d / "src" / f"dictation-{i}" / "meta.json").write_text(json.dumps(
                    {"rawText": f"note number {i} um about the plan", "createdAt": 1000 + i}))
            (d / "src" / "dictation-dup").mkdir()
            (d / "src" / "dictation-dup" / "meta.json").write_text(json.dumps(
                {"rawText": "note number 3 um about the plan", "createdAt": 5}))
            subprocess.run([sys.executable, "-I", str(HERE / "import_dictations.py"), str(d / "src"),
                            "--out", str(d / "all.jsonl")], check=True, capture_output=True)
            rows = [json.loads(line) for line in (d / "all.jsonl").read_text().splitlines()]
            self.assertEqual(len(rows), 12)
            self.assertEqual([r["created_at"] for r in rows], sorted(r["created_at"] for r in rows))
            subprocess.run([sys.executable, "-I", str(HERE / "label_dictations.py"), "split", "--input",
                            str(d / "all.jsonl"), "--dir", str(d / "work"), "--gold", "3", "--valid", "2"],
                           check=True, capture_output=True)
            gold = [json.loads(line) for line in (d / "work" / "raw-gold.jsonl").read_text().splitlines()]
            train = [json.loads(line) for line in (d / "work" / "raw-train.jsonl").read_text().splitlines()]
            self.assertEqual(len(gold), 3)
            self.assertGreater(min(r["created_at"] for r in gold), max(r["created_at"] for r in train))
            with open(d / "work" / "clean.jsonl", "w") as f:
                for r in train:
                    f.write(json.dumps({"id": r["id"], "clean": r["raw"].replace(" um", "").capitalize() + "."})
                            + "\n")
            subprocess.run([sys.executable, "-I", str(HERE / "label_dictations.py"), "build", "--dir",
                            str(d / "work")], check=True, capture_output=True)
            built = contract.load_labelled(d / "work" / "train.jsonl")
            self.assertEqual(len(built), len(train))
            self.assertTrue(all(row["action"][3] == "filler" for row in built))
            subprocess.run([sys.executable, "-I", str(HERE / "label_dictations.py"), "mix", "--dir",
                            str(d / "work"), "--synthetic", str(FIXTURES / "sample.jsonl"), "--share", "0.5"],
                           check=True, capture_output=True)
            self.assertEqual(len(contract.load_labelled(d / "work" / "synthetic-mix.jsonl")), len(train))


def write_sample(path):
    sys.path.insert(0, str(HERE))
    import generate_data
    rows = generate_data.generate(11, "sample", 40)
    with open(path, "w", encoding="utf-8") as f:
        for row in rows:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    if "--write-fixtures" in sys.argv:
        (FIXTURES / "decode.json").write_text(json.dumps({"cases": decode_cases()}, indent=1, ensure_ascii=False)
                                              + "\n")
        write_sample(FIXTURES / "sample.jsonl")
        print("wrote fixtures/decode.json and fixtures/sample.jsonl")
    else:
        unittest.main()
