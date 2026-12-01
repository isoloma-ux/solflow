//! GigaAM v4 recognition for dictation, meetings and saved audio. Each job
//! owns its recognizer and stream on the worker thread that created them.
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

pub(crate) fn write_enabled(app: &AppHandle, enabled: bool) -> Result<()> {
    let root = root(app)?;
    std::fs::create_dir_all(&root)?;
    Ok(transcript_store::atomic_write(&root.join("enabled"), if enabled { b"on" } else { b"off" })?)
}

#[tauri::command]
pub(crate) async fn gigaam_v4_enable(app: AppHandle, enabled: bool) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || crate::change_speech_choice(&app, || {
        if enabled && !status(&app)?.installed {
            bail!("Download GigaAM v4 first");
        }
        if !enabled && crate::model_path(&app).is_some() {
            crate::load_gguf_locked(&app)?;
        }
        write_enabled(&app, enabled)?;
        status(&app)
    })).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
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
    fn sf_gigaam_v4_json(session: *mut c_void) -> *const c_char;
    fn sf_gigaam_v4_free_json(json: *const c_char);
    fn sf_gigaam_v4_free_text(text: *mut c_char);
    fn sf_gigaam_v4_destroy(session: *mut c_void);
}

pub(crate) struct Session(NonNull<c_void>);

impl Session {
    pub(crate) fn open_installed(app: &AppHandle) -> Result<Self> {
        Self::open(&installed(&root(app)?))
    }

    pub(crate) fn open(dir: &Path) -> Result<Self> {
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

    pub(crate) fn accept(&mut self, pcm: &[f32], rate: usize) -> Result<()> {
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

    pub(crate) fn timed(&self) -> Result<Vec<(String, f32)>> {
        #[derive(Deserialize)]
        struct Timed {
            tokens: Vec<String>,
            timestamps: Vec<f32>,
        }
        let json = unsafe { sf_gigaam_v4_json(self.0.as_ptr()) };
        if json.is_null() {
            bail!("could not read GigaAM v4 timestamps");
        }
        let parsed = serde_json::from_slice::<Timed>(unsafe { CStr::from_ptr(json) }.to_bytes());
        unsafe { sf_gigaam_v4_free_json(json) };
        let result = parsed?;
        if result.tokens.len() != result.timestamps.len() {
            bail!("incomplete GigaAM v4 timestamps");
        }
        Ok(result.tokens.into_iter().zip(result.timestamps).collect())
    }

    fn finish_input(&mut self) -> Result<()> {
        if unsafe { sf_gigaam_v4_finish(self.0.as_ptr()) } == 0 {
            bail!("GigaAM v4 failed to finish decoding");
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Result<String> {
        self.finish_input()?;
        self.text()
    }

    pub(crate) fn finish_timed(&mut self) -> Result<Vec<(String, f32)>> {
        self.finish_input()?;
        self.timed()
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
        let times = session.finish_timed()?;
        let final_text = session.text()?;
        let joined: String = times.iter().map(|(piece, _)| piece.as_str()).collect();
        assert_eq!(joined.trim(), final_text.trim());
        assert!(times.windows(2).all(|pair| pair[0].1 <= pair[1].1));
        assert!(times.first().unwrap().1 >= 0.0 && times.last().unwrap().1 < pcm.len() as f32 / 16_000.0);
        assert!(partials > 1, "no progressive text");
        assert!(final_text.contains("похвал") && final_text.contains("life was changing"));
        assert!(final_text.trim_end_matches('.').ends_with("someone"));
        assert_ne!(text, final_text, "the last packet should be flushed");
        println!("{partials} partial updates; final: {final_text}");
        Ok(())
    }
}
