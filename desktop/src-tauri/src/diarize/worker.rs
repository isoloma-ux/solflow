//! Keep the Windows Sherpa runtime out of the UI process, just like Nemotron.
//! Only the parent owns meetings and writes transcripts. No paths in argv,
//! stdout or diagnostics. Paths arrive over an inherited stdin handle.
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const SWITCH: &str = "--solflow-cam-worker";
type Turns = Vec<(f32, f32, usize)>;

#[derive(Serialize, Deserialize)]
struct Job {
    audio: PathBuf,
    segmentation: PathBuf,
    embedding: PathBuf,
    count: i32,
}

#[derive(Serialize, Deserialize)]
enum Message {
    Progress(u8),
    Complete(Turns),
    Error(String),
}

fn send(message: Message) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    // Framing separates our messages from any native library diagnostics.
    writeln!(out, "\nSF_CAM {}", serde_json::to_string(&message)?)?;
    out.flush()
}

fn process() -> Result<Turns> {
    let job: Job = serde_json::from_reader(std::io::stdin().take(512 * 1024))?;
    ensure!((0..=5).contains(&job.count), "некорректное число говорящих");
    let last = std::cell::Cell::new(None);
    let disconnected = std::cell::Cell::new(false);
    let progress = |pct| {
        if last.replace(Some(pct)) != Some(pct) && send(Message::Progress(pct)).is_err() {
            disconnected.set(true);
        }
    };
    let turns = super::turns_of(
        &job.audio,
        &job.segmentation,
        &job.embedding,
        job.count,
        &progress,
        &|| disconnected.get(),
    )?;
    Ok(turns
        .into_iter()
        .map(|t| (t.start, t.end, t.speaker))
        .collect())
}

// Called before single-instance registration, WebView, mic and tray setup.
pub(crate) fn enter_if_requested() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(SWITCH)) || args.next().is_some() {
        return;
    }
    let reply = match process() {
        Ok(turns) => Message::Complete(turns),
        Err(error) => Message::Error(error.to_string()),
    };
    std::process::exit(if send(reply).is_ok() { 0 } else { 1 });
}

pub(super) fn run(
    audio: &Path,
    segmentation: &Path,
    embedding: &Path,
    count: i32,
    progress: &dyn Fn(u8),
    cancelled: &dyn Fn() -> bool,
) -> Result<Turns> {
    let mut command = crate::sys::command(std::env::current_exe()?);
    command.arg(SWITCH);
    let job = Job {
        audio: audio.into(),
        segmentation: segmentation.into(),
        embedding: embedding.into(),
        count,
    };
    supervise(&mut command, &job, progress, cancelled)
}

