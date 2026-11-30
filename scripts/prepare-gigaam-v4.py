#!/usr/bin/env python3
"""Build the pinned Sherpa runtime used by Sol Flow's GigaAM v4 integration."""

import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SHERPA_REVISION = "fc5b49d9becc340ffc8ec5b54d6e5a530183479b"
SHERPA_SHA256 = "ed3ee00ae50f3cb8f3e1725a11105e8ccc4ff5164d5382ece264d5c351016e59"
SHERPA_URL = f"https://codeload.github.com/ai-babai/sherpa-onnx/tar.gz/{SHERPA_REVISION}"
ANDROID_LIBRARIES = ("libonnxruntime.so", "libsherpa-onnx-c-api.so", "libsherpa-onnx-jni.so")
WINDOWS_LIBRARIES = (
    "onnxruntime.dll", "onnxruntime.lib", "onnxruntime_providers_shared.dll",
    "sherpa-onnx-c-api.dll", "sherpa-onnx-c-api.lib",
)
MACOS_LIBRARIES = ("libonnxruntime.a", "libsherpa-onnx-c-api.a", "libsherpa-onnx-core.a")


def build_options(args):
    options = [
        "-DCMAKE_BUILD_TYPE=Release",
        "-DCMAKE_TLS_VERIFY=ON",
        "-DSHERPA_ONNX_USE_PRE_INSTALLED_ONNXRUNTIME_IF_AVAILABLE=OFF",
        "-DSHERPA_ONNX_ENABLE_C_API=ON",
        "-DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=ON",
        "-DSHERPA_ONNX_ENABLE_TTS=OFF",
        "-DSHERPA_ONNX_ENABLE_BINARY=OFF",
        "-DSHERPA_ONNX_ENABLE_GPU=OFF",
        "-DSHERPA_ONNX_ENABLE_DIRECTML=OFF",
        "-DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF",
        "-DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF",
        "-DSHERPA_ONNX_ENABLE_TESTS=OFF",
    ]
    if args.platform == "macos":
        return options + [
            "-DBUILD_SHARED_LIBS=OFF",
            "-DCMAKE_OSX_ARCHITECTURES=arm64",
            "-DCMAKE_OSX_DEPLOYMENT_TARGET=14.0",
        ]
    if args.platform == "windows":
        return options + ["-A", "x64", "-DBUILD_SHARED_LIBS=ON", "-DSHERPA_ONNX_USE_STATIC_CRT=OFF"]

    ndk = args.ndk or os.environ.get("ANDROID_NDK_HOME") or os.environ.get("ANDROID_NDK_ROOT")
    if not ndk:
        raise SystemExit("Pass --ndk or set ANDROID_NDK_HOME to the installed Android NDK.")
    toolchain = Path(ndk).resolve() / "build/cmake/android.toolchain.cmake"
    if not toolchain.is_file():
        raise SystemExit(f"Android NDK toolchain is missing: {toolchain}")
    options += [
        "-G", "Ninja",
        f"-DCMAKE_TOOLCHAIN_FILE={toolchain.as_posix()}",
        "-DANDROID_ABI=arm64-v8a",
        "-DANDROID_PLATFORM=android-26",
        "-DANDROID_STL=c++_shared",
        "-DBUILD_SHARED_LIBS=ON",
        "-DSHERPA_ONNX_ENABLE_JNI=ON",
    ]
    ninja = Path(args.cmake).parent / ("ninja.exe" if os.name == "nt" else "ninja")
    if ninja.parent != Path(".") and ninja.is_file():
        options.append(f"-DCMAKE_MAKE_PROGRAM={ninja.resolve().as_posix()}")
    return options


def stage_install(installed, destination, target):
    lib = installed / "lib"
    required = {"macos": MACOS_LIBRARIES, "windows": WINDOWS_LIBRARIES, "android": ANDROID_LIBRARIES}[target]
    for path in [installed / "include/sherpa-onnx/c-api/c-api.h", *(lib / name for name in required)]:
        if not path.is_file() or path.stat().st_size == 0:
            raise SystemExit(f"Sherpa build output is missing: {path}")

    with tempfile.TemporaryDirectory(prefix=".sherpa-v4-", dir=destination.parent) as temp:
        stage = Path(temp) / "stage"
        if target == "android":
            shutil.copytree(installed / "include", stage / "include")
            abi = stage / "arm64-v8a"
            abi.mkdir()
            # The APK supplies libc++_shared.so through its own NDK build.
            for name in ANDROID_LIBRARIES:
                shutil.copy2(lib / name, abi / name)
        else:
            shutil.copytree(installed, stage)
        if destination.exists():
            raise SystemExit(f"Stage directory already exists: {destination}")
        stage.rename(destination)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", required=True, choices=("macos", "windows", "android"))
    parser.add_argument("--output", type=Path, help="New directory for the staged runtime")
    parser.add_argument("--source-archive", type=Path, help="Local copy of the exact pinned Sherpa archive")
    parser.add_argument("--jobs", type=int, default=min(os.cpu_count() or 1, 4))
    parser.add_argument("--cmake", default="cmake")
    parser.add_argument("--ndk", type=Path, help="Android NDK directory for cross-compiling")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    host = {"macos": "Darwin", "windows": "Windows"}.get(args.platform)
    if host and platform.system() != host:
        parser.error(f"Building for {args.platform} requires a {host} host")

    default_dir = ROOT / ("app-android" if args.platform == "android" else "desktop/src-tauri")
    destination = (args.output or default_dir / "sherpa-v4").resolve()
    if destination.exists():
        parser.error(f"Stage directory already exists: {destination}")
    options = build_options(args)

    with tempfile.TemporaryDirectory(prefix="sf-") as temp:
        work = Path(temp)
        archive = args.source_archive.resolve() if args.source_archive else work / "sherpa.tar.gz"
        if args.source_archive is None:
            subprocess.run([
                "curl", "--fail", "--silent", "--show-error", "--location", "--retry", "4",
                "--connect-timeout", "20", "--max-time", "180", SHERPA_URL, "--output", str(archive),
            ], check=True)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != SHERPA_SHA256:
            raise SystemExit("The Sherpa archive does not match the pinned SHA-256.")

        if args.platform == "windows":
            # Examples in the pinned source contain Unix symlinks. The
            # Windows library build uses regular files and directories only.
            with tarfile.open(archive, "r:gz") as source_archive:
                source_archive.extractall(
                    work,
                    members=(item for item in source_archive if item.isfile() or item.isdir()),
                    filter="data",
                )
        else:
            subprocess.run([args.cmake, "-E", "tar", "xzf", str(archive)], cwd=work, check=True)
        source = work / "s"
        (work / f"sherpa-onnx-{SHERPA_REVISION}").rename(source)
        build = work / "b"
        installed = work / "install"
        # The pinned Sherpa CMake files select ONNX Runtime 1.28.2 and verify its archive hash.
        subprocess.run([args.cmake, "-S", str(source), "-B", str(build), *options], check=True)
        subprocess.run([
            args.cmake, "--build", str(build), "--config", "Release", "--parallel", str(args.jobs),
        ], check=True)
        subprocess.run([
            args.cmake, "--install", str(build), "--config", "Release", "--prefix", str(installed),
        ], check=True)
        destination.parent.mkdir(parents=True, exist_ok=True)
        stage_install(installed, destination, args.platform)
    print(f"Staged Sherpa {SHERPA_REVISION} for {args.platform} at {destination}")


if __name__ == "__main__":
    main()
