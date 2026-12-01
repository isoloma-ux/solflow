#!/usr/bin/env python3
"""Test the media downloader, or use --install DIR / --fetch DIR URL with isolated data."""
import argparse
import os
from pathlib import Path
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
modes = parser.add_mutually_exclusive_group()
modes.add_argument('--install', type=Path, metavar='DIR')
modes.add_argument('--fetch', nargs=2, metavar=('DIR', 'URL'))
args = parser.parse_args()
arguments = []
if args.install:
    arguments = ['--install', str(args.install.resolve())]
elif args.fetch:
    arguments = ['--fetch', str(Path(args.fetch[0]).resolve()), args.fetch[1]]

desktop = Path(__file__).resolve().parents[1] / 'desktop/src-tauri'
command = ['cargo', 'run' if arguments else 'test', '--locked', '--release',
           '--example', 'media_import_check']
env = os.environ.copy()
if env.get('SOLFLOW_GIGAAM_V4_SHERPA'):
    command += ['--features', 'gpu,gigaam-v4' if os.name == 'nt' else 'gigaam-v4']
else:
    command.append('--no-default-features')
if os.name == 'nt':
    libdirs = [desktop / 'target/windows-package-runtime', desktop / 'target/release', desktop / 'sherpa-v4/lib', desktop / 'llama/lib']
    env['PATH'] = os.pathsep.join([*map(str, libdirs), env['PATH']])
subprocess.run([*command, '--', *(arguments or ['--test-threads=1'])], cwd=desktop, env=env, check=True)
