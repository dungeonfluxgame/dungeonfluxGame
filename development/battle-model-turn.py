"""Turn a generated battle model about its up axis so it faces +Z, the way riggers expect.

Tripo returns figures facing +X; Meshy's rigging wants them facing +Z. This bakes a turn
about Y into every mesh's POSITION and NORMAL data (tightly packed float32, as Tripo writes
it) and updates their bounds, so the file needs no node transform.

    py -3 development/battle-model-turn.py --glb IN.glb --out OUT.glb --degrees -90
"""

import argparse
import json
import math
import struct
import sys
from array import array

GLB_MAGIC = 0x46546C67
JSON_CHUNK = 0x4E4F534A
FLOAT32 = 5126


def turn(source: bytes, degrees: float) -> bytes:
    magic, _version, _length = struct.unpack_from("<III", source, 0)
    if magic != GLB_MAGIC:
        raise ValueError("not a binary glTF file")
    json_length, json_type = struct.unpack_from("<II", source, 12)
    if json_type != JSON_CHUNK:
        raise ValueError("the first GLB chunk is not JSON")
    gltf = json.loads(source[20 : 20 + json_length])
    binary_start = 20 + json_length + 8
    output = bytearray(source)
    cos, sin = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
    turned = set()
    for mesh in gltf["meshes"]:
        for primitive in mesh["primitives"]:
            for attribute in ("POSITION", "NORMAL"):
                index = primitive["attributes"].get(attribute)
                if index is None or index in turned:
                    continue
                turned.add(index)
                accessor = gltf["accessors"][index]
                view = gltf["bufferViews"][accessor["bufferView"]]
                if accessor["componentType"] != FLOAT32 or view.get("byteStride", 12) != 12:
                    raise ValueError(f"{attribute} is not tightly packed float32 VEC3")
                start = binary_start + view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
                values = array("f")
                values.frombytes(bytes(output[start : start + accessor["count"] * 12]))
                for i in range(0, len(values), 3):
                    x, z = values[i], values[i + 2]
                    values[i], values[i + 2] = x * cos + z * sin, -x * sin + z * cos
                output[start : start + len(values) * 4] = values.tobytes()
                accessor["min"] = [min(values[axis::3]) for axis in range(3)]
                accessor["max"] = [max(values[axis::3]) for axis in range(3)]
    text = json.dumps(gltf, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    rest = bytes(output[20 + json_length :])
    header = struct.pack("<III", GLB_MAGIC, 2, 12 + 8 + len(text) + len(rest))
    return header + struct.pack("<II", len(text), JSON_CHUNK) + text + rest


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--glb", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--degrees", type=float, required=True, help="turn about +Y")
    args = parser.parse_args()
    with open(args.glb, "rb") as handle:
        source = handle.read()
    with open(args.out, "wb") as handle:
        handle.write(turn(source, args.degrees))
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
