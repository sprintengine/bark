"""The cleanup tagger's contract: its labels, how a transcript becomes model
input, how the model's output becomes text, and the runtime file that tells an
app all of this.

The Rust and Swift ports will follow this file. `fixtures/decode.json` holds
cases that every implementation must reproduce, and `fixtures/runtime.json` is
the runtime file that the export writes for the published model.

A transcript is split on whitespace into words. Each word has three parts:
leading characters that are not letters or digits (an opening quote or
bracket), the core, and trailing characters that are not letters or digits.
The trailing part is itself split into its closers (quotes, brackets, a
percent sign) and its mark (any of . , ? ! : ; and the ellipsis). The model
predicts three labels for every word:

* an action: keep it, or drop it as a filler, as part of a restart, as a
  phrase that a later self-correction replaces, or as the cue that announces
  the correction;
* the mark that should follow the word, which replaces the word's own mark;
* a change to the case of the word's first letter, or all capitals.

The decoder only removes words; it never writes a word that was not heard.
"""
import json
import math
import re

ACTIONS = ["keep", "filler", "restart", "corrected", "cue"]
PUNCTUATION = ["none", "comma", "period", "question", "exclamation", "colon", "newline"]
CASES = ["keep", "upper", "lower", "allcaps"]

MARK_OF = {"none": "", "comma": ",", "period": ".", "question": "?", "exclamation": "!", "colon": ":",
           "newline": "\n"}
LABEL_OF_MARK = {v: k for k, v in MARK_OF.items() if k != "newline"}
# Marks that the decoder replaces. Anything else at the end of a word (a
# closing quote, a bracket, a percent sign) stays.
REPLACED_MARKS = set(".,?!:;…")
SENTENCE_ENDS = set(".?!")

# Defaults for the runtime file. export.py writes the tuned values.
DEFAULT_RUNTIME = {
    "format": "bark-cleanup-tagger",
    "version": 1,
    "labels": {"action": ACTIONS, "punctuation": PUNCTUATION, "case": CASES},
    "tokenizer": {
        "file": "tokenizer.json",
        "word_prefix": " ",
        "cls_token_id": 50281,
        "sep_token_id": 50282,
        "pad_token_id": 50283,
        "label_token": "first",
    },
    "windowing": {"max_tokens": 256, "overlap_tokens": 64, "max_word_tokens": 16},
    "thresholds": {"delete": 0.5, "punctuation": 0.5, "case": 0.5},
    "model": {"file": "", "sha256": "", "bytes": 0,
              "inputs": ["input_ids", "attention_mask"],
              "outputs": ["action_probs", "punctuation_probs", "case_probs"]},
}


# ---------------------------------------------------------------------------
# Words


def split_word(word):
    """(prefix, core, closers, mark) of one whitespace-separated word.

    A word with no letters or digits at all (a dash, an ampersand) is all
    prefix, and the decoder writes it back unchanged."""
    m = re.match(r"^([^\w]*)(.*?)([^\w]*)$", word, re.S)
    prefix, core, suffix = m.groups()
    if not core:
        return word, "", "", ""
    closers = "".join(c for c in suffix if c not in REPLACED_MARKS)
    marks = [c for c in suffix if c in REPLACED_MARKS]
    return prefix, core, closers, (marks[-1] if marks else "")


def words_of(text):
    return text.split()


def mark_label(mark):
    """The punctuation label for a word's own mark (";" reads as a comma and
    "…" as a period, the nearest labels the model has)."""
    if mark == ";":
        return "comma"
    if mark == "…":
        return "period"
    return LABEL_OF_MARK.get(mark, "none")


def case_label(heard, wanted):
    """The case label that turns the core `heard` into `wanted`, or None when
    no label can (the two differ in more than case, or in the wrong places)."""
    if heard == wanted:
        return "keep"
    if not heard or heard.lower() != wanted.lower():
        return None
    if apply_case(heard, "upper") == wanted:
        return "upper"
    if apply_case(heard, "lower") == wanted:
        return "lower"
    if apply_case(heard, "allcaps") == wanted:
        return "allcaps"
    return None


