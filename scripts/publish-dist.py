#!/usr/bin/env python3
"""Builds the GitHub `dist` branch payload for FourCord's updater and plugin catalog."""

import argparse
import json
import os
import re
import shutil
import sys
import zlib
from pathlib import Path

WINDOWS_TARGETS = {"desktop", "windows", "windows-x86", "windows-x86_64"}
VERSION_RE = re.compile(rb"phoenix-version:([0-9A-Za-z._-]+);")


def crc32_file(path: Path) -> int:
    return zlib.crc32(path.read_bytes()) & 0xFFFFFFFF


def extract_loader_version(dll_path: Path) -> str:
    data = dll_path.read_bytes()
    match = VERSION_RE.search(data)
    if not match:
        raise RuntimeError(f"Could not find phoenix-version marker in {dll_path}")
    return match.group(1).decode("ascii")


def is_windows_plugin(platform) -> bool:
    if platform is None:
        return True
    if isinstance(platform, str):
        return platform in WINDOWS_TARGETS
    if isinstance(platform, list):
        return any(entry in WINDOWS_TARGETS for entry in platform)
    return False


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dll", required=True, type=Path, help="Path to FourCord.dll")
    parser.add_argument("--exe", required=True, type=Path, help="Path to FourCord.exe")
    parser.add_argument("--plugins-dir", required=True, type=Path, help="Directory holding packed *.wasm files")
    parser.add_argument("--manifests", required=True, type=Path, help="JSONL output from plugin-pack")
    parser.add_argument("--out", required=True, type=Path, help="Output directory for dist branch")
    args = parser.parse_args()

    loader_version = extract_loader_version(args.dll)
    dll_crc = crc32_file(args.dll)
    exe_crc = crc32_file(args.exe)

    if args.out.exists():
        shutil.rmtree(args.out)
    plugins_out = args.out / "plugins"
    plugins_out.mkdir(parents=True, exist_ok=True)

    shutil.copy2(args.dll, plugins_out / "phoenix-windows-x86_64.dll")

    wasm_plugins: dict[str, int] = {}
    plugin_versions: dict[str, str] = {}
    index_entries: list[dict] = []

    for line_no, raw_line in enumerate(args.manifests.read_text(encoding="utf-8").splitlines(), start=1):
        line = raw_line.strip()
        if not line:
            continue
        record = json.loads(line)
        name = record["name"]
        manifest = record["manifest"]

        if name in {"example", "canary"} or manifest.get("unlisted"):
            continue
        platform = manifest.get("platform")
        if not is_windows_plugin(platform):
            continue

        wasm_src = args.plugins_dir / f"{name}.wasm"
        if not wasm_src.is_file():
            raise FileNotFoundError(f"Line {line_no}: missing packed plugin {wasm_src}")

        shutil.copy2(wasm_src, plugins_out / f"{name}.wasm")
        wasm_plugins[name] = crc32_file(wasm_src)
        plugin_versions[name] = manifest["version"]

        entry: dict = {
            "name": name,
            "description": manifest["description"],
            "format": "wasm",
        }
        if manifest.get("warning"):
            entry["warning"] = manifest["warning"]
        if platform is not None:
            entry["platform"] = platform
        index_entries.append(entry)

    index_entries.sort(key=lambda item: item["name"])

    version_json = {
        "loader": loader_version,
        "loader_crcs": {
            "phoenix-windows-x86_64.dll": dll_crc,
        },
        "launcher_crcs": {
            "fourcord-windows-x86_64.exe": exe_crc,
        },
        "plugins": {},
        "wasm_plugins": dict(sorted(wasm_plugins.items())),
        "plugin_versions": dict(sorted(plugin_versions.items())),
    }

    (args.out / "version.json").write_text(
        json.dumps(version_json, indent=2) + "\n",
        encoding="utf-8",
    )
    (plugins_out / "index.json").write_text(
        json.dumps(index_entries, indent=2) + "\n",
        encoding="utf-8",
    )
    (args.out / "discord.json").write_text("{}\n", encoding="utf-8")

    print(f"Published FourCord loader {loader_version} with {len(index_entries)} Windows WASM plugins.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
