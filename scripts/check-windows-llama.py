#!/usr/bin/env python3
"""Verify the Windows x64 summary DLL before it enters the installer."""
import argparse
import ctypes
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


def check_cache(path):
    flags = dict(re.findall(r"^(GGML_\w+):BOOL=(\S+)", path.read_text(encoding="utf-8"), re.M))
    for key, expected in (("GGML_NATIVE", "OFF"), ("GGML_AVX2", "ON"), ("GGML_AVX512", "OFF")):
        if flags.get(key) != expected:
            raise SystemExit(f"Expected {key}={expected} in {path}, got {flags.get(key)}")
    for key, value in flags.items():
        if key.startswith(("GGML_AVX512", "GGML_AMX_", "GGML_AVX_VNNI")) and value != "OFF":
            raise SystemExit(f"Nonportable CPU flag in {path}: {key}={value}")


def find_objdump():
    command = shutil.which("llvm-objdump")
    if command:
        return command
    if sys.platform == "darwin":
        return "/usr/bin/objdump"  # Apple LLVM
    llvm = Path(os.environ.get("ProgramFiles", r"C:\Program Files")) / "LLVM/bin/llvm-objdump.exe"
    if llvm.is_file():
        return str(llvm)
    raise SystemExit("Install LLVM or pass --objdump with the path to llvm-objdump.")


def check_code(dll, objdump):
    # Restrict to decoded instructions in .text. The DLL also contains large
    # blobs of Vulkan shaders and feature names that are not host CPU code.
    code = subprocess.check_output(
        [objdump, "-d", "--section=.text", "--no-show-raw-insn", "-M", "intel", str(dll)],
        timeout=120,
    )
    if b"file format coff-x86-64" not in code or not re.search(rb"^\s*[0-9a-f]+:\s+\w", code, re.M):
        raise SystemExit("Expected nonempty LLVM disassembly of an x64 Windows DLL.")
    # Match vector/mask operands only, not symbol names or trailing comments.
    # Static GGML has no per-CPU dispatch here. A capable CI host alone cannot
    # expose an unsupported instruction in a build intended for AVX2 machines.
    pattern = rb"^[ \t]*[0-9a-f]+:[ \t]+[vk]\w+[ \t]+[^<#;\r\n]*?\b(?:zmm(?:[12]?\d|3[01])|k[0-7])\b"
    first = re.search(pattern, code, re.M | re.I)
    if first:
        raise SystemExit(f"AVX-512 register in {dll.name}: {first.group().decode('ascii', 'replace')}")
    print(f"{dll.name}: x64 .text has no decoded ZMM or mask register operands.")


def probe(dll):
    # This entry point enumerates backends without a model, app or user files.
    # The CI runner has a Vulkan SDK but may not have a system GPU driver.
    # Python's DLL loader does not consult the PATH set by the build step.
    sdk = os.environ.get("VULKAN_SDK")
    if sdk and (Path(sdk) / "Bin").is_dir():
        with os.add_dll_directory(str(Path(sdk) / "Bin")):
            library = ctypes.CDLL(str(dll))
    else:
        library = ctypes.CDLL(str(dll))
    devices = library.sf_llm_devices
    devices.argtypes = [ctypes.POINTER(ctypes.c_char), ctypes.c_int]
    devices.restype = ctypes.c_int
    buf = ctypes.create_string_buffer(1024)
    n = devices(buf, len(buf))
    if not 0 < n < len(buf) or n != len(buf.value):
        raise SystemExit("sf_llm_devices returned an invalid device list.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dll", type=Path)
    parser.add_argument("--cache", type=Path, help="CMakeCache.txt for this build")
    parser.add_argument("--objdump", help="Path to llvm-objdump")
    parser.add_argument("--probe", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    dll = args.dll.resolve(strict=True)
    if args.probe:
        return probe(dll)
    if args.cache:
        check_cache(args.cache)
    check_code(dll, args.objdump or find_objdump())
    if sys.platform != "win32":
        print("Skipped native initialization outside Windows.")
        return
    # Isolate native faults and time out hung backends, including driver init.
    result = subprocess.run(
        [sys.executable, "-I", str(Path(__file__).resolve()), str(dll), "--probe"], timeout=45
    )
    if result.returncode:
        raise SystemExit(f"sf_llm_devices failed: 0x{result.returncode & 0xFFFFFFFF:08X}")
    print("sf_llm_devices initialized successfully.")


if __name__ == "__main__":
    main()
