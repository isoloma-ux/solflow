//! Отчёт о проблеме: что за машина, что за версия, что в последних
//! ошибках. Собирается в текст, который человек отправляет почтой или
//! кладёт в буфер — сам ничего никуда не шлёт.
//!
//! Логи приложения, запущенного из Finder, уходят в никуда, поэтому
//! предупреждения и ошибки попутно копятся в кольцевом буфере: без них
//! отчёт бесполезен.

use std::sync::Mutex;

use log::{Level, LevelFilter, Log, Metadata, Record};

/// Сколько последних записей держим. Больше и не нужно: интересен хвост
/// перед тем, как что-то сломалось.
const KEEP: usize = 60;

static RECENT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Логгер поверх env_logger: печатает как раньше и запоминает жалобы.
struct Recorder {
    inner: env_logger::Logger,
}

impl Log for Recorder {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        if record.level() <= Level::Warn {
            if let Ok(mut recent) = RECENT.lock() {
                if recent.len() >= KEEP {
                    recent.remove(0);
                }
                recent.push(format!(
                    "{} [{}] {}",
                    now_label(),
                    record.level(),
                    record.args()
                ));
            }
        }
        self.inner.log(record);
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

fn now_label() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Часы:минуты:секунды по UTC — точной даты в отчёте достаточно.
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

pub fn init() {
    let inner = env_logger::Builder::from_default_env()
        .filter_level(LevelFilter::Info)
        .build();
    let max = inner.filter();
    if log::set_boxed_logger(Box::new(Recorder { inner })).is_ok() {
        log::set_max_level(max);
    }
}

// A single local marker survives loss of the in-memory ring buffer. The schema
// deliberately cannot contain meeting IDs, file paths, names, text or audio.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub(crate) enum SpeakerStage { Download, Analyze, Assign, Save }

#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub(crate) struct SpeakerTrace {
    unix_seconds: u64,
    nemotron: bool,
    requested: i32,
    pub stage: SpeakerStage,
    pub failed: bool,
}

fn trace_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    app.path().app_local_data_dir().ok().map(|d| d.join("last-speaker-job.json"))
}

impl SpeakerTrace {
    pub fn new(requested: i32, nemotron: bool) -> Self {
        Self {
            unix_seconds: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
            requested, nemotron, stage: SpeakerStage::Analyze, failed: false,
        }
    }

    pub fn mark(&mut self, app: &tauri::AppHandle, stage: SpeakerStage) {
        self.stage = stage;
        if let Some(path) = trace_path(app) {
            if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
            if let Ok(bytes) = serde_json::to_vec(self) {
                let _ = crate::transcript_store::atomic_write(&path, &bytes);
            }
        }
    }

    pub fn clear(app: &tauri::AppHandle) {
        if let Some(path) = trace_path(app) { let _ = std::fs::remove_file(path); }
    }

    fn label(&self) -> String {
        let engine = if self.nemotron { "Nemotron" } else { "CAM++" };
        let mode = if self.requested == 0 { "авто".to_owned() } else { self.requested.to_string() };
        let result = if self.failed { "ошибка" } else { "завершение не отмечено" };
        format!("{engine}, {mode}, {:?}, {result}, Unix {}", self.stage, self.unix_seconds)
    }
}

fn speaker_models(automatic: bool, manual: bool) -> String {
    let auto = if automatic { "Nemotron в комплекте" }
        else if manual { "CAM++" } else { "нет локальной модели" };
    let fixed = if manual { "CAM++ скачана" } else { "CAM++ не скачана" };
    format!("Говорящие (авто): {auto}\nГоворящие (вручную): {fixed}\n")
}

/// Текст отчёта: версия, машина, настройки, последние жалобы в логе.
pub fn build(app: &tauri::AppHandle, description: &str) -> String {
    use tauri::Manager;

    let state = app.state::<crate::AppState>();
    let settings = state.settings.lock().unwrap().clone();
    let model = state
        .engine
        .model_name
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| "не загружена".to_string());
    #[cfg(feature = "gigaam-v4")]
    let model = if crate::gigaam_v4::enabled(app) {
        "GigaAM v4".to_owned()
    } else {
        model
    };

    let os = crate::sys::os_version();

    let recent = RECENT
        .lock()
        .map(|r| r.join("\n"))
        .unwrap_or_default();

    let mut out = String::new();
    if !description.trim().is_empty() {
        out.push_str(description.trim());
        out.push_str("\n\n");
    }
    out.push_str("— — —\n");
    out.push_str(&format!("Sol Flow {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!(
        "{} {os}, {}\n",
        crate::sys::OS_NAME,
        crate::sys::cpu_name()
    ));
    out.push_str(&format!(
        "Память {} ГБ\n",
        crate::sys::memory_bytes() / 1_073_741_824
    ));
    out.push_str(&format!("Модель: {model}\n"));
    out.push_str(&format!(
        "Микрофон: {}\n",
        settings.input_device.unwrap_or_else(|| "системный".to_string())
    ));
    out.push_str(&format!("Сочетание: {}\n", settings.hotkey));
    out.push_str(&format!(
        "Универсальный доступ: {}\n",
        if crate::paste::accessibility_granted() { "выдан" } else { "нет" }
    ));
    out.push_str(&format!(
        "Загрузчик ссылок: {}\n",
        if crate::tools::ready() { "стоит" } else { "нет" }
    ));
    if !cfg!(target_os = "macos") {
        out.push_str(&format!(
            "ffmpeg: {}\n",
            if crate::tools::converter_ready() { "стоит" } else { "нет" }
        ));
    }
    out.push_str(&speaker_models(crate::diarize::has_nemotron(0), crate::diarize::models_ready(app)));
    if let Some(last) = trace_path(app).and_then(|path| std::fs::read(path).ok())
        .and_then(|data| serde_json::from_slice::<SpeakerTrace>(&data).ok()) {
        out.push_str(&format!("Последнее разделение голосов: {}\n", last.label()));
    }
    out.push_str(&format!(
        "Встреч: {}\n",
        crate::meetings::rows(app).len()
    ));

    if !recent.is_empty() {
        out.push_str("\nПоследние сообщения:\n");
        out.push_str(&recent);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_model_does_not_depend_on_the_manual_download() {
        let report = speaker_models(true, false);
        assert!(report.contains("Nemotron в комплекте"));
        assert!(report.contains("CAM++ не скачана"));
        assert!(speaker_models(false, true).contains("(авто): CAM++"));
        assert!(speaker_models(false, false).contains("нет локальной модели"));
    }
    #[test]
    fn diagnostic_marker_has_only_fixed_fields_and_no_free_text() {
        let mut marker = SpeakerTrace::new(0, true);
        marker.stage = SpeakerStage::Assign;
        let json = serde_json::to_value(marker).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 5);
        let last: SpeakerTrace = serde_json::from_value(json).unwrap();
        assert!(last.label().contains("Nemotron, авто, Assign, завершение не отмечено"));
    }
}
