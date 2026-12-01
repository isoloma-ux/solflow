#!/usr/bin/env python3
"""Catch a mismatched Android, desktop or update version before packaging."""
import json
import os
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def match(path, pattern):
    found = re.search(pattern, read(path), re.MULTILINE)
    if not found:
        raise SystemExit(f"Missing version information in {path}")
    return found.groups()


desktop = "desktop/src-tauri/"
android = "app-android/app/"
version = json.loads(read(desktop + "tauri.conf.json"))["version"]
gradle = android + "build.gradle.kts"
code, = match(gradle, r"^\s*versionCode\s*=\s*(\d+)$")
history_code, history_version = match(
    android + "src/main/java/com/handy/voice/MainActivity.kt",
    r'Triple\((\d+), "([\d.]+)", R\.string\.whatsnew_body_',
)
if history_code != code:
    raise SystemExit(f"Android version history is {history_code}, build is {code}")

sources = {
    "Android": match(gradle, r'^\s*versionName\s*=\s*"([^"]+)"$')[0],
    "desktop binary": match(desktop + "Cargo.toml", r'^version\s*=\s*"([^"]+)"$')[0],
    "desktop lock": match(desktop + "Cargo.lock", r'^name = "solflow"\nversion = "([^"]+)"$')[0],
    "desktop release notes": match("desktop/ui/index.html", r'data-whatsnew-version="([^"]+)"')[0],
    "Android release notes": history_version,
}
if os.environ.get("GITHUB_REF_TYPE") == "tag":
    sources["release tag"] = os.environ["GITHUB_REF_NAME"].removeprefix("v")
for source, actual in sources.items():
    if actual != version:
        raise SystemExit(f"{source} uses {actual}, expected {version}")
print(f"macOS, Windows and Android use {version} (Android build {code})")
