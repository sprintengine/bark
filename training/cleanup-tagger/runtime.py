"""The reference runtime: what the Rust and Swift integrations will do, in
Python, on the exported ONNX file.

    tagger = OnnxTagger("<dir with runtime.json, the .onnx file and tokenizer.json>")
    text, removed = tagger.clean("um so I I think we should ship it")

It loads and strictly validates runtime.json, checks the model file's size
and SHA-256 against it, tokenizes each word on its own, runs the model on
windows of whole words and decodes the labels with contract.decode.
"""
import hashlib
import json
from pathlib import Path

import numpy as np

import contract


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


class OnnxTagger:
    def __init__(self, directory, model_file=None, threads=0, check_hash=True):
        import onnxruntime as ort
        from tokenizers import Tokenizer

        directory = Path(directory)
        self.runtime = contract.load_runtime(directory / "runtime.json")
        model = self.runtime["model"]
        path = directory / (model_file or model["file"])
        if model_file is None and check_hash:
            if path.stat().st_size != model["bytes"] or sha256_of(path) != model["sha256"]:
                raise ValueError(f"{path} does not match the size and SHA-256 in runtime.json")
        opts = ort.SessionOptions()
        if threads:
            opts.intra_op_num_threads = threads
            opts.inter_op_num_threads = 1
        self.session = ort.InferenceSession(str(path), opts, providers=["CPUExecutionProvider"])
        self.tokenizer = Tokenizer.from_file(str(directory / self.runtime["tokenizer"]["file"]))
        self.cache = {}

    def word_ids(self, words):
        tok = self.runtime["tokenizer"]
        limit = self.runtime["windowing"]["max_word_tokens"]
        out = []
        for w in words:
            ids = self.cache.get(w)
            if ids is None:
                ids = self.tokenizer.encode(tok["word_prefix"] + w, add_special_tokens=False).ids[:limit]
                self.cache[w] = ids
            out.append(ids)
        return out

    def probabilities(self, words):
        """Per-word (action, punctuation, case) probability lists."""
        tok = self.runtime["tokenizer"]
        win = self.runtime["windowing"]
        word_ids = self.word_ids(words)
        n = len(words)
        probs = [[None] * n for _ in range(3)]
        for s, e, own_s, own_e in contract.windows(word_ids, win["max_tokens"], win["overlap_tokens"]):
            ids, first = contract.window_input(word_ids, s, e, tok["cls_token_id"], tok["sep_token_id"])
            feed = {"input_ids": np.array([ids], dtype=np.int64),
                    "attention_mask": np.ones((1, len(ids)), dtype=np.int64)}
            outs = self.session.run(None, feed)
            for k, pos in enumerate(first):
                w = s + k
                if own_s <= w < own_e:
                    for h in range(3):
                        probs[h][w] = outs[h][0, pos].tolist()
        return probs

    def clean(self, text, thresholds=None):
        words = contract.words_of(text)
        if not words:
            return text, []
        a, p, c = self.probabilities(words)
        return contract.decode(words, a, p, c, thresholds or self.runtime["thresholds"])


def write_runtime(directory, model_file, thresholds, max_tokens, overlap_tokens):
    directory = Path(directory)
    doc = json.loads(json.dumps(contract.DEFAULT_RUNTIME))
    doc["thresholds"] = thresholds
    doc["windowing"]["max_tokens"] = max_tokens
    doc["windowing"]["overlap_tokens"] = overlap_tokens
    doc["model"]["file"] = model_file
    doc["model"]["bytes"] = (directory / model_file).stat().st_size
    doc["model"]["sha256"] = sha256_of(directory / model_file)
    contract.validate_runtime(doc)
    (directory / "runtime.json").write_text(json.dumps(doc, indent=2) + "\n")
    return doc
