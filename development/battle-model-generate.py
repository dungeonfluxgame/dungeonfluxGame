#!/usr/bin/env python3
"""Turn one character reference image into a textured 3D model with Tripo on fal.ai, once.

Asks `tripo3d/h3.5/image-to-3d` through fal's queue for the image given, downloads the model into
`assets/battle/models/<id>/`, and appends the call to `assets/battle/models/models.json` (endpoint,
inputs, price, request id, files). Every call is recorded, failures included, and a failed call is
never retried. The credential is read from the environment or `.env` into this process only and is
never printed or written. Rigging is a separate step.

Usage: py -3 development/battle-model-generate.py --id ID --image PATH --source TEXT --max-usd N
"""
import argparse
import base64
import datetime
import json
import os
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MODELS = ROOT / "assets" / "battle" / "models"
LEDGER = MODELS / "models.json"
ENDPOINT = "tripo3d/h3.5/image-to-3d"
QUEUE = "https://queue.fal.run/"
# Standard texture ($0.40) plus detailed geometry ($0.15), from the endpoint's page (2026-12-08).
INPUT = {
    "texture": True,
    "pbr": True,
    "texture_quality": "standard",
    "geometry_quality": "detailed",
    "face_limit": 60000,
}
PRICE_USD = 0.55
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
    ledger = json.loads(LEDGER.read_text(encoding="utf-8")) if LEDGER.is_file() else {"calls": []}
    ledger["calls"].append(entry)
    LEDGER.write_text(json.dumps(ledger, indent=2) + "\n", encoding="utf-8", newline="\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--id", required=True)
    parser.add_argument("--image", required=True, type=Path)
    parser.add_argument("--source", required=True, help="where the image came from, for the ledger")
    parser.add_argument("--max-usd", required=True, type=float)
    args = parser.parse_args()
    if PRICE_USD > args.max_usd:
        sys.exit(f"the call costs ${PRICE_USD:.2f}, over --max-usd {args.max_usd:.2f}")
    key = credential()
    image = "data:image/png;base64," + base64.b64encode(args.image.read_bytes()).decode()
    entry = {
        "id": args.id,
        "endpoint": ENDPOINT,
        "input": INPUT,
        "source": args.source,
        "price_usd": PRICE_USD,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    try:
        queued = request(QUEUE + ENDPOINT, key, {"image_url": image, **INPUT})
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
        mesh = result["model_mesh"]
        folder = MODELS / args.id
        folder.mkdir(parents=True, exist_ok=True)
        suffix = Path(mesh.get("file_name") or "model.glb").suffix or ".glb"
        target = folder / f"{args.id}-tripo{suffix}"
        urllib.request.urlretrieve(mesh["url"], target)
        entry.update(
            outcome="ok",
            file=str(target.relative_to(ROOT)).replace("\\", "/"),
            bytes=target.stat().st_size,
            model_url=mesh["url"],
            task_id=result.get("task_id"),
            took_s=round(time.monotonic() - started),
        )
        print(f"saved {entry['file']} ({entry['bytes']} bytes) in {entry['took_s']} s")
    except (urllib.error.URLError, KeyError, TimeoutError, ValueError) as error:
        entry.update(outcome="failed", error=str(error)[:300])
        print(f"failed: {entry['error']}")
    finally:
        record(entry)


if __name__ == "__main__":
    main()