def apply_case(core, label):
    if label == "upper":
        return core[:1].upper() + core[1:]
    if label == "lower":
        return core[:1].lower() + core[1:]
    if label == "allcaps":
        return core.upper()
    return core


# ---------------------------------------------------------------------------
# Model input


def encode_words(tokenizer, words, prefix=" ", max_word_tokens=16):
    """Token ids for each word, encoded on its own with `prefix` in front, so
    word boundaries never depend on the tokenizer's merges. A word longer than
    `max_word_tokens` is cut (its first token carries the labels)."""
    out = []
    for w in words:
        ids = tokenizer.encode(prefix + w, add_special_tokens=False)
        out.append(ids[:max_word_tokens] or [tokenizer.unk_token_id])
    return out


def windows(word_ids, max_tokens=256, overlap_tokens=64):
    """Split a dictation into windows of whole words.

    Returns a list of (first word, end word, owned first word, owned end word):
    every word is owned by exactly one window, the one in which it sits
    furthest from an edge, and its labels are read from that window. A window
    holds at most `max_tokens` tokens including [CLS] and [SEP]; consecutive
    windows share about `overlap_tokens` tokens of context."""
    budget = max_tokens - 2
    n = len(word_ids)
    if n == 0:
        return []
    spans = []
    start = 0
    while True:
        used, end = 0, start
        while end < n and used + len(word_ids[end]) <= budget:
            used += len(word_ids[end])
            end += 1
        end = max(end, start + 1)
        spans.append((start, end))
        if end >= n:
            break
        # Step back so that about `overlap_tokens` tokens are seen twice.
        back, nxt = 0, end
        while nxt > start + 1 and back + len(word_ids[nxt - 1]) <= overlap_tokens:
            nxt -= 1
            back += len(word_ids[nxt])
        start = nxt
    out = []
    for k, (s, e) in enumerate(spans):
        own_s = s if k == 0 else (s + spans[k - 1][1]) // 2
        own_e = e if k == len(spans) - 1 else (spans[k + 1][0] + e) // 2
        out.append((s, e, own_s, own_e))
    return out


def window_input(word_ids, s, e, cls_id, sep_id):
    """input_ids for words s..e, and the index of each word's first token."""
    ids, first = [cls_id], []
    for w in word_ids[s:e]:
        first.append(len(ids))
        ids.extend(w)
    ids.append(sep_id)
    return ids, first


# ---------------------------------------------------------------------------
# Decoding


def _argmax(row):
    return max(range(len(row)), key=lambda i: row[i])


