//! Packaged desktop meeting diarization. Running the packaged CLI in a child
//! process keeps its GGML libraries separate from dictation and summaries.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use serde::Deserialize;

use crate::wav::{WavReader, SAMPLE_RATE};

const MODEL: &str = "Nemotron-3-Diarization.q8_0.gguf";
const MODEL_BYTES: u64 = 107_012_128;

pub(crate) struct Bundle {
    helper: PathBuf,
    model: PathBuf,
}

impl Bundle {
    pub(crate) fn installed_for(num_speakers: i32) -> Option<Self> {
        Self::from_executable(&std::env::current_exe().ok()?, num_speakers)
    }

    pub(crate) fn from_executable(executable: &Path, num_speakers: i32) -> Option<Self> {
        if num_speakers != 0 {
            return None;
        }
        let bin = executable.parent()?;
        #[cfg(target_os = "macos")]
        let (helper, model) = (
            bin.join("solflow-nemotron"),
            bin.parent()?.join("Resources/nemotron").join(MODEL),
        );
        #[cfg(windows)]
        let (helper, model) = (
            bin.join("nemotron/bin/nemo-speech.exe"),
            bin.join("nemotron").join(MODEL),
        );
        (helper.is_file() && model.metadata().ok()?.len() == MODEL_BYTES)
            .then_some(Self { helper, model })
    }

    pub(crate) fn diarize(
        &self,
        audio: &Path,
        on_progress: &dyn Fn(u8),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<(f32, f32, usize)>> {
        ensure!(!cancelled(), "отменено");
        let duration = WavReader::open(audio)?.total_samples as f32 / SAMPLE_RATE as f32;
        let recovered = recovered_wav(audio)?;
        let input = recovered.as_ref().map(|f| f.path()).unwrap_or(audio);
        // The upstream Windows CLI consumes narrow argv. Run inside a private
        // directory with ASCII file names for profiles containing Cyrillic.
        #[cfg(windows)]
        let working_files = if !input.as_os_str().as_encoded_bytes().is_ascii()
            || !self.model.as_os_str().as_encoded_bytes().is_ascii()
        {
            let directory = tempfile::tempdir()?;
            for (source, name) in [(input, "meeting.wav"), (self.model.as_path(), MODEL)] {
                let destination = directory.path().join(name);
                if std::fs::hard_link(source, &destination).is_err() {
                    std::fs::copy(source, destination)?;
                }
            }
            Some(directory)
        } else {
            None
        };
        let mut device = if cfg!(windows) { "cpu" } else { "metal" };
        loop {
            ensure!(!cancelled(), "отменено");
            let mut output = tempfile::tempfile()?;
            let mut errors = tempfile::tempfile()?;
            // v3-offline streams the whole meeting with retained speaker IDs.
            // The separate --offline flag uses full attention on short files.
            let mut command = crate::sys::command(&self.helper);
            let model = self.model.as_path();
            #[cfg(windows)]
            let (input, model) = if let Some(directory) = &working_files {
                command.current_dir(directory.path());
                (Path::new("meeting.wav"), Path::new(MODEL))
            } else {
                (input, model)
            };
            let mut child = command
                .arg("diarize")
                .arg(input)
                .arg("--model")
                .arg(model)
                .args([
                    "--device",
                    device,
                    "--preset",
                    "v3-offline",
                    "--format",
                    "json",
                ])
                .stdin(Stdio::null())
                .stdout(output.try_clone()?)
                .stderr(errors.try_clone()?)
                .spawn()
                .context("не удалось запустить Nemotron")?;
            let status = loop {
                if cancelled() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(anyhow!("отменено"));
                }
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error.into());
                    }
                }
            };
            if status.success() {
                output.rewind()?;
                let response: Output = serde_json::from_reader(BufReader::new(output))
                    .context("не удалось прочитать разметку Nemotron")?;
                let turns = response.turns(duration)?;
                on_progress(99);
                log::info!("диаризация Nemotron ({device}), отрезков: {}", turns.len());
                return Ok(turns);
            }
            let offset = errors.metadata()?.len().saturating_sub(2048);
            errors.seek(SeekFrom::Start(offset))?;
            let mut tail = Vec::new();
            errors.read_to_end(&mut tail)?;
            log::warn!(
                "Nemotron ({device}): {status}; {}",
                String::from_utf8_lossy(&tail)
            );
            if device == "cpu" {
                return Err(anyhow!("Nemotron не смог обработать запись ({status})"));
            }
            device = "cpu";
        }
    }
}

