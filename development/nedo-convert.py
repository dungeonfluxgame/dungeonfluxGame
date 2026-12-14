#!/usr/bin/env python3
"""Convert a NeDO PyTorch checkpoint (.pt) into a packed WebGPU weight binary (.bin).

Reads the PyTorch ZIP archive directly with Python's stdlib (no PyTorch installation
needed), algebraically folds LayerNorm affine parameters into downstream linear layers
in float64 (matching vendor/nedo/nedo/nn/fused.py), packs weight matrices into IEEE-754
float16 pairs (WGSL unpack2x16float) for 2x L2 cache density across all WebGPU GPUs,
and verifies numerical parity against an exact float64 reference forward pass.
"""

from __future__ import annotations

import argparse
from collections import OrderedDict
import io
import json
import math
from pathlib import Path
import pickle
import struct
import zipfile

MAGIC = b"NEDO"
FORMAT_VERSION = 2
EXPECTED_WIDTH = 96
EXPECTED_DEPTH = 1
NORM_EPS = 1e-5


class _Storage:
    def __init__(self, key: str, dtype: str, size: int) -> None:
        self.key = key
        self.dtype = dtype
        self.size = size


class _TensorRef:
    def __init__(self, storage: _Storage, offset: int, shape: tuple[int, ...], stride: tuple[int, ...]) -> None:
        self.storage = storage
        self.offset = offset
        self.shape = tuple(shape)
        self.stride = tuple(stride)


class _CheckpointUnpickler(pickle.Unpickler):
    def persistent_load(self, pid: tuple) -> _Storage:
        # PyTorch persistent_id format: ('storage', storage_type, key, location, size)
        return _Storage(str(pid[2]), str(pid[1]), int(pid[4]))

    def find_class(self, module: str, name: str):
        if name == "_rebuild_tensor_v2":
            return lambda storage, offset, shape, stride, _req_grad, _hooks: _TensorRef(
                storage, int(offset), shape, stride
            )
        if module == "torch" and name.endswith("Storage"):
            return name
        if module == "collections" and name == "OrderedDict":
            return OrderedDict
        return lambda *args, **kwargs: (module, name, args, kwargs)


def load_pt_tensors(pt_path: Path) -> tuple[dict[str, tuple[tuple[int, ...], list[float]]], dict]:
    with zipfile.ZipFile(pt_path, "r") as zf:
        pkl_entries = [n for n in zf.namelist() if n.endswith("data.pkl")]
        if not pkl_entries:
            raise ValueError(f"No data.pkl found in {pt_path}")
        pkl_name = pkl_entries[0]
        prefix = pkl_name.rsplit("data.pkl", 1)[0]
        payload = _CheckpointUnpickler(io.BytesIO(zf.read(pkl_name))).load()
        config = payload.get("config", {})
        network = payload["network"]
        tensors: dict[str, tuple[tuple[int, ...], list[float]]] = {}
        for key, ref in network.items():
            if not isinstance(ref, _TensorRef):
                raise TypeError(f"Unexpected entry {key}: {type(ref)}")
            if ref.storage.dtype != "FloatStorage":
                raise ValueError(f"Unsupported storage dtype {ref.storage.dtype} for {key}")
            raw = zf.read(f"{prefix}data/{ref.storage.key}")
            count = 1
            for dim in ref.shape:
                count *= dim
            start_byte = ref.offset * 4
            vals = list(struct.unpack_from(f"<{count}f", raw, start_byte))
            tensors[key] = (ref.shape, vals)
        return tensors, config


def f32_to_f16_u16(value: float) -> int:
    """Round float to IEEE-754 binary16 bit pattern (uses struct 'e' round-to-nearest-even)."""
    packed = struct.pack("<e", value)
    return struct.unpack("<H", packed)[0]


def pack_f16_pairs(values: list[float]) -> list[int]:
    if len(values) % 2 != 0:
        raise ValueError(f"Expected even count for f16 packing, got {len(values)}")
    out: list[int] = []
    for i in range(0, len(values), 2):
        lo = f32_to_f16_u16(values[i])
        hi = f32_to_f16_u16(values[i + 1])
        out.append(lo | (hi << 16))
    return out


