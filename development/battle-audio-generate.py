#!/usr/bin/env python3
"""Generate the battle sound library and scene ambience once (planning: BRIEF-audio, 2026-12-08).

Reads `assets/battle/audio/source-manifest.json` (prompts, lengths, kinds), asks ElevenLabs
`POST /v1/sound-generation` once for every entry whose raw take is missing, post-processes each take
with ffmpeg into its file under `assets/battle/audio/`, and writes the measurements (duration,
loudness, peak, loop seam) back into the source manifest. Every call is counted in the manifest's
`calls.sound_generation`, failures included; a failed call is recorded and never retried. The
credential is read from `.env` into this process only and is never printed or written.

Usage: py -3 development/battle-audio-generate.py --max-calls N [--only id,id] [--process-only]
"""
import argparse
import array
import json
import math
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AUDIO = ROOT / "assets" / "battle" / "audio"
SOURCE_MANIFEST = AUDIO / "source-manifest.json"
RAW = ROOT / "artifacts" / "tmp" / "battle-ui" / "audio" / "raw"
ENDPOINT = "https://api.elevenlabs.io/v1/sound-generation?output_format=mp3_44100_128"
MODEL = "eleven_text_to_sound_v2"
PROMPT_INFLUENCE = 0.5
CALL_DEADLINE_S = 120
CREDENTIAL_VARIABLES = ("ELEVENLABS_API_KEY", "DF_ELEVENLABS_API_KEY")
ONE_SHOT_LUFS = -16.0
BED_LUFS = -28.0
LIMIT_DBFS = -3.0
SEAM_WINDOW_S = 0.05
# Tone: a one-shot whose energy above HARSH_HZ is within HARSH_DB of its whole is softened by a
# high shelf; scene ambience is filtered to sit far back (beds and distant one-shots), and a bed's
# peaks are held to BED_CREST_DB over its loudness so no drip or knock startles.
HARSH_HZ = 6000
HARSH_DB = -10.0
HARSH_SHELF = "highshelf=f=5000:g=-9,lowpass=f=12000"
BED_TONE = "highpass=f=60,lowpass=f=4500,lowpass=f=4500"
DISTANT_TONE = "highpass=f=120,lowpass=f=3200,lowpass=f=3200"
BED_CREST_DB = 12.0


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
    sys.exit("no ElevenLabs credential in the environment or .env")


def generate(key, entry):
    body = {
        "text": entry["prompt"],
        "duration_seconds": entry["requested_seconds"],
        "prompt_influence": PROMPT_INFLUENCE,
        "model_id": MODEL,
    }
    if entry["kind"] == "bed":
        body["loop"] = True
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps(body).encode(),
        headers={"xi-api-key": key, "Content-Type": "application/json", "Accept": "audio/mpeg"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=CALL_DEADLINE_S) as response:
            return response.read(), None
    except urllib.error.HTTPError as error:
        return None, f"status {error.code}"
    except (urllib.error.URLError, TimeoutError) as error:
        return None, f"transport {type(error).__name__}"


def ffmpeg(*args):
    return subprocess.run(["ffmpeg", "-hide_banner", "-nostats", "-y", *args],
                          capture_output=True, text=True, encoding="utf-8", errors="replace")


def duration_s(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of",
                          "csv=p=0", str(path)], capture_output=True, text=True).stdout.strip()
    return float(out) if out else 0.0


def max_volume_db(path):
    text = ffmpeg("-i", str(path), "-af", "volumedetect", "-f", "null", "-").stderr
    found = re.search(r"max_volume: (-?[\d.]+) dB", text)
    return float(found.group(1)) if found else None


def loudness(path):
    """Integrated loudness (LUFS) and true peak (dBTP) of `path`; None when too short to read."""
    text = ffmpeg("-i", str(path), "-af", "loudnorm=print_format=json", "-f", "null", "-").stderr
    found = re.search(r"\{[^{}]*\"input_i\"[^{}]*\}", text, re.S)
    if not found:
        return None, None
    reading = json.loads(found.group(0))
    try:
        integrated, peak = float(reading["input_i"]), float(reading["input_tp"])
    except ValueError:
        return None, None
    return (integrated if integrated > -70 else None), peak


