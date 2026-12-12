<p align="center">
  <img src="docs/cover.jpg" alt="Sol Flow on a laptop and a phone" width="100%">
</p>

# Sol Flow

[Русский](README.md) · **English**

Speech recognition that never leaves your device. Dictation into any input
field and meeting transcription — on Mac, Windows and Android. Free, with no
subscription and no uploading of audio anywhere: the models run right on
your computer or phone, and the internet is needed once, to download them.

The app's interface, README and release notes are available in
Russian and English. The website is in Russian.

**Website with screenshots and setup steps:** [ivansolomin.ru/solflow](https://ivansolomin.ru/solflow)
· **Latest version:** [Releases](https://github.com/isoloma-ux/solflow/releases/latest)

MCP runs locally on Mac/Windows and does not host recordings on a website. A connected cloud AI receives selected texts on request, with separate user permission. Android syncs materials and permissions.

## Download

One version number covers all three platforms; the files live in the latest
release.

| System | Requirements | File in the release |
|---|---|---|
| Mac | Apple silicon (M1 or newer), macOS 14 or later | `SolFlow_X.Y.Z_macOS.zip` |
| Windows | 64-bit Windows 10 or 11 | `SolFlow_X.Y.Z_x64-setup.exe` |
| Android | Android 8.0 or later, 64-bit processor | `SolFlow_X.Y.Z.apk` |

The app is not in the app stores and is not signed with Apple or Microsoft
certificates, so each system asks a question or two on the first launch.
Step-by-step with screenshots (in Russian) on the
[installation page](https://ivansolomin.ru/solflow#install). In short:

- **Mac.** Unpack, drag into Applications, launch. On the "Sol Flow was not
  opened" window press Done, then System Settings → Privacy & Security →
  Open Anyway. Allow the microphone and enable Accessibility (without it the
  text lands in the clipboard instead of the input field).
- **Windows.** Run the installer; in the SmartScreen window click More info →
  Run anyway. Allow the microphone.
- **Android.** Allow installing from this source, then Settings → Apps →
  Sol Flow → ⋮ → Allow restricted settings, after which enable Sol Flow in
  Accessibility and allow display over other apps. On Xiaomi also enable
  autostart and lift the battery restrictions.

After installing, open Models. Download and select GigaAM v4 for dictation, meetings and audio files in Russian and English. The app offers updates as they become available.

## New in 1.3.1

- **Windows.** Qwen uses AVX2, FMA and F16C and no longer requires AVX-512. Automatic recording type detection and speaker detection started from the meeting window run in separate processes.
- **Mac and Windows.** Opening a transcript no longer starts Qwen. If a recording has no type yet, choose one manually or use automatic detection with the downloaded model.
- Search no longer reloads the transcript. Select “Review segments” to see where the speaker needs checking.
- Sol Flow checks for truncated model responses when summarizing long meetings. “Decisions and tasks” uses stricter criteria to identify action items.
- **Android.** Highlighting keeps the text in place. Cancel buttons are easier to tap. For recordings without audio, TalkBack reads timestamps without offering playback.

## New in 1.3.0

- When selected, GigaAM v4 handles both dictation and recordings. GigaAM v4 alone is enough to transcribe meetings and imported audio files.
- In Auto mode, NVIDIA Nemotron 3 identifies speakers in recordings on your device.

## New in 1.1.1

- Six new interface languages: Simplified Chinese, Korean, Japanese, German, French and Spanish.
- Language search now works from the first letter.
- Resizable desktop sidebar, smaller AI badges and compact mobile project menus.
- Mobile settings and About information are organized into sections.

[Update details](docs/release-1.1.1.en.md).

## New in 1.1.0

- Shared recording trash through the selected provider: Yandex Disk or Google Drive.
- Restore the transcript, project, summary, map and retained audio on another device.
- Archives are verified before sharing deletions; retrying a restore does not create another copy.
- Archives never expire automatically. Older deletions without an archive cannot be restored from the cloud.

- Menu icons, a trash count and explicit restore buttons.
- Empty Trash with confirmation from the sidebar or Trash screen; permanent deletion syncs to updated devices.

[Changes, limitations and updating](docs/release-1.1.0.en.md).

## New in 1.0.0

- Connect selected projects to AI through MCP: only permitted texts are shared, and access can be revoked.
- Purple highlighting and an AI badge identify shared projects. Manage access in the project panel or context menu.
- Project permissions sync across devices. Changes take effect after both devices sync.
- A ready-made request helps an assistant configure the AI client on your computer. The command and arguments can also be copied separately.
- Updated Russian and English guide with dedicated Android instructions and interface screenshots.

[MCP setup, changes and update instructions](docs/release-1.0.0.en.md).

## New in 0.9.9

- **Android:** fixed missing side margins on older firmware. Main screens, the recording map and the floating button respect the safe display area; an extra-spacing setting is available for curved screens.
- **Mac and Windows:** a VPN/proxy hint for Rutube connection failures, with a retry of the same link.
- **Recording menu:** Delete → Really delete? without reopening the menu; other actions still take one click.

[Detailed changes and validation limits](docs/release-0.9.9.en.md).

## New in 0.9.8

Rutube stream imports on Mac, download stall fixes, updated YouTube components and explicit browser-session selection. After installing, update the downloader in Settings.
[Full changes and instructions in English](docs/release-0.9.8.en.md).

## New in 0.9.7

Faster dictation, speaker review and recording maps with PNG/SVG export.
The desktop creates maps locally; Android displays and edits synced results.
[Full changes, downloads and update instructions in English](docs/release-0.9.7.en.md).

## What it does

- **Dictation into any app.** On the computer — a keyboard shortcut
  (Option+Space on Mac, Ctrl+Space on Windows by default): press, speak, the
  text lands in the active field. On the phone — a floating button that
  comes with the keyboard. Filler words can be dropped, sending a message can
  be automated.
- **Meetings.** Hours of recording with pause, transcription after you stop
  with time markers, search across all recordings that jumps to the exact
  line. Hesitations like "uh" and "um" stay out of the transcript.
  Transcriptions run in a queue; any job can be cancelled.
- **Speakers.** Diarization by voice: the app compares timbres rather than
  words, so it works in any language. Speakers can be renamed, the names go
  into the export.
- **Summary and title.** On Mac and Windows a local language model turns the
  transcript into a detailed summary by topic and names the recording by its
  content. The model downloads once on your confirmation; on Windows the
  NVIDIA or AMD graphics card does the computing.
- **Ask the recording.** On Mac and Windows there is a field under the
  summary: "what was decided about the budget", "which deadlines did Sergey
  name". The same local model answers, and the times in the answer lead to
  the lines.
- **Recording type and breakdowns.** The model detects what it is looking
  at: a meeting, a webinar or lecture, an interview or podcast. The summary
  and the "Break down" menu adapt to the type: decisions and tasks, a
  follow-up letter, an outline with timecodes, key points, advice, cases and
  numbers, questions and answers, quotes, about the guest, a glossary, a
  recap for a post.
- **Translation.** On Mac and Windows the transcript and summary can be
  translated into one of twelve languages by the same local model; the
  translation is shown in place of the original and goes into the export.
- **Projects.** Recordings go into folders; drag a recording onto
  "+ Project" and the folder is created.
- **Sync through your own cloud.** Yandex.Disk or Google Drive, signing in
  with a short code; the app has no server of its own. Meetings and projects
  are the same on the phone and the computer: the phone records and
  transcribes, the computer writes the summary and the title and sends them
  back. Audio is sent by a separate switch.
- **Your own recordings.** Import audio and video from disk, transcribe by
  link (on the computer also YouTube and VK through a separate downloader).
- **Export.** txt, markdown, pdf and docx; several meetings as separate
  files or one; the summary and the wav audio separately. The export folder
  can be chosen on every platform. The phone has the system Share sheet.
- **Recording audio.** Keep it or delete it right after transcription; a
  "Delete audio of finished recordings" button frees space at once.
- **Model catalogue.** Fifty models covering a hundred and three languages,
  with search and a language filter; downloads run in the background,
  several at once, with cancel.
- **Updates.** The app checks for a new version, tells you with a
  notification and installs it itself.

## How to use it

**Dictation.** Put the cursor into any field, press the shortcut (or the
button on the phone), speak. A short press records until the next press,
holding records while you hold. The text is pasted by itself; the dictation
history is kept in the app, with audio if you wish.

**Meeting.** The Meetings tab → the record button. It can be paused, on
Android from the notification shade. After you stop, transcription starts
by itself; inside an open meeting — speakers, summary, search in the text,
export.

**The on-board model.** On Mac and Windows the first summary, question or
breakdown offers to download a language model, about 2.5 GB, once. From
then on everything is computed on the computer: the recording type is
detected after transcription, the "Break down" and "Translate" menus live in
the open meeting, the question field sits under the summary. A long
recording takes minutes, with a progress bar and cancel.

**Recognition models.** Several models can sit side by side, switching takes
seconds. On phones with Qualcomm and Samsung processors take the F16
variant: it is faster than the compressed Q4, because the processor computes
fp16 directly.

**Sync.** Settings → Cloud → Yandex.Disk or Google Drive: the login code is
copied to the clipboard at once, three steps in one window. The data lives
in the app's folder in your cloud; the exchange goes directly between your
devices and the cloud. One cloud at a time; to switch, disconnect and
connect the other.

## About the models

**GigaAM v4** recognizes Russian and English, including both languages in one recording. The streaming model runs through sherpa-onnx. The catalog also includes GigaAM v3 for Russian, Parakeet TDT for English, and multilingual Parakeet, Canary and Whisper models. GGUF models run through [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp).

Measured along the way: size does not predict speed (Parakeet at 463 MB is
twelve times faster than Whisper Medium at 481 MB), and the F16 variant on a
phone is faster than the quantized Q4.

## Repository layout

| Folder | What it is |
|---|---|
| `app-android/` | The Android app: Kotlin, package `com.handy.voice`, the engine through JNI |
| `desktop/` | The Mac and Windows app: Tauri 2 + Rust, the interface in plain HTML/CSS/JS without bundlers |
| `desktop/src-tauri/src/sync/` | The Yandex.Disk sync protocol (mirrored in `SyncEngine.kt`) |
| `tcpp/` | [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) — the recognition engine, built for arm64 |
| `sherpa-onnx/` | [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) — speaker diarization |
| `llama.cpp/`, `desktop/src-tauri/llama-shim/` | The local language model for summaries (desktop only) |
| `build-catalog.py` | Prepares the model catalogue for the apps |
| `.github/workflows/` | Checks on every push and the release build on a tag |

The development rules, above all platform parity, are in
[CLAUDE.md](CLAUDE.md) (in Russian).

## Building

**Android** (JDK 17, Android SDK with NDK and cmake):

```bash
cd app-android && gradle assembleRelease --no-daemon
```

Build release only: in debug the native code is compiled without
optimizations and runs dozens of times slower.

**Mac and Windows** (Rust, `@tauri-apps/cli`; on Mac the Xcode command line
tools, on Windows the Vulkan SDK for computing summaries on the GPU):

```bash
cd desktop/src-tauri && cargo tauri build
```

The full list of steps, including building sherpa-onnx and the summary
library, is in `.github/workflows/release.yml`: the release is built exactly
that way.

**Release** — push a `vX.Y.Z` tag after a successful main build: CI builds
Windows, Mac and the APK and uploads them to a draft release. Once all
builds, packages and updater signatures are verified, the release is
published and marked Latest. The apps use its `latest.json` manifest.

## Deliberate platform differences

- Summaries, automatic titles, asking the recording, breakdowns and
  translation are computed only on the desktop: the language model is too
  heavy for a phone. The phone receives summaries and titles through sync.
- The Share sheet exists only on Android; on the computer — export to a
  file.
- Transcribing YouTube and VK — only on the computer (needs yt-dlp).

## Built on

- [Handy](https://github.com/cjpais/Handy) by cjpais — the idea, the model
  catalogue and the text cleanup logic.
- [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) —
  recognition; [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) —
  speakers; [llama.cpp](https://github.com/ggml-org/llama.cpp) — summaries.
- The GigaAM (Sber), Parakeet and Canary (NVIDIA) and Whisper (OpenAI)
  models.

## Author and support

The app was put together by [Ivan Solomin](https://ivansolomin.ru) — a
marketer, not a developer — in a dialogue with neural networks and first of
all for his own tasks. A bug report lives inside the app in the About
section; email —
[me@isoloma.ru](mailto:me@isoloma.ru?subject=Sol%20Flow). The app is free
and will stay that way; the project can be supported on
[DonationAlerts](https://www.donationalerts.com/r/isoloma).
