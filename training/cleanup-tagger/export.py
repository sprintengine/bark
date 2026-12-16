#!/usr/bin/env python3
"""Export a trained tagger for the apps.

    python3 -I export.py --run <run dir> --base <base encoder dir> --out <export dir>
                         [--thresholds thresholds.json] [--coreml]

Writes, into the export directory:

* `cleanup-tagger.int8.onnx`: the shipped file, with int8 weights (dynamic
  quantization), for the ONNX Runtime that the desktop app already bundles;
* `cleanup-tagger.fp32.onnx`: the same graph before quantization, kept only
  to measure what quantization costs;
* `tokenizer.json`: the base encoder's tokenizer;
* `runtime.json`: labels, tokenizer, windowing, thresholds and the model
  file's size and SHA-256 (see contract.py), validated before it is written;
* with --coreml, `CleanupTagger.mlpackage`, an ML Program with int8 weights
  and float32 compute for the macOS app, which runs Core ML and has no ONNX
  Runtime.

Each file is checked against the PyTorch model on held-out text before the
command succeeds.
"""
import argparse
import json
import shutil
import sys
from pathlib import Path

import numpy as np
import torch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import contract  # noqa: E402
import model as M  # noqa: E402
import runtime as R  # noqa: E402
from train import load_trained  # noqa: E402

OPSET = 17
CHECK_TEXTS = [
    "um so I I think we should, you know, ship it on Tuesday, no wait, Wednesday",
    "Can you send the report to Sarah by Friday? I like the new layout.",
    "open src/lib.rs and look at line 42 it's 42, not 24",
    "the steps are clone the repo run the installer and start the dev server",
]


def export_onnx(net, path):
    wrapped = M.Exported(net).eval()
    ids = torch.tensor([[50281] + [100] * 30 + [50282]], dtype=torch.long)
    mask = torch.ones_like(ids)
    torch.onnx.export(
        wrapped, (ids, mask), str(path), opset_version=OPSET, dynamo=False,
        input_names=["input_ids", "attention_mask"],
        output_names=["action_probs", "punctuation_probs", "case_probs"],
        dynamic_axes={"input_ids": {0: "batch", 1: "tokens"}, "attention_mask": {0: "batch", 1: "tokens"},
                      "action_probs": {0: "batch", 1: "tokens"}, "punctuation_probs": {0: "batch", 1: "tokens"},
                      "case_probs": {0: "batch", 1: "tokens"}},
    )


def quantize(src, dst):
    from onnxruntime.quantization import QuantType, quantize_dynamic
    from onnxruntime.quantization.shape_inference import quant_pre_process

    pre = dst.with_suffix(".pre.onnx")
    quant_pre_process(str(src), str(pre), skip_symbolic_shape=True)
    quantize_dynamic(str(pre), str(dst), weight_type=QuantType.QInt8, per_channel=True,
                     op_types_to_quantize=["MatMul", "Gemm", "Gather"])
    pre.unlink()


def torch_probs(net, tokenizer, words, runtime):
    cache = M.WordCache(tokenizer, runtime["tokenizer"]["word_prefix"], runtime["windowing"]["max_word_tokens"])
    ids, _ = contract.window_input(cache(words), 0, len(words), runtime["tokenizer"]["cls_token_id"],
                                   runtime["tokenizer"]["sep_token_id"])
    x, ones = torch.tensor([ids]), torch.ones((1, len(ids)), dtype=torch.long)
    with torch.no_grad():
        out = M.Exported(net)(x, ones)
        # The masks that Exported builds must match the library's own.
        ref = [o.softmax(-1) for o in net(x, ones)]
    worst = max(float((a - b).abs().max()) for a, b in zip(out, ref))
    if worst > 1e-4:
        raise SystemExit(f"the exported attention masks change the output by {worst}")
    return ids, [o[0].numpy() for o in out]


def check_onnx(net, tokenizer, out_dir, model_file, runtime):
    tagger = R.OnnxTagger(out_dir, model_file=model_file)
    worst, agree, total = 0.0, 0, 0
    for text in CHECK_TEXTS:
        words = contract.words_of(text)
        ids, ref = torch_probs(net, tokenizer, words, runtime)
        feed = {"input_ids": np.array([ids], dtype=np.int64), "attention_mask": np.ones((1, len(ids)), np.int64)}
        got = tagger.session.run(None, feed)
        for h in range(3):
            worst = max(worst, float(np.abs(got[h][0] - ref[h]).max()))
            agree += int((got[h][0].argmax(-1) == ref[h].argmax(-1)).sum())
            total += ref[h].shape[0]
    return worst, agree / total