def rms_db(path, tone=""):
    """The RMS level (dBFS) of `path`, after the ffmpeg filters `tone` when given."""
    text = ffmpeg("-i", str(path), "-af",
                  f"{tone},astats=measure_overall=RMS_level:measure_perchannel=none" if tone
                  else "astats=measure_overall=RMS_level:measure_perchannel=none",
                  "-f", "null", "-").stderr
    found = re.findall(r"RMS level dB: (-?[\d.]+)", text)
    return float(found[-1]) if found else None


def high_share_db(path):
    """How far the energy above `HARSH_HZ` sits under the whole, in dB (0 is all highs)."""
    whole = rms_db(path)
    high = rms_db(path, f"highpass=f={HARSH_HZ},highpass=f={HARSH_HZ}")
    return round(high - whole, 1) if whole is not None and high is not None else None


def process_one_shot(raw, entry, out):
    work = RAW / f"{entry['id']}.work.wav"
    peak = max_volume_db(raw) or 0.0
    longest = entry["requested_seconds"] + 0.5
    tone = DISTANT_TONE + "," if entry["file"].startswith("ambience/") else ""
    ffmpeg("-i", str(raw), "-af",
           f"{tone}volume={-1.0 - peak}dB,"
           "silenceremove=start_periods=1:start_threshold=-38dB,areverse,"
           "silenceremove=start_periods=1:start_threshold=-42dB,areverse,"
           f"atrim=end={longest}", "-ac", "1", "-ar", "44100", str(work))
    if not tone and (high_share_db(work) or -99.0) > HARSH_DB:
        softened = RAW / f"{entry['id']}.soft.wav"
        ffmpeg("-i", str(work), "-af", HARSH_SHELF, str(softened))
        softened.replace(work)
    integrated, _ = loudness(work)
    gain = ONE_SHOT_LUFS - integrated if integrated is not None else LIMIT_DBFS - (max_volume_db(work) or 0.0)
    limit = 10 ** (LIMIT_DBFS / 20)
    result = ffmpeg("-i", str(work), "-af",
                    f"volume={gain}dB,alimiter=limit={limit}:level=disabled,apad=whole_dur=0.3",
                    "-ac", "1", "-ar", "44100", "-b:a", "128k", str(out))
    work.unlink(missing_ok=True)
    return result.returncode == 0


def process_bed(raw, entry, out):
    work = RAW / f"{entry['id']}.work.wav"
    toned = RAW / f"{entry['id']}.tone.wav"
    ffmpeg("-i", str(raw), "-af", BED_TONE, "-ac", "2", "-ar", "44100", str(toned))
    integrated, _ = loudness(toned)
    gain = BED_LUFS - (integrated if integrated is not None else BED_LUFS)
    limit = 10 ** ((BED_LUFS + BED_CREST_DB) / 20)
    ffmpeg("-i", str(toned), "-af",
           f"volume={gain}dB,alimiter=limit={limit}:level=disabled:latency=1", str(work))
    toned.unlink(missing_ok=True)
    length = duration_s(work)
    fade = entry["crossfade_seconds"]
    seamed = RAW / f"{entry['id']}.seam.wav"
    graph = (
        f"[0]asplit=3[a][b][c];"
        f"[a]atrim=0:{fade},asetpts=PTS-STARTPTS,afade=t=in:st=0:d={fade}:curve=qsin[head];"
        f"[b]atrim=start={length - fade},asetpts=PTS-STARTPTS,"
        f"afade=t=out:st=0:d={fade}:curve=qsin[tail];"
        f"[head][tail]amix=inputs=2:normalize=0[seam];"
        f"[c]atrim=start={fade}:end={length - fade},asetpts=PTS-STARTPTS[body];"
        f"[seam][body]concat=n=2:v=0:a=1[out]"
    )
    ffmpeg("-i", str(work), "-filter_complex", graph, "-map", "[out]", str(seamed))
    integrated, _ = loudness(seamed)
    gain = BED_LUFS - (integrated if integrated is not None else BED_LUFS)
    result = ffmpeg("-i", str(seamed), "-af", f"volume={gain}dB", "-c:a", "libvorbis", "-q:a", "5",
                    str(out))
    work.unlink(missing_ok=True)
    seamed.unlink(missing_ok=True)
    return result.returncode == 0


