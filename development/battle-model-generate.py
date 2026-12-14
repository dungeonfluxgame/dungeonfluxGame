#!/usr/bin/env python3
"""Make a battle figure on fal.ai, one paid call at a time.

`mesh` sends one character reference image to Tripo `tripo3d/h3.5/image-to-3d` and saves the
textured model. `rig` sends a model facing +Z to Meshy `fal-ai/meshy/rigging` with the `mixamo`
skeleton and saves the rigged model, Meshy's walking and running clips and, when asked, one clip
from Meshy's animation library; clip files keep only the skeleton and its motion. Files go into `assets/battle/models/<id>/`; every call is appended
to `assets/battle/models/models.json` (endpoint, inputs, price, request id, files), failures
included, and a failed call is never retried. The credential is read from the environment or
`.env` into this process only and is never printed or written.

Usage:
  py -3 development/battle-model-generate.py mesh --id ID --image PATH --source TEXT --max-usd N
  py -3 development/battle-model-generate.py rig --id ID --glb PATH [--animation ACTION_ID]
      [--height-m 1.7] [--clip-only] --max-usd N
"""
import argparse
import base64
import datetime
import json
import os
import struct
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MODELS = ROOT / "assets" / "battle" / "models"
LEDGER = MODELS / "models.json"
QUEUE = "https://queue.fal.run/"
MESH_ENDPOINT = "tripo3d/h3.5/image-to-3d"
# Standard texture ($0.40) plus detailed geometry ($0.15), from the endpoint's page (2026-12-08).
MESH_INPUT = {
    "texture": True,
    "pbr": True,
    "texture_quality": "standard",
    "geometry_quality": "detailed",
    "face_limit": 60000,
}
MESH_PRICE_USD = 0.55
RIG_ENDPOINT = "fal-ai/meshy/rigging"
# One skeleton for every biped, so all rigs share bone names (planning/battle-models.md).
RIG_SKELETON = "mixamo"
# Rigging $0.20, one library animation $0.12 more, from the endpoint's page (2026-12-08).
RIG_PRICE_USD = 0.20
ANIMATION_PRICE_USD = 0.12
CREDENTIAL_VARIABLES = ("DF_FAL_KEY", "FAL_KEY")
POLL_S = 5
DEADLINE_S = 900


def credential():
    for name in CREDENTIAL_VARIABLES:
        if os.environ.get(name):
            return os.environ[name]
    env = ROOT / ".env"
    if env.is_file():
        for line in env.read_text(encoding="utf-8").splitlines():
            key, _, value = line.partition("=")
            if key.strip() in CREDENTIAL_VARIABLES and value.strip():
                return value.strip().strip('"')
    sys.exit("no fal credential in the environment or .env")


def request(url, key, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method="POST" if data else "GET")
    req.add_header("Authorization", f"Key {key}")
    if data:
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=120) as reply:
        return json.load(reply)


def record(entry):
    """Append to the ledger under a lock file, so calls running side by side keep every entry."""
    lock = LEDGER.with_suffix(".lock")
    while True:
        try:
            handle = os.open(lock, os.O_CREAT | os.O_EXCL)
            break
        except FileExistsError:
            time.sleep(0.2)
    try:
        ledger = json.loads(LEDGER.read_text(encoding="utf-8")) if LEDGER.is_file() else {"calls": []}
        ledger["calls"].append(entry)
        LEDGER.write_text(json.dumps(ledger, indent=2) + "\n", encoding="utf-8", newline="\n")
    finally:
        os.close(handle)
        lock.unlink()


def data_uri(path, mime):
    return f"data:{mime};base64," + base64.b64encode(path.read_bytes()).decode()


