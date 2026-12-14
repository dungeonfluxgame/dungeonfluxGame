#!/usr/bin/env python3
"""Top-5 SRD 5.2.1 Battle Mob pipeline: FLUX.2 Pro A-pose concept -> Tripo H3.5 Detailed PBR 3D ->
+Z turn -> Meshy Mixamo Rigging -> 2K WebP PBR optimization & 2D fallback sprite export.

Every paid API call is appended to `assets/battle/models/models.json` under a lock file.
Credentials (`BFL_API_KEY`, `DF_FAL_KEY`) are read from env or `.env` in-process only.

Usage:
  py -3 development/battle-mob-generate.py concept --ids goblin skeleton zombie bandit ogre [--force]
  py -3 development/battle-mob-generate.py concept-sheet --out sheet.png --ids goblin skeleton zombie bandit ogre
  py -3 development/battle-mob-generate.py mesh --ids goblin skeleton zombie bandit ogre [--force] [--max-usd 5]
  py -3 development/battle-mob-generate.py turn --ids goblin ... --degrees -90
  py -3 development/battle-mob-generate.py rig --ids goblin skeleton zombie bandit ogre [--force] [--max-usd 2]
  py -3 development/battle-mob-generate.py optimize --ids goblin skeleton zombie bandit ogre
"""
import argparse
import base64
import concurrent.futures
import datetime
import io
import json
import math
import os
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
MODELS_DIR = ROOT / "assets" / "battle" / "models"
CONCEPTS_DIR = MODELS_DIR / "concepts"
LEDGER = MODELS_DIR / "models.json"
SPRITES_DIR = ROOT / "assets" / "battle" / "vfx" / "sprites"

BFL_ENDPOINT = "https://api.bfl.ai/v1/flux-2-pro"
BFL_PRICE_USD = 0.04
FAL_QUEUE = "https://queue.fal.run/"
TRIPO_ENDPOINT = "tripo3d/h3.5/image-to-3d"
TRIPO_INPUT = {
    "texture": True,
    "pbr": True,
    "texture_quality": "extreme",
    "geometry_quality": "detailed",
    "texture_alignment": "original_image",
    "face_limit": 50000,
}
TRIPO_PRICE_USD = 0.75
RIG_ENDPOINT = "fal-ai/meshy/rigging"
RIG_PRICE_USD = 0.20

STYLE_APOSE = (
    "Full-body 3D character turnaround studio photograph of a single isolated dark-fantasy tabletop "
    "RPG creature standing strictly upright facing straight forward directly toward the camera in "
    "a clean symmetrical neutral A-pose: feet shoulder-width apart flat on the ground, legs straight "
    "and separated, BOTH arms extended straight downward and outward at a 40-degree angle well clear "
    "of the torso, BOTH HANDS COMPLETELY EMPTY with relaxed open fingers (NO weapons, NO shields, "
    "NO held items whatsoever). Centered full body filling 80 percent of the vertical frame from top "
    "of head to soles of feet with generous clean margin on all four sides against a solid plain "
    "light neutral studio grey background. Flat even shadowless diffused studio lighting with zero "
    "harsh highlights or cast shadows. Photorealistic AAA game character asset with true PBR material "
    "separation: fine skin pores, dry matte weathered leather with stitched seams, dull tarnished "
    "riveted iron, coarse woven cloth fibers, porous dry bone, solid watertight layered clothing, "
    "no floor, no stand, no pedestal, no text, no watermark. Character: "
)