def decode(words, action_probs, punct_probs, case_probs, thresholds=None):
    """Apply per-word label probabilities to `words` and return (text, removed).

    Deletions are made a run at a time. A run is a stretch of consecutive
    words whose most likely action is not "keep". The run goes only when every
    word in it has a probability of not being kept of at least the delete
    threshold, and when it makes sense on its own: a corrected phrase must be
    followed by its cue inside the run, and a cue with no corrected phrase
    before it is not a correction, so neither is removed alone. When a run is
    kept, its words and the word before it keep the marks and case they were
    heard with, because the predicted marks around it assumed it would go.

    The word after a kept run keeps its heard case too, for the same reason.

    A predicted mark or case change replaces what was heard only when its
    probability reaches its threshold."""
    t = dict(DEFAULT_RUNTIME["thresholds"], **(thresholds or {}))
    n = len(words)
    parts = [split_word(w) for w in words]
    actions = [ACTIONS[_argmax(p)] for p in action_probs]
    drop = [False] * n
    frozen = [False] * n
    frozen_case = [False] * n
    i = 0
    while i < n:
        if actions[i] == "keep" or not parts[i][1]:
            i += 1
            continue
        j = i
        while j < n and actions[j] != "keep" and parts[j][1]:
            j += 1
        run = range(i, j)
        sure = all(1.0 - action_probs[k][0] >= t["delete"] for k in run)
        kinds = [actions[k] for k in run]
        ok = sure
        if "corrected" in kinds:
            last_corrected = max(k for k, a in enumerate(kinds) if a == "corrected")
            ok = ok and "cue" in kinds[last_corrected:]
        if "cue" in kinds:
            first_cue = kinds.index("cue")
            ok = ok and "corrected" in kinds[:first_cue]
        # A run that would leave nothing behind is a misreading.
        if ok and i == 0 and j == n:
            ok = False
        for k in run:
            drop[k] = ok
            frozen[k] = not ok
        if not ok and i > 0:
            frozen[i - 1] = True
        if not ok and j < n:
            frozen_case[j] = True
        i = j

    out = []
    removed = []
    for k in range(n):
        prefix, core, closers, mark = parts[k]
        if drop[k]:
            removed.append(words[k])
            continue
        if not core:
            out.append([words[k], ""])
            continue
        if not frozen[k]:
            p = punct_probs[k]
            label = PUNCTUATION[_argmax(p)]
            if max(p) >= t["punctuation"] and label != mark_label(mark):
                if label == "newline":
                    mark = (mark if mark in SENTENCE_ENDS else ".") + "\n"
                else:
                    mark = MARK_OF[label]
        out.append([prefix, core, closers, mark, k])

    text_parts = []
    for item in out:
        if len(item) == 2:
            text_parts.append(item[0])
            continue
        prefix, core, closers, mark, k = item
        if not frozen[k] and not frozen_case[k]:
            p = case_probs[k]
            if max(p) >= t["case"]:
                core = apply_case(core, CASES[_argmax(p)])
        text_parts.append(prefix + core + closers + mark)
    text = ""
    for piece in text_parts:
        if text and not text.endswith("\n"):
            text += " "
        text += piece
    # A dictation never ends on a line break.
    return text.rstrip("\n"), removed


def render_labels(words, actions, puncts, cases):
    """The text that a set of hard labels describes: decode() with certainty."""
    one = lambda labels, i: [1.0 if k == i else 0.0 for k in range(len(labels))]
    return decode(words,
                  [one(ACTIONS, ACTIONS.index(a)) for a in actions],
                  [one(PUNCTUATION, PUNCTUATION.index(p)) for p in puncts],
                  [one(CASES, CASES.index(c)) for c in cases],
                  {"delete": 0.5, "punctuation": 0.5, "case": 0.5})[0]


def load_labelled(path):
    """Labelled rows from a JSONL file, each checked: `words` and one
    `action`, `punctuation` and `case` label per word, from the contract's
    label lists. Generated data and real dictations labelled the same way
    both load through here (train.py --extra-train, eval.py --extra-test)."""
    rows = []
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            row = json.loads(line)
            words = row.get("words")
            ok = isinstance(words, list) and words and all(isinstance(w, str) and w and not any(c.isspace() for c in w)
                                                          for w in words)
            for key, labels in (("action", ACTIONS), ("punctuation", PUNCTUATION),
                                ("case", CASES)):
                value = row.get(key)
                ok = ok and isinstance(value, list) and len(value) == len(words) and all(v in labels for v in value)
            if not ok:
                raise ValueError(f"{path}:{n}: a row needs words and one action, punctuation and case label per word")
            rows.append(row)
    return rows


# ---------------------------------------------------------------------------
# The runtime file


class RuntimeFileError(ValueError):
    pass


def _check(cond, message):
    if not cond:
        raise RuntimeFileError(message)