def run(entry, endpoint, body, save):
    """Queue one call, wait for it, let `save` keep its files, and record it whatever happens."""
    key = credential()
    entry["at"] = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")
    try:
        queued = request(QUEUE + endpoint, key, body)
        entry["request_id"] = queued.get("request_id")
        started = time.monotonic()
        while True:
            status = request(queued["status_url"], key).get("status")
            if status == "COMPLETED":
                break
            if time.monotonic() - started > DEADLINE_S:
                raise TimeoutError(f"still {status} after {DEADLINE_S} s")
            time.sleep(POLL_S)
        result = request(queued["response_url"], key)
        folder = MODELS / entry["id"]
        folder.mkdir(parents=True, exist_ok=True)
        entry.update(save(result, folder), outcome="ok", took_s=round(time.monotonic() - started))
        print(f"ok in {entry['took_s']} s: {', '.join(entry['files'])}")
    except urllib.error.HTTPError as error:
        entry.update(outcome="failed", error=f"{error.code} {error.read()[:300]!r}")
        print(f"failed: {entry['error']}")
    except (urllib.error.URLError, KeyError, TimeoutError, ValueError) as error:
        entry.update(outcome="failed", error=str(error)[:300])
        print(f"failed: {entry['error']}")
    finally:
        record(entry)


def download(url, target):
    urllib.request.urlretrieve(url, target)
    return str(target.relative_to(ROOT)).replace("\\", "/")