MOBS = [
    {
        "id": "goblin",
        "name": "Goblin",
        "size": "small",
        "species": "human",
        "height_m": 1.10,
        "cr": "1/4",
        "prompt": (
            "Gritty dark-fantasy cave goblin raider (compact wiry humanoid proportions), mottled "
            "weathered olive-moss green skin with subtle battle scars, long swept pointed ears with "
            "a notched ear and brass ring, fierce amber eyes, sharp crooked grin, wearing a patched "
            "boiled-leather sleeveless jerkin over a ragged charcoal linen tunic cinched with a "
            "studded rope-and-iron belt holding small bone trinkets and a leather pouch, tattered "
            "knee-length dark breeches and wrapped leather foot bindings, empty clawed hands held "
            "open at 40 degrees away from hips"
        ),
    },
    {
        "id": "skeleton",
        "name": "Skeleton",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "1/4",
        "prompt": (
            "Museum-grade dark-fantasy undead tomb warrior skeleton (sturdy solid human-proportioned "
            "articulated bleached-ivory bone anatomy with dark weathered crevices), fierce grinning "
            "human skull with deep shadowed eye sockets, wearing a battered corroded rusted-iron "
            "breastplate cuirass over dark decayed quilted gambeson padding, dented iron pauldrons, "
            "thick leather cross-belt baldric, riveted iron vambraces on the forearms, rusted iron "
            "knee cops and shin greaves over dark skeletal legs and worn iron-shod boots, empty "
            "sturdy skeletal hands held open at 40 degrees away from hips"
        ),
    },
    {
        "id": "zombie",
        "name": "Zombie",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "1/4",
        "prompt": (
            "Gritty dark-fantasy risen crypt foot-soldier zombie (human proportions, upright neutral "
            "A-pose), desiccated sunken ash-grey and bruised slate-olive decaying skin with dark "
            "hollowed eyes and gaunt grimacing jaw, wearing a mud-caked torn linen gambeson tunic "
            "under a dented rusted-iron left shoulder pauldron and cracked leather chest straps, "
            "weathered dark wool trousers torn at the knee and muddy battered leather boots, empty "
            "calloused grey hands held open at 40 degrees away from hips"
        ),
    },
    {
        "id": "bandit",
        "name": "Bandit",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "1/8",
        "prompt": (
            "Gritty realistic dark-fantasy human highwayman bandit marauder, weathered scarred rugged "
            "face with stubble and narrowed eyes, wearing a lowered dark charcoal wool hood/scarf "
            "wrapped around the neck and shoulders, layered distressed espresso boiled-leather "
            "brigandine vest with tarnished iron rivets over a worn olive-grey long-sleeve linen "
            "shirt, heavy leather utility belt with brass buckle and pouches, studded leather forearm "
            "bracers, fitted dark canvas trousers and mud-scuffed cuffed leather boots, empty gloved "
            "hands held open at 40 degrees away from hips"
        ),
    },
    {
        "id": "ogre",
        "name": "Ogre",
        "size": "large",
        "species": "orc",
        "height_m": 2.80,
        "cr": "2",
        "prompt": (
            "Towering massive dark-fantasy mountain ogre brute (heavy hulking thick-muscled biped "
            "proportions, broad powerful chest and thick legs), scarred weathered ochre-taupe and "
            "mottled grey-brown thick hide skin, heavy brow ridge, flat scarred nose, prominent lower "
            "tusks, bald scarred head, wearing a crude stitched shaggy bear-pelt mantle across one "
            "shoulder fastened by a thick rusted iron chain strap, wide crude iron-ringed rawhide "
            "loincloth and heavy leather war-belt with iron skull buckle, thick riveted iron forearm "
            "bracers, wrapped fur shin guards and bare thick calloused feet, empty massive hands "
            "held open at 40 degrees away from torso"
        ),
    },
    # --- Wave 2: 5 Realistic Human Baddies (SRD 5.2.1) ---
    {
        "id": "cultist",
        "name": "Cultist",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "1/8",
        "prompt": (
            "Sinister dark-fantasy human dark-ritual cultist acolyte, lean gaunt build, pale weathered "
            "human face with realistic skin pores and intense shadowed eyes visible beneath a deep "
            "charcoal coarse-woven wool hood, wearing layered dark-charcoal and dried-oxblood-crimson "
            "split-hem hooded ritual surcoat belted at the waist with heavy cracked dark leather straps "
            "and tarnished wrought-iron chains and an ornate dull-iron geometric medallion on the chest, "
            "coarse soot-stained linen inner sleeves with wrapped leather wrist bindings, dark wool "
            "trousers clearly visible between the knee-length split robe panels so both legs are fully "
            "separated, scuffed matte dark-brown leather ankle boots, empty bare human hands with "
            "relaxed open fingers held at 40 degrees away from hips"
        ),
    },
    {
        "id": "bandit_captain",
        "name": "Bandit Captain",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "2",
        "prompt": (
            "Swaggering battle-hardened dark-fantasy human outlaw bandit captain, athletic broad build, "
            "photorealistic weathered human face with fine skin pores, short dark trimmed beard, cheek "
            "scar, swept-back dark hair (no helmet or hat), wearing a richly worn dark-oxblood and "
            "espresso distressed leather long-coat open at the front over a riveted dark-brown boiled "
            "leather brigandine vest and coarse off-white linen shirt, thick double-buckled leather "
            "sword-belt with tarnished brass buckles, brass shoulder clasp, and leather belt pouches, "
            "fitted stitched leather forearm bracers, dark charcoal wool breeches clearly separated "
            "between the split coat tails, tall cuffed oiled-leather riding boots with brass side "
            "buckles, empty fingerless-gloved hands held open at 40 degrees away from hips"
        ),
    },
    {
        "id": "assassin",
        "name": "Assassin",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "8",
        "prompt": (
            "Ruthless dark-fantasy human guild assassin, lean athletic build, dark charcoal matte-woven "
            "hood and fitted cloth half-mask covering nose and mouth leaving realistic cold weathered "
            "human eyes, brow skin pores, and scar visible, wearing fitted matte-black oiled leather "
            "jerkin with fine stitched ribs and layered dark-charcoal boiled-leather shoulder guards "
            "over a textured charcoal quilted under-tunic, crossed leather chest harness with tarnished "
            "gunmetal-steel buckles and small stoppered glass poison vials along the hip belt, "
            "blackened brushed-steel forearm vambraces over leather wrist straps, dark slim-fit rugged "
            "cloth trousers and silent soft-soled dark leather shin boots, empty black-leather gloved "
            "hands held open at 40 degrees away from hips"
        ),
    },
    {
        "id": "berserker",
        "name": "Berserker",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "2",
        "prompt": (
            "Fierce battle-scarred dark-fantasy human northern berserker marauder, powerful muscular "
            "broad-shouldered build, photorealistic sun-weathered matte human skin with visible pores, "
            "faded healed battle scars and subtle charcoal ash war-paint across chest and brow, "
            "braided dark brown beard and rugged shoulder-length hair, wearing a thick shaggy grey-brown "
            "wolf-fur pelt mantle draped over the shoulders fastened by a forged tarnished-iron ring "
            "brooch and thick stitched rawhide chest straps leaving muscular scarred chest and upper "
            "arms clearly visible, heavy studded brown leather war-belt with iron buckle and metal "
            "plates over layered leather tassets, hammered dull-iron riveted forearm bracers, rugged "
            "coarse dark wool trousers and fur-cuffed heavy leather winter boots, empty scarred human "
            "hands held open at 40 degrees away from torso"
        ),
    },
    {
        "id": "knight",
        "name": "Knight",
        "size": "medium",
        "species": "human",
        "height_m": 1.75,
        "cr": "3",
        "prompt": (
            "Grim dark-fantasy human mercenary dark knight captain, strong armored build, bare head "
            "with photorealistic battle-worn middle-aged human face, fine skin pores, short iron-grey "
            "stubble, stern scarred brow, cropped dark hair (no helmet), wearing weathered darkened "
            "brushed-steel fluted breastplate cuirass with edge scratches and riveted layered steel "
            "pauldrons over a dark riveted iron chainmail hauberk, torn dried-crimson coarse wool "
            "waist tabard split cleanly down the center between the legs, thick dark leather cross-belt "
            "with tarnished iron buckle, articulated darkened steel vambraces and steel-plated knee "
            "cops and shin greaves over dark leather straps and heavy iron-shod armored boots, empty "
            "darkened-leather and articulated-steel half-gauntlet hands held open at 40 degrees away "
            "from hips"
        ),
    },
]