def validate_runtime(doc):
    """Strictly check a runtime file: every key known, every value of the
    right type and range, and the label lists exactly the ones this decoder
    knows. Raises ValueError on the first problem."""
    _check(isinstance(doc, dict), "the runtime file must be a JSON object")
    want = set(DEFAULT_RUNTIME)
    _check(set(doc) == want, f"top-level keys must be exactly {sorted(want)}, got {sorted(doc)}")
    _check(doc["format"] == "bark-cleanup-tagger", "format must be bark-cleanup-tagger")
    _check(doc["version"] == 1 and type(doc["version"]) is int, "version must be the integer 1")
    _check(doc["labels"] == DEFAULT_RUNTIME["labels"], "labels must match the decoder's label lists exactly")

    tok = doc["tokenizer"]
    _check(isinstance(tok, dict) and set(tok) == set(DEFAULT_RUNTIME["tokenizer"]),
           f"tokenizer keys must be exactly {sorted(DEFAULT_RUNTIME['tokenizer'])}")
    _check(isinstance(tok["file"], str) and tok["file"] and "/" not in tok["file"] and ".." not in tok["file"],
           "tokenizer.file must be a plain file name")
    _check(tok["word_prefix"] in (" ", ""), "tokenizer.word_prefix must be a space or empty")
    for key in ("cls_token_id", "sep_token_id", "pad_token_id"):
        _check(type(tok[key]) is int and tok[key] >= 0, f"tokenizer.{key} must be a non-negative integer")
    _check(tok["label_token"] == "first", "tokenizer.label_token must be first")

    win = doc["windowing"]
    _check(isinstance(win, dict) and set(win) == set(DEFAULT_RUNTIME["windowing"]),
           f"windowing keys must be exactly {sorted(DEFAULT_RUNTIME['windowing'])}")
    for key in win:
        _check(type(win[key]) is int, f"windowing.{key} must be an integer")
    _check(32 <= win["max_tokens"] <= 8192, "windowing.max_tokens must be between 32 and 8192")
    _check(0 <= win["overlap_tokens"] <= win["max_tokens"] // 2,
           "windowing.overlap_tokens must be between 0 and half of max_tokens")
    _check(1 <= win["max_word_tokens"] <= win["max_tokens"] - 2,
           "windowing.max_word_tokens must fit in a window")

    th = doc["thresholds"]
    _check(isinstance(th, dict) and set(th) == set(DEFAULT_RUNTIME["thresholds"]),
           f"thresholds keys must be exactly {sorted(DEFAULT_RUNTIME['thresholds'])}")
    for key, value in th.items():
        _check(type(value) in (int, float) and not isinstance(value, bool) and math.isfinite(value)
               and 0.5 <= value <= 1.0, f"thresholds.{key} must be a number from 0.5 to 1")

    model = doc["model"]
    _check(isinstance(model, dict) and set(model) == set(DEFAULT_RUNTIME["model"]),
           f"model keys must be exactly {sorted(DEFAULT_RUNTIME['model'])}")
    _check(isinstance(model["file"], str) and model["file"].endswith(".onnx") and "/" not in model["file"]
           and ".." not in model["file"], "model.file must be a plain .onnx file name")
    _check(isinstance(model["sha256"], str) and re.fullmatch(r"[0-9a-f]{64}", model["sha256"]) is not None,
           "model.sha256 must be 64 lowercase hex digits")
    _check(type(model["bytes"]) is int and model["bytes"] > 0, "model.bytes must be a positive integer")
    _check(model["inputs"] == DEFAULT_RUNTIME["model"]["inputs"], "model.inputs must be input_ids, attention_mask")
    _check(model["outputs"] == DEFAULT_RUNTIME["model"]["outputs"],
           "model.outputs must be action_probs, punctuation_probs, case_probs")
    return doc


def load_runtime(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    try:
        doc = json.loads(text, object_pairs_hook=_no_duplicates)
    except json.JSONDecodeError as e:
        raise RuntimeFileError(f"the runtime file is not valid JSON: {e}") from e
    return validate_runtime(doc)


def _no_duplicates(pairs):
    keys = [k for k, _ in pairs]
    _check(len(keys) == len(set(keys)), f"duplicate keys in the runtime file: {keys}")
    return dict(pairs)