// The recorder finalizes its 44-byte header on close. The legacy reader can
// recover samples after an interrupted recording. Give the CLI a fixed copy
// in that case and preserve the original recording byte for byte.
fn recovered_wav(audio: &Path) -> Result<Option<tempfile::NamedTempFile>> {
    let mut source = File::open(audio)?;
    let mut header = [0u8; 44];
    source.read_exact(&mut header)?;
    let length = source.metadata()?.len();
    if &header[0..4] != b"RIFF"
        || &header[8..16] != b"WAVEfmt "
        || &header[36..40] != b"data"
        || header[40..44] != [0; 4]
        || length <= 44
    {
        return Ok(None);
    }
    let riff_size = u32::try_from(length - 8)?;
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[40..44].copy_from_slice(&(riff_size - 36).to_le_bytes());
    let mut copy = tempfile::Builder::new().suffix(".wav").tempfile()?;
    copy.write_all(&header)?;
    std::io::copy(&mut source, &mut copy)?;
    Ok(Some(copy))
}

#[derive(Deserialize)]
struct Output {
    segments: Vec<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    start: f32,
    end: f32,
    speaker: usize,
}

impl Output {
    fn turns(self, duration: f32) -> Result<Vec<(f32, f32, usize)>> {
        let mut turns = Vec::with_capacity(self.segments.len());
        for s in self.segments {
            ensure!(
                s.start.is_finite()
                    && s.end.is_finite()
                    && s.start >= 0.0
                    && s.end > s.start
                    && (1..=8).contains(&s.speaker),
                "некорректная разметка Nemotron"
            );
            // The final acoustic frame can extend beyond the recording.
            let end = s.end.min(duration);
            if s.start < end {
                turns.push((s.start, end, s.speaker - 1));
            }
        }
        Ok(turns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a packaged app and the one-minute public meeting fixture"]
    fn installed_bundle_recognizes_speakers_from_unicode_path() -> Result<()> {
        let app = PathBuf::from(std::env::var_os("SOLFLOW_NEMOTRON_TEST_APP").context("test app")?);
        let fixture = std::env::var_os("SOLFLOW_GIGAAM_TEST_WAV").context("test WAV")?;
        let bundle = Bundle::from_executable(&app, 0).context("missing packaged Nemotron")?;
        assert!(Bundle::from_executable(&app, 2).is_none());
        let sample_directory = tempfile::tempdir()?;
        let recording = sample_directory.path().join("Проверка встречи.wav");
        std::fs::copy(fixture, &recording)?;
        let turns = bundle.diarize(&recording, &|_| {}, &|| false)?;
        let speakers: std::collections::HashSet<_> = turns.iter().map(|turn| turn.2).collect();
        assert!((2..=4).contains(&speakers.len()));
        assert!(turns.len() >= 10 && turns.last().unwrap().1 >= 55.0);
        Ok(())
    }

    #[test]
    fn native_turns_retain_overlap_and_stay_inside_recording() {
        let output: Output = serde_json::from_str(
            r#"{"segments":[
            {"start":0,"end":4,"speaker":1},{"start":3,"end":6.01,"speaker":8}
        ]}"#,
        )
        .unwrap();
        assert_eq!(
            output.turns(6.0).unwrap(),
            vec![(0.0, 4.0, 0), (3.0, 6.0, 7)]
        );
        let invalid: Output =
            serde_json::from_str(r#"{"segments":[{"start":0,"end":1,"speaker":0}]}"#).unwrap();
        assert!(invalid.turns(1.0).is_err());
    }
}