def pack_f32_words(values: list[float]) -> list[int]:
    return [struct.unpack("<I", struct.pack("<f", v))[0] for v in values]


def fold_norm_linear(
    w_shape: tuple[int, int],
    w_vals: list[float],
    b_vals: list[float],
    gamma: list[float],
    beta: list[float],
) -> tuple[list[float], list[float]]:
    """Fold y = W * (gamma * x_hat + beta) + b into W_folded * x_hat + b_folded in float64."""
    rows, cols = w_shape
    w_folded = [0.0] * (rows * cols)
    b_folded = [0.0] * rows
    for r in range(rows):
        b_acc = float(b_vals[r])
        row_off = r * cols
        for c in range(cols):
            w_rc = float(w_vals[row_off + c])
            w_folded[row_off + c] = w_rc * float(gamma[c])
            b_acc += w_rc * float(beta[c])
        b_folded[r] = b_acc
    return w_folded, b_folded


def transpose_2d(rows: int, cols: int, vals: list[float]) -> list[float]:
    out = [0.0] * (rows * cols)
    for r in range(rows):
        for c in range(cols):
            out[c * rows + r] = vals[r * cols + c]
    return out


def pack_coalesced_f16(out_dim: int, in_dim: int, w_row_major: list[float]) -> list[int]:
    """Pack (OUT, IN) matrix as coalesced (ceil(IN/2), OUT) u32 fp16 pairs for workgroup_size(96).

    word[k2 * OUT + c] = pack2x16float(W[c, 2*k2], W[c, 2*k2 + 1]) so all 96 lanes reading
    consecutive output channels `c` hit contiguous global memory cache lines.
    """
    in_pairs = (in_dim + 1) // 2
    out: list[int] = []
    for k2 in range(in_pairs):
        k0 = k2 * 2
        k1 = k0 + 1
        for c in range(out_dim):
            v0 = w_row_major[c * in_dim + k0]
            v1 = w_row_major[c * in_dim + k1] if k1 < in_dim else 0.0
            lo = f32_to_f16_u16(v0)
            hi = f32_to_f16_u16(v1)
            out.append(lo | (hi << 16))
    return out


def pack_coalesced_f32(out_dim: int, in_dim: int, w_row_major: list[float]) -> list[int]:
    """Pack (OUT, IN) matrix transposed as (IN, OUT) f32 for coalesced workgroup_size(96) reads."""
    t = transpose_2d(out_dim, in_dim, w_row_major)
    return pack_f32_words(t)


def silu(x: float) -> float:
    return x / (1.0 + math.exp(-x))


def gelu(x: float) -> float:
    return 0.5 * x * (1.0 + math.erf(x * 0.7071067811865476))


def layer_norm(x: list[float], gamma: list[float] | None, beta: list[float] | None) -> list[float]:
    n = len(x)
    mean = sum(x) / n
    var = sum((v - mean) ** 2 for v in x) / n
    inv_std = 1.0 / math.sqrt(var + NORM_EPS)
    out = [(v - mean) * inv_std for v in x]
    if gamma is not None and beta is not None:
        out = [out[i] * gamma[i] + beta[i] for i in range(n)]
    return out


def matvec(rows: int, cols: int, w: list[float], b: list[float], x: list[float]) -> list[float]:
    out = [0.0] * rows
    for r in range(rows):
        acc = b[r]
        off = r * cols
        for c in range(cols):
            acc += w[off + c] * x[c]
        out[r] = acc
    return out


def f16_roundtrip(vals: list[float]) -> list[float]:
    return [struct.unpack("<e", struct.pack("<e", v))[0] for v in vals]