fn supervise(
    command: &mut Command,
    job: &Job,
    progress: &dyn Fn(u8),
    cancelled: &dyn Fn() -> bool,
) -> Result<Turns> {
    ensure!(!cancelled(), "отменено");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("не удалось запустить CAM++")?;
    let result = (|| {
        let input = child.stdin.take().context("CAM++: stdin")?;
        serde_json::to_writer(input, job)?;
        let output = child.stdout.take().context("CAM++: stdout")?;
        let (tx, rx) = mpsc::channel();
        // Drain concurrently. A long meeting can fill a pipe before exit.
        let reader = std::thread::Builder::new().spawn(move || -> Result<Message> {
            let mut final_message = None;
            for line in BufReader::new(output).lines() {
                let line = line?;
                let Some(data) = line.strip_prefix("SF_CAM ") else {
                    continue;
                };
                ensure!(final_message.is_none(), "CAM++: данные после результата");
                match serde_json::from_str(data)? {
                    Message::Progress(pct) if pct <= 99 => {
                        let _ = tx.send(pct);
                    }
                    Message::Progress(_) => return Err(anyhow!("CAM++: неверный прогресс")),
                    msg => final_message = Some(msg),
                }
            }
            final_message.context("CAM++: нет результата")
        })?;
        loop {
            ensure!(!cancelled(), "отменено");
            while let Ok(pct) = rx.try_recv() {
                progress(pct);
            }
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    if let Some(code) = status.code() {
                        return Err(anyhow!("CAM++: {code} (0x{:08X})", code as u32));
                    }
                    return Err(anyhow!("CAM++: {status}"));
                }
                let reply = reader.join().map_err(|_| anyhow!("CAM++: сбой чтения"))??;
                for pct in rx.try_iter() {
                    progress(pct);
                }
                ensure!(!cancelled(), "отменено");
                return match reply {
                    Message::Complete(turns) => {
                        ensure!(
                            turns.iter().all(|&(s, e, _)| s.is_finite()
                                && e.is_finite()
                                && s >= 0.
                                && e > s),
                            "CAM++: некорректная разметка"
                        );
                        Ok(turns)
                    }
                    Message::Error(reason) => Err(anyhow!("CAM++: {reason}")),
                    Message::Progress(_) => Err(anyhow!("CAM++: нет результата")),
                };
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // Run the same executable with a synthetic worker, never the Tauri app.
    #[test]
    fn fake_worker() {
        let Some(case) = std::env::var_os("SOLFLOW_TEST_WORKER") else {
            return;
        };
        if case == "native" {
            send(Message::Complete(process().unwrap())).unwrap();
            return;
        }
        let request: Job = serde_json::from_reader(std::io::stdin()).unwrap();
        assert_eq!(request.audio, Path::new("Запись.wav"));
        send(Message::Progress(34)).unwrap();
        match case.to_str().unwrap() {
            "cancel" => std::thread::sleep(Duration::from_secs(8)),
            "truncated" => println!("\nSF_CAM {{"),
            "invalid" => send(Message::Complete(vec![(2., 1., 0)])).unwrap(),
            "failure" => send(Message::Error("fixture".to_owned())).unwrap(),
            other => {
                send(Message::Complete(vec![(0., 1., 0); 8192])).unwrap();
                // Even a complete reply must be discarded on an abnormal exit.
                if other == "crash" {
                    std::process::exit(42);
                }
            }
        }
    }

    // Exercise both halves of the production pipe with real inference, even
    // on macOS, where the normal application runs Sherpa in-process.
    #[test]
    #[ignore = "requires a two-speaker WAV and the CAM++ model"]
    fn native_round_trip() -> Result<()> {
        let job = Job {
            audio: std::env::var_os("SOLFLOW_TWO_SPEAKER_WAV")
                .context("test WAV")?
                .into(),
            segmentation: Path::new(env!("CARGO_MANIFEST_DIR")).join("models/segmentation.onnx"),
            embedding: std::env::var_os("SOLFLOW_CAM_MODEL")
                .context("test CAM++ model")?
                .into(),
            count: 2,
        };
        let mut cmd = crate::sys::command(std::env::current_exe()?);
        cmd.args([
            "--exact",
            "diarize::worker::tests::fake_worker",
            "--nocapture",
        ])
        .env("SOLFLOW_TEST_WORKER", "native");
        let last = Cell::new(0);
        let start = std::time::Instant::now();
        let turns = supervise(&mut cmd, &job, &|p| last.set(p), &|| {
            start.elapsed() > Duration::from_secs(180)
        })?;
        assert_eq!(last.get(), 99);
        assert_eq!(
            turns
                .iter()
                .map(|t| t.2)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            2
        );
        Ok(())
    }

    fn sample(case: &str) -> Result<Turns> {
        let job = Job {
            audio: "Запись.wav".into(),
            segmentation: "test".into(),
            embedding: "test".into(),
            count: 2,
        };
        let mut cmd = crate::sys::command(std::env::current_exe()?);
        cmd.args([
            "--exact",
            "diarize::worker::tests::fake_worker",
            "--nocapture",
        ])
        .env("SOLFLOW_TEST_WORKER", case);
        let last = Cell::new(0);
        let response = supervise(&mut cmd, &job, &|p| last.set(p), &|| {
            case == "cancel" && last.get() > 0
        });
        if response.is_ok() {
            assert_eq!(last.get(), 34);
        }
        response
    }
    #[test]
    fn receives_progress_and_large_result() {
        assert_eq!(sample("ok").unwrap().len(), 8192);
    }
    #[test]
    fn rejects_abnormal_exit_even_with_result() {
        assert!(sample("crash")
            .unwrap_err()
            .to_string()
            .contains("42 (0x0000002A)"));
    }
    #[test]
    fn rejects_missing_or_bad_turns() {
        for case in ["truncated", "invalid", "failure"] {
            assert!(sample(case).is_err());
        }
    }
    #[test]
    fn cancels_live_worker() {
        let start = std::time::Instant::now();
        assert_eq!(sample("cancel").unwrap_err().to_string(), "отменено");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
