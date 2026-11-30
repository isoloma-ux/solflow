//! Experimental live dictation. Each capture owns an independent recognizer
//! stream. The meeting engine and the GGUF model catalogue remain independent.
use crate::{audio::CapturedAudio, net, transcript_store, AppState};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

const PACKAGE: &str = include_str!("../../../models/gigaam-v4-streaming.json");
const ENC: &str = "v4_rnnt_640ms_stream_step.int8.onnx";
const DEC: &str = "v4_rnnt_640ms_e2e_decoder.onnx";
const JOIN: &str = "v4_rnnt_640ms_e2e_joint.onnx";
const TOKENS: &str = "tokens.e2e.txt";

#[derive(Deserialize)]
struct Package {
    revision: String,
    files: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
    bytes: u64,
    sha256: String,
}

fn package() -> &'static Package {
    static MANIFEST: OnceLock<Package> = OnceLock::new();
    MANIFEST.get_or_init(|| serde_json::from_str(PACKAGE).expect("built-in GigaAM v4 manifest"))
}

fn root(app: &AppHandle) -> Result<PathBuf> {
    Ok(app
        .path()
        .app_data_dir()?
        .join("models/gigaam-v4-streaming"))
}

fn installed(root: &Path) -> PathBuf {
    root.join(&package().revision)
}

fn expected_size(path: &Path, asset: &Asset) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == asset.bytes)
}

fn verified(path: &PathBuf, asset: &Asset) -> bool {
    expected_size(path, asset) && crate::models::sha256_ok(path, &asset.sha256)
}

#[derive(Serialize)]
pub(crate) struct Status {
    installed: bool,
    enabled: bool,
    bytes: u64,
}

#[tauri::command]
pub(crate) fn gigaam_v4_status(app: AppHandle) -> Result<Status, String> {
    status(&app).map_err(|e| e.to_string())
}

fn status(app: &AppHandle) -> Result<Status> {
    let root = root(app)?;
    let dir = installed(&root);
    let ready = package()
        .files
        .iter()
        .all(|asset| expected_size(&dir.join(&asset.name), asset));
    Ok(Status {
        installed: ready,
        enabled: ready && std::fs::read_to_string(root.join("enabled")).is_ok_and(|s| s == "on"),
        bytes: package().files.iter().map(|asset| asset.bytes).sum(),
    })
}

pub(crate) fn enabled(app: &AppHandle) -> bool {
    status(app).is_ok_and(|status| status.enabled)
}