def verify_parity(
    tensors: dict[str, tuple[tuple[int, ...], list[float]]],
    p_f: list[float],
    bp_f: list[float],
    w3_f: list[float],
    b3_f: list[float],
    d1_f: list[float],
    bd1_f: list[float],
    s1_f: list[float],
    bs1_f: list[float],
) -> tuple[float, float]:
    """Compare exact fp64 LearnedOptimizer against all-3-LayerNorms-folded fp16 WebGPU math
    on a 3-vertex connected graph across 16 diverse feature trials."""
    def g(name: str) -> list[float]:
        return tensors[name][1]

    w1_q = f16_roundtrip(g("input_encoder.0.weight"))
    w2_q = f16_roundtrip(g("input_encoder.2.weight"))
    p_q = f16_roundtrip(p_f)
    w3_q = f16_roundtrip(w3_f)
    w4_q = f16_roundtrip(g("blocks.0.mlp.2.weight"))
    d1_q = f16_roundtrip(d1_f)
    s1_q = f16_roundtrip(s1_f)

    max_dir_err = 0.0
    max_sc_err = 0.0
    for trial in range(16):
        feats = [[math.sin((trial * 13 + v * 7 + i) * 1.37 + 0.5) * 2.5 for i in range(9)] for v in range(3)]
        # Exact fp64 reference on 3-vertex neighborhood
        h0_ref, v_ref = [], []
        for feat in feats:
            x = [silu(val) for val in matvec(96, 9, g("input_encoder.0.weight"), g("input_encoder.0.bias"), feat)]
            h0 = matvec(96, 96, g("input_encoder.2.weight"), g("input_encoder.2.bias"), x)
            h0_ref.append(h0)
            v_ref.append(layer_norm(h0, g("blocks.0.norm1.weight"), g("blocks.0.norm1.bias")))
        nbr_ref = [sum(v_ref[j][c] for j in range(3)) / 3.0 for c in range(96)]
        proj_ref = matvec(96, 96, g("blocks.0.projection.weight"), g("blocks.0.projection.bias"), nbr_ref)
        r_ref = [h0_ref[0][i] + proj_ref[i] for i in range(96)]
        n2_ref = layer_norm(r_ref, g("blocks.0.norm2.weight"), g("blocks.0.norm2.bias"))
        m1_ref = [gelu(val) for val in matvec(384, 96, g("blocks.0.mlp.0.weight"), g("blocks.0.mlp.0.bias"), n2_ref)]
        m2_ref = matvec(96, 384, g("blocks.0.mlp.2.weight"), g("blocks.0.mlp.2.bias"), m1_ref)
        out_ref = layer_norm([r_ref[i] + m2_ref[i] for i in range(96)], g("output_norm.weight"), g("output_norm.bias"))
        dh1_ref = [silu(val) for val in matvec(96, 96, g("direction_head.0.weight"), g("direction_head.0.bias"), out_ref)]
        dir_ref = [math.tanh(val) for val in matvec(3, 96, g("direction_head.2.weight"), g("direction_head.2.bias"), dh1_ref)]
        sh1_ref = [silu(val) for val in matvec(96, 96, g("scale_head.0.weight"), g("scale_head.0.bias"), out_ref)]
        sc_ref = [2.0 * math.tanh(val * 0.5) - 1.0 for val in matvec(3, 96, g("scale_head.2.weight"), g("scale_head.2.bias"), sh1_ref)]

        # Packed fp16 + all 3 LayerNorms folded WebGPU v2 simulation
        h0_q, v_q = [], []
        for feat in feats:
            xq = [silu(val) for val in matvec(96, 9, w1_q, g("input_encoder.0.bias"), feat)]
            h0q = f16_roundtrip(matvec(96, 96, w2_q, g("input_encoder.2.bias"), xq))
            h0_q.append(h0q)
            v_q.append(f16_roundtrip(layer_norm(h0q, None, None)))
        nbr_q = [sum(v_q[j][c] for j in range(3)) / 3.0 for c in range(96)]
        pq = matvec(96, 96, p_q, bp_f, nbr_q)
        rq = [h0_q[0][i] + pq[i] for i in range(96)]
        n2q = layer_norm(rq, None, None)
        m1q = [gelu(val) for val in matvec(384, 96, w3_q, b3_f, n2q)]
        m2q = matvec(96, 384, w4_q, g("blocks.0.mlp.2.bias"), m1q)
        outq = layer_norm([rq[i] + m2q[i] for i in range(96)], None, None)
        dh1q = [silu(val) for val in matvec(96, 96, d1_q, bd1_f, outq)]
        dir_q = [math.tanh(val) for val in matvec(3, 96, g("direction_head.2.weight"), g("direction_head.2.bias"), dh1q)]
        sh1q = [silu(val) for val in matvec(96, 96, s1_q, bs1_f, outq)]
        sc_q = [2.0 * math.tanh(val * 0.5) - 1.0 for val in matvec(3, 96, g("scale_head.2.weight"), g("scale_head.2.bias"), sh1q)]

        max_dir_err = max(max_dir_err, max(abs(a - b) for a, b in zip(dir_ref, dir_q)))
        max_sc_err = max(max_sc_err, max(abs(a - b) for a, b in zip(sc_ref, sc_q)))
    return max_dir_err, max_sc_err


