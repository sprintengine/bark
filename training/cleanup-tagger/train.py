#!/usr/bin/env python3
"""Fine-tune the cleanup tagger with PyTorch, with a memory ceiling.

It runs on an NVIDIA GPU (CUDA), on Apple Silicon (MPS) or on the CPU,
whichever is there, in that order. With bf16 on, the forward pass runs in
bfloat16 on CUDA and MPS.

    python3 -I train.py --config configs/base.json --data <data dir> --out <run dir>
                        [--max-memory-gb 6] [--max-steps N] [--init <run dir>] [--extra-train <jsonl>]

--init starts from a trained run's weights instead of the bare base encoder,
which is how a model trained on synthetic data is fine-tuned on real
dictations. --extra-train adds another labelled JSONL to the training rows.

The run directory gets `model.safetensors` (the encoder and the three heads),
the base model's tokenizer and config, `train_config.json` and `log.jsonl`. A
checkpoint is written every `save_every` steps and the run resumes from it
when started again with the same --out.

A watchdog samples the process's resident size and the memory that the GPU's
allocator holds every second, and stops the run (exit code 3) when either
passes the ceiling (FAIRSPOKEN_TRAIN_MAX_GB, default 6; use 7 on an 8 GB
graphics card). The shipped configs peak well under that; see the README
for the measured numbers.
"""
import argparse
import json
import os
import random
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

import torch
from safetensors.torch import load_file, save_file
from transformers import AutoTokenizer

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import contract  # noqa: E402
import model as M  # noqa: E402

GB = 1 << 30


def resident_bytes():
    try:
        out = subprocess.run(["ps", "-o", "rss=", "-p", str(os.getpid())], capture_output=True, text=True,
                             timeout=5).stdout
        return int(out.strip() or 0) * 1024
    except (OSError, ValueError, subprocess.SubprocessError):
        return 0


def pick_device():
    """CUDA when there is an NVIDIA GPU, else Apple's MPS, else the CPU."""
    if torch.cuda.is_available():
        return torch.device("cuda")
    if torch.backends.mps.is_available():
        return torch.device("mps")
    return torch.device("cpu")


def reserved_bytes(device):
    """What the GPU's allocator holds, including memory it keeps for reuse."""
    if device.type == "cuda":
        return torch.cuda.memory_reserved()
    if device.type == "mps":
        return torch.mps.driver_allocated_memory()
    return 0


def live_bytes(device):
    if device.type == "cuda":
        return torch.cuda.memory_allocated()
    if device.type == "mps":
        return torch.mps.current_allocated_memory()
    return 0


def watchdog(limit, peak, device):
    while True:
        gpu = reserved_bytes(device)
        rss = resident_bytes()
        peak["gpu"] = max(peak["gpu"], gpu)
        peak["rss"] = max(peak["rss"], rss)
        if max(gpu, rss) > limit:
            print(f"\ntrain.py: memory {max(gpu, rss) / GB:.1f} GB passed the {limit / GB:.1f} GB ceiling; "
                  "stopping. Lower max_batch_tokens, or raise --max-memory-gb on a bigger machine.",
                  file=sys.stderr, flush=True)
            os._exit(3)
        time.sleep(1)


def encode(rows, cache, runtime):
    out = []
    for row in rows:
        out += M.encode_row(row, cache, runtime)
    return out


