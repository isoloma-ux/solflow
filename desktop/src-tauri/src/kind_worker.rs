//! Windows Qwen classification runs before the tray, WebView and microphone
//! are initialized. Only the parent has access to the meeting store. The
//! model path and a short transcript prefix only travel through stdin.
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SWITCH: &str = "--solflow-kind-worker";
const LIMIT: u64 = 512 * 1024;

#[derive(Serialize, Deserialize)]
struct Job {
    model: PathBuf,
    head: String,
}

fn process() -> Result<()> {
    let job: Job = serde_json::from_reader(std::io::stdin().take(LIMIT))?;
    let kind = crate::summary::classify_with(&job.model, &job.head)?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "\nSF_KIND {kind}")?;
    out.flush()?;
    Ok(())
}

pub(crate) fn enter_if_requested() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new(SWITCH)) && args.next().is_none() {
        std::process::exit(if process().is_ok() { 0 } else { 1 });
    }
}

pub(crate) fn classify(model: &Path, head: &str, cancel: &AtomicBool) -> Result<String> {
    let mut cmd = crate::sys::command(std::env::current_exe()?);
    cmd.arg(SWITCH);
    supervise(&mut cmd, model, head, cancel, Duration::from_secs(180))
}

fn read_kind(output: impl Read) -> Result<String> {
    let mut reply = None;
    for line in BufReader::new(output.take(64 * 1024)).lines() {
        let line = line?;
        if let Some(kind) = line.strip_prefix("SF_KIND ") {
            ensure!(
                reply.is_none() && matches!(kind, "meeting" | "talk" | "interview" | "other"),
                "Qwen: неверный тип записи"
            );
            reply = Some(kind.to_owned());
        }
    }
    reply.context("Qwen: нет результата")
}

fn supervise(
    cmd: &mut Command,
    model: &Path,
    head: &str,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String> {
    ensure!(!cancel.load(Ordering::Relaxed), "отменено");
    let bytes = serde_json::to_vec(&Job {
        model: model.into(),
        head: head.into(),
    })?;
    ensure!(bytes.len() < LIMIT as usize, "Qwen: слишком длинный запрос");
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Qwen: не удалось запустить определение типа записи")?;
    let result = (|| {
        let mut input = child.stdin.take().context("Qwen: stdin")?;
        let output = child.stdout.take().context("Qwen: stdout")?;
        // Never block cancellation on a stalled or crashing native runtime.
        let writer = std::thread::Builder::new().spawn(move || input.write_all(&bytes))?;
        let reader = std::thread::Builder::new().spawn(move || read_kind(output))?;
        let start = Instant::now();
        loop {
            ensure!(!cancel.load(Ordering::Relaxed), "отменено");
            ensure!(start.elapsed() < timeout, "Qwen: время ожидания истекло");
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    if let Some(code) = status.code() {
                        return Err(anyhow!(
                            "Qwen: определение типа записи, код 0x{:08X}",
                            code as u32
                        ));
                    }
                    return Err(anyhow!("Qwen: {status}"));
                }
                writer
                    .join()
                    .map_err(|_| anyhow!("Qwen: сбой отправки"))??;
                return reader.join().map_err(|_| anyhow!("Qwen: сбой чтения"))?;
            }
            std::thread::sleep(Duration::from_millis(50));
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
    const HEAD: &str =
        "Иван, посмотрим план проекта? Да, коллеги, договорились о встрече в пятницу.";
    fn child(case: &str) -> Command {
        let mut cmd = crate::sys::command(std::env::current_exe().unwrap());
        cmd.args(["--exact", "kind_worker::tests::fixture", "--nocapture"])
            .env("SOLFLOW_TEST_KIND", case);
        cmd
    }

    #[test]
    fn fixture() {
        let Ok(case) = std::env::var("SOLFLOW_TEST_KIND") else {
            return;
        };
        if case == "native" {
            return process().unwrap();
        }
        let job: Job = serde_json::from_reader(std::io::stdin()).unwrap();
        assert_eq!(job.head, HEAD);
        assert_eq!(job.model, Path::new("Модель Qwen.gguf"));
        match case.as_str() {
            "stalled" => std::thread::sleep(Duration::from_secs(8)),
            "invalid" => println!("\nSF_KIND unexpected"),
            "crash" => {
                println!("\nSF_KIND meeting");
                std::process::exit(42);
            }
            "ok" => println!("\nSF_KIND interview"),
            _ => {}
        }
    }
    fn sample(case: &str, cancel: &AtomicBool, timeout: Duration) -> Result<String> {
        supervise(
            &mut child(case),
            Path::new("Модель Qwen.gguf"),
            HEAD,
            cancel,
            timeout,
        )
    }
    #[test]
    fn accepts_only_valid_complete_result() {
        let cancel = AtomicBool::new(false);
        let timeout = Duration::from_secs(5);
        assert_eq!(sample("ok", &cancel, timeout).unwrap(), "interview");
        for case in ["invalid", "empty"] {
            assert!(sample(case, &cancel, timeout).is_err());
        }
        let err = sample("crash", &cancel, timeout).unwrap_err().to_string();
        assert!(err.contains("0x0000002A") && !err.contains(HEAD));
        assert!(read_kind(&b"SF_KIND talk\nSF_KIND meeting\n"[..]).is_err());
    }
    #[test]
    fn timeout_and_cancel_stop_work() {
        let cancel = AtomicBool::new(false);
        assert!(sample("stalled", &cancel, Duration::from_millis(150))
            .unwrap_err()
            .to_string()
            .contains("истекло"));
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(150));
                cancel.store(true, Ordering::Relaxed);
            });
            assert_eq!(
                sample("stalled", &cancel, Duration::from_secs(5))
                    .unwrap_err()
                    .to_string(),
                "отменено"
            );
        });
    }
    #[test]
    #[ignore = "requires the local Qwen3 4B model"]
    fn real_model_round_trip() -> Result<()> {
        let model = PathBuf::from(std::env::var_os("SOLFLOW_TEST_QWEN").context("Qwen model")?);
        let kind = supervise(
            &mut child("native"),
            &model,
            HEAD,
            &AtomicBool::new(false),
            Duration::from_secs(180),
        )?;
        assert_eq!(kind, crate::summary::classify_with(&model, HEAD)?);
        Ok(())
    }
}