def convert(pt_path: Path, out_path: Path) -> dict:
    tensors, config = load_pt_tensors(pt_path)
    net_cfg = config.get("network", {})
    width = int(net_cfg.get("width", EXPECTED_WIDTH))
    depth = int(net_cfg.get("depth", EXPECTED_DEPTH))
    initial_scale = float(net_cfg.get("initial_scale", 1e-4))
    if width != EXPECTED_WIDTH or depth != EXPECTED_DEPTH:
        raise ValueError(f"Expected width={EXPECTED_WIDTH}, depth={EXPECTED_DEPTH}, got {width}, {depth}")

    def req(name: str, expected_shape: tuple[int, ...]) -> list[float]:
        shape, vals = tensors[name]
        if shape != expected_shape:
            raise ValueError(f"{name}: expected {expected_shape}, got {shape}")
        return vals

    w1_raw = req("input_encoder.0.weight", (96, 9))
    b1 = req("input_encoder.0.bias", (96,))
    w2 = req("input_encoder.2.weight", (96, 96))
    b2 = req("input_encoder.2.bias", (96,))
    norm1_g = req("blocks.0.norm1.weight", (96,))
    norm1_b = req("blocks.0.norm1.bias", (96,))
    p = req("blocks.0.projection.weight", (96, 96))
    bp = req("blocks.0.projection.bias", (96,))
    norm2_g = req("blocks.0.norm2.weight", (96,))
    norm2_b = req("blocks.0.norm2.bias", (96,))
    w3_raw = req("blocks.0.mlp.0.weight", (384, 96))
    b3_raw = req("blocks.0.mlp.0.bias", (384,))
    w4_raw = req("blocks.0.mlp.2.weight", (96, 384))
    b4 = req("blocks.0.mlp.2.bias", (96,))
    out_g = req("output_norm.weight", (96,))
    out_b = req("output_norm.bias", (96,))
    d1_raw = req("direction_head.0.weight", (96, 96))
    bd1_raw = req("direction_head.0.bias", (96,))
    d2 = req("direction_head.2.weight", (3, 96))
    bd2_raw = req("direction_head.2.bias", (3,))
    s1_raw = req("scale_head.0.weight", (96, 96))
    bs1_raw = req("scale_head.0.bias", (96,))
    s2 = req("scale_head.2.weight", (3, 96))
    bs2_raw = req("scale_head.2.bias", (3,))

    # Fold ALL THREE LayerNorm affine parameters into downstream linear layers in float64.
    # norm1 folds cleanly into projection because neighbor_mean is linear!
    p_f, bp_f = fold_norm_linear((96, 96), p, bp, norm1_g, norm1_b)
    w3_f, b3_f = fold_norm_linear((384, 96), w3_raw, b3_raw, norm2_g, norm2_b)
    d1_f, bd1_f = fold_norm_linear((96, 96), d1_raw, bd1_raw, out_g, out_b)
    s1_f, bs1_f = fold_norm_linear((96, 96), s1_raw, bs1_raw, out_g, out_b)

    dir_err, sc_err = verify_parity(tensors, p_f, bp_f, w3_f, b3_f, d1_f, bd1_f, s1_f, bs1_f)
    if dir_err > 5e-3 or sc_err > 6e-3:
        raise RuntimeError(f"Quantization parity exceeded threshold: dir_err={dir_err}, sc_err={sc_err}")

    bd2_pad = list(bd2_raw) + [0.0]
    bs2_pad = list(bs2_raw) + [0.0]

    words: list[int] = []
    offsets: dict[str, int] = {}

    def push(name: str, chunk: list[int]) -> None:
        offsets[name] = len(words)
        words.extend(chunk)

    # All 7 linear matrices packed in coalesced (ceil(IN/2), OUT) fp16-pair layout for workgroup_size(96).
    push("W1", pack_coalesced_f16(96, 9, w1_raw))      # 5 * 96 = 480 u32
    push("B1", pack_f32_words(b1))                     # 96 u32
    push("W2", pack_coalesced_f16(96, 96, w2))         # 48 * 96 = 4608 u32
    push("B2", pack_f32_words(b2))                     # 96 u32
    push("P", pack_coalesced_f16(96, 96, p_f))         # 48 * 96 = 4608 u32 (norm1 folded!)
    push("BP", pack_f32_words(bp_f))                   # 96 u32
    push("W3", pack_coalesced_f16(384, 96, w3_f))      # 48 * 384 = 18432 u32 (norm2 folded!)
    push("B3", pack_f32_words(b3_f))                   # 384 u32
    push("W4", pack_coalesced_f16(96, 384, w4_raw))    # 192 * 96 = 18432 u32
    push("B4", pack_f32_words(b4))                     # 96 u32
    push("D1", pack_coalesced_f16(96, 96, d1_f))       # 48 * 96 = 4608 u32 (output_norm folded!)
    push("BD1", pack_f32_words(bd1_f))                 # 96 u32
    # D2 (3, 96) kept as f32 (3 * 96 = 288 u32) for parallel 96-lane dot reduction.
    push("D2", pack_f32_words(d2))                     # 288 u32
    push("BD2", pack_f32_words(bd2_pad))               # 4 u32
    # S1 (96, 96) packed as coalesced fp16 (cuts fused scale_head loads in half!).
    push("S1", pack_coalesced_f16(96, 96, s1_f))       # 48 * 96 = 4608 u32 (output_norm folded!)
    push("BS1", pack_f32_words(bs1_f))                 # 96 u32
    push("S2", pack_f32_words(s2))                     # 3 * 96 = 288 u32
    push("BS2", pack_f32_words(bs2_pad))               # 4 u32

    header = struct.pack(
        "<4sIIIffII",
        MAGIC,
        FORMAT_VERSION,
        width,
        depth,
        initial_scale,
        NORM_EPS,
        len(words),
        0,
    )
    assert len(header) == 32
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("wb") as handle:
        handle.write(header)
        handle.write(struct.pack(f"<{len(words)}I", *words))

    return {
        "source": str(pt_path.as_posix()),
        "output": str(out_path.as_posix()),
        "width": width,
        "depth": depth,
        "initial_scale": initial_scale,
        "norm_eps": NORM_EPS,
        "body_u32_count": len(words),
        "total_bytes": len(header) + len(words) * 4,
        "parity_max_direction_error": round(dir_err, 6),
        "parity_max_scale_error": round(sc_err, 6),
        "offsets_u32": offsets,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--checkpoint",
        type=Path,
        default=Path("vendor/nedo/checkpoints/2026-12-08.pt"),
        help="Input PyTorch NeDO checkpoint (.pt)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("assets/battle/cloth/nedo-2026-12-08.bin"),
        help="Output packed WebGPU binary (.bin)",
    )
    parser.add_argument(
        "--manifest",
        type=Path,
        default=Path("assets/battle/cloth/manifest.json"),
        help="Output cloth assets manifest (.json)",
    )
    args = parser.parse_args()
    report = convert(args.checkpoint, args.output)
    manifest = {
        "version": 1,
        "default_weights": args.output.name,
        "weights": {
            "nedo_2026_12_08": {
                "file": args.output.name,
                "source": "vendor/nedo/checkpoints/2026-12-08.pt (Apache-2.0, Jingyu Zhou et al., 2026)",
                "width": report["width"],
                "depth": report["depth"],
                "initial_scale": report["initial_scale"],
                "body_u32_count": report["body_u32_count"],
                "total_bytes": report["total_bytes"],
                "parity_max_direction_error": report["parity_max_direction_error"],
                "parity_max_scale_error": report["parity_max_scale_error"],
            }
        },
    }
    args.manifest.parent.mkdir(parents=True, exist_ok=True)
    args.manifest.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
