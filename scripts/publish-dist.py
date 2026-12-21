#!/usr/bin/env python3
"""Builds the GitHub `dist` branch payload for 4Cord's updater.

Layout (each channel's root is the site the launcher and runtime read):
  version.json                         loader version + CRC-32s
  plugins/phoenix-windows-x86_64.dll   the loader
  plugins/fourcord-windows-x86_64.exe  the launcher, beside the manifest that
                                       lists its CRC-32 (also in the release)
  prerelease/...                       the same for the prerelease channel
  previous/...                         the release before this one (rollback)

Manual rollback (no client reads `previous/`; it is only a known-good copy):
  1. Check out the `dist` branch.
  2. Copy `previous/plugins/phoenix-windows-x86_64.dll` over
     `plugins/` and `prerelease/plugins/`, and set `"loader"` and
     `"loader_crcs"` in `version.json` and `prerelease/version.json` to the
     values in `previous/version.json`. Leave `launcher_crcs` and the launcher
     alone: older launchers download the exe from the GitHub release, which
     still holds the current one, and verify it against `launcher_crcs`.
  3. Commit and push `dist` (not force: keep `previous/`).
  Effect: launchers with auto-update on install the older loader on their
  next start (they take any loader version that differs from theirs). The
  in-app updater only offers strictly newer loaders, so it doesn't push the
  rollback, and installs with auto-update off keep the bad loader until the
  user repairs. The next push to main overwrites `dist` again, so land the
  fix (a revert gets a newer version) before that.
"""

import argparse
import json
import re
import shutil
import sys
import zlib
from pathlib import Path

VERSION_RE = re.compile(rb"phoenix-version:([0-9A-Za-z._-]+);")
LOADER_ASSET = "phoenix-windows-x86_64.dll"
LAUNCHER_ASSET = "fourcord-windows-x86_64.exe"


def crc32_file(path: Path) -> int:
    return zlib.crc32(path.read_bytes()) & 0xFFFFFFFF


def extract_loader_version(dll_path: Path) -> str:
    data = dll_path.read_bytes()
    match = VERSION_RE.search(data)
    if not match:
        raise RuntimeError(f"Could not find phoenix-version marker in {dll_path}")
    return match.group(1).decode("ascii")


def keep_previous(current: Path, dest: Path, loader_version: str) -> None:
    """Copies the release `current` (a dist checkout) serves into `dest`.

    When `current` already serves `loader_version` (a re-run of the same
    commit), its own `previous/` is carried forward instead, so a re-run never
    replaces the rollback copy with the build it would roll back from.
    Anything missing is skipped: the first run has no dist branch, and dist
    branches from before this change carry no launcher.
    """
    source = current
    manifest = source / "version.json"
    try:
        listed = json.loads(manifest.read_text(encoding="utf-8")).get("loader")
    except (OSError, ValueError) as err:
        print(f"No previous release kept ({manifest}: {err}).")
        return
    if listed == loader_version:
        source = current / "previous"
        manifest = source / "version.json"
        if not manifest.is_file():
            print("No previous release kept (dist already serves this build).")
            return
    dll = source / "plugins" / LOADER_ASSET
    if not dll.is_file():
        print(f"No previous release kept ({dll} is missing).")
        return
    (dest / "plugins").mkdir(parents=True)
    shutil.copy2(manifest, dest / "version.json")
    shutil.copy2(dll, dest / "plugins" / LOADER_ASSET)
    exe = source / "plugins" / LAUNCHER_ASSET
    if exe.is_file():
        shutil.copy2(exe, dest / "plugins" / LAUNCHER_ASSET)
    kept = json.loads(manifest.read_text(encoding="utf-8")).get("loader")
    print(f"Kept previous loader {kept} in previous/.")


def publish_prerelease(args: argparse.Namespace, loader_version: str) -> int:
    """Rewrites only `prerelease/` of the current dist checkout into `--out`.

    Stable's root and `previous/` are copied verbatim, so a prerelease run never
    changes what the stable channel serves. A real prerelease build carries
    `-pre.<run>` in its version; one without it is refused as a mistake.
    """
    if args.previous is None or not (args.previous / "version.json").is_file():
        print("--prerelease needs --previous with an existing dist (publish stable first).", file=sys.stderr)
        return 1
    if "-pre." not in loader_version:
        print(f"{loader_version} is not a prerelease build (no -pre.<run>).", file=sys.stderr)
        return 1
    if args.out.exists():
        shutil.rmtree(args.out)
    shutil.copytree(args.previous, args.out, ignore=shutil.ignore_patterns(".git"))
    prerelease = args.out / "prerelease"
    if prerelease.exists():
        shutil.rmtree(prerelease)
    plugins_out = prerelease / "plugins"
    plugins_out.mkdir(parents=True)
    shutil.copy2(args.dll, plugins_out / LOADER_ASSET)
    shutil.copy2(args.exe, plugins_out / LAUNCHER_ASSET)
    version_json = json.loads((args.previous / "version.json").read_text(encoding="utf-8"))
    version_json["loader"] = loader_version
    version_json["loader_crcs"] = {LOADER_ASSET: crc32_file(args.dll)}
    version_json["launcher_crcs"] = {LAUNCHER_ASSET: crc32_file(args.exe)}
    (prerelease / "version.json").write_text(json.dumps(version_json, indent=2) + "\n", encoding="utf-8")
    (prerelease / "discord.json").write_text("{}\n", encoding="utf-8")
    print(f"Published 4Cord prerelease loader {loader_version} to prerelease/ only.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dll", required=True, type=Path, help="Path to FourCord.dll")
    parser.add_argument("--exe", required=True, type=Path, help="Path to FourCord.exe")
    parser.add_argument("--out", required=True, type=Path, help="Output directory for dist branch")
    parser.add_argument(
        "--previous",
        type=Path,
        help="Checkout of the current dist branch, kept as previous/ (skipped when missing)",
    )
    parser.add_argument(
        "--prerelease",
        action="store_true",
        help="Keep --previous as is and replace only prerelease/ (stable is untouched)",
    )
    args = parser.parse_args()

    loader_version = extract_loader_version(args.dll)

    if args.prerelease:
        return publish_prerelease(args, loader_version)

    if args.out.exists():
        shutil.rmtree(args.out)
    plugins_out = args.out / "plugins"
    plugins_out.mkdir(parents=True, exist_ok=True)

    shutil.copy2(args.dll, plugins_out / LOADER_ASSET)
    # The launcher sits beside the manifest that lists its CRC-32, so the
    # launcher and runtime fetch it from the same source they verify against.
    shutil.copy2(args.exe, plugins_out / LAUNCHER_ASSET)

    # 4Cord's own plugins (official-plugins/) are no longer published here:
    # the client reads official-plugins/index.json and the plugin files from
    # the `main` branch, so a plugin changes with a push and no release. The
    # empty lists keep version.json's layout for the updater.
    js_plugins: dict[str, int] = {}
    plugin_versions: dict[str, str] = {}

    version_json = {
        "loader": loader_version,
        "loader_crcs": {
            LOADER_ASSET: crc32_file(args.dll),
        },
        "launcher_crcs": {
            LAUNCHER_ASSET: crc32_file(args.exe),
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

    if args.previous is not None:
        keep_previous(args.previous, args.out / "previous", loader_version)

    print(f"Published 4Cord loader {loader_version} with {len(js_plugins)} official plugins.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