#[tauri::command]
pub(crate) async fn gigaam_v4_download(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || download(&app).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

fn download(app: &AppHandle) -> Result<()> {
    static DOWNLOADING: Mutex<()> = Mutex::new(());
    let _job = DOWNLOADING
        .try_lock()
        .map_err(|_| anyhow!("GigaAM v4 is already downloading"))?;
    let dir = installed(&root(app)?);
    std::fs::create_dir_all(&dir)?;
    let mut total_done = 0;
    let total: u64 = package().files.iter().map(|file| file.bytes).sum();
    for asset in &package().files {
        let dest = dir.join(&asset.name);
        if !verified(&dest, asset) {
            let tmp = dir.join(format!("{}.part", asset.name));
            let _ = std::fs::remove_file(&tmp);
            let report = |done: u64, _: u64| {
                let pct = (100 * (total_done + done.min(asset.bytes)) / total).min(99) as u8;
                let _ = app.emit("solflow-gigaam-download", pct);
            };
            let result = (|| {
                net::download(&asset.url, &tmp, &report, &|| false)?;
                if !verified(&tmp, asset) {
                    bail!("GigaAM v4: checksum mismatch for {}", asset.name);
                }
                std::fs::rename(&tmp, dest)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            result?;
        }
        total_done += asset.bytes;
    }
    let _ = app.emit("solflow-gigaam-download", 100_u8);
    Ok(())
}

#[tauri::command]
pub(crate) fn gigaam_v4_enable(app: AppHandle, enabled: bool) -> Result<Status, String> {
    (|| -> Result<Status> {
        let root = root(&app)?;
        if enabled && !status(&app)?.installed {
            bail!("Download GigaAM v4 first");
        }
        std::fs::create_dir_all(&root)?;
        transcript_store::atomic_write(
            &root.join("enabled"),
            if enabled { b"on" } else { b"off" },
        )?;
        let updated = status(&app)?;
        crate::emit_state(&app, None);
        Ok(updated)
    })()
    .map_err(|e| e.to_string())
}

extern "C" {
    fn sf_gigaam_v4_create(
        encoder: *const c_char,
        decoder: *const c_char,
        joiner: *const c_char,
        tokens: *const c_char,
    ) -> *mut c_void;
    fn sf_gigaam_v4_accept(session: *mut c_void, pcm: *const f32, count: i32, rate: i32) -> i32;
    fn sf_gigaam_v4_finish(session: *mut c_void) -> i32;
    fn sf_gigaam_v4_text(session: *mut c_void) -> *mut c_char;
    fn sf_gigaam_v4_free_text(text: *mut c_char);
    fn sf_gigaam_v4_destroy(session: *mut c_void);
}

struct Session(NonNull<c_void>);

impl Session {
    fn open(dir: &Path) -> Result<Self> {
        for asset in &package().files {
            if !verified(&dir.join(&asset.name), asset) {
                bail!("GigaAM v4: invalid or missing {}", asset.name);
            }
        }
        let paths = [ENC, DEC, JOIN, TOKENS].map(|name| dir.join(name));
        let paths = paths
            .iter()
            .map(|path| {
                Ok(CString::new(
                    path.to_str().context("GigaAM model path is not UTF-8")?,
                )?)
            })
            .collect::<Result<Vec<_>>>()?;
        let handle = unsafe {
            sf_gigaam_v4_create(
                paths[0].as_ptr(),
                paths[1].as_ptr(),
                paths[2].as_ptr(),
                paths[3].as_ptr(),
            )
        };
        Ok(Self(
            NonNull::new(handle).context("could not initialize GigaAM v4")?,
        ))
    }

    fn accept(&mut self, pcm: &[f32], rate: usize) -> Result<()> {
        for samples in pcm.chunks(rate) {
            let success = unsafe {
                sf_gigaam_v4_accept(
                    self.0.as_ptr(),
                    samples.as_ptr(),
                    samples.len() as i32,
                    rate as i32,
                )
            };
            if success == 0 {
                bail!("GigaAM v4 failed to decode audio");
            }
        }
        Ok(())
    }

    fn text(&self) -> Result<String> {
        let text = unsafe { sf_gigaam_v4_text(self.0.as_ptr()) };
        let ptr = NonNull::new(text).context("could not read GigaAM v4 result")?;
        let value = unsafe { CStr::from_ptr(ptr.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        unsafe { sf_gigaam_v4_free_text(ptr.as_ptr()) }
        Ok(value)
    }

    fn finish(&mut self) -> Result<String> {
        if unsafe { sf_gigaam_v4_finish(self.0.as_ptr()) } == 0 {
            bail!("GigaAM v4 failed to finish decoding");
        }
        self.text()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { sf_gigaam_v4_destroy(self.0.as_ptr()) };
    }
}

pub(crate) struct Live {
    finish: mpsc::Sender<Arc<CapturedAudio>>,
    result: mpsc::Receiver<Result<String>>,
}

impl Live {
    pub(crate) fn start(app: AppHandle) -> Option<Self> {
        if !enabled(&app) {
            return None;
        }
        let dir = installed(&root(&app).ok()?);
        let (finish, complete) = mpsc::channel();
        let (reply, result) = mpsc::channel();
        std::thread::spawn(move || {
            let value = drive(&app, &dir, complete);
            let _ = reply.send(value);
        });
        Some(Self { finish, result })
    }

    pub(crate) fn finish(self, capture: Arc<CapturedAudio>) -> Result<String> {
        // Initialization can fail before the finish signal arrives. Always
        // read the worker result to keep its original error.
        let _ = self.finish.send(capture);
        self.result
            .recv_timeout(Duration::from_secs(15))
            .context("GigaAM v4 did not finish in time")?
    }
}

fn drive(
    app: &AppHandle,
    dir: &Path,
    complete: mpsc::Receiver<Arc<CapturedAudio>>,
) -> Result<String> {
    let mut session = Session::open(dir)?;
    let mut offset = 0;
    let mut previous = String::new();
    let state = app.state::<AppState>();
    loop {
        match complete.recv_timeout(Duration::from_millis(100)) {
            Ok(capture) => {
                let tail = capture
                    .samples
                    .get(offset..)
                    .context("inconsistent live recording")?;
                session.accept(tail, capture.rate)?;
                return session.finish();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("recording closed"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let next = state.recorder.read_since(offset)?;
                if next.samples.is_empty() {
                    continue;
                }
                session.accept(&next.samples, next.rate)?;
                offset += next.samples.len();
                let text = session.text()?;
                if text != previous {
                    let _ = app.emit_to("main", "solflow-gigaam-partial", &text);
                    previous = text;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the pinned model package and a public mixed RU/EN sample"]
    fn native_stream_emits_partial_and_flushes() -> Result<()> {
        let dir = PathBuf::from(std::env::var("SOLFLOW_GIGAAM_TEST_MODELS")?);
        let sample = PathBuf::from(std::env::var("SOLFLOW_GIGAAM_TEST_WAV")?);
        let mut reader = crate::wav::WavReader::open(&sample)?;
        let pcm = reader.read(0, reader.total_samples as usize)?;
        let mut session = Session::open(&dir)?;
        let mut text = String::new();
        let mut partials = 0;
        for packet in pcm.chunks(1600) {
            session.accept(packet, 16_000)?;
            let next = session.text()?;
            if next != text {
                partials += 1;
                text = next;
            }
        }
        let final_text = session.finish()?;
        assert!(partials > 1, "no progressive text");
        assert!(final_text.contains("похвал") && final_text.contains("life was changing"));
        assert!(final_text.trim_end_matches('.').ends_with("someone"));
        assert_ne!(text, final_text, "the last packet should be flushed");
        println!("{partials} partial updates; final: {final_text}");
        Ok(())
    }
}
