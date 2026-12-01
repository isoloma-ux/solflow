#!/usr/bin/env python3
"""Prepare the pinned desktop diarizer, model and redistribution notices for Tauri."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[1]
RUNTIME = 'nemo-speech-0.3.0-macos-aarch64-metal'
ARCHIVE_SHA = '2b972ed8b5dba07492212acf8cb75cbf34ecb141198ffa1997febe84b7c4d9ed'
MODEL = 'Nemotron-3-Diarization.q8_0.gguf'
MODEL_SHA = '08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1'
MODEL_REV = 'f667ed73aee57d40cc39428eb768b4fd87a0a29e'
RUNTIME_URL = f'https://github.com/NVIDIA/NeMo-Speech.cpp/releases/download/v0.3.0/{RUNTIME}.tar.gz'
MODEL_URL = f'https://huggingface.co/nvidia/Nemotron-3-Diarization/resolve/{MODEL_REV}/{MODEL}'


def verify(path, expected):
    digest = hashlib.sha256()
    with path.open('rb') as file:
        for chunk in iter(lambda: file.read(1024 * 1024), b''):
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f'Unexpected SHA-256 for {path}')


def download(url, destination):
    subprocess.run(['curl.exe' if os.name == 'nt' else 'curl',
                    '--fail', '--location', '--silent', '--show-error', '--retry', '3',
                    '--output', str(destination), url], check=True)
    return destination


def copy_dependencies(executable, source_libs, frameworks):
    """Copy the transitive, relocatable library set under its actual load names."""
    pending = [executable]
    while pending:
        binary = pending.pop()
        listing = subprocess.check_output(['/usr/bin/otool', '-L', binary], text=True)
        for line in listing.splitlines()[1:]:
            install_name = line.strip().split(' (compatibility version', 1)[0]
            if install_name.startswith(('/System/Library/', '/usr/lib/')):
                continue
            if not install_name.startswith('@rpath/'):
                raise ValueError(f'Unexpected dependency in {binary}: {install_name}')
            name = install_name.removeprefix('@rpath/')
            if Path(name).name != name:
                raise ValueError(f'Unexpected library name: {name}')
            destination = frameworks / name
            if not destination.exists():
                shutil.copy2(source_libs / name, destination)
                pending.append(destination)


def stage_macos(archive, scratch, stage, identity):
    subprocess.run(['/usr/bin/tar', '-xzf', archive, '-C', scratch], check=True)
    runtime = scratch / RUNTIME
    contents = stage / 'Contents'
    helper = contents / 'MacOS' / 'solflow-nemotron'
    frameworks = contents / 'Frameworks'
    resources = contents / 'Resources' / 'nemotron'
    for folder in (helper.parent, frameworks, resources):
        folder.mkdir(parents=True)
    shutil.copy2(runtime / 'bin/nemo-speech', helper)
    copy_dependencies(helper, runtime / 'lib', frameworks)
    subprocess.run(['/usr/bin/install_name_tool', '-rpath', '@loader_path/../lib',
                    '@loader_path/../Frameworks', helper], check=True)
    signature = ['/usr/bin/codesign', '--force', '--sign', identity]
    if identity != '-':
        signature += ['--options', 'runtime', '--entitlements',
                      str(ROOT / 'desktop/src-tauri/nemotron-helper.plist')]
    subprocess.run([*signature, helper], check=True)
    version = subprocess.check_output([helper, '--version'], text=True).strip()
    if version != 'nemo-speech 0.3.0':
        raise ValueError(f'Unexpected staged helper version: {version}')

    return runtime, resources


def stage_windows(archive, scratch, stage):
    with zipfile.ZipFile(archive) as zipped:
        zipped.extractall(scratch)
    runtime = scratch / WINDOWS_RUNTIME
    binaries = runtime / 'bin'
    helper = binaries / 'nemo-speech.exe'
    if not helper.is_file() or not list(binaries.glob('*.dll')):
        raise ValueError('Incomplete Windows Nemotron CPU runtime.')
    (stage / 'bin').mkdir(parents=True)
    for binary in [helper, *binaries.glob('*.dll')]:
        shutil.copy2(binary, stage / 'bin' / binary.name)
    return runtime, stage


WINDOWS_RUNTIME = 'nemo-speech-0.3.0-windows-x86_64-cpu'
WINDOWS_SHA = '4ed9740e361e4653f56c3dce7d1e81883a1c8b831c1bd7d01567fff1130b5b05'
WINDOWS_URL = f'https://github.com/NVIDIA/NeMo-Speech.cpp/releases/download/v0.3.0/{WINDOWS_RUNTIME}.zip'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--platform', required=True, choices=['windows', 'macos'])
    parser.add_argument('--archive', type=Path, help='Previously downloaded official runtime')
    parser.add_argument('--model', type=Path, help='Previously downloaded Q8 GGUF')
    parser.add_argument('--sign-identity', default='-', help='macOS helper signing identity')
    parser.add_argument('--output', type=Path, default=ROOT / 'desktop/src-tauri/nemotron')
    args = parser.parse_args()
    if args.output.exists() and args.output != ROOT / 'desktop/src-tauri/nemotron':
        parser.error('Use a new custom output directory.')
    mac = args.platform == 'macos'
    with tempfile.TemporaryDirectory(dir=args.output.parent) as work:
        scratch = Path(work).resolve()
        archive = (args.archive or download(RUNTIME_URL if mac else WINDOWS_URL, scratch / 'runtime')).resolve()
        model = args.model or download(MODEL_URL, scratch / MODEL)
        verify(archive, ARCHIVE_SHA if mac else WINDOWS_SHA)
        verify(model, MODEL_SHA)
        stage = scratch / 'stage'
        runtime, resources = (stage_macos(archive, scratch, stage, args.sign_identity)
                              if mac else stage_windows(archive, scratch, stage))
        shutil.copy2(model, resources / MODEL)
        licenses = resources / 'licenses'
        shutil.copytree(runtime / 'share/licenses/nemo-speech', licenses / 'nemo-speech')
        model_notice = ROOT / 'native/licenses/Nemotron-3-Diarization.txt'
        shutil.copy2(model_notice, licenses / model_notice.name)
        if args.output.exists():
            args.output.rename(scratch / 'old-stage')
        stage.rename(args.output)
    print(args.output)


if __name__ == '__main__':
    main()
