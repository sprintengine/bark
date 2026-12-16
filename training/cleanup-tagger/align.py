"""Turn a (heard, clean) pair of texts into the tagger's three labels.

Used for the challenge set, the conformance corpus and real dictations that a
model has cleaned (label_dictations.py). The clean text may only drop words,
change the mark after a word and change the case of its first letter (or
write it in capitals). A pair that needs anything else, such as a reworded
word, a word that was not heard or an added quote, cannot be labelled and is
dropped.
"""
import difflib
import re

import contract

HARD_FILLERS = {"um", "uh", "er", "erm", "hmm", "mm", "mm-hmm", "uh-huh", "ah", "umm", "uhh", "hm", "mhm", "mmm",
                "uhm", "eh", "oh", "like", "you", "know", "basically", "so", "well", "okay", "ok", "yeah", "right"}
# Cue phrases, longest first, as lists of words.
CUE_PHRASES = sorted(([p.split() for p in (
    "no wait", "wait no", "no sorry", "sorry I meant", "I meant", "I mean", "or rather", "scratch that",
    "forget that", "never mind", "delete that", "let me rephrase", "start again", "make that", "no no", "oops",
    "sorry", "actually", "no", "wait", "rather", "instead")]), key=len, reverse=True)


def norm_word(word):
    return re.sub(r"[^\w]", "", word.lower())


def output_words(text):
    """(word, followed by a line break) for each word of an output text."""
    return [(m.group(1), "\n" in m.group(2)) for m in re.finditer(r"(\S+)(\s*)", text)]


def align(heard, text, prefer=None):
    """For each heard word, the index of the output word it became, or None.

    A longest common subsequence of the normalised words. With `prefer` (one
    flag per heard word: the word should stay), a tie between two copies of a
    repeated word goes to the copy that should stay, so that an output equal
    to the target always scores as exactly right ("the the report" has one
    right answer, whichever "the" a system happened to drop)."""
    out = output_words(text)
    a = [norm_word(w) for w in heard]
    b = [norm_word(w) for w, _ in out]
    if prefer is None:
        sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
        kept = [None] * len(heard)
        for i, j, n in sm.get_matching_blocks():
            for k in range(n):
                kept[i + k] = j + k
        return kept, out
    n, m = len(a), len(b)
    score = [[0.0] * (m + 1) for _ in range(n + 1)]
    for i in range(1, n + 1):
        w = 1.001 if prefer[i - 1] else 1.0
        row, prev = score[i], score[i - 1]
        for j in range(1, m + 1):
            best = prev[j] if prev[j] > row[j - 1] else row[j - 1]
            if a[i - 1] == b[j - 1] and prev[j - 1] + w > best:
                best = prev[j - 1] + w
            row[j] = best
    kept = [None] * n
    i, j = n, m
    while i > 0 and j > 0:
        w = 1.001 if prefer[i - 1] else 1.0
        if a[i - 1] == b[j - 1] and abs(score[i][j] - (score[i - 1][j - 1] + w)) < 1e-9:
            kept[i - 1] = j - 1
            i, j = i - 1, j - 1
        elif score[i - 1][j] >= score[i][j - 1]:
            i -= 1
        else:
            j -= 1
    return kept, out


def run_kinds(words):
    """Action labels for one run of removed words.

    Fillers are recognised by the word. When the run holds a cue phrase with
    other words before it, those words are the corrected phrase and the
    phrase is its cue ("Tuesday, no wait,"). Any other word is a restart. The
    decoder only removes a corrected phrase together with its cue, so the
    labels never leave one without the other."""
    cores = [norm_word(w) for w in words]
    kinds = ["filler" if c in HARD_FILLERS else "restart" for c in cores]
    # The cue is the phrase that ends last in the run, the longest on a tie.
    best = None
    for k in range(1, len(cores)):
        if not any(kinds[j] != "filler" for j in range(k)):
            continue
        for phrase in CUE_PHRASES:
            p = [norm_word(x) for x in phrase]
            if cores[k:k + len(p)] == p and (best is None or (k + len(p), len(p)) > (best[0] + best[1], best[1])):
                best = (k, len(p))
    if best:
        k, n = best
        for j in range(k):
            if kinds[j] != "filler":
                kinds[j] = "corrected"
        for j in range(k, k + n):
            kinds[j] = "cue"
    return kinds


def label_pair(heard, target):
    """The labels that turn `heard` into `target`, or None when there are none."""
    words = heard.split()
    if not words:
        return None
    kept, out = align(words, target)
    if sum(k is not None for k in kept) != len(out):
        return None  # the clean text has a word that was not heard
    actions, puncts, cases = [None] * len(words), [], []
    i = 0
    while i < len(words):
        if kept[i] is None:
            j = i
            while j < len(words) and kept[j] is None:
                j += 1
            actions[i:j] = run_kinds(words[i:j])
            i = j
        else:
            actions[i] = "keep"
            i += 1
    for i, w in enumerate(words):
        if actions[i] != "keep":
            puncts.append("none")
            cases.append("keep")
            continue
        ow, newline = out[kept[i]]
        hp, hcore, hcl, _ = contract.split_word(w)
        op, ocore, ocl, omark = contract.split_word(ow)
        label = contract.case_label(hcore, ocore)
        if label is None or hp != op or hcl != ocl or (omark and omark not in ".,?!:;…"):
            return None  # reworded, or a quote or bracket added or removed
        if newline:
            if omark not in ("", ".", "?", "!"):
                return None
            puncts.append("newline")
        else:
            if omark in (";", "…"):
                return None  # the decoder would write a comma or a full stop
            puncts.append(contract.mark_label(omark))
        cases.append(label)
    return {"words": words, "action": actions, "punctuation": puncts, "case": cases}


def rows_from_pairs(pairs, kind):
    """Rows like the generator's from (heard, target) pairs; returns (rows,
    skipped). The row's target is what its labels decode to, which can differ
    from the given text only in spacing and line-break punctuation."""
    rows, skipped = [], 0
    for heard, target in pairs:
        if "\n" in heard:
            skipped += 1
            continue
        labels = label_pair(heard, target)
        if labels is None:
            skipped += 1
            continue
        labels["target"] = contract.render_labels(labels["words"], labels["action"], labels["punctuation"],
                                                  labels["case"])
        labels.update(source=" ".join(labels["words"]), kinds=[kind])
        rows.append(labels)
    return rows, skipped
