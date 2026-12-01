"""Package a real StoatMC terrain export and user-supplied textures for StoatOS.

Host tooling only. No textures or generated worlds are committed. Missing
resources fail explicitly; this does not replace block textures with invented art.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct

from PIL import Image


def resource_path(root: Path, kind: str, key: str, extension: str) -> Path:
    namespace, sep, path = key.partition(":")
    if not sep:
        namespace, path = "minecraft", namespace
    if namespace != "minecraft" or ".." in Path(path).parts or Path(path).is_absolute():
        raise ValueError(f"unsupported resource path: {key}")
    return root / "assets" / namespace / kind / (path + extension)


def model(root: Path, key: str, seen: tuple[str, ...] = ()) -> dict:
    if key in seen or len(seen) > 32:
        raise ValueError(f"cyclic model: {key}")
    data = json.loads(resource_path(root, "models", key, ".json").read_text())
    result = model(root, data["parent"], seen + (key,)) if "parent" in data else {}
    result["textures"] = {**result.get("textures", {}), **data.get("textures", {})}
    if "elements" in data:
        result["elements"] = data["elements"]
    return result


def resolve_texture(textures: dict, reference: str) -> str:
    seen = set()
    while reference.startswith("#"):
        if reference in seen:
            raise ValueError(f"cyclic texture: {reference}")
        seen.add(reference)
        reference = textures[reference[1:]]
    return reference


def block_faces(root: Path, state: dict) -> tuple[list[str], list[str]]:
    if state["air"]:
        return [], []
    if state["fluid"]:
        name = state["name"].split(":")[1]
        if name not in {"water", "lava"}:
            raise ValueError(f"unhandled fluid {state['name']}")
        return [f"minecraft:block/{name}_still"] * 3, ["opaque first animation frame; fluid geometry pending"]
    data = json.loads(resource_path(root, "blockstates", state["name"], ".json").read_text())
    candidates = []
    for condition, value in data.get("variants", {}).items():
        if not condition or all(state["properties"].get(k) == v for k, v in (item.split("=", 1) for item in condition.split(","))):
            candidates.append(value)
    if not candidates:
        raise ValueError(f"no supported model variant for {state}")
    variant = candidates[0]
    limitations = []
    if isinstance(variant, list):
        if len(variant) > 1:
            limitations.append("first weighted model variant; position-dependent selection pending")
        variant = variant[0]
    if variant.get("x", 0) or variant.get("y", 0):
        limitations.append("model rotation pending")
    baked = model(root, variant["model"])
    faces = {}
    for element in baked.get("elements", []):
        if element["from"] != [0, 0, 0] or element["to"] != [16, 16, 16]:
            limitations.append("noncube block shape pending")
        for face, info in element.get("faces", {}).items():
            if face in faces:
                limitations.append("model face overlays pending")
                continue
            if "tintindex" in info:
                limitations.append("biome tint pending")
            faces[face] = resolve_texture(baked["textures"], info["texture"])
    if not all(face in faces for face in ["up", "north", "down"]):
        raise ValueError(f"model lacks the initial backend's cube faces: {state['name']}")
    return [faces[face] for face in ["up", "north", "down"]], sorted(set(limitations))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--resources", type=Path, default=Path("horizon-source/.local/horizon-client/26.3"))
    parser.add_argument("--world", type=Path, default=Path("build/stoatmc-export/world.bin"))
    parser.add_argument("--output", type=Path, default=Path("build/stoatmc-assets"))
    args = parser.parse_args()
    metadata = json.loads(args.world.with_suffix(".json").read_text())
    if metadata["format"] != "TMCWLD05":
        raise ValueError("incorrect world export format")
    result = bytearray(b"TMCTEX05" + struct.pack("<I", len(metadata["palette"])))
    records = []
    for state in metadata["palette"]:
        keys, limitations = block_faces(args.resources, state)
        result += struct.pack("<I", state["id"])
        for key in keys or [None] * 3:
            if key is None:
                result += bytes(16 * 16 * 4)
                continue
            path = resource_path(args.resources, "textures", key, ".png")
            with Image.open(path) as original:
                if original.width != 16:
                    raise ValueError(f"texture size {original.size} unsupported: {path}")
                frame = original.convert("RGBA").crop((0, 0, 16, 16))
                for r, g, b, a in frame.getdata():
                    result += struct.pack("<I", a << 24 | r << 16 | g << 8 | b)
            if not any(r.get("path") == str(path) for r in records):
                records.append({"path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
        records.append({"state_id": state["id"], "name": state["name"], "textures": keys, "limitations": limitations})
    args.output.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(args.world, args.output / "world.bin")
    shutil.copyfile(args.world.parent / "core-oracle.bin", args.output / "core-oracle.bin")
    (args.output / "textures.bin").write_bytes(result)
    (args.output / "scene.json").write_text(json.dumps(metadata, indent=2) + "\n")
    manifest = {
        "scope": "Actual original-generator blocks and supplied texture pixels. Initial native CPU scene backend; not the complete game.",
        "source_world_sha256": hashlib.sha256(args.world.read_bytes()).hexdigest(),
        "texture_pack_sha256": hashlib.sha256(result).hexdigest(),
        "state_hash": metadata["state_hash"],
        "resources": records,
    }
    (args.output / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Packaged {len(metadata['palette'])} real block states, {len(result)} texture bytes -> {args.output}")


if __name__ == "__main__":
    main()
