#!/usr/bin/env python3
"""Package DLLs from the Cargo build and exercise its actual Windows test executable."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

DESKTOP = Path(__file__).resolve().parents[1] / 'desktop/src-tauri'
STAGE = DESKTOP / 'target/windows-package-runtime'


def records(path):
    return [json.loads(line) for line in path.read_text(encoding='utf-8-sig').splitlines() if line]


def one(items, label):
    if len(items) != 1:
        raise ValueError(f'Expected one {label}, found {items}')
    return items[0]


def stage(build):
    # The native crate installs CMake outputs here, independently of Cargo's
    # layout for final binaries and integration tests.
    producers = [Path(m['out_dir']) for m in build if m['reason'] == 'build-script-executed'
                 and '#transcribe-cpp-sys@' in m['package_id']]
    prefix = one(producers, 'transcribe-cpp-sys native build')
    manifest_path = one([p for lib in ['lib', 'lib64']
                         if (p := prefix / lib / 'transcribe-link.json').exists()], 'native manifest')
    manifest = json.loads(manifest_path.read_text())
    if not manifest['shared'] or not manifest['backend_dl'] or not manifest['module_dir']:
        raise ValueError('Windows GPU release needs the shared transcription runtime and backend modules.')
    native_files = set((prefix / 'bin').glob('*.dll')) | set((prefix / manifest['module_dir']).glob('*.dll'))
    native_names = {p.name.lower() for p in native_files}
    if not {'transcribe.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-vulkan.dll'} <= native_names or not any(
            name.startswith('ggml-cpu') for name in native_names):
        raise ValueError(f'Incomplete transcription runtime: {sorted(native_names)}')
    sherpa = Path(os.environ['SOLFLOW_GIGAAM_V4_SHERPA']) / 'lib'
    dlls = [*sorted(native_files), *sorted(sherpa.glob('*.dll')), DESKTOP / 'llama/lib/solflow_llama.dll']
    output_dlls = [Path(f) for m in build if m['reason'] == 'compiler-artifact'
                   and m['target']['name'] == 'solflow_lib' for f in m['filenames'] if f.endswith('.dll')]
    dlls.append(one(output_dlls, 'Sol Flow library'))
    with tempfile.TemporaryDirectory(dir=STAGE.parent) as tmp:
        new = Path(tmp) / 'stage'
        new.mkdir()
        for dll in dlls:
            if (new / dll.name).exists():
                raise ValueError(f'Duplicate release DLL: {dll.name}')
            shutil.copy2(dll, new / dll.name)
        if STAGE.exists():
            STAGE.rename(Path(tmp) / 'previous')
        new.rename(STAGE)
    print('Windows release DLLs:', ', '.join(sorted(p.name for p in STAGE.iterdir())), flush=True)


def test(build):
    tests = [Path(m['executable']) for m in build if m['reason'] == 'compiler-artifact' and
             m['target']['name'] == 'solflow_lib' and m['profile']['test'] and m.get('executable')]
    binary = one(tests, 'Sol Flow test executable')
    for dll in STAGE.glob('*.dll'):
        shutil.copy2(dll, binary.parent / dll.name)
    print(f'Running {binary} with the installer libraries', flush=True)
    subprocess.run([binary, '--test-threads=1'], check=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=['stage', 'test'])
    parser.add_argument('cargo_messages', type=Path)
    args = parser.parse_args()
    (stage if args.operation == 'stage' else test)(records(args.cargo_messages))
