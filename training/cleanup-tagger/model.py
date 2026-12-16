"""The tagger network and the code that turns labelled rows into batches.

The network is a pretrained encoder with three linear heads on top, one per
label set. Each word's labels are read from its first token. The exported
model applies softmax inside the graph, so an app reads probabilities and
needs no maths of its own beyond the decoder in contract.py.
"""
import random

import torch
from torch import nn
from transformers import AutoModel

import contract

IGNORE = -100


class Tagger(nn.Module):
    def __init__(self, encoder, dropout=0.1):
        super().__init__()
        self.encoder = encoder
        hidden = encoder.config.hidden_size
        self.dropout = nn.Dropout(dropout)
        self.action = nn.Linear(hidden, len(contract.ACTIONS))
        self.punctuation = nn.Linear(hidden, len(contract.PUNCTUATION))
        self.case = nn.Linear(hidden, len(contract.CASES))

    @classmethod
    def from_base(cls, path, attn="sdpa"):
        return cls(AutoModel.from_pretrained(path, attn_implementation=attn, dtype=torch.float32))

    def forward(self, input_ids, attention_mask, position_ids=None):
        x = self.encoder(input_ids=input_ids, attention_mask=attention_mask,
                         position_ids=position_ids).last_hidden_state
        x = self.dropout(x)
        return self.action(x), self.punctuation(x), self.case(x)


class Exported(nn.Module):
    """What the ONNX and Core ML files contain: probabilities, not logits.

    The attention masks are built here, from the 0 and 1 attention mask, so
    that the exported graph does not depend on how the transformers library
    builds them (which neither exporter can trace). ModernBERT's local layers
    let a token see the tokens at most `local_attention / 2` positions away;
    its global layers see every token that is not padding."""

    def __init__(self, tagger):
        super().__init__()
        self.tagger = tagger
        self.window = tagger.encoder.config.local_attention // 2

    def forward(self, input_ids, attention_mask):
        # Positions as a running count rather than arange(length), which
        # Core ML's converter cannot trace with a flexible length.
        pos = torch.ones_like(input_ids[0]).cumsum(0) - 1
        keys = attention_mask[:, None, None, :].to(torch.float32)
        near = ((pos[:, None] - pos[None, :]).abs() <= self.window).to(torch.float32)[None, None]
        # -1e4 rather than the float minimum, so a float16 Core ML model
        # does not overflow; exp(-1e4) is zero either way.
        full = (1.0 - keys) * -1e4
        local = (1.0 - keys * near) * -1e4
        masks = {"full_attention": full, "sliding_attention": local}
        a, p, c = self.tagger(input_ids, masks, pos[None])
        return a.softmax(-1), p.softmax(-1), c.softmax(-1)


class WordCache:
    """Token ids per word, cached: the corpus repeats the same words a lot."""

    def __init__(self, tokenizer, prefix=" ", max_word_tokens=16):
        self.tok = tokenizer
        self.prefix = prefix
        self.max = max_word_tokens
        self.cache = {}

    def __call__(self, words):
        out = []
        for w in words:
            ids = self.cache.get(w)
            if ids is None:
                ids = contract.encode_words(self.tok, [w], self.prefix, self.max)[0]
                self.cache[w] = ids
            out.append(ids)
        return out


def encode_row(row, words_to_ids, runtime):
    """One labelled row as one or more model windows.

    Each window is (input_ids, action, punctuation, case), the label lists
    holding IGNORE except at the first token of the words that the window
    owns (see contract.windows)."""
    win = runtime["windowing"]
    tok = runtime["tokenizer"]
    word_ids = words_to_ids(row["words"])
    out = []
    for s, e, own_s, own_e in contract.windows(word_ids, win["max_tokens"], win["overlap_tokens"]):
        ids, first = contract.window_input(word_ids, s, e, tok["cls_token_id"], tok["sep_token_id"])
        labels = [[IGNORE] * len(ids) for _ in range(3)]
        for k, pos in enumerate(first):
            w = s + k
            if own_s <= w < own_e:
                labels[0][pos] = contract.ACTIONS.index(row["action"][w])
                labels[1][pos] = contract.PUNCTUATION.index(row["punctuation"][w])
                labels[2][pos] = contract.CASES.index(row["case"][w])
        out.append((ids, *labels))
    return out


def batches(samples, max_batch_tokens, rng=None, max_batch=64):
    """Length-bucketed batches of padded sample indices: similar lengths are
    batched together so little compute goes on padding."""
    order = sorted(range(len(samples)), key=lambda i: len(samples[i][0]))
    groups, cur, longest = [], [], 0
    for i in order:
        n = len(samples[i][0])
        if cur and (max(longest, n) * (len(cur) + 1) > max_batch_tokens or len(cur) >= max_batch):
            groups.append(cur)
            cur, longest = [], 0
        cur.append(i)
        longest = max(longest, n)
    if cur:
        groups.append(cur)
    if rng is not None:
        rng.shuffle(groups)
    return groups


def collate(samples, idx, pad_id):
    n = max(len(samples[i][0]) for i in idx)
    ids = torch.full((len(idx), n), pad_id, dtype=torch.long)
    mask = torch.zeros((len(idx), n), dtype=torch.long)
    labels = [torch.full((len(idx), n), IGNORE, dtype=torch.long) for _ in range(3)]
    for b, i in enumerate(idx):
        s = samples[i]
        L = len(s[0])
        ids[b, :L] = torch.tensor(s[0])
        mask[b, :L] = 1
        for h in range(3):
            labels[h][b, :L] = torch.tensor(s[1 + h])
    return ids, mask, labels


def seed_everything(seed):
    random.seed(seed)
    torch.manual_seed(seed)