MOBS_BY_ID = {m["id"]: m for m in MOBS}
_LEDGER_LOCK = threading.Lock()


def read_env_key(*names):
    for name in names:
        if os.environ.get(name):
            return os.environ[name]
    env = ROOT / ".env"
    if env.is_file():
        for line in env.read_text(encoding="utf-8").splitlines():
            k, _, v = line.partition("=")
            if k.strip() in names and v.strip():
                return v.strip().strip('"').strip("'")
    sys.exit(f"missing credential in env or .env: {', '.join(names)}")


def record_ledger(entry):
    with _LEDGER_LOCK:
        MODELS_DIR.mkdir(parents=True, exist_ok=True)
        ledger = json.loads(LEDGER.read_text(encoding="utf-8")) if LEDGER.is_file() else {"calls": []}
        ledger["calls"].append(entry)
        LEDGER.write_text(json.dumps(ledger, indent=2) + "\n", encoding="utf-8", newline="\n")


def http_json(url, headers, body=None, timeout=120):
    data = None if body is None else json.dumps(body).encode("utf-8")
    req = urllib.request.Request(url, data=data, method="POST" if data is not None else "GET")
    for k, v in headers.items():
        req.add_header(k, v)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def download_bytes(url, timeout=240):
    req = urllib.request.Request(url, headers={"User-Agent": "DungeonFlux-MobGen/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def generate_one_concept(mob, bfl_key, force=False):
    mid = mob["id"]
    out = CONCEPTS_DIR / f"{mid}.png"
    if out.is_file() and not force:
        return mid, "skipped", str(out)
    CONCEPTS_DIR.mkdir(parents=True, exist_ok=True)
    payload = {
        "prompt": STYLE_APOSE + mob["prompt"],
        "width": 768,
        "height": 1408,
        "output_format": "png",
    }
    entry = {
        "stage": "mob_concept",
        "id": mid,
        "endpoint": BFL_ENDPOINT,
        "price_usd": BFL_PRICE_USD,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    started = time.monotonic()
    try:
        headers = {"accept": "application/json", "x-key": bfl_key}
        submitted = http_json(BFL_ENDPOINT, headers, payload)
        entry["request_id"] = submitted.get("id")
        poll_url = submitted["polling_url"]
        while True:
            polled = http_json(poll_url, headers)
            status = polled.get("status")
            if status == "Ready":
                img_bytes = download_bytes(polled["result"]["sample"])
                out.write_bytes(img_bytes)
                entry.update(outcome="ok", took_s=round(time.monotonic() - started, 1), file=str(out.relative_to(ROOT)).replace("\\", "/"))
                record_ledger(entry)
                return mid, "ok", f"{entry['took_s']}s"
            if status in ("Error", "Failed", "Request Moderated", "Content Moderated", "Task not found"):
                raise RuntimeError(f"BFL status={status}: {polled}")
            if time.monotonic() - started > 180:
                raise TimeoutError(f"BFL timeout status={status}")
            time.sleep(0.8)
    except Exception as err:
        entry.update(outcome="failed", error=str(err)[:300])
        record_ledger(entry)
        return mid, "failed", str(err)


def select_tripo_pbr_url(result):
    for key in ("pbr_model", "model_mesh", "base_model"):
        asset = result.get(key)
        if isinstance(asset, dict) and asset.get("url"):
            return key, asset["url"]
    urls = result.get("model_urls")
    if isinstance(urls, dict):
        for key in ("pbr_model", "glb", "model"):
            val = urls.get(key)
            if isinstance(val, str) and val.startswith("http"):
                return f"model_urls.{key}", val
            if isinstance(val, dict) and val.get("url"):
                return f"model_urls.{key}", val["url"]
    raise RuntimeError(f"no GLB URL in Tripo response keys={list(result.keys())}")


def generate_one_mesh(mob, fal_key, force=False):
    mid = mob["id"]
    folder = MODELS_DIR / mid
    out = folder / f"{mid}-tripo.glb"
    if out.is_file() and not force:
        return mid, "skipped", str(out)
    concept = CONCEPTS_DIR / f"{mid}.png"
    if not concept.is_file():
        return mid, "failed", f"missing concept {concept}"
    folder.mkdir(parents=True, exist_ok=True)
    uri = "data:image/png;base64," + base64.b64encode(concept.read_bytes()).decode("ascii")
    body = {"image_url": uri, **TRIPO_INPUT}
    entry = {
        "id": mid,
        "endpoint": TRIPO_ENDPOINT,
        "input": TRIPO_INPUT,
        "source": str(concept.relative_to(ROOT)).replace("\\", "/"),
        "price_usd": TRIPO_PRICE_USD,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    started = time.monotonic()
    headers = {"Authorization": f"Key {fal_key}"}
    try:
        queued = http_json(FAL_QUEUE + TRIPO_ENDPOINT, headers, body)
        entry["request_id"] = queued.get("request_id")
        while True:
            st = http_json(queued["status_url"], headers)
            status = st.get("status")
            if status == "COMPLETED":
                break
            if status in ("FAILED", "CANCELLED"):
                raise RuntimeError(f"fal status={status}: {st}")
            if time.monotonic() - started > 900:
                raise TimeoutError(f"fal timeout status={status}")
            time.sleep(4.0)
        result = http_json(queued["response_url"], headers)
        asset_key, glb_url = select_tripo_pbr_url(result)
        glb_bytes = download_bytes(glb_url)
        out.write_bytes(glb_bytes)
        entry.update(
            outcome="ok",
            asset_key=asset_key,
            files=[str(out.relative_to(ROOT)).replace("\\", "/")],
            took_s=round(time.monotonic() - started, 1),
        )
        record_ledger(entry)
        return mid, "ok", f"{asset_key} {len(glb_bytes)//1024}KB in {entry['took_s']}s"
    except Exception as err:
        entry.update(outcome="failed", error=str(err)[:300])
        record_ledger(entry)
        return mid, "failed", str(err)


def shrink_glb_textures_for_rig(raw: bytes, max_px=2048) -> bytes:
    """Super-sample 8K/4K textures down to 2048px JPEG/PNG so Meshy rigging payloads stay well
    under fal.ai's request size ceiling while preserving full 2K PBR crispness."""
    jlen = struct.unpack_from("<I", raw, 12)[0]
    gltf = json.loads(raw[20 : 20 + jlen].decode("utf-8"))
    bh = 20 + jlen
    blen = struct.unpack_from("<I", raw, bh)[0]
    old_bin = raw[bh + 8 : bh + 8 + blen]
    images = gltf.get("images") or []
    if not images:
        return raw
    img_bv_set = {im["bufferView"] for im in images if "bufferView" in im}
    new_bin = bytearray()
    new_bvs = []
    for bvi, bv in enumerate(gltf["bufferViews"]):
        off = bv.get("byteOffset", 0)
        ln = bv["byteLength"]
        chunk = old_bin[off : off + ln]
        if bvi in img_bv_set:
            img_idx = next(i for i, im in enumerate(images) if im.get("bufferView") == bvi)
            im = Image.open(io.BytesIO(chunk))
            if max(im.size) > max_px:
                im = im.resize((max_px, max_px), Image.Resampling.LANCZOS)
                buf = io.BytesIO()
                mime = images[img_idx].get("mimeType", "image/jpeg")
                if mime == "image/png":
                    im.save(buf, format="PNG", optimize=True)
                else:
                    im.convert("RGB").save(buf, format="JPEG", quality=93, subsampling=0)
                    images[img_idx]["mimeType"] = "image/jpeg"
                chunk = buf.getvalue()
        while len(new_bin) % 4 != 0:
            new_bin.append(0)
        new_off = len(new_bin)
        new_bin.extend(chunk)
        nbv = dict(bv)
        nbv["byteOffset"] = new_off
        nbv["byteLength"] = len(chunk)
        new_bvs.append(nbv)
    while len(new_bin) % 4 != 0:
        new_bin.append(0)
    gltf["bufferViews"] = new_bvs
    gltf["buffers"][0]["byteLength"] = len(new_bin)
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "
    total_len = 12 + 8 + len(json_bytes) + 8 + len(new_bin)
    out = bytearray()
    out += struct.pack("<III", 0x46546C67, 2, total_len)
    out += struct.pack("<II", len(json_bytes), 0x4E4F534A)
    out += json_bytes
    out += struct.pack("<II", len(new_bin), 0x004E4942)
    out += new_bin
    return bytes(out)


def rig_one_mob(mob, fal_key, force=False):
    mid = mob["id"]
    folder = MODELS_DIR / mid
    out = folder / f"{mid}-rigged.glb"
    if out.is_file() and not force:
        return mid, "skipped", str(out)
    src = folder / f"{mid}-turned.glb"
    if not src.is_file():
        src = folder / f"{mid}-tripo.glb"
    if not src.is_file():
        return mid, "failed", f"missing mesh {src}"
    rig_input = {"height_meters": mob["height_m"], "skeleton_template": "mixamo"}
    src_bytes = src.read_bytes()
    if len(src_bytes) > 10 * 1024 * 1024:
        src_bytes = shrink_glb_textures_for_rig(src_bytes, max_px=2048)
    uri = "data:model/gltf-binary;base64," + base64.b64encode(src_bytes).decode("ascii")
    body = {"model_url": uri, **rig_input}
    entry = {
        "id": mid,
        "endpoint": RIG_ENDPOINT,
        "input": rig_input,
        "source": str(src.relative_to(ROOT)).replace("\\", "/"),
        "price_usd": RIG_PRICE_USD,
        "at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    started = time.monotonic()
    headers = {"Authorization": f"Key {fal_key}"}
    try:
        queued = http_json(FAL_QUEUE + RIG_ENDPOINT, headers, body)
        entry["request_id"] = queued.get("request_id")
        while True:
            st = http_json(queued["status_url"], headers)
            status = st.get("status")
            if status == "COMPLETED":
                break
            if status in ("FAILED", "CANCELLED"):
                raise RuntimeError(f"fal status={status}: {st}")
            if time.monotonic() - started > 900:
                raise TimeoutError(f"fal timeout status={status}")
            time.sleep(4.0)
        result = http_json(queued["response_url"], headers)
        glb_url = result["rigged_character_glb"]["url"]
        glb_bytes = download_bytes(glb_url)
        out.write_bytes(glb_bytes)
        files = [str(out.relative_to(ROOT)).replace("\\", "/")]
        entry.update(
            outcome="ok",
            rig_task_id=result.get("rig_task_id"),
            files=files,
            took_s=round(time.monotonic() - started, 1),
        )
        record_ledger(entry)
        return mid, "ok", f"{len(glb_bytes)//1024}KB rigged in {entry['took_s']}s"
    except Exception as err:
        entry.update(outcome="failed", error=str(err)[:300])
        record_ledger(entry)
        return mid, "failed", str(err)


def calibrate_orm_image(im: Image.Image) -> Image.Image:
    """Physically-based ORM calibration:
    - Keeps true metals (B >= 0.25) 100% untouched for crisp GGX metallic reflections.
    - Strips near-zero metallic noise (B < 0.08 -> 0) from skin/leather/cloth/bone.
    - Gently lifts overly glossy dielectric roughness (0.36 + 0.64 * g) so skin and weathered
      leather read natural and tactile rather than wet/plastic in both WebGPU and glTF viewers.
    """
    rgb = im.convert("RGB")
    r_ch, g_ch, b_ch = rgb.split()
    rb = r_ch.tobytes()
    gb = g_ch.tobytes()
    bb = b_ch.tobytes()
    out_g = bytearray(len(gb))
    out_b = bytearray(len(bb))
    # Precompute 256x256 lookup or fast per-byte branch
    for i in range(len(gb)):
        b = bb[i]
        g = gb[i]
        if b < 20:
            out_b[i] = 0
            out_g[i] = 118 + (g * 137) // 255
        elif b < 64:
            # Smoothly blend from dielectric lift to untouched metal across B in [20..64]
            out_b[i] = b
            g_lift = 118 + (g * 137) // 255
            t = b - 20  # 0..44
            out_g[i] = (g_lift * (44 - t) + g * t) // 44
        else:
            out_b[i] = b
            out_g[i] = g
    return Image.merge(
        "RGB",
        (
            r_ch,
            Image.frombytes("L", rgb.size, bytes(out_g)),
            Image.frombytes("L", rgb.size, bytes(out_b)),
        ),
    )


def reencode_glb_textures_webp(glb_path: Path, max_px=2048, quality_color=92, quality_data=95):
    raw = glb_path.read_bytes()
    jlen = struct.unpack_from("<I", raw, 12)[0]
    gltf = json.loads(raw[20 : 20 + jlen].decode("utf-8"))
    bin_header = 20 + jlen
    blen = struct.unpack_from("<I", raw, bin_header)[0]
    old_bin = raw[bin_header + 8 : bin_header + 8 + blen]
    images = gltf.get("images") or []
    if not images:
        return
    color_imgs = set()
    orm_imgs = set()
    texs = gltf.get("textures") or []
    for mat in gltf.get("materials") or []:
        pbr = mat.get("pbrMetallicRoughness") or {}
        if "baseColorTexture" in pbr:
            ti = pbr["baseColorTexture"]["index"]
            if ti < len(texs) and "source" in texs[ti]:
                color_imgs.add(texs[ti]["source"])
        if "metallicRoughnessTexture" in pbr:
            ti = pbr["metallicRoughnessTexture"]["index"]
            if ti < len(texs) and "source" in texs[ti]:
                orm_imgs.add(texs[ti]["source"])
        if "emissiveTexture" in mat:
            ti = mat["emissiveTexture"]["index"]
            if ti < len(texs) and "source" in texs[ti]:
                color_imgs.add(texs[ti]["source"])
    img_bv_set = {im["bufferView"] for im in images if "bufferView" in im}
    new_bin = bytearray()
    new_bvs = []
    for bvi, bv in enumerate(gltf["bufferViews"]):
        off = bv.get("byteOffset", 0)
        ln = bv["byteLength"]
        chunk = old_bin[off : off + ln]
        if bvi in img_bv_set:
            img_idx = next(i for i, im in enumerate(images) if im.get("bufferView") == bvi)
            im = Image.open(io.BytesIO(chunk))
            if max(im.size) > max_px:
                im = im.resize((max_px, max_px), Image.Resampling.LANCZOS)
            if img_idx in orm_imgs:
                im = calibrate_orm_image(im)
            buf = io.BytesIO()
            q = quality_color if img_idx in color_imgs else quality_data
            im.save(buf, format="WEBP", quality=q, method=4)
            chunk = buf.getvalue()
            images[img_idx]["mimeType"] = "image/webp"
        while len(new_bin) % 4 != 0:
            new_bin.append(0)
        new_off = len(new_bin)
        new_bin.extend(chunk)
        nbv = dict(bv)
        nbv["byteOffset"] = new_off
        nbv["byteLength"] = len(chunk)
        new_bvs.append(nbv)
    while len(new_bin) % 4 != 0:
        new_bin.append(0)
    gltf["bufferViews"] = new_bvs
    gltf["buffers"][0]["byteLength"] = len(new_bin)
    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "
    total_len = 12 + 8 + len(json_bytes) + 8 + len(new_bin)
    out = bytearray()
    out += struct.pack("<III", 0x46546C67, 2, total_len)
    out += struct.pack("<II", len(json_bytes), 0x4E4F534A)
    out += json_bytes
    out += struct.pack("<II", len(new_bin), 0x004E4942)
    out += new_bin
    tmp = glb_path.with_suffix(".tmp.glb")
    tmp.write_bytes(bytes(out))
    os.replace(tmp, glb_path)


def build_concept_sheet(ids, out_path, cols=5, tile_w=320, tile_h=560):
    rows = math.ceil(len(ids) / cols)
    sheet = Image.new("RGB", (cols * tile_w, rows * tile_h), (16, 18, 24))
    draw = ImageDraw.Draw(sheet)
    for idx, mid in enumerate(ids):
        r, c = divmod(idx, cols)
        p = CONCEPTS_DIR / f"{mid}.png"
        if p.is_file():
            im = Image.open(p).convert("RGB")
            scale = min((tile_w - 8) / im.width, (tile_h - 8) / im.height)
            nw, nh = int(im.width * scale), int(im.height * scale)
            im = im.resize((nw, nh), Image.Resampling.LANCZOS)
            sheet.paste(im, (c * tile_w + (tile_w - nw) // 2, r * tile_h + (tile_h - nh) // 2))
        draw.rectangle([c * tile_w + 4, r * tile_h + 4, c * tile_w + 180, r * tile_h + 28], fill=(12, 14, 20))
        draw.text((c * tile_w + 10, r * tile_h + 10), mid, fill=(240, 244, 252))
    Path(out_path).parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out_path)
    print(f"Saved concept sheet {out_path}")


def resolve_ids(raw):
    if not raw or raw == ["all"]:
        return [m["id"] for m in MOBS]
    for mid in raw:
        if mid not in MOBS_BY_ID:
            sys.exit(f"unknown mob id: {mid}")
    return raw


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_c = sub.add_parser("concept")
    p_c.add_argument("--ids", nargs="+", default=["all"])
    p_c.add_argument("--force", action="store_true")
    p_c.add_argument("--workers", type=int, default=4)

    p_cs = sub.add_parser("concept-sheet")
    p_cs.add_argument("--ids", nargs="+", default=["all"])
    p_cs.add_argument("--out", required=True)

    p_m = sub.add_parser("mesh")
    p_m.add_argument("--ids", nargs="+", default=["all"])
    p_m.add_argument("--force", action="store_true")
    p_m.add_argument("--workers", type=int, default=5)
    p_m.add_argument("--max-usd", type=float, default=5.0)

    p_t = sub.add_parser("turn")
    p_t.add_argument("--ids", nargs="+", default=["all"])
    p_t.add_argument("--degrees", type=float, default=-90.0)

    p_r = sub.add_parser("rig")
    p_r.add_argument("--ids", nargs="+", default=["all"])
    p_r.add_argument("--force", action="store_true")
    p_r.add_argument("--workers", type=int, default=5)
    p_r.add_argument("--max-usd", type=float, default=2.0)

    p_o = sub.add_parser("optimize")
    p_o.add_argument("--ids", nargs="+", default=["all"])
    p_o.add_argument("--max-px", type=int, default=2048)

    args = ap.parse_args()
    ids = resolve_ids(args.ids)

    if args.cmd == "concept":
        bfl_key = read_env_key("BFL_API_KEY")
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            for f in concurrent.futures.as_completed([ex.submit(generate_one_concept, MOBS_BY_ID[i], bfl_key, args.force) for i in ids]):
                mid, st, msg = f.result()
                print(f"[concept] {mid:16s} {st:8s} {msg}", flush=True)
    elif args.cmd == "concept-sheet":
        build_concept_sheet(ids, args.out)
    elif args.cmd == "mesh":
        todo = [MOBS_BY_ID[i] for i in ids if args.force or not (MODELS_DIR / i / f"{i}-tripo.glb").is_file()]
        est = len(todo) * TRIPO_PRICE_USD
        if est > args.max_usd + 1e-6:
            sys.exit(f"est ${est:.2f} > --max-usd ${args.max_usd:.2f}")
        fal_key = read_env_key("DF_FAL_KEY", "FAL_KEY")
        print(f"Dispatching {len(todo)} Tripo H3.5 mob jobs (est ${est:.2f})...", flush=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            for f in concurrent.futures.as_completed([ex.submit(generate_one_mesh, m, fal_key, args.force) for m in todo]):
                mid, st, msg = f.result()
                print(f"[mesh]    {mid:16s} {st:8s} {msg}", flush=True)
    elif args.cmd == "turn":
        for mid in ids:
            src = MODELS_DIR / mid / f"{mid}-tripo.glb"
            dst = MODELS_DIR / mid / f"{mid}-turned.glb"
            subprocess.run(
                [sys.executable, str(ROOT / "development" / "battle-model-turn.py"), "--glb", str(src), "--out", str(dst), "--degrees", str(args.degrees)],
                check=True,
            )
    elif args.cmd == "rig":
        todo = [MOBS_BY_ID[i] for i in ids if args.force or not (MODELS_DIR / i / f"{i}-rigged.glb").is_file()]
        est = len(todo) * RIG_PRICE_USD
        if est > args.max_usd + 1e-6:
            sys.exit(f"est ${est:.2f} > --max-usd ${args.max_usd:.2f}")
        fal_key = read_env_key("DF_FAL_KEY", "FAL_KEY")
        print(f"Dispatching {len(todo)} Meshy Mixamo rig jobs (est ${est:.2f})...", flush=True)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
            for f in concurrent.futures.as_completed([ex.submit(rig_one_mob, m, fal_key, args.force) for m in todo]):
                mid, st, msg = f.result()
                print(f"[rig]     {mid:16s} {st:8s} {msg}", flush=True)
    elif args.cmd == "optimize":
        for mid in ids:
            p = MODELS_DIR / mid / f"{mid}-rigged.glb"
            if p.is_file():
                before = p.stat().st_size // 1024
                reencode_glb_textures_webp(p, max_px=args.max_px)
                after = p.stat().st_size // 1024
                print(f"[opt]     {mid:16s} {before}KB -> {after}KB (2K WebP PBR)")


if __name__ == "__main__":
    main()