@torch.no_grad()
def evaluate(net, samples, device, pad_id, max_batch_tokens):
    """Token-level accuracy per head and word-level deletion precision and
    recall, on argmax labels (no thresholds)."""
    net.eval()
    stats = {"tp": 0, "fp": 0, "fn": 0, "n": 0, "action": 0, "punct": 0, "case": 0}
    for idx in M.batches(samples, max_batch_tokens):
        ids, mask, labels = M.collate(samples, idx, pad_id)
        outs = net(ids.to(device), mask.to(device))
        preds = [o.argmax(-1).cpu() for o in outs]
        sel = labels[0] != M.IGNORE
        gold_del = labels[0][sel] != 0
        pred_del = preds[0][sel] != 0
        stats["tp"] += int((gold_del & pred_del).sum())
        stats["fp"] += int((~gold_del & pred_del).sum())
        stats["fn"] += int((gold_del & ~pred_del).sum())
        stats["n"] += int(sel.sum())
        for h, name in enumerate(("action", "punct", "case")):
            stats[name] += int((preds[h][sel] == labels[h][sel]).sum())
    net.train()
    n = max(1, stats["n"])
    return {
        "delete_precision": stats["tp"] / max(1, stats["tp"] + stats["fp"]),
        "delete_recall": stats["tp"] / max(1, stats["tp"] + stats["fn"]),
        "action_acc": stats["action"] / n, "punct_acc": stats["punct"] / n, "case_acc": stats["case"] / n,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--config", required=True, type=Path)
    ap.add_argument("--data", required=True, type=Path)
    ap.add_argument("--base", required=True, type=Path, help="the base encoder's directory")
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--max-memory-gb", type=float, default=float(os.environ.get("FAIRSPOKEN_TRAIN_MAX_GB", 6)))
    ap.add_argument("--max-steps", type=int, default=0, help="stop early (for timing)")
    ap.add_argument("--extra-train", type=Path, action="append", default=[],
                    help="another JSONL of labelled rows to train on (repeatable)")
    ap.add_argument("--init", type=Path, help="start from this run directory's model.safetensors")
    args = ap.parse_args()
    cfg = json.loads(args.config.read_text())

    device = pick_device()
    print(f"training on {device.type}", flush=True)
    peak = {"gpu": 0, "rss": 0}
    threading.Thread(target=watchdog, args=(args.max_memory_gb * GB, peak, device), daemon=True).start()
    M.seed_everything(cfg["seed"])
    runtime = json.loads(json.dumps(contract.DEFAULT_RUNTIME))
    runtime["windowing"]["max_tokens"] = cfg["max_tokens"]

    tok = AutoTokenizer.from_pretrained(args.base)
    for key in ("cls_token_id", "sep_token_id", "pad_token_id"):
        assert getattr(tok, key) == runtime["tokenizer"][key], f"the base tokenizer's {key} changed"
    cache = M.WordCache(tok, runtime["tokenizer"]["word_prefix"], runtime["windowing"]["max_word_tokens"])
    t0 = time.time()
    rows = contract.load_labelled(args.data / "train.jsonl")
    for path in args.extra_train:
        extra = contract.load_labelled(path)
        print(f"adding {len(extra)} rows from {path}", flush=True)
        rows += extra
    train = encode(rows, cache, runtime)
    valid = encode(contract.load_labelled(args.data / "valid.jsonl"), cache, runtime)
    print(f"encoded {len(train)} train and {len(valid)} valid windows in {time.time() - t0:.0f} s", flush=True)

    net = M.Tagger.from_base(args.base)
    if args.init:
        net.load_state_dict(load_file(args.init / "model.safetensors"))
        print(f"starting from {args.init}", flush=True)
    net = net.to(device)
    heads = [p for n, p in net.named_parameters() if not n.startswith("encoder.")]
    body = [p for n, p in net.named_parameters() if n.startswith("encoder.")]
    opt = torch.optim.AdamW([{"params": body, "lr": cfg["lr"]}, {"params": heads, "lr": cfg["head_lr"]}],
                            weight_decay=cfg["weight_decay"])
    rng = random.Random(cfg["seed"])
    plan = [M.batches(train, cfg["max_batch_tokens"], rng, cfg["max_batch"]) for _ in range(cfg["epochs"])]
    total = sum(len(p) for p in plan)
    if args.max_steps:
        total = min(total, args.max_steps)
    if cfg["gradient_checkpointing"]:
        net.encoder.gradient_checkpointing_enable()
    warmup = int(total * cfg["warmup"])
    sched = torch.optim.lr_scheduler.LambdaLR(
        opt, lambda s: min(1.0, (s + 1) / max(1, warmup)) * max(0.0, (total - s) / max(1, total - warmup)))
    weights = cfg["loss_weights"]
    ce = torch.nn.CrossEntropyLoss(ignore_index=M.IGNORE)

    args.out.mkdir(parents=True, exist_ok=True)
    ckpt = args.out / "checkpoint.pt"
    step = 0
    if ckpt.exists():
        state = torch.load(ckpt, map_location="cpu", weights_only=False)
        net.load_state_dict(state["model"])
        opt.load_state_dict(state["opt"])
        sched.load_state_dict(state["sched"])
        step = state["step"]
        print(f"resumed at step {step}", flush=True)

    log = open(args.out / "log.jsonl", "a", encoding="utf-8")
    flat = [g for p in plan for g in p][:total]
    net.train()
    started = time.time()
    running = None
    while step < total:
        idx = flat[step]
        ids, mask, labels = M.collate(train, idx, tok.pad_token_id)
        with torch.autocast(device.type, dtype=torch.bfloat16, enabled=cfg["bf16"]):
            outs = net(ids.to(device), mask.to(device))
        outs = [o.float() for o in outs]
        loss = sum(w * ce(o.reshape(-1, o.shape[-1]), l.to(device).reshape(-1))
                   for w, o, l in zip((weights["action"], weights["punctuation"], weights["case"]), outs, labels))
        opt.zero_grad(set_to_none=True)
        loss.backward()
        torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0)
        opt.step()
        sched.step()
        step += 1
        running = loss.item() if running is None else 0.98 * running + 0.02 * loss.item()
        if device.type == "mps" and step % 10 == 0:
            # Batches vary in shape, so the allocator's cache fragments and
            # grows unless it is returned now and then.
            torch.mps.empty_cache()
        if step % 50 == 0 or step == total or step in (5, 20):
            rate = (time.time() - started) / step if step else 0
            print(f"step {step}/{total} loss {running:.4f} {rate:.2f} s/step "
                  f"rss {peak['rss'] / GB:.1f} GB {device.type} {peak['gpu'] / GB:.1f} GB "
                  f"live {live_bytes(device) / GB:.1f} GB", flush=True)
        if step % cfg["eval_every"] == 0 or step == total:
            metrics = evaluate(net, valid, device, tok.pad_token_id, cfg["max_batch_tokens"])
            metrics.update(step=step, loss=running, seconds=round(time.time() - started))
            print(json.dumps(metrics), flush=True)
            log.write(json.dumps(metrics) + "\n")
            log.flush()
        if step % cfg["save_every"] == 0 and step < total:
            torch.save({"model": net.state_dict(), "opt": opt.state_dict(), "sched": sched.state_dict(),
                        "step": step}, ckpt)

    save_file({k: v.contiguous().cpu() for k, v in net.state_dict().items()}, args.out / "model.safetensors")
    tok.save_pretrained(args.out)
    shutil.copy(args.base / "config.json", args.out / "encoder_config.json")
    (args.out / "train_config.json").write_text(json.dumps(
        {**cfg, "steps": total, "train_windows": len(train), "base": str(args.base),
         "seconds": round(time.time() - started), "peak_rss_gb": round(peak["rss"] / GB, 2),
         "device": device.type, "peak_gpu_gb": round(peak["gpu"] / GB, 2)}, indent=2))
    if ckpt.exists():
        ckpt.unlink()
    print(f"done: {args.out / 'model.safetensors'}", flush=True)


def load_trained(run_dir, base, device="cpu", attn="sdpa"):
    """The trained Tagger from a run directory."""
    net = M.Tagger.from_base(base, attn=attn)
    net.load_state_dict(load_file(Path(run_dir) / "model.safetensors"))
    return net.to(device).eval()


if __name__ == "__main__":
    main()