def seam_check(path):
    """RMS (dBFS) of the last and first `SEAM_WINDOW_S` of a loop, and the sample step across the
    seam against the file's median step, so a click at the loop point shows."""
    decoded = RAW / "seam-check.wav"
    ffmpeg("-i", str(path), "-ac", "1", "-ar", "44100", "-c:a", "pcm_s16le", str(decoded))
    with wave.open(str(decoded), "rb") as reader:
        samples = array.array("h", reader.readframes(reader.getnframes()))
    decoded.unlink(missing_ok=True)
    window = int(44100 * SEAM_WINDOW_S)

    def rms_db(part):
        mean = sum(value * value for value in part) / max(len(part), 1)
        return round(10 * math.log10(max(mean, 1e-9) / 32768 ** 2), 1)

    steps = sorted(abs(samples[i + 1] - samples[i]) for i in range(0, len(samples) - 1, 97))
    median = steps[len(steps) // 2] or 1
    return {
        "tail_rms_db": rms_db(samples[-window:]),
        "head_rms_db": rms_db(samples[:window]),
        "seam_step_over_median": round(abs(samples[0] - samples[-1]) / median, 2),
    }


def measure(entry, out):
    integrated, peak = loudness(out)
    entry["duration_seconds"] = round(duration_s(out), 3)
    entry["measured_lufs"] = round(integrated, 1) if integrated is not None else None
    entry["true_peak_dbtp"] = round(peak, 1) if peak is not None else None
    entry["max_volume_db"] = max_volume_db(out)
    entry["bytes"] = out.stat().st_size
    entry["high_share_db"] = high_share_db(out)
    if entry["kind"] == "bed":
        entry["seam"] = seam_check(out)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--max-calls", type=int, required=True,
                        help="the most generation calls this run may make")
    parser.add_argument("--only", default="", help="comma-separated ids")
    parser.add_argument("--process-only", action="store_true")
    options = parser.parse_args()
    manifest = json.loads(SOURCE_MANIFEST.read_text(encoding="utf-8"))
    only = set(filter(None, options.only.split(",")))
    RAW.mkdir(parents=True, exist_ok=True)
    key = None
    made = 0

    def save():
        SOURCE_MANIFEST.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8",
                                   newline="\n")

    for entry in manifest["files"]:
        if only and entry["id"] not in only:
            continue
        raw = RAW / f"{entry['id']}.mp3"
        if not raw.is_file() and not options.process_only and "status" not in entry:
            if made >= options.max_calls:
                print(f"call limit reached before {entry['id']}")
                break
            key = key or credential()
            audio, failure = generate(key, entry)
            made += 1
            manifest["calls"]["sound_generation"] += 1
            if failure:
                entry["status"] = f"failed: {failure}"
                print(f"{entry['id']}: {entry['status']}")
                save()
                continue
            raw.write_bytes(audio)
        if not raw.is_file():
            continue
        out = AUDIO / entry["file"]
        out.parent.mkdir(parents=True, exist_ok=True)
        processed = process_bed(raw, entry, out) if entry["kind"] == "bed" else \
            process_one_shot(raw, entry, out)
        if not processed:
            entry["status"] = "failed: post-processing"
            print(f"{entry['id']}: post-processing failed")
            save()
            continue
        entry.pop("status", None)
        measure(entry, out)
        print(f"{entry['id']}: {entry['duration_seconds']} s {entry['measured_lufs']} LUFS"
              + (f" seam {entry['seam']}" if "seam" in entry else ""))
        save()
    print(f"calls this run: {made}; total recorded: {manifest['calls']['sound_generation']}")


if __name__ == "__main__":
    main()
