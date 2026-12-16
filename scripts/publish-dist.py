#!/usr/bin/env python3
"""Builds the GitHub `dist` branch payload for 4Cord's updater and its own plugins."""

import argparse
import json
import re
import shutil
import sys
import zlib
from pathlib import Path

VERSION_RE = re.compile(rb"phoenix-version:([0-9A-Za-z._-]+);")
OFFICIAL_DIR = Path(__file__).resolve().parent.parent / "official-plugins"


def crc32_file(path: Path) -> int:
    return zlib.crc32(path.read_bytes()) & 0xFFFFFFFF


def extract_loader_version(dll_path: Path) -> str:
    data = dll_path.read_bytes()
    match = VERSION_RE.search(data)
    if not match:
        raise RuntimeError(f"Could not find phoenix-version marker in {dll_path}")
    return match.group(1).decode("ascii")


def header_version(source: Path) -> str:
    """The `// @version` line from the comment block a plugin opens with."""
    for line in source.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line:
            continue
        if not line.startswith("//"):
            break
        tag = line[2:].strip()
        if tag.startswith("@version "):
            return tag[len("@version "):].strip()
    raise ValueError(f"{source}: missing // @version")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dll", required=True, type=Path, help="Path to FourCord.dll")
    parser.add_argument("--exe", required=True, type=Path, help="Path to FourCord.exe")
    parser.add_argument("--out", required=True, type=Path, help="Output directory for dist branch")
    args = parser.parse_args()

    loader_version = extract_loader_version(args.dll)

    if args.out.exists():
        shutil.rmtree(args.out)
    plugins_out = args.out / "plugins"
    plugins_out.mkdir(parents=True, exist_ok=True)

    shutil.copy2(args.dll, plugins_out / "phoenix-windows-x86_64.dll")

    # 4Cord's own plugins (official-plugins/*.js), which the Plugins tab
    # downloads from here when one is first switched on and the updater keeps
    # current by CRC-32 and version.
    js_plugins: dict[str, int] = {}
    plugin_versions: dict[str, str] = {}
    for source in sorted(OFFICIAL_DIR.glob("*.js")):
        name = source.stem
        plugin_versions[name] = header_version(source)
        shutil.copy2(source, plugins_out / source.name)
        js_plugins[name] = crc32_file(source)

    version_json = {
        "loader": loader_version,
        "loader_crcs": {
            "phoenix-windows-x86_64.dll": crc32_file(args.dll),
        },
        "launcher_crcs": {
            "fourcord-windows-x86_64.exe": crc32_file(args.exe),
        },
        "plugins": js_plugins,
        "wasm_plugins": {},
        "plugin_versions": plugin_versions,
    }

    (args.out / "version.json").write_text(
        json.dumps(version_json, indent=2) + "\n",
        encoding="utf-8",
    )
    (args.out / "discord.json").write_text("{}\n", encoding="utf-8")

    # There is no separate prerelease branch yet, so the prerelease channel
    # serves the same build. Without this, an install switched to it in the
    # Updater tab (or `--channel prerelease`) would find no version.json.
    prerelease = args.out / "prerelease"
    prerelease.mkdir()
    shutil.copytree(plugins_out, prerelease / "plugins")
    shutil.copy2(args.out / "version.json", prerelease / "version.json")
    shutil.copy2(args.out / "discord.json", prerelease / "discord.json")

    print(f"Published 4Cord loader {loader_version} with {len(js_plugins)} official plugins.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