def patch_coremltools():
    """coremltools 9.0 turns a one-element constant into an int with int(),
    which NumPy 2 refuses for an array of shape (1,). Read the element
    instead. The traced attention code has such constants (head counts)."""
    from coremltools.converters.mil import Builder as mb
    from coremltools.converters.mil.frontend.torch import ops

    original = ops._cast
    if getattr(original, "patched", False):
        return

    def cast(context, node, dtype, dtype_name):
        x = ops._get_inputs(context, node, expected=1)[0]
        if x.can_be_folded_to_const() and not isinstance(x.val, dtype) and np.size(x.val) == 1:
            context.add(mb.const(val=dtype(np.asarray(x.val).reshape(-1)[0]), name=node.name), node.name)
            return
        original(context, node, dtype, dtype_name)

    cast.patched = True
    ops._cast = cast


def export_coreml(net, tokenizer, out_dir, runtime):
    import coremltools as ct
    from coremltools.optimize.coreml import OpLinearQuantizerConfig, OptimizationConfig, linear_quantize_weights

    patch_coremltools()
    wrapped = M.Exported(net).eval()
    ids = torch.tensor([[50281] + [100] * 30 + [50282]], dtype=torch.long)
    traced = torch.jit.trace(wrapped, (ids, torch.ones_like(ids)))
    tokens = ct.RangeDim(lower_bound=2, upper_bound=runtime["windowing"]["max_tokens"], default=32)
    mlmodel = ct.convert(
        traced,
        inputs=[ct.TensorType(name="input_ids", shape=(1, tokens), dtype=np.int32),
                ct.TensorType(name="attention_mask", shape=(1, tokens), dtype=np.int32)],
        outputs=[ct.TensorType(name="action_probs"), ct.TensorType(name="punctuation_probs"),
                 ct.TensorType(name="case_probs")],
        minimum_deployment_target=ct.target.macOS15,
        # Float16 changes about one label in ten: the encoder's activations
        # do not fit it. Float32 matches PyTorch exactly, and the weights are
        # still stored as int8 below.
        compute_precision=ct.precision.FLOAT32,
        convert_to="mlprogram",
    )
    mlmodel = linear_quantize_weights(mlmodel, OptimizationConfig(
        global_config=OpLinearQuantizerConfig(mode="linear_symmetric", dtype="int8", granularity="per_channel")))
    path = out_dir / "CleanupTagger.mlpackage"
    if path.exists():
        shutil.rmtree(path)
    mlmodel.save(str(path))
    agree, total = 0, 0
    for text in CHECK_TEXTS:
        words = contract.words_of(text)
        ids, ref = torch_probs(net, tokenizer, words, runtime)
        got = mlmodel.predict({"input_ids": np.array([ids], np.int32),
                               "attention_mask": np.ones((1, len(ids)), np.int32)})
        for h, name in enumerate(["action_probs", "punctuation_probs", "case_probs"]):
            agree += int((np.asarray(got[name])[0].argmax(-1) == ref[h].argmax(-1)).sum())
            total += ref[h].shape[0]
    return path, agree / total


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--run", required=True, type=Path)
    ap.add_argument("--base", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--thresholds", type=Path)
    ap.add_argument("--coreml", action="store_true")
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    cfg = json.loads((args.run / "train_config.json").read_text())

    from transformers import AutoTokenizer
    tokenizer = AutoTokenizer.from_pretrained(args.run)
    shutil.copy(args.run / "tokenizer.json", args.out / "tokenizer.json")
    net = load_trained(args.run, args.base, attn="eager")
    runtime = json.loads(json.dumps(contract.DEFAULT_RUNTIME))
    runtime["windowing"]["max_tokens"] = cfg["max_tokens"]
    thresholds = json.loads(args.thresholds.read_text()) if args.thresholds else runtime["thresholds"]

    fp32 = args.out / "cleanup-tagger.fp32.onnx"
    int8 = args.out / "cleanup-tagger.int8.onnx"
    export_onnx(net, fp32)
    quantize(fp32, int8)
    R.write_runtime(args.out, int8.name, thresholds, cfg["max_tokens"], runtime["windowing"]["overlap_tokens"])
    for path in (fp32, int8):
        worst, agree = check_onnx(net, tokenizer, args.out, path.name, runtime)
        print(f"{path.name}: {path.stat().st_size / 1e6:.1f} MB, largest probability difference from "
              f"PyTorch {worst:.4f}, same top label {agree:.1%}")
        if path == fp32 and worst > 1e-3:
            raise SystemExit("the fp32 ONNX file does not match the PyTorch model")
    R.OnnxTagger(args.out)  # runtime.json validates and names this exact file
    if args.coreml:
        path, agree = export_coreml(net, tokenizer, args.out, runtime)
        size = sum(f.stat().st_size for f in path.rglob("*") if f.is_file())
        print(f"{path.name}: {size / 1e6:.1f} MB, same top label as PyTorch {agree:.1%}")


if __name__ == "__main__":
    main()
