#!/usr/bin/env python3
"""Exercise the installed Nemotron helper and optionally the native GigaAM meeting pipeline."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
FIXTURE_URL = ('https://raw.githubusercontent.com/NVIDIA/NeMo-Speech.cpp/'
               '20999cc921d2b14aa58708f61756a8b2e787ba20/test_files/diar/ami_en2002d_2132.wav')
FIXTURE_SHA = 'f00f92e53115a4a6724aec0ddaf9c675df6d5fabd3a489b43fffe56ba52a3ae9'
MODEL = 'Nemotron-3-Diarization.q8_0.gguf'
MODEL_SHA = '08456d9e22cd9a323c0364d98375f3746d6e68507ebb705cd46438c534c7a3a1'


def check_file(path, expected):
    digest = hashlib.sha256()
    with path.open('rb') as file:
        for block in iter(lambda: file.read(1024 * 1024), b''):
            digest.update(block)
    if digest.hexdigest() != expected:
        raise ValueError(f'Unexpected SHA-256 for {path}')


def fetch(url, path):
    subprocess.run(['curl.exe' if os.name == 'nt' else 'curl', '--fail', '--location',
                    '--silent', '--show-error', '--retry', '3', '--output', path, url], check=True)


def test_native_speech(fixture, model_dir, app):
    manifest = json.loads((ROOT / 'models/gigaam-v4-streaming.json').read_text())
    model_dir.mkdir(exist_ok=True)
    for item in manifest['files']:
        path = model_dir / item['name']
        if not path.exists():
            fetch(item['url'], path)
        check_file(path, item['sha256'])
    environment = dict(os.environ, SOLFLOW_GIGAAM_TEST_MODELS=str(model_dir.resolve()),
                       SOLFLOW_GIGAAM_TEST_WAV=str(fixture.resolve()),
                       SOLFLOW_NEMOTRON_TEST_APP=str(app))
    features = 'gpu,gigaam-v4' if os.name == 'nt' else 'gigaam-v4'
    cargo = ['cargo', 'test', '--locked', '--lib', '--features', features]
    if os.name == 'nt':
        cargo.append('--release')
        desktop = ROOT / 'desktop/src-tauri'
        paths = [desktop / 'target/windows-package-runtime', desktop / 'sherpa-v4/lib', desktop / 'llama/lib', desktop / 'target/release']
        environment['PATH'] = os.pathsep.join([*map(str, paths), environment['PATH']])
    tests = ['meetings::v4::tests::native_meeting_preserves_every_token_and_time_order',
             'nemotron::tests::installed_bundle_recognizes_speakers_from_unicode_path']
    for test in tests:
        check = subprocess.run([*cargo, test, '--', '--exact', '--ignored', '--nocapture'],
                               stdout=subprocess.PIPE, text=True, env=environment,
                               cwd=ROOT / 'desktop/src-tauri', check=True)
        print(check.stdout)
        if '1 passed' not in check.stdout:
            raise ValueError(f'Native speech test did not run: {test}')



def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--installed', type=Path, required=True)
    parser.add_argument('--fixture', type=Path)
    parser.add_argument('--test-gigaam', action='store_true')
    parser.add_argument('--models', type=Path, help='Existing pinned GigaAM test models')
    args = parser.parse_args()
    installed = args.installed.resolve()
    if os.name == 'nt':
        model_dir = installed / 'nemotron'
        helper = model_dir / 'bin/nemo-speech.exe'
    else:
        model_dir = installed / 'Contents/Resources/nemotron'
        helper = installed / 'Contents/MacOS/solflow-nemotron'
    check_file(model_dir / MODEL, MODEL_SHA)
    for notice in ['Nemotron-3-Diarization.txt', 'nemo-speech/LICENSE', 'nemo-speech/THIRD_PARTY_NOTICES.md']:
        if not (model_dir / 'licenses' / notice).is_file():
            raise ValueError(f'Missing installed license: {notice}')
    with tempfile.TemporaryDirectory() as temporary:
        scratch = Path(temporary)
        fixture = args.fixture or scratch / 'meeting.wav'
        if not args.fixture:
            fetch(FIXTURE_URL, fixture)
        check_file(fixture, FIXTURE_SHA)
        version = subprocess.check_output([helper, '--version'], text=True).strip()
        if version != 'nemo-speech 0.3.0':
            raise ValueError(f'Unexpected installed runtime version: {version}')
        output = subprocess.check_output([helper, 'diarize', fixture.resolve(), '--model', MODEL,
                                         '--device', 'cpu', '--preset', 'v3-offline', '--format', 'json'],
                                        cwd=model_dir, timeout=180)
        turns = json.loads(output)['segments']
        speakers = {t['speaker'] for t in turns}
        if not (2 <= len(speakers) <= 4 and len(turns) >= 10 and turns[-1]['end'] >= 55
                and all(0 <= t['start'] < t['end'] <= 60.1 for t in turns)):
            raise ValueError(f'Invalid speaker timeline: {turns}')
        print(f'Installed Nemotron: {len(speakers)} speakers, {len(turns)} turns, final timestamp {turns[-1]["end"]}s')
        if args.test_gigaam:
            app = installed / ('solflow.exe' if os.name == 'nt' else 'Contents/MacOS/solflow')
            test_native_speech(fixture, args.models or scratch / 'gigaam-v4', app)


if __name__ == '__main__':
    main()
