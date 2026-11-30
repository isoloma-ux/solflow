# GigaAM v4 live dictation pilot

The pilot adds a switch for live Russian and English dictation in Settings.
It downloads the INT8 RNN-T model once (about 252 MB). The main dictation
screen shows partial text during capture. The hotkey and Android bubble
paste only the final result. The ordinary recognition model remains
available for fallback, meetings, imports, and retries.

The toggle is off by default. Published builds should keep the pilot out
until the pinned native build has passed Windows and Android acceptance.

## Native builds

- Sherpa preview [commit `fc5b49d9`](https://github.com/k2-fsa/sherpa-onnx/pull/4329/commits/fc5b49d9becc340ffc8ec5b54d6e5a530183479b).
- Source archive SHA-256 `ed3ee00ae50f3cb8f3e1725a11105e8ccc4ff5164d5382ece264d5c351016e59`.
- Use its pinned ONNX Runtime 1.28.2 packages and matching C API header.
- Keep speaker diarization and the C API enabled. Enable JNI on Android.
- The [model manifest](../models/gigaam-v4-streaming.json) pins the model revision
  and SHA-256 for each downloaded asset. Keep the five original basenames
  together, including the frontend loaded alongside the encoder.

Configure Sherpa for Release with `SHERPA_ONNX_ENABLE_C_API=ON`,
`SHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=ON`, and
`SHERPA_ONNX_ENABLE_TTS=OFF`. On macOS, use arm64 static libraries and
`CMAKE_OSX_DEPLOYMENT_TARGET=14.0`. On Windows, use x64 shared libraries
with the MSVC dynamic CRT. Set `SOLFLOW_GIGAAM_V4_SHERPA` to the installed
prefix with `lib/` and `include/sherpa-onnx/c-api/`, then add Cargo
feature `gigaam-v4` to the desktop build. On Windows, package the preview
DLLs in place of the ordinary Sherpa DLLs.

On Android, use arm64-v8a with API level 26 and build both the shared C API
and JNI. Stage the shared libraries in `arm64-v8a/` and the matching
header under `include/sherpa-onnx/c-api/` in one directory. Pass
`-PsolflowGigaAmV4=true -PsolflowGigaAmV4Sherpa=/path/to/stage` to Gradle.

## Acceptance before a combined update

1. On Windows, dismiss What's New on the first visible opening after an
   update. Quit via the tray, reboot, and open the same version again.
2. With the model downloaded and enabled, dictate in Russian, English,
   and mixed speech. Verify partials before Stop, the last words after
   Stop, and one paste from the hotkey or bubble. Repeat with a long take.
3. Check cancel, switching back to the ordinary model, CPU and memory on
   Windows, and sustained performance on a physical Android phone.
4. Verify meetings, imports, diarization and existing transcripts across
   an update before preparing the signed release packages.

For the macOS streaming smoke test, set `SOLFLOW_GIGAAM_TEST_MODELS` to the
verified five-file package and `SOLFLOW_GIGAAM_TEST_WAV` to the 16 kHz
mono PCM16 public sample used for the pilot (Russian GigaAM example
followed by the English Sherpa example). Run
`cargo test --features gigaam-v4 --lib native_stream_emits_partial_and_flushes
-- --ignored --nocapture`.