def keep_motion_only(path):
    """Rewrite a clip GLB as its node tree and animation: the mesh, skin and textures are the
    rigged model's, already kept once."""
    data = path.read_bytes()
    json_length = struct.unpack_from("<I", data, 12)[0]
    gltf = json.loads(data[20 : 20 + json_length])
    binary_start = 20 + json_length + 8
    sizes = {5126: 4, 5125: 4, 5123: 2, 5122: 2, 5121: 1, 5120: 1}
    widths = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}
    blob, accessors, views, renumber = bytearray(), [], [], {}
    for animation in gltf["animations"]:
        for sampler in animation["samplers"]:
            for field in ("input", "output"):
                old = sampler[field]
                if old not in renumber:
                    accessor = dict(gltf["accessors"][old])
                    view = gltf["bufferViews"][accessor.pop("bufferView")]
                    start = binary_start + view.get("byteOffset", 0) + accessor.pop("byteOffset", 0)
                    length = accessor["count"] * widths[accessor["type"]] * sizes[accessor["componentType"]]
                    views.append({"buffer": 0, "byteOffset": len(blob), "byteLength": length})
                    blob += data[start : start + length] + b"\0" * (-length % 4)
                    accessor["bufferView"] = len(views) - 1
                    accessors.append(accessor)
                    renumber[old] = len(accessors) - 1
                sampler[field] = renumber[old]
    nodes = [{key: value for key, value in node.items() if key not in ("mesh", "skin")}
             for node in gltf["nodes"]]
    motion = {"asset": gltf["asset"], "scene": gltf.get("scene", 0), "scenes": gltf["scenes"],
              "nodes": nodes, "animations": gltf["animations"], "accessors": accessors,
              "bufferViews": views, "buffers": [{"byteLength": len(blob)}]}
    text = json.dumps(motion, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    total = 12 + 8 + len(text) + 8 + len(blob)
    path.write_bytes(struct.pack("<III", 0x46546C67, 2, total)
                     + struct.pack("<II", len(text), 0x4E4F534A) + text
                     + struct.pack("<II", len(blob), 0x004E4942) + bytes(blob))


def select_mesh_asset(result):
    """Prefer explicit PBR GLB outputs when a provider returns both plain and PBR meshes."""
    for candidate in (
        result.get("pbr_model"),
        (result.get("model_urls") or {}).get("pbr_model"),
        result.get("model_mesh"),
        (result.get("model_urls") or {}).get("model"),
        result.get("base_model"),
    ):
        if isinstance(candidate, dict) and candidate.get("url"):
            return candidate
        if isinstance(candidate, str) and candidate:
            return {"url": candidate, "file_name": "model.glb"}
    raise KeyError("no PBR or mesh GLB URL in fal response")


def mesh(args):
    mesh_input = {**MESH_INPUT, "texture_quality": args.texture_quality}

    def save(result, folder):
        model = select_mesh_asset(result)
        suffix = Path(model.get("file_name") or "model.glb").suffix or ".glb"
        file = download(model["url"], folder / f"{args.id}-tripo{suffix}")
        return {"files": [file], "model_url": model["url"], "task_id": result.get("task_id")}

    entry = {"id": args.id, "endpoint": MESH_ENDPOINT, "input": mesh_input,
             "source": args.source, "price_usd": MESH_PRICE_USD}
    run(entry, MESH_ENDPOINT, {"image_url": data_uri(args.image, "image/png"), **mesh_input}, save)


def rig(args):
    rig_input = {"height_meters": args.height_m, "skeleton_template": RIG_SKELETON}
    if args.animation is not None:
        rig_input.update(enable_animation=True, animation_action_id=args.animation)

    def save(result, folder):
        files = []
        if not args.clip_only:
            files.append(download(result["rigged_character_glb"]["url"], folder / f"{args.id}-rigged.glb"))
        basic = {} if args.clip_only else result.get("basic_animations") or {}
        for clip in ("walking", "running"):
            if basic.get(f"{clip}_glb"):
                target = folder / f"{args.id}-{clip}.glb"
                files.append(download(basic[f"{clip}_glb"]["url"], target))
                keep_motion_only(target)
        if result.get("animation_glb"):
            target = folder / f"{args.id}-action-{args.animation}.glb"
            files.append(download(result["animation_glb"]["url"], target))
            keep_motion_only(target)
        return {"files": files, "rig_task_id": result.get("rig_task_id")}

    if args.clip_only and args.animation is None:
        sys.exit("--clip-only needs --animation")
    price = RIG_PRICE_USD + (ANIMATION_PRICE_USD if args.animation is not None else 0)
    entry = {"id": args.id, "endpoint": RIG_ENDPOINT, "input": rig_input,
             "source": str(args.glb).replace("\\", "/"), "price_usd": round(price, 2)}
    if price > args.max_usd:
        sys.exit(f"the call costs ${price:.2f}, over --max-usd {args.max_usd:.2f}")
    body = {"model_url": data_uri(args.glb, "model/gltf-binary"), **rig_input}
    run(entry, RIG_ENDPOINT, body, save)


def main():
    parser = argparse.ArgumentParser()
    steps = parser.add_subparsers(dest="step", required=True)
    mesh_step = steps.add_parser("mesh")
    mesh_step.add_argument("--id", required=True)
    mesh_step.add_argument("--image", required=True, type=Path)
    mesh_step.add_argument("--source", required=True, help="where the image came from, for the ledger")
    mesh_step.add_argument(
        "--texture-quality",
        choices=("standard", "detailed"),
        default="standard",
        help="Tripo PBR texture tier (default: standard 2K PBR; detailed for HD PBR)",
    )
    mesh_step.add_argument("--max-usd", required=True, type=float)
    rig_step = steps.add_parser("rig")
    rig_step.add_argument("--id", required=True)
    rig_step.add_argument("--glb", required=True, type=Path, help="a textured model facing +Z")
    rig_step.add_argument("--animation", type=int, help="Meshy library action id, 0-696")
    rig_step.add_argument("--height-m", type=float, default=1.7)
    rig_step.add_argument("--clip-only", action="store_true",
                          help="keep only the library clip; the character's rig and walks stay as they are")
    rig_step.add_argument("--max-usd", required=True, type=float)
    args = parser.parse_args()
    if args.step == "mesh":
        if MESH_PRICE_USD > args.max_usd:
            sys.exit(f"the call costs ${MESH_PRICE_USD:.2f}, over --max-usd {args.max_usd:.2f}")
        mesh(args)
    else:
        rig(args)


if __name__ == "__main__":
    main()
