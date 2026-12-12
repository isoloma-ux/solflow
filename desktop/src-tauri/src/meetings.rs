//! Раздел встреч: запись длинных встреч в WAV на диске, расшифровка в два
//! прохода с таймлайном, проекты-папки, импорт чужих аудио и видео, экспорт.
//! Порт MeetingService/MeetingStore с Android, поверх — проекты, которых на
//! телефоне нет.
//!
//! По каталогу на встречу в `Application Support/.../meetings/<id>/`:
//! внутри `audio.wav`, `meta.json` и, после расшифровки, `transcript.json`.
//! Аудио остаётся и после расшифровки — можно расшифровать заново другой
//! моделью. Список проектов — `projects.json` рядом с настройками.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::wav::{WavReader, WavWriter, SAMPLE_RATE};
use crate::{cleanup, segmenter};

#[cfg(feature = "gigaam-v4")]
mod v4;

// --- данные ----------------------------------------------------------------

pub const STATE_RECORDED: &str = "recorded";
pub const STATE_TRANSCRIBING: &str = "transcribing";
pub const STATE_DONE: &str = "done";
pub const STATE_FAILED: &str = "failed";

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Meta {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub seconds: f32,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub imported: bool,
    /// Id проекта из projects.json; None — «без проекта». Пустое не
    /// пишется: Android читает JSON null как строку «null».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Сколько говорящих нашла диаризация; 0 — ещё не запускалась.
    #[serde(default)]
    pub speakers: u32,
    /// Имена, которые пользователь дал говорящим, по их номерам.
    #[serde(default)]
    pub names: HashMap<String, String>,
    /// Саммери от локальной языковой модели; пустая строка — не делали.
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mindmap: Option<crate::mindmap::Map>,
    /// Почему не вышло, если не вышло: строку показывает список встреч.
    /// Молчаливая неудача — худшее, что может случиться с импортом.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Момент последнего сохранения (millis) — по нему синхронизация
    /// решает, чья правка новее, когда встречу поменяли на двух устройствах.
    #[serde(default)]
    pub updated: i64,
}

/// Одна реплика таймлайна: границы в секундах от начала записи.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Segment {
    pub s: f32,
    pub e: f32,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spk: Option<u32>,
    /// Acoustic candidates for a mixed fragment; optional for older clients.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spk_review: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Project {
    pub id: String,
    pub name: String,
}

/// Вопрос к записи и ответ локальной модели. Лежат в qa.json рядом со
/// встречей, в синхронизацию не ходят: телефону отвечать нечем, а ответы
/// привязаны к репликам этой расшифровки.
#[derive(Serialize, Deserialize, Clone)]
pub struct QaItem {
    pub q: String,
    pub a: String,
    pub at: i64,
}

/// Перевод расшифровки и саммери на один язык — translation-<код>.json
/// рядом со встречей. `count` — сколько реплик было в расшифровке: после
/// повторной расшифровки перевод устаревает и не показывается.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Translation {
    pub lang: String,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub segments: Vec<String>,
}

/// Разборы записи моделью и её тип — в extras.json рядом со встречей,
/// как и вопросы: десктоп считает, десктоп и показывает.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Extras {
    /// "meeting", "talk", "interview", "other"; пусто — ещё не определяли.
    #[serde(default)]
    pub kind: String,
    /// Готовые разборы по id из summary::BREAKDOWNS.
    #[serde(default)]
    pub items: HashMap<String, String>,
}

/// Строка списка встреч для интерфейса.
#[derive(Serialize)]
pub struct MeetingRow {
    pub id: i64,
    pub title: String,
    pub at: i64,
    pub seconds: f32,
    pub state: String,
    pub imported: bool,
    pub project: Option<String>,
    pub speakers: u32,
    /// Имена говорящих по номерам — их показывает и экспортирует окно.
    pub names: HashMap<String, String>,
    /// Почему не вышло, если не вышло.
    pub error: Option<String>,
    /// Проценты идущей работы; None — работа не идёт или без процентов.
    pub progress: Option<u8>,
    /// Скачано и всего байт, пока идёт загрузка по ссылке.
    pub fetched: Option<(u64, u64)>,
    /// Что за работа идёт: "transcribing" или "importing".
    pub phase: Option<String>,
    /// Саммери локальной модели; пустая строка — его ещё не делали.
    pub summary: String,
    /// Есть ли звук на этом компьютере. Приехавшая по синхронизации без
    /// звука встреча — обычное дело: расшифровать заново или разделить
    /// говорящих у неё нельзя, и кнопок для этого окно не рисует.
    pub audio: bool,
    pub updated: i64,
}

// --- состояние -------------------------------------------------------------

pub(crate) fn inference_gate(app: &AppHandle) -> Arc<Mutex<()>> {
    app.state::<MeetingState>().engine_gate.clone()
}

pub struct MeetingState {
    progress: Mutex<HashMap<i64, u8>>,
    phase: Mutex<HashMap<i64, &'static str>>,
    cancel: Mutex<HashMap<i64, Arc<AtomicBool>>>,
    /// Скачано и всего байт по ссылке — окно показывает мегабайты и скорость.
    fetched: Mutex<HashMap<i64, (u64, u64)>>,
    gguf_transcription: Mutex<Option<i64>>,
    recording_id: Mutex<Option<i64>>,
    rec_stop: Mutex<Option<Arc<AtomicBool>>>,
    rec_samples: Arc<AtomicU64>,
    rec_level: Arc<AtomicU32>,
    /// Запись на паузе: звук читается, но мимо файла.
    rec_paused: Arc<AtomicBool>,
    /// Движок один, и две расшифровки одновременно только мешают друг другу:
    /// по очереди суммарно быстрее. Ждущие висят «в очереди» — как на Android.
    engine_gate: Arc<Mutex<()>>,
}

impl MeetingState {
    pub fn new() -> Self {
        Self {
            progress: Mutex::new(HashMap::new()),
            phase: Mutex::new(HashMap::new()),
            cancel: Mutex::new(HashMap::new()),
            fetched: Mutex::new(HashMap::new()),
            gguf_transcription: Mutex::new(None),
            recording_id: Mutex::new(None),
            rec_stop: Mutex::new(None),
            rec_samples: Arc::new(AtomicU64::new(0)),
            rec_level: Arc::new(AtomicU32::new(0)),
            rec_paused: Arc::new(AtomicBool::new(false)),
            engine_gate: Arc::new(Mutex::new(())),
        }
    }
}

pub fn notify(app: &AppHandle) {
    crate::throttle::emit(app, "solflow-meetings");
}

// --- каталоги и файлы ------------------------------------------------------

fn root(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .map(|d| d.join("meetings"))
        .unwrap_or_default()
}

pub fn dir(app: &AppHandle, id: i64) -> PathBuf {
    root(app).join(id.to_string())
}

pub fn audio_file(app: &AppHandle, id: i64) -> PathBuf {
    dir(app, id).join("audio.wav")
}

/// Сколько байт занимает звук готовых записей — для настройки.
pub fn audio_usage(app: &AppHandle) -> u64 {
    rows(app)
        .into_iter()
        .filter(|m| m.state == "done")
        .filter_map(|m| std::fs::metadata(audio_file(app, m.id)).ok())
        .map(|md| md.len())
        .sum()
}

/// Удалить звук у всех готовых записей, кроме тех, над которыми сейчас
/// идёт работа. Возвращает, сколько байт освободилось.
pub fn purge_audio(app: &AppHandle) -> u64 {
    let state = app.state::<MeetingState>();
    let busy: std::collections::HashSet<i64> =
        state.phase.lock().unwrap().keys().copied().collect();
    let mut freed = 0;
    for m in rows(app) {
        if m.state != "done" || busy.contains(&m.id) {
            continue;
        }
        let path = audio_file(app, m.id);
        if let Ok(md) = std::fs::metadata(&path) {
            if std::fs::remove_file(&path).is_ok() {
                freed += md.len();
            }
        }
    }
    notify(app);
    freed
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Каждое сохранение — правка: штамп `updated` ставится здесь, а не у
/// вызывающих, чтобы его нельзя было забыть.
fn try_save_meta(app: &AppHandle, id: i64, meta: &Meta) -> Result<()> {
    let mut stamped = meta.clone();
    stamped.updated = now_ms();
    crate::transcript_store::atomic_write(
        &dir(app, id).join("meta.json"), &serde_json::to_vec_pretty(&stamped)?,
    )?;
    crate::mcp::invalidate(app);
    crate::sync::touch(app);
    Ok(())
}

fn save_meta(app: &AppHandle, id: i64, meta: &Meta) {
    if let Err(e) = try_save_meta(app, id, meta) {
        log::error!("не удалось сохранить встречу {id}: {e}");
        let _ = app.emit("solflow-save-failed", e.to_string());
    }
}

pub fn load_meta(app: &AppHandle, id: i64) -> Option<Meta> {
    let raw = std::fs::read_to_string(dir(app, id).join("meta.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_transcript(app: &AppHandle, id: i64, segments: &[Segment]) -> Result<()> {
    crate::transcript_store::atomic_write(
        &dir(app, id).join("transcript.json"), &serde_json::to_vec(segments)?,
    )?;
    crate::mcp::invalidate(app);
    crate::sync::touch(app);
    Ok(())
}

/// Все встречи на диске — по каталогам с meta.json.
pub fn local_ids(app: &AppHandle) -> Vec<i64> {
    std::fs::read_dir(root(app))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_string_lossy().parse::<i64>().ok())
        .filter(|id| dir(app, *id).join("meta.json").exists())
        .collect()
}

/// По каким встречам сейчас идёт работа — их синхронизация не трогает:
/// файлы под ними меняются, а запись и вовсе ещё пишется.
pub fn busy_ids(app: &AppHandle) -> std::collections::HashSet<i64> {
    let state = app.state::<MeetingState>();
    let mut ids: std::collections::HashSet<i64> =
        state.phase.lock().unwrap().keys().copied().collect();
    ids.extend(state.cancel.lock().unwrap().keys().copied());
    if let Some(rec) = *state.recording_id.lock().unwrap() {
        ids.insert(rec);
    }
    ids
}

/// Название для служебных строк вроде «Отправляю звук: …».
pub fn display_title(meta: &Meta) -> String {
    if meta.title.trim().is_empty() {
        "запись без названия".to_string()
    } else {
        meta.title.clone()
    }
}

pub fn load_qa(app: &AppHandle, id: i64) -> Vec<QaItem> {
    std::fs::read_to_string(dir(app, id).join("qa.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_qa(app: &AppHandle, id: i64, items: &[QaItem]) {
    let path = dir(app, id).join("qa.json");
    if path.parent().map(|p| p.exists()).unwrap_or(false) {
        let _ = std::fs::write(path, serde_json::to_string_pretty(items).unwrap());
    }
}

pub fn clear_qa(app: &AppHandle, id: i64) {
    let _ = std::fs::remove_file(dir(app, id).join("qa.json"));
}

fn translation_file(app: &AppHandle, id: i64, lang: &str) -> PathBuf {
    dir(app, id).join(format!("translation-{lang}.json"))
}

pub fn load_translation(app: &AppHandle, id: i64, lang: &str) -> Option<Translation> {
    let raw = std::fs::read_to_string(translation_file(app, id, lang)).ok()?;
    let t: Translation = serde_json::from_str(&raw).ok()?;
    // Перевод от прежней расшифровки — не показываем: реплики не совпадут.
    if t.count != load_transcript(app, id).len() {
        return None;
    }
    Some(t)
}

/// Коды языков, на которые запись уже переведена (и перевод актуален).
pub fn translations(app: &AppHandle, id: i64) -> Vec<String> {
    let count = load_transcript(app, id).len();
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir(app, id)) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(code) = name
                .strip_prefix("translation-")
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            let fresh = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|raw| serde_json::from_str::<Translation>(&raw).ok())
                .map(|t| t.count == count)
                .unwrap_or(false);
            if fresh {
                out.push(code.to_string());
            }
        }
    }
    out.sort();
    out
}

pub fn delete_translation(app: &AppHandle, id: i64, lang: &str) {
    let _ = std::fs::remove_file(translation_file(app, id, lang));
}

/// Перевод записи на язык — той же очередью, что саммери.
pub fn translate(app: &AppHandle, id: i64, lang: String) {
    if crate::summary::language_name(&lang).is_none() {
        return;
    }
    llm_job(app, id, "solflow-translation-error", "перевод", move |app, id, flag| {
        translate_job(app, id, &lang, flag)
    });
}

fn translate_job(app: &AppHandle, id: i64, lang: &str, flag: Arc<AtomicBool>) -> Result<()> {
    ensure_llm(app, id, &flag)?;
    let state = app.state::<MeetingState>();
    state.phase.lock().unwrap().insert(id, "translating");
    state.progress.lock().unwrap().insert(id, 0);
    notify(app);

    let meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    let segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }
    let lines: Vec<String> = segments.iter().map(|s| s.text.clone()).collect();

    // Реплики — почти вся работа; саммери — короткий хвост, поэтому
    // полоса до 95% идёт по репликам.
    let progress_app = app.clone();
    let translated = crate::summary::translate_lines(
        app,
        lang,
        &lines,
        move |pct| {
            let state = progress_app.state::<MeetingState>();
            state.progress.lock().unwrap().insert(id, (pct as u32 * 95 / 100) as u8);
            notify(&progress_app);
        },
        flag.clone(),
    )?;
    let summary = if meta.summary.trim().is_empty() {
        String::new()
    } else {
        match crate::summary::translate_text(app, lang, &meta.summary) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("саммери не перевелось: {e}");
                String::new()
            }
        }
    };

    let t = Translation {
        lang: lang.to_string(),
        count: segments.len(),
        summary,
        segments: translated,
    };
    std::fs::write(translation_file(app, id, lang), serde_json::to_string(&t)?)?;
    use tauri::Emitter;
    let _ = app.emit("solflow-translation", id);
    Ok(())
}

pub fn load_extras(app: &AppHandle, id: i64) -> Extras {
    std::fs::read_to_string(dir(app, id).join("extras.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn read_extras(path: &Path) -> Result<Extras> {
    match std::fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Extras::default()),
        Err(e) => Err(e.into()),
    }
}

fn try_save_extras(app: &AppHandle, id: i64, extras: &Extras) -> Result<()> {
    crate::transcript_store::atomic_write(
        &dir(app, id).join("extras.json"), &serde_json::to_vec_pretty(extras)?,
    )?;
    crate::mcp::invalidate(app);
    Ok(())
}

pub fn clear_extra(app: &AppHandle, id: i64, kind: &str) {
    let mut extras = load_extras(app, id);
    if extras.items.remove(kind).is_some() {
        if let Err(e) = try_save_extras(app, id, &extras) { log::warn!("разбор не удалён: {e}"); }
    }
}

/// Preserve manual choices and existing analyses, even if an old automatic
/// classification finishes after the user edits the type.
fn write_kind(path: &Path, kind: &str, automatic: bool) -> Result<()> {
    if !matches!(kind, "meeting" | "talk" | "interview" | "other") {
        return Err(anyhow!("неизвестный тип записи"));
    }
    let mut extras = read_extras(path)?;
    if automatic && !extras.kind.is_empty() { return Ok(()); }
    extras.kind = kind.to_owned();
    crate::transcript_store::atomic_write(path, &serde_json::to_vec_pretty(&extras)?)?;
    Ok(())
}

pub fn set_kind(app: &AppHandle, id: i64, kind: &str) -> Result<()> {
    let state = app.state::<MeetingState>();
    let busy = state.cancel.lock().unwrap();
    if busy.contains_key(&id) { return Err(anyhow!("запись сейчас обрабатывается")); }
    write_kind(&dir(app, id).join("extras.json"), kind, false)?;
    drop(busy);
    crate::mcp::invalidate(app);
    Ok(())
}

/// Начало расшифровки для коротких запросов к модели — названия и типа.
fn transcript_head(segments: &[Segment]) -> String {
    let mut head = String::new();
    for s in segments {
        head.push_str(&s.text);
        head.push(' ');
        if head.len() > 6000 {
            break;
        }
    }
    head
}

/// Classification uses only the transcript prefix. Its result is optional
/// after transcription, and never replaces an existing type.
fn classify_if_needed(app: &AppHandle, id: i64, segments: &[Segment], flag: Arc<AtomicBool>) -> Result<()> {
    if !load_extras(app, id).kind.is_empty() { return Ok(()); }
    if segments.is_empty() { return Err(anyhow!("расшифровки нет")); }
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
    let kind = crate::summary::classify(app, &transcript_head(segments), flag.clone())?;
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
    write_kind(&dir(app, id).join("extras.json"), &kind, true)?;
    crate::mcp::invalidate(app);
    Ok(())
}

impl MeetingState {
    /// Reserve phase + cancellation together. A delayed request from a
    /// previous render must never overwrite another operation's phase.
    fn reserve_analysis(&self, id: i64, name: &'static str) -> Option<Arc<AtomicBool>> {
        let mut cancel = self.cancel.lock().unwrap();
        let mut phase = self.phase.lock().unwrap();
        if cancel.contains_key(&id) || phase.contains_key(&id) { return None; }
        let flag = Arc::new(AtomicBool::new(false));
        cancel.insert(id, flag.clone());
        phase.insert(id, name);
        Some(flag)
    }

    fn wait_engine(&self, flag: &AtomicBool) -> Result<std::sync::MutexGuard<'_, ()>> {
        loop {
            if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
            match self.engine_gate.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::WouldBlock) =>
                    std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(std::sync::TryLockError::Poisoned(_)) =>
                    return Err(anyhow!("движок недоступен")),
            }
        }
    }
}

/// Only an explicit UI action starts this job. Viewing a saved recording
/// must not load a multi-gigabyte model, especially after an interrupted job.
pub fn detect_kind(app: &AppHandle, id: i64) -> bool {
    if !load_extras(app, id).kind.is_empty() { return false; }
    let state = app.state::<MeetingState>();
    let Some(flag) = state.reserve_analysis(id, "classifying") else { return false; };
    notify(app);
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<MeetingState>();
        let result = (|| -> Result<()> {
            crate::sync::wait_for_prior_sync(&app, &|| flag.load(Ordering::Relaxed))?;
            let _guard = state.wait_engine(&flag)?;
            let segments = load_transcript(&app, id);
            classify_if_needed(&app, id, &segments, flag.clone())
        })();
        state.phase.lock().unwrap().remove(&id);
        state.cancel.lock().unwrap().remove(&id);
        let status = match result {
            Ok(()) => "done",
            Err(_) if flag.load(Ordering::Relaxed) => "cancelled",
            Err(error) => {
                log::warn!("тип записи не определился: {error}");
                "failed"
            }
        };
        let _ = app.emit("solflow-kind-result", serde_json::json!({"id": id, "status": status}));
        let _ = app.emit("solflow-extras", id);
        notify(&app);
    });
    true
}

/// Расшифровка со временем в начале строк — для вопросов к записи. Реплики
/// склеиваются по двадцать секунд, чтобы метки не съедали контекст; при
/// смене говорящего строка начинается заново и подписывается его именем.
pub fn timed_text(meta: &Meta, segments: &[Segment]) -> String {
    let clock = |sec: f32| {
        let total = sec.max(0.0) as u64;
        let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
        if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m}:{s:02}")
        }
    };
    let name = |spk: u32| {
        meta.names
            .get(&spk.to_string())
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Говорящий {}", spk + 1))
    };
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut started = 0.0f32;
    let mut speaker: Option<u32> = None;
    for seg in segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        let new_line = current.is_empty()
            || seg.s - started >= 20.0
            || seg.spk != speaker
            || (seg.spk.is_none() && meta.speakers > 0);
        if new_line {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            started = seg.s;
            speaker = seg.spk;
            current = match seg.spk {
                Some(spk) => format!("[{}] {}: {}", clock(seg.s), name(spk), text),
                None if seg.voices.len() > 1 => format!("[{}] [Несколько голосов, требуется проверка]: {}", clock(seg.s), text),
                None if meta.speakers > 0 || seg.spk_review => format!("[{}] [Голос не определён]: {}", clock(seg.s), text),
                None => format!("[{}] {}", clock(seg.s), text),
            };
        } else {
            current.push(' ');
            current.push_str(text);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines.join("\n")
}

pub fn load_transcript(app: &AppHandle, id: i64) -> Vec<Segment> {
    crate::transcript_store::read_visible(&dir(app, id))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

fn create(app: &AppHandle, imported: bool) -> Result<(i64, Meta)> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let meta = Meta {
        title: String::new(),
        at: now,
        seconds: 0.0,
        state: STATE_RECORDED.to_string(),
        imported,
        project: None,
        speakers: 0,
        names: HashMap::new(),
        summary: String::new(),
        mindmap: None,
        error: None,
        updated: now,
    };
    std::fs::create_dir_all(dir(app, now))?;
    save_meta(app, now, &meta);
    Ok((now, meta))
}

/// Все встречи, новые сверху. Каталоги без meta.json — мусор, пропускаем.
pub fn rows(app: &AppHandle) -> Vec<MeetingRow> {
    let state = app.state::<MeetingState>();
    let progress = state.progress.lock().unwrap();
    let phase = state.phase.lock().unwrap();
    let fetched = state.fetched.lock().unwrap();
    let recording = *state.recording_id.lock().unwrap();

    let mut list: Vec<MeetingRow> = std::fs::read_dir(root(app))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().to_string_lossy().parse::<i64>().ok())
        .filter_map(|id| {
            let mut m = load_meta(app, id)?;
            // Приложение погибло посреди записи: звук на диске есть, а в
            // meta.json длительность так и осталась нулевой. Считаем её по
            // файлу — иначе встреча выглядит пустой и её нечем расшифровать.
            if m.seconds == 0.0 && recording.map(|r| r != id).unwrap_or(true) {
                if let Ok(wav) = WavReader::open(&audio_file(app, id)) {
                    if wav.total_samples > 0 {
                        m.seconds = wav.total_samples as f32 / SAMPLE_RATE as f32;
                        save_meta(app, id, &m);
                    }
                }
            }
            Some(MeetingRow {
                id,
                title: m.title,
                at: m.at,
                seconds: m.seconds,
                state: m.state,
                imported: m.imported,
                project: m.project,
                speakers: m.speakers,
                names: m.names,
                error: m.error,
                progress: progress.get(&id).copied(),
                fetched: fetched.get(&id).copied(),
                phase: phase.get(&id).map(|p| p.to_string()),
                summary: m.summary,
                audio: audio_file(app, id).exists(),
                updated: m.updated,
            })
        })
        .collect();
    list.sort_by_key(|m| std::cmp::Reverse(m.at));
    list
}

pub fn rename(app: &AppHandle, id: i64, title: String) {
    if let Some(mut m) = load_meta(app, id) {
        m.title = title.trim().to_string();
        save_meta(app, id, &m);
        notify(app);
    }
}

/// Имя говорящего: пустое возвращает подпись «Говорящий N».
pub fn rename_speaker(app: &AppHandle, id: i64, speaker: u32, name: String) {
    if let Some(mut m) = load_meta(app, id) {
        let name = name.trim().to_string();
        if name.is_empty() {
            m.names.insert(speaker.to_string(), String::new());
        } else {
            m.names.insert(speaker.to_string(), name);
        }
        save_meta(app, id, &m);
        notify(app);
    }
}

/// Optimistic per-fragment correction. A snapshot precedes every write.
pub fn assign_speaker(app: &AppHandle, id: i64, index: usize, expected: &Segment, speaker: Option<u32>) -> Result<()> {
    let state = app.state::<MeetingState>();
    let busy = state.cancel.lock().unwrap();
    if busy.contains_key(&id) { return Err(anyhow!("запись сейчас обрабатывается")); }
    let m = load_meta(app, id).ok_or_else(|| anyhow!("запись не найдена"))?;
    if speaker.is_some_and(|s| s >= m.speakers) { return Err(anyhow!("говорящий не найден")); }
    let mut segments = load_transcript(app, id);
    if segments.get(index) != Some(expected) { return Err(anyhow!("расшифровка изменилась; откройте запись заново")); }
    crate::transcript_store::TranscriptDraft::begin(&dir(app, id))?;
    segments[index].spk = speaker;
    segments[index].voices.clear();
    segments[index].spk_review = speaker.is_none();
    save_transcript(app, id, &segments)?;
    try_save_meta(app, id, &m)?;
    drop(busy);
    notify(app);
    Ok(())
}

pub fn set_project(app: &AppHandle, id: i64, project: Option<String>) {
    if let Some(mut m) = load_meta(app, id) {
        m.project = project;
        save_meta(app, id, &m);
        notify(app);
    }
}

pub fn delete(app: &AppHandle, id: i64) -> anyhow::Result<()> {
    crate::sync::local_change(app, || {
        if busy_ids(app).contains(&id) { anyhow::bail!("Запись обрабатывается / Recording is being processed") }
        crate::trash::retain(app,id,true)?;
        crate::sync::note_deleted(app,id);
        crate::mcp::invalidate(app); notify(app); Ok(())
    })
}

/// Что нашлось внутри одной записи: сколько совпадений и первые из них
/// с временем и куском текста вокруг слова.
#[derive(Serialize)]
pub struct Hit {
    pub id: i64,
    pub count: usize,
    /// До трёх фрагментов: время реплики и текст с найденным словом.
    pub quotes: Vec<(f32, String)>,
}

/// Ищет по названию и тексту расшифровки, регистр не важен. Возвращает не
/// просто список записей, а где именно нашлось: по одному совпадению
/// пролистывать всю расшифровку невозможно.
pub fn search(app: &AppHandle, query: &str) -> Vec<Hit> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }

    rows(app)
        .into_iter()
        .filter_map(|m| {
            let in_title = m.title.to_lowercase().contains(&needle);
            let segments = load_transcript(app, m.id);
            let matches: Vec<&Segment> = segments
                .iter()
                .filter(|s| s.text.to_lowercase().contains(&needle))
                .collect();
            if !in_title && matches.is_empty() {
                return None;
            }
            Some(Hit {
                id: m.id,
                count: matches.len(),
                quotes: matches
                    .iter()
                    .take(3)
                    .map(|s| (s.s, quote_around(&s.text, &needle)))
                    .collect(),
            })
        })
        .collect()
}

/// Кусок реплики вокруг найденного слова: целую реплику в списке не
/// показать, а без контекста непонятно, то ли это.
fn quote_around(text: &str, needle: &str) -> String {
    const AROUND: usize = 60;
    let lower = text.to_lowercase();
    let Some(at) = lower.find(needle) else {
        return text.chars().take(AROUND * 2).collect();
    };

    // Границы режем по символам, а не байтам: кириллица двухбайтовая.
    let before: usize = text[..at].chars().count();
    let start = before.saturating_sub(AROUND);
    let end = (before + needle.chars().count() + AROUND).min(text.chars().count());

    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(text.chars().skip(start).take(end - start));
    if end < text.chars().count() {
        out.push('…');
    }
    out
}

// --- проекты ---------------------------------------------------------------

fn projects_file(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .map(|d| d.join("projects.json"))
        .unwrap_or_default()
}

pub fn projects(app: &AppHandle) -> Vec<Project> {
    std::fs::read_to_string(projects_file(app))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_projects(app: &AppHandle, list: &[Project]) {
    if let Some(parent) = projects_file(app).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(
        projects_file(app),
        serde_json::to_string_pretty(list).unwrap(),
    );
    crate::mcp::invalidate(app);
    crate::sync::touch(app);
}

/// Список проектов целиком — так его приносит синхронизация. Встречи из
/// пропавших проектов остаются, просто выходят из них, как при удалении
/// проекта руками.
pub fn replace_projects(app: &AppHandle, list: &[Project]) {
    let alive: std::collections::HashSet<&str> = list.iter().map(|p| p.id.as_str()).collect();
    for id in local_ids(app) {
        if let Some(mut m) = load_meta(app, id) {
            if m.project.as_deref().map(|p| !alive.contains(p)).unwrap_or(false) {
                m.project = None;
                save_meta(app, id, &m);
            }
        }
    }
    save_projects(app, list);
    notify(app);
}

pub fn create_project(app: &AppHandle, name: String) -> Option<Project> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let mut list = projects(app);
    let project = Project {
        id: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            .to_string(),
        name,
    };
    list.push(project.clone());
    save_projects(app, &list);
    notify(app);
    Some(project)
}

pub fn rename_project(app: &AppHandle, id: &str, name: String) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    let mut list = projects(app);
    if let Some(p) = list.iter_mut().find(|p| p.id == id) {
        p.name = name;
        save_projects(app, &list);
        notify(app);
    }
}

/// Удаляет проект; его встречи становятся «без проекта», записи остаются.
pub fn delete_project(app: &AppHandle, id: &str) {
    let list: Vec<Project> = projects(app).into_iter().filter(|p| p.id != id).collect();
    save_projects(app, &list);
    for m in rows(app) {
        if m.project.as_deref() == Some(id) {
            set_project(app, m.id, None);
        }
    }
    notify(app);
}

// --- запись ----------------------------------------------------------------

#[derive(Serialize, Clone)]
struct RecEvent {
    active: bool,
    seconds: u64,
    level: f32,
    paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn emit_rec(app: &AppHandle, active: bool, seconds: u64, level: f32, error: Option<String>) {
    let paused = app
        .state::<MeetingState>()
        .rec_paused
        .load(Ordering::Relaxed);
    let _ = app.emit(
        "solflow-meetrec",
        RecEvent {
            active,
            seconds,
            // На паузе волна лежит: уровень из колбэка микрофона живой,
            // но показывать его — врать, что звук пишется.
            level: if paused { 0.0 } else { level },
            paused,
            error,
        },
    );
}

pub fn record_start(app: &AppHandle) -> Result<()> {
    let state = app.state::<MeetingState>();
    if state.recording_id.lock().unwrap().is_some() {
        return Ok(());
    }

    let (id, meta) = create(app, false)?;
    let stop = Arc::new(AtomicBool::new(false));
    *state.recording_id.lock().unwrap() = Some(id);
    *state.rec_stop.lock().unwrap() = Some(stop.clone());
    state.rec_samples.store(0, Ordering::Relaxed);
    state.rec_level.store(0f32.to_bits(), Ordering::Relaxed);
    state.rec_paused.store(false, Ordering::Relaxed);

    let handle = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = record_loop(&handle, id, stop) {
            log::error!("запись встречи: {e}");
            let state = handle.state::<MeetingState>();
            *state.recording_id.lock().unwrap() = None;
            *state.rec_stop.lock().unwrap() = None;
            // Встреча без звука в списке бессмысленна — убираем след.
            let _ = std::fs::remove_dir_all(dir(&handle, id));
            emit_rec(&handle, false, 0, 0.0, Some(format!("{e}")));
            notify(&handle);
            return;
        }
        let state = handle.state::<MeetingState>();
        *state.recording_id.lock().unwrap() = None;
        *state.rec_stop.lock().unwrap() = None;
        emit_rec(&handle, false, 0, 0.0, None);

        let seconds = state.rec_samples.load(Ordering::Relaxed) as f32 / SAMPLE_RATE as f32;
        let mut meta = load_meta(&handle, id).unwrap_or(meta);
        meta.seconds = seconds;
        save_meta(&handle, id, &meta);
        notify(&handle);
        // Расшифровка стартует сама: пользователь просил результат, а не
        // промежуточное состояние «записано, нажмите ещё раз».
        transcribe(&handle, id);
    });

    // Пульс записи для интерфейса: таймер и волна.
    let pulse = app.clone();
    std::thread::spawn(move || loop {
        let state = pulse.state::<MeetingState>();
        if state.recording_id.lock().unwrap().is_none() {
            break;
        }
        let seconds = state.rec_samples.load(Ordering::Relaxed) / SAMPLE_RATE as u64;
        let level = f32::from_bits(state.rec_level.load(Ordering::Relaxed));
        emit_rec(&pulse, true, seconds, level, None);
        std::thread::sleep(std::time::Duration::from_millis(200));
    });

    notify(app);
    Ok(())
}

pub fn record_stop(app: &AppHandle) {
    let state = app.state::<MeetingState>();
    let guard = state.rec_stop.lock().unwrap();
    if let Some(stop) = guard.as_ref() {
        stop.store(true, Ordering::Relaxed);
    }
}

/// Пауза записи: микрофон продолжает читаться, но мимо файла — таймер и
/// волна замирают сами, а в WAV не остаётся ни стыка, ни тишины.
pub fn record_pause(app: &AppHandle) {
    let state = app.state::<MeetingState>();
    if state.recording_id.lock().unwrap().is_none() {
        return;
    }
    let paused = !state.rec_paused.load(Ordering::Relaxed);
    state.rec_paused.store(paused, Ordering::Relaxed);
    let seconds = state.rec_samples.load(Ordering::Relaxed) / SAMPLE_RATE as u64;
    emit_rec(app, true, seconds, 0.0, None);
}

/// Пишет с микрофона на диск, пока не попросят остановиться. Живёт в своём
/// треде: cpal-поток не Send, а диктовка держит собственный поток — записи
/// друг другу не мешают.
fn record_loop(app: &AppHandle, id: i64, stop: Arc<AtomicBool>) -> Result<()> {
    let state = app.state::<MeetingState>();
    let samples = state.rec_samples.clone();
    let level = state.rec_level.clone();

    let wanted = app
        .state::<crate::AppState>()
        .settings
        .lock()
        .unwrap()
        .input_device
        .clone();
    let device = crate::audio::pick_device(&wanted).ok_or_else(|| anyhow!("микрофон не найден"))?;
    let config = device
        .default_input_config()
        .map_err(|e| anyhow!("микрофон не открылся: {e}"))?;
    let src_rate = config.sample_rate().0 as usize;
    let channels = config.channels() as usize;

    let (tx, rx) = channel::<Vec<f32>>();
    let cb_level = level.clone();
    let stream = device
        .build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                let mut sum = 0.0f64;
                let mut mono = Vec::with_capacity(data.len() / channels.max(1));
                for frame in data.chunks_exact(channels.max(1)) {
                    let v = frame.iter().sum::<f32>() / channels.max(1) as f32;
                    mono.push(v);
                    sum += (v as f64) * (v as f64);
                }
                if !mono.is_empty() {
                    let rms = (sum / mono.len() as f64).sqrt();
                    let shown = ((rms.sqrt() * 2.2) as f32).clamp(0.0, 1.0);
                    cb_level.store(shown.to_bits(), Ordering::Relaxed);
                }
                let _ = tx.send(mono);
            },
            |e| log::error!("ошибка аудиопотока встречи: {e}"),
            None,
        )
        .map_err(|e| anyhow!("не удалось открыть поток: {e}"))?;
    stream.play().map_err(|e| anyhow!("поток не стартовал: {e}"))?;

    let mut wav = WavWriter::create(&audio_file(app, id))?;
    let mut resampler = Downsampler::new(src_rate, SAMPLE_RATE);
    let mut out = Vec::new();

    let paused = state.rec_paused.clone();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            // На паузе куски выбрасываются: буфер не копится, файл не растёт.
            Ok(_) if paused.load(Ordering::Relaxed) => {}
            Ok(chunk) => {
                out.clear();
                resampler.feed(&chunk, &mut out);
                wav.write(&out)?;
                samples.store(wav.samples_written(), Ordering::Relaxed);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
    }

    // Гибель посреди записи не теряет звук: он уже на диске, а заголовок WAV
    // чинится по длине файла при чтении. Здесь — штатный хвост.
    drop(stream);
    while let Ok(chunk) = rx.try_recv() {
        if paused.load(Ordering::Relaxed) {
            continue;
        }
        out.clear();
        resampler.feed(&chunk, &mut out);
        wav.write(&out)?;
    }
    let written = wav.finish()?;
    samples.store(written, Ordering::Relaxed);
    level.store(0f32.to_bits(), Ordering::Relaxed);
    Ok(())
}

/// Потоковое приведение частоты к 16 кГц: кусок за куском, с переносом
/// хвоста между вызовами. Вниз — среднее по интервалу, вверх — линейная
/// интерполяция; та же математика, что в audio::resample, но позиция
/// считается дробью src/dst в целых числах. Часовая запись — это сотни
/// миллионов шагов, и накопленная ошибка f64 сдвигала бы границы окон,
/// а с ней и таймкоды таймлайна.
pub struct Downsampler {
    src: u64,
    dst: u64,
    /// Позиция во входных отсчётах, умноженная на dst.
    pos: u64,
    /// Сколько входных отсчётов уже выброшено из буфера.
    dropped: u64,
    buf: Vec<f32>,
}

impl Downsampler {
    pub fn new(src: usize, dst: usize) -> Self {
        Self {
            src: src as u64,
            dst: dst as u64,
            pos: 0,
            dropped: 0,
            buf: Vec::new(),
        }
    }

    pub fn feed(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.src == self.dst {
            out.extend_from_slice(input);
            return;
        }
        self.buf.extend_from_slice(input);
        let available = self.dropped + self.buf.len() as u64;

        if self.src > self.dst {
            // Вниз: среднее по интервалу — заодно фильтр от алиасинга.
            while (self.pos + self.src) / self.dst <= available {
                let from = (self.pos / self.dst - self.dropped) as usize;
                let to = (((self.pos + self.src) / self.dst - self.dropped) as usize)
                    .min(self.buf.len());
                let sum: f32 = self.buf[from..to].iter().sum();
                out.push(sum / (to - from).max(1) as f32);
                self.pos += self.src;
            }
        } else {
            // Вверх: линейная интерполяция между соседними отсчётами.
            while self.pos / self.dst + 1 < available {
                let index = self.pos / self.dst;
                let i = (index - self.dropped) as usize;
                let frac = (self.pos - index * self.dst) as f32 / self.dst as f32;
                out.push(self.buf[i] * (1.0 - frac) + self.buf[i + 1] * frac);
                self.pos += self.src;
            }
        }

        // Хвост, который ещё понадобится следующему окну, остаётся в буфере.
        let keep_from = self.pos / self.dst;
        let used = (keep_from - self.dropped) as usize;
        self.buf.drain(..used.min(self.buf.len()));
        self.dropped = keep_from;
    }
}

#[cfg(test)]
mod tests {
    use super::{Downsampler, SAMPLE_RATE};

    #[test]
    fn speaker_metadata_failure_restores_previous_or_partial_transcript() {
        use crate::transcript_store::{read_visible, TranscriptDraft};
        for name in ["transcript.json", "transcript.partial.json"] {
            let meeting = tempfile::tempdir().unwrap();
            let path = meeting.path();
            std::fs::write(path.join(name), b"previous").unwrap();
            let draft = TranscriptDraft::begin(path).unwrap();
            std::fs::create_dir(path.join("meta.json")).unwrap(); // Force rename failure.
            assert!(draft.save_speakers(b"new", b"names").is_err());
            assert_eq!(read_visible(path).unwrap(), b"previous");
            std::fs::remove_dir(path.join("meta.json")).unwrap();
            let retry = TranscriptDraft::begin(path).unwrap();
            retry.save_speakers(b"new", b"names").unwrap();
            assert_eq!(read_visible(path).unwrap(), b"new");
            assert_eq!(std::fs::read(path.join("meta.json")).unwrap(), b"names");
        }
    }

    #[test]
    fn classification_and_diarization_have_an_exclusive_cancellable_slot() {
        let state = super::MeetingState::new();
        for (first, second) in [("classifying", "speaker_queue"), ("speaker_queue", "classifying")] {
            let flag = state.reserve_analysis(7, first).unwrap();
            assert!(state.reserve_analysis(7, second).is_none());
            assert_eq!(state.phase.lock().unwrap()[&7], first);
            let _busy = state.engine_gate.lock().unwrap();
            state.cancel.lock().unwrap().remove(&7).unwrap().store(true, super::Ordering::Relaxed);
            assert!(state.wait_engine(&flag).is_err());
            state.phase.lock().unwrap().remove(&7);
        }
    }

    #[test]
    fn automatic_kind_never_replaces_manual_type_or_existing_analyses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("extras.json");
        std::fs::write(&path, br#"{"kind":"","items":{"tasks":"original"}}"#).unwrap();
        super::write_kind(&path, "meeting", true).unwrap();
        super::write_kind(&path, "talk", false).unwrap();
        super::write_kind(&path, "interview", true).unwrap();
        assert!(super::write_kind(&path, "invalid", true).is_err());
        let stored: super::Extras = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored.kind, "talk");
        assert_eq!(stored.items["tasks"], "original");
        std::fs::write(&path, b"incomplete").unwrap();
        assert!(super::write_kind(&path, "meeting", true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"incomplete");
    }

    fn tone(src: usize, seconds: usize) -> Vec<f32> {
        (0..src * seconds)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / src as f32).sin())
            .collect()
    }

    /// Нарезка на куски не должна менять результат: если стык теряет или
    /// задваивает отсчёты, звук уезжает от таймкодов таймлайна.
    #[test]
    fn chunked_matches_single_feed() {
        let src = 44_100usize;
        let input = tone(src, 3);

        let mut whole = Vec::new();
        Downsampler::new(src, SAMPLE_RATE).feed(&input, &mut whole);

        for size in [1, 7, 1024, 4096] {
            let mut streamed = Vec::new();
            let mut down = Downsampler::new(src, SAMPLE_RATE);
            for chunk in input.chunks(size) {
                down.feed(chunk, &mut streamed);
            }
            assert_eq!(
                streamed.len(),
                whole.len(),
                "куски по {size}: длина разошлась"
            );
            for i in 0..whole.len() {
                assert!(
                    (streamed[i] - whole[i]).abs() < 1e-6,
                    "куски по {size}: отсчёт {i} разошёлся"
                );
            }
        }
    }

    /// Длина и темп совпадают с разовым ресемплером диктовки: расхождения
    /// допускаются только на краях окон усреднения, где точная позиция
    /// попадает ровно на целый отсчёт.
    #[test]
    fn keeps_pace_with_one_shot() {
        let src = 44_100usize;
        let input = tone(src, 3);

        let mut streamed = Vec::new();
        let mut down = Downsampler::new(src, SAMPLE_RATE);
        for chunk in input.chunks(1024) {
            down.feed(chunk, &mut streamed);
        }
        let once = crate::audio::resample_for_test(&input, src, SAMPLE_RATE);

        assert!(
            (streamed.len() as i64 - once.len() as i64).abs() <= 2,
            "длины разошлись: {} против {}",
            streamed.len(),
            once.len()
        );
        let n = streamed.len().min(once.len());
        let drifted = (0..n).filter(|&i| (streamed[i] - once[i]).abs() > 0.05).count();
        assert!(
            drifted * 200 < n,
            "разошлось {drifted} отсчётов из {n} — похоже на дрейф, а не на края окон"
        );
    }

    /// Повышение частоты — редкий случай (микрофон на 8 кГц), но код тот же.
    #[test]
    fn upsampling_survives_chunks() {
        let src = 8_000usize;
        let input = tone(src, 2);

        let mut whole = Vec::new();
        Downsampler::new(src, SAMPLE_RATE).feed(&input, &mut whole);

        let mut streamed = Vec::new();
        let mut down = Downsampler::new(src, SAMPLE_RATE);
        for chunk in input.chunks(333) {
            down.feed(chunk, &mut streamed);
        }
        assert_eq!(streamed.len(), whole.len());
        for i in 0..whole.len() {
            assert!((streamed[i] - whole[i]).abs() < 1e-6, "отсчёт {i} разошёлся");
        }
        // Вверх — значит выходных отсчётов должно стать вдвое больше.
        assert!(streamed.len() > input.len());
    }
}

// --- расшифровка -----------------------------------------------------------

/// Идёт ли сейчас работа хоть над одной встречей. Сторож, выгружающий
/// модель по простою, обязан это знать: расшифровка встречи для него
/// выглядела бездействием, и он вынимал модель прямо из-под неё — отсюда
/// «модель не загружена» посреди двухчасовой записи.
pub fn busy(app: &AppHandle) -> bool {
    !app.state::<MeetingState>().phase.lock().unwrap().is_empty()
}

pub fn transcribe(app: &AppHandle, id: i64) {
    let state = app.state::<MeetingState>();
    // Встреча приехала по синхронизации без звука — расшифровывать нечего,
    // и говорим об этом сразу, а не после «запись пустая».
    if !audio_file(app, id).exists() {
        let _ = app.emit(
            "solflow-import-failed",
            "Звука этой записи на этом компьютере нет — включите передачу звука в настройках синхронизации".to_string(),
        );
        return;
    }
    {
        let mut cancel = state.cancel.lock().unwrap();
        if cancel.contains_key(&id) {
            return;
        }
        cancel.insert(id, Arc::new(AtomicBool::new(false)));
    }
    state.progress.lock().unwrap().insert(id, 0);
    state.phase.lock().unwrap().insert(id, "queued");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        // Очередь: движок отдаётся расшифровкам по одной. Пока чужая идёт,
        // эта висит с подписью «в очереди», и её можно отменить.
        let gate = app.state::<MeetingState>().engine_gate.clone();
        let _turn = gate.lock().unwrap();

        let state = app.state::<MeetingState>();
        let cancelled_in_queue = state
            .cancel
            .lock()
            .unwrap()
            .get(&id)
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(true);
        let result = if cancelled_in_queue {
            Ok(())
        } else {
            state.phase.lock().unwrap().insert(id, "transcribing");
            notify(&app);
            transcribe_job(&app, id)
        };
        let state = app.state::<MeetingState>();
        let cancelled = state
            .cancel
            .lock()
            .unwrap()
            .get(&id)
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(false);
        state.cancel.lock().unwrap().remove(&id);
        state.progress.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);

        if cancelled {
            if let Some(mut m) = load_meta(&app, id) {
                if m.state == STATE_TRANSCRIBING {
                    m.state = if dir(&app, id).join("transcript.json").exists() {
                        STATE_DONE
                    } else {
                        STATE_RECORDED
                    }.to_string();
                    save_meta(&app, id, &m);
                }
            }
        }
        if let Err(e) = result {
            log::error!("расшифровка не удалась: {e}");
            if !cancelled {
                if let Some(mut m) = load_meta(&app, id) {
                    m.state = STATE_FAILED.to_string();
                    // Причину храним рядом: «не удалось расшифровать» без
                    // объяснения — это тупик и для человека, и для разбора.
                    m.error = Some(e.to_string());
                    save_meta(&app, id, &m);
                }
            }
        }
        notify(&app);
    });
}

fn transcribe_job(app: &AppHandle, id: i64) -> Result<()> {
    let mut meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    let mut wav = WavReader::open(&audio_file(app, id))?;
    if wav.total_samples < SAMPLE_RATE as u64 / 2 {
        return Err(anyhow!("запись пустая"));
    }

    let draft = crate::transcript_store::TranscriptDraft::begin(&dir(app, id))?;
    meta.state = STATE_TRANSCRIBING.to_string();
    try_save_meta(app, id, &meta)?;
    notify(app);

    let state = app.state::<MeetingState>();
    let cancelled = || {
        state
            .cancel
            .lock()
            .unwrap()
            .get(&id)
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(true)
    };

    let progress = |pct| {
        let changed = state.progress.lock().unwrap().insert(id, pct) != Some(pct);
        if changed {
            notify(app);
        }
    };
    let mut segments = Vec::new();
    let mut raw_segments = Vec::new();
    let mut checkpoint = |rows: Vec<TimedText>| -> Result<()> {
        for (s, e, raw_text) in rows {
            let text = cleanup::clean(&raw_text);
            let raw = Segment {
                s, e, text: raw_text, spk: None, voices: Vec::new(), spk_review: false,
            };
            if !text.is_empty() {
                segments.push(Segment { text, ..raw.clone() });
            }
            raw_segments.push(raw);
        }
        draft.checkpoint(&serde_json::to_vec(&segments)?, &serde_json::to_vec(&raw_segments)?)?;
        Ok(())
    };

    if crate::using_v4(app) {
        #[cfg(feature = "gigaam-v4")]
        {
            let mut session = crate::gigaam_v4::Session::open_installed(app)?;
            v4::transcribe(&mut session, &mut wav, &cancelled, &progress, &mut checkpoint)?;
        }
    } else {
        crate::load_selected_gguf(app)?;
        let app_state = app.state::<crate::AppState>();
        let engine = &app_state.engine;
        engine.clear_cancel();
        *state.gguf_transcription.lock().unwrap() = Some(id);
        let result = transcribe_gguf(engine, &mut wav, &cancelled, &progress, &mut checkpoint);
        *state.gguf_transcription.lock().unwrap() = None;
        engine.clear_cancel();
        *app_state.last_used.lock().unwrap() = std::time::Instant::now();
        result?;
    }
    if cancelled() {
        return Ok(());
    }
    if segments.is_empty() {
        return Err(anyhow!(crate::lang::t(app, "Речь не распознана. Прежний текст и звук сохранены.")));
    }
    draft.commit()?;
    crate::sync::touch(app);
    meta.state = STATE_DONE.to_string();
    meta.error = None;
    // Сначала подтверждённое сохранение, только потом удаление звука.
    try_save_meta(app, id, &meta)?;

    // Настройка «удалять звук после расшифровки»: текст готов, файл в
    // сотни мегабайт больше не нужен.
    let drop_audio = app
        .state::<crate::AppState>()
        .settings
        .lock()
        .unwrap()
        .meeting_audio
        == "delete_done";
    if drop_audio {
        let _ = std::fs::remove_file(audio_file(app, id));
    }

    // Автоназвание: безымянной встрече — короткое имя от модели саммери,
    // если та уже скачана (качать гигабайты ради названия не станем).
    // Ошибка названия не должна валить готовую расшифровку — молча живём
    // с «Встречей 1 сентября».
    if meta.title.trim().is_empty() && crate::summary::model_ready(app) {
        match crate::summary::title(app, &transcript_head(&segments)) {
            Ok(title) if !title.is_empty() => meta.title = title,
            Ok(_) => {}
            Err(e) => log::warn!("автоназвание не удалось: {e}"),
        }
    }
    // Тип записи — тем же коротким заходом: от него зависят саммери и
    // набор разборов.
    if crate::summary::model_ready(app) && !cancelled() {
        let flag = state.cancel.lock().unwrap().get(&id).cloned();
        if let Some(flag) = flag {
            if let Err(error) = classify_if_needed(app, id, &segments, flag) {
                if !cancelled() { log::warn!("тип записи не определился: {error}"); }
            }
        }
    }

    save_meta(app, id, &meta);
    Ok(())
}

type TimedText = (f32, f32, String);

fn transcribe_gguf(
    engine: &crate::engine::Engine,
    wav: &mut WavReader,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(u8),
    checkpoint: &mut dyn FnMut(Vec<TimedText>) -> Result<()>,
) -> Result<()> {
    let total = wav.total_samples;
    let frame = segmenter::frame_samples(SAMPLE_RATE);
    // Первый проход: энергии кадров всего файла. Для двух часов это 360
    // тысяч float — копейки по сравнению с самим звуком.
    let frames = (total / frame as u64) as usize;
    let mut loud = Vec::with_capacity(frames);
    let block = frame * 500;
    let mut offset = 0u64;
    while loud.len() < frames {
        if cancelled() {
            return Ok(());
        }
        let pcm = wav.read(offset, block)?;
        if pcm.is_empty() {
            break;
        }
        let mut o = 0usize;
        while o + frame <= pcm.len() && loud.len() < frames {
            loud.push(segmenter::frame_energy(&pcm, o, frame));
            o += frame;
        }
        offset += o as u64;
    }

    let max_single = (segmenter::MAX_SEGMENT_SEC * SAMPLE_RATE as f32) as u64;
    let cuts = if total <= max_single {
        Vec::new()
    } else {
        segmenter::cut_frames(&loud)
    };
    let mut bounds = vec![0u64];
    bounds.extend(cuts.iter().map(|&c| c as u64 * frame as u64));
    bounds.push(frames as u64 * frame as u64);
    let ranges: Vec<(u64, u64)> = bounds
        .windows(2)
        .map(|w| (w[0], w[1].min(total)))
        .filter(|(a, b)| b.saturating_sub(*a) > (frame * 5) as u64)
        .collect();

    for (index, (from, to)) in ranges.iter().enumerate() {
        if cancelled() {
            return Ok(());
        }
        let pcm = wav.read(*from, (*to - *from) as usize)?;
        // Брошенный по отмене кусок возвращает ошибку — это не поломка, а
        // ровно то, чего просил человек.
        let raw_text = match engine.transcribe_segment(&pcm) {
            Ok(text) => text,
            Err(e) => {
                if cancelled() {
                    return Ok(());
                }
                return Err(e);
            }
        };
        if cancelled() {
            return Ok(());
        }
        checkpoint(vec![(
            *from as f32 / SAMPLE_RATE as f32,
            *to as f32 / SAMPLE_RATE as f32,
            raw_text,
        )])?;
        progress((((index + 1) * 100) / ranges.len().max(1)).min(100) as u8);
    }
    Ok(())
}

// --- саммери ----------------------------------------------------------------

/// Саммери готовой встречи локальной моделью. Если модель ещё не скачана,
/// сначала тянем её (интерфейс предупреждает о размере заранее). Очередь
/// та же, что у расшифровок: движки тяжёлые, пусть ходят по одному.
pub fn summarize(app: &AppHandle, id: i64) {
    llm_job(app, id, "solflow-summary-error", "саммери", summarize_job);
}

/// Вопрос к записи — той же очередью и с той же отменой, что саммери.
pub fn ask(app: &AppHandle, id: i64, question: String) {
    llm_job(app, id, "solflow-qa-error", "вопрос к записи", move |app, id, flag| {
        ask_job(app, id, &question, flag)
    });
}

/// Разбор записи: решения и задачи, письмо по итогам или оглавление.
pub fn derive(app: &AppHandle, id: i64, kind: String) {
    let Some(b) = crate::summary::breakdown(&kind) else {
        return;
    };
    let phase: &'static str = b.id;
    let event = if kind == "mindmap" { "solflow-map-error" } else { "solflow-extras-error" };
    llm_job(app, id, event, "разбор записи", move |app, id, flag| {
        derive_job(app, id, phase, flag)
    });
}

fn derive_job(app: &AppHandle, id: i64, kind: &'static str, flag: Arc<AtomicBool>) -> Result<()> {
    ensure_llm(app, id, &flag)?;
    let state = app.state::<MeetingState>();
    state.phase.lock().unwrap().insert(id, kind);
    state.progress.lock().unwrap().insert(id, 0);
    notify(app);

    let meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    let segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }
    // Композициям (письмо, пост) время реплик ни к чему, выпискам — опора
    // для ссылок.
    let extras_path = dir(app, id).join("extras.json");
    let original = read_extras(&extras_path)?.items.remove(kind);
    let timed = crate::summary::breakdown(kind).map(|b| b.timed).unwrap_or(true);
    let text = if timed {
        timed_text(&meta, &segments)
    } else {
        segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };

    let progress_app = app.clone();
    let result = crate::summary::derive(
        app,
        kind,
        &text,
        move |pct| {
            let state = progress_app.state::<MeetingState>();
            state.progress.lock().unwrap().insert(id, pct);
            notify(&progress_app);
        },
        flag.clone(),
    )?;
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("Отменено")); }

    if kind == "mindmap" {
        let mut map = crate::mindmap::parse(&result)?;
        map.source = crate::mindmap::source(segments.iter().map(|s| s.text.as_str()));
        if map.source != crate::mindmap::source(load_transcript(app, id).iter().map(|s| s.text.as_str())) {
            return Err(anyhow!("Расшифровка изменилась; создайте карту заново"));
        }
        let mut current = load_meta(app, id).ok_or_else(|| anyhow!("запись не найдена"))?;
        if current.mindmap != meta.mindmap { return Err(anyhow!("Карта изменилась на другом устройстве; откройте её заново")); }
        crate::transcript_store::TranscriptDraft::begin(&dir(app, id))?;
        map.revised = now_ms().max(current.mindmap.as_ref().map_or(0, |m| m.revised + 1));
        current.mindmap = Some(map);
        try_save_meta(app, id, &current)?;
        let _ = app.emit("solflow-extras", id);
        return Ok(());
    }
    anyhow::ensure!(!result.trim().is_empty(), "Модель вернула пустой ответ. Попробуйте ещё раз.");
    let mut extras = read_extras(&extras_path)?;
    let current = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    if extras.items.get(kind) != original.as_ref() || load_transcript(app, id) != segments
        || (timed && current.names != meta.names) {
        return Err(anyhow!("Расшифровка изменилась. Повторите обработку."));
    }
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
    extras.items.insert(kind.to_string(), result);
    try_save_extras(app, id, &extras)?;
    use tauri::Emitter;
    let _ = app.emit("solflow-extras", id);
    Ok(())
}

/// Общая обвязка работ языковой модели над встречей: отметка отмены,
/// очередь движков, фаза и прогресс для окна, ошибка — событием.
fn llm_job(
    app: &AppHandle,
    id: i64,
    error_event: &'static str,
    what: &'static str,
    job: impl FnOnce(&AppHandle, i64, Arc<AtomicBool>) -> Result<()> + Send + 'static,
) {
    let state = app.state::<MeetingState>();
    {
        let mut cancel = state.cancel.lock().unwrap();
        if cancel.contains_key(&id) {
            return;
        }
        cancel.insert(id, Arc::new(AtomicBool::new(false)));
    }
    state.progress.lock().unwrap().insert(id, 0);
    state.phase.lock().unwrap().insert(id, "queued");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        let gate = app.state::<MeetingState>().engine_gate.clone();
        let _turn = gate.lock().unwrap();

        let state = app.state::<MeetingState>();
        let flag = state
            .cancel
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));

        let result = if flag.load(Ordering::Relaxed) {
            Ok(())
        } else {
            job(&app, id, flag.clone())
        };

        let state = app.state::<MeetingState>();
        let cancelled = flag.load(Ordering::Relaxed);
        state.cancel.lock().unwrap().remove(&id);
        state.progress.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);

        if error_event == "solflow-map-error" {
            if cancelled {
                let _ = app.emit("solflow-map-cancelled", id);
            } else if let Err(e) = &result {
                let error = e.to_string();
                let _ = crate::transcript_store::atomic_write(&dir(&app,id).join("mindmap-error.json"),
                    &serde_json::to_vec(&error).unwrap_or_default());
                let _ = app.emit("solflow-map-error", serde_json::json!({"id":id,"error":error}));
            } else {
                let _ = std::fs::remove_file(dir(&app,id).join("mindmap-error.json"));
                let _ = app.emit("solflow-map-ready", id);
            }
        }
        if let Err(e) = result {
            log::error!("{what}: не удалось: {e}");
            if !cancelled && error_event != "solflow-map-error" {
                use tauri::Emitter;
                let _ = app.emit(error_event, format!("{e}"));
            }
        }
        notify(&app);
    });
}

/// Докачать модель, если её нет, — с фазой и процентами в окне.
fn ensure_llm(app: &AppHandle, id: i64, flag: &Arc<AtomicBool>) -> Result<()> {
    let state = app.state::<MeetingState>();
    if !crate::summary::model_ready(app) {
        state.phase.lock().unwrap().insert(id, "llm_downloading");
        notify(app);
        crate::summary::download(
            app,
            &|pct| {
                let state = app.state::<MeetingState>();
                state.progress.lock().unwrap().insert(id, pct);
                notify(app);
            },
            &|| flag.load(Ordering::Relaxed),
        )?;
    }
    Ok(())
}

fn ask_job(app: &AppHandle, id: i64, question: &str, flag: Arc<AtomicBool>) -> Result<()> {
    ensure_llm(app, id, &flag)?;
    let state = app.state::<MeetingState>();
    state.phase.lock().unwrap().insert(id, "asking");
    state.progress.lock().unwrap().insert(id, 0);
    notify(app);

    let meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    let segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }
    let timed = timed_text(&meta, &segments);

    let progress_app = app.clone();
    let answer = crate::summary::ask(
        app,
        &timed,
        question,
        move |pct| {
            let state = progress_app.state::<MeetingState>();
            state.progress.lock().unwrap().insert(id, pct);
            notify(&progress_app);
        },
        flag,
    )?;

    let mut items = load_qa(app, id);
    items.push(QaItem {
        q: question.trim().to_string(),
        a: answer,
        at: now_ms(),
    });
    save_qa(app, id, &items);
    use tauri::Emitter;
    let _ = app.emit("solflow-qa", id);
    Ok(())
}

fn summarize_job(app: &AppHandle, id: i64, flag: Arc<AtomicBool>) -> Result<()> {
    let state = app.state::<MeetingState>();

    ensure_llm(app, id, &flag)?;

    state.phase.lock().unwrap().insert(id, "summarizing");
    state.progress.lock().unwrap().insert(id, 0);
    notify(app);

    let segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }
    // Don't immediately re-enter the native DLL in the main process if
    // classification failed in a worker. A manual type skips this step.
    classify_if_needed(app, id, &segments, flag.clone())?;
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
    let kind = read_extras(&dir(app, id).join("extras.json"))?.kind;
    let original = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    let text = if kind == "meeting" || kind.is_empty() {
        timed_text(&original, &segments)
    } else {
        segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n")
    };

    // Кто считает — в лог и в окно: пользователь с видеокартой должен
    // видеть, что она в деле (и мы — если вдруг нет).
    let devices = crate::summary::devices();
    if !devices.is_empty() {
        log::info!("саммери считают: {devices}");
        use tauri::Emitter;
        let _ = app.emit("solflow-summary-device", devices);
    }
    let progress_app = app.clone();
    let summary = crate::summary::summarize(
        app,
        &text,
        &kind,
        move |pct| {
            let state = progress_app.state::<MeetingState>();
            state.progress.lock().unwrap().insert(id, pct);
            notify(&progress_app);
        },
        flag.clone(),
    )?;
    anyhow::ensure!(!summary.trim().is_empty(), "Модель вернула пустой ответ. Попробуйте ещё раз.");
    let mut meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    if meta.summary != original.summary || meta.names != original.names
        || read_extras(&dir(app, id).join("extras.json"))?.kind != kind
        || load_transcript(app, id) != segments {
        return Err(anyhow!("Расшифровка изменилась. Повторите обработку."));
    }
    if flag.load(Ordering::Relaxed) { return Err(anyhow!("отменено")); }
    meta.summary = summary;
    try_save_meta(app, id, &meta)
}

/// Саммери и название для встречи, приехавшей по синхронизации готовой,
/// но без них: телефон считать не умеет, компьютер делает это за него и
/// отправляет обратно. Название — только безымянной: данное руками имя
/// не трогаем. Модель должна быть уже скачана — проверяет вызывающий.
pub fn summarize_and_title(app: &AppHandle, id: i64) {
    let state = app.state::<MeetingState>();
    {
        let mut cancel = state.cancel.lock().unwrap();
        if cancel.contains_key(&id) || state.phase.lock().unwrap().contains_key(&id) {
            return;
        }
        cancel.insert(id, Arc::new(AtomicBool::new(false)));
    }
    state.progress.lock().unwrap().insert(id, 0);
    state.phase.lock().unwrap().insert(id, "queued");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        let gate = app.state::<MeetingState>().engine_gate.clone();
        let _turn = gate.lock().unwrap();

        let state = app.state::<MeetingState>();
        let flag = state
            .cancel
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));

        let result = if flag.load(Ordering::Relaxed) {
            Ok(())
        } else {
            summarize_job(&app, id, flag.clone()).and_then(|()| {
                let mut meta = load_meta(&app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
                if meta.title.trim().is_empty() {
                    let segments = load_transcript(&app, id);
                    match crate::summary::title(&app, &transcript_head(&segments)) {
                        Ok(title) if !title.is_empty() => {
                            meta.title = title;
                            save_meta(&app, id, &meta);
                        }
                        Ok(_) => {}
                        Err(e) => log::warn!("название приехавшей встречи не удалось: {e}"),
                    }
                }
                Ok(())
            })
        };

        let state = app.state::<MeetingState>();
        state.cancel.lock().unwrap().remove(&id);
        state.progress.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);
        if let Err(e) = result {
            log::warn!("саммери приехавшей встречи не удалось: {e}");
        }
        notify(&app);
    });
}

/// Название по кнопке: для уже готовых встреч и когда автоназвание не
/// сработало. В отличие от авто, перезаписывает и данное руками имя —
/// кнопку нажали осознанно.
pub fn autotitle(app: &AppHandle, id: i64) {
    let state = app.state::<MeetingState>();
    if state.phase.lock().unwrap().contains_key(&id) {
        return;
    }
    state.phase.lock().unwrap().insert(id, "titling");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        let gate = app.state::<MeetingState>().engine_gate.clone();
        let _turn = gate.lock().unwrap();

        let result = (|| -> Result<()> {
            let segments = load_transcript(&app, id);
            if segments.is_empty() {
                return Err(anyhow!("расшифровки ещё нет"));
            }
            let title = crate::summary::title(&app, &transcript_head(&segments))?;
            if title.is_empty() {
                return Err(anyhow!("название не придумалось"));
            }
            let mut meta = load_meta(&app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
            meta.title = title;
            save_meta(&app, id, &meta);
            Ok(())
        })();

        let state = app.state::<MeetingState>();
        state.phase.lock().unwrap().remove(&id);
        if let Err(e) = result {
            log::warn!("название по кнопке не удалось: {e}");
            use tauri::Emitter;
            let _ = app.emit("solflow-summary-error", format!("{e}"));
        }
        notify(&app);
    });
}

// --- разделение говорящих --------------------------------------------------

/// Диаризация готовой встречи: если модель голосов ещё не скачана, сначала
/// тянем её (второй раз уже не понадобится), потом гоним разбор. Встреча всё
/// это время остаётся готовой — таймлайн и экспорт живут, прогресс рисуется
/// поверх.
pub fn diarize(app: &AppHandle, id: i64, num_speakers: i32) {
    let state = app.state::<MeetingState>();
    let Some(flag) = state.reserve_analysis(id, "speaker_queue") else { return; };
    notify(app);
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<MeetingState>();
        let cancelled = || flag.load(Ordering::Relaxed);
        // Share the existing inference queue. In particular two simultaneous
        // downloads must not truncate the same embedding.part file.
        let result = (|| -> Result<()> {
            crate::sync::wait_for_prior_sync(&app, &cancelled)?;
            let _guard = state.wait_engine(&flag)?;
            let mut trace = crate::report::SpeakerTrace::new(
                num_speakers, crate::diarize::has_nemotron(num_speakers));
            let result = diarize_job(&app, id, num_speakers, &mut trace, &cancelled);
            if result.is_ok() || cancelled() {
                crate::report::SpeakerTrace::clear(&app);
            } else {
                trace.failed = true;
                trace.mark(&app, trace.stage);
            }
            result
        })();

        state.progress.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);
        state.cancel.lock().unwrap().remove(&id);
        let event = match result {
            Ok(()) => serde_json::json!({"id":id, "status":"done"}),
            Err(_) if cancelled() => serde_json::json!({"id":id, "status":"cancelled"}),
            Err(e) => {
                log::error!("диаризация не удалась: {e}");
                serde_json::json!({"id":id, "status":"failed", "error":e.to_string()})
            }
        };
        let _ = app.emit("solflow-diarize-result", event);
        notify(&app);
    });
}

fn diarize_job(
    app: &AppHandle, id: i64, num_speakers: i32, trace: &mut crate::report::SpeakerTrace,
    cancelled: &dyn Fn() -> bool,
) -> Result<()> {
    use crate::report::SpeakerStage;
    let state = app.state::<MeetingState>();
    let report = |pct: u8| {
        let changed = state.progress.lock().unwrap().insert(id, pct) != Some(pct);
        if changed {
            notify(app);
        }
    };

    if !crate::diarize::ready_for(app, num_speakers) {
        trace.mark(app, SpeakerStage::Download);
        state.phase.lock().unwrap().insert(id, "downloading");
        report(0);
        crate::diarize::download(app, &report, cancelled)?;
    }
    if cancelled() { return Err(anyhow!("отменено")); }
    trace.mark(app, SpeakerStage::Analyze);
    // Nemotron doesn't report partial progress. Don't display a frozen 0%.
    state.progress.lock().unwrap().remove(&id);
    state.phase.lock().unwrap().insert(id, "diarizing");
    notify(app);
    let segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки нет"));
    }
    let bounds: Vec<(f32, f32)> = segments.iter().map(|s| (s.s, s.e)).collect();

    let turns = crate::diarize::run(
        app,
        &audio_file(app, id),
        &bounds,
        num_speakers,
        &report,
        cancelled,
    )?;
    if cancelled() { return Err(anyhow!("отменено")); }
    trace.mark(app, SpeakerStage::Assign);
    let (assignments, count) = crate::speaker_attribution::assign(&bounds, &turns);
    if count == 0 { return Err(anyhow!("голоса не найдены; прежняя разметка сохранена")); }
    if cancelled() { return Err(anyhow!("отменено")); }
    if load_transcript(app, id) != segments {
        return Err(anyhow!("расшифровка изменилась; откройте запись заново"));
    }
    let labelled: Vec<Segment> = segments.into_iter().zip(assignments)
        .map(|(s, label)| Segment { spk: label.speaker, spk_review: label.speaker.is_none(), voices: label.voices, ..s }).collect();
    // Keep the old labels/names and original acoustic turns locally, without
    // changing the sync allowlist or splitting words by approximate timing.
    let backup = crate::transcript_store::TranscriptDraft::begin(&dir(app, id))?;
    crate::transcript_store::atomic_write(&backup.version.join("diarization-turns.json"), &serde_json::to_vec(&turns)?)?;
    if cancelled() { return Err(anyhow!("отменено")); }
    trace.mark(app, SpeakerStage::Save);
    let mut m = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    m.speakers = count as u32;
    m.names = (0..count).map(|i| (i.to_string(), String::new())).collect(); // Sync tombstones.
    m.updated = now_ms();
    let transcript = serde_json::to_vec(&labelled)?;
    let meta = serde_json::to_vec_pretty(&m)?;
    if cancelled() { return Err(anyhow!("отменено")); }
    backup.save_speakers(&transcript, &meta)?;
    crate::mcp::invalidate(app);
    crate::sync::touch(app);
    Ok(())
}

// --- импорт ----------------------------------------------------------------

/// Диалог выбора файла — системный, через plugin-dialog: osascript есть
/// только на Mac. Вызывать с отдельного потока: blocking_* ждёт ответа
/// пользователя и на главном потоке заблокировал бы окно.
pub fn pick_import_file(app: &AppHandle) -> Option<PathBuf> {
    app.dialog()
        .file()
        .set_title("Аудио или видео встречи")
        .blocking_pick_file()
        .and_then(|file| file.into_path().ok())
}

/// Импорт по ссылке. Скачивание идёт в каталоге встречи, чтобы файл не
/// пришлось никуда переносить, а название берётся из источника.
pub fn import_url(app: &AppHandle, url: String, browser: Option<String>) -> Result<()> {
    import_url_to_project(app, url, browser, None)
}
pub fn import_url_to_project(app: &AppHandle, url: String, browser: Option<String>, project: Option<String>) -> Result<()> {
    crate::fetch::validate_browser(&url, browser.as_deref())?;
    let (id, mut meta) = create(app, true)?;
    meta.project = project.filter(|id| projects(app).iter().any(|p| &p.id == id));
    save_meta(app, id, &meta);
    let state = app.state::<MeetingState>();
    state.cancel.lock().unwrap().insert(id, Arc::new(AtomicBool::new(false)));
    state.phase.lock().unwrap().insert(id, "fetching");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        let cancelled = || {
            let state = app.state::<MeetingState>();
            let flag = state.cancel.lock().unwrap().get(&id).cloned();
            flag.map(|f| f.load(Ordering::Relaxed)).unwrap_or(true)
        };
        let report = |done: u64, total: u64| {
            let state = app.state::<MeetingState>();
            state.fetched.lock().unwrap().insert(id, (done, total));
            let pct = if total > 0 {
                ((done * 100 / total).min(99)) as u8
            } else {
                0
            };
            state.progress.lock().unwrap().insert(id, pct);
            notify(&app);
        };
        let progress = crate::fetch::Progress {
            report: &report,
            cancelled: &cancelled,
        };

        let result = crate::fetch::fetch(&url, &dir(&app, id), &progress, browser.as_deref()).and_then(
            |(file, title)| {
                meta.title = clean_title(&title, &meta.title);
                save_meta(&app, id, &meta);
                let state = app.state::<MeetingState>();
                state.phase.lock().unwrap().insert(id, "importing");
                state.fetched.lock().unwrap().remove(&id);
                state.progress.lock().unwrap().remove(&id);
                notify(&app);

                let outcome = import_job(&app, id, &file, meta.clone());
                if outcome.is_ok() { keep_or_drop_source(&app, &file, &meta.title); }
                outcome
            },
        );

        let state = app.state::<MeetingState>();
        state.cancel.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);
        state.fetched.lock().unwrap().remove(&id);
        state.progress.lock().unwrap().remove(&id);
        match result {
            Ok(()) => transcribe(&app, id),
            Err(e) => {
                log::error!("ссылка не пошла: {e}");
                // Встречу не удаляем: строка с причиной — единственный
                // способ узнать, что пошло не так, не открывая логи.
                let _ = std::fs::remove_file(audio_file(&app, id));
                mark_failed(&app, id, &e.to_string());
                let _ = app.emit("solflow-import-failed", format!("{e}"));
                if e.to_string() == crate::fetch::RUTUBE_CONNECTION_HINT {
                    let _ = app.emit("solflow-rutube-connection-failed", serde_json::json!({
                        "url": url, "error": crate::fetch::RUTUBE_CONNECTION_HINT
                    }));
                }
            }
        }
        notify(&app);
    });
    Ok(())
}

/// Скачанный исходник либо переезжает в папку из настроек, либо удаляется:
/// для расшифровки он больше не нужен, а весит порой гигабайты.
fn keep_or_drop_source(app: &AppHandle, file: &Path, title: &str) {
    let keep = app
        .state::<crate::AppState>()
        .settings
        .lock()
        .unwrap()
        .downloads_dir
        .clone();
    let Some(dir) = keep.filter(|d| !d.is_empty()) else {
        let _ = std::fs::remove_file(file);
        return;
    };

    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_else(|| "media".to_string());
    let safe: String = title
        .chars()
        .map(|c| match c {
            ':' | '/' | '\\' => '.',
            c => c,
        })
        .collect();

    let mut target = dir.join(format!("{safe}.{ext}"));
    let mut counter = 2;
    while target.exists() {
        target = dir.join(format!("{safe} {counter}.{ext}"));
        counter += 1;
    }
    if std::fs::rename(file, &target).is_err() {
        // Через границу тома rename не работает — копируем и убираем.
        if std::fs::copy(file, &target).is_ok() {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Остановить работу над встречей: загрузку, импорт, расшифровку.
pub fn cancel(app: &AppHandle, id: i64) {
    let state = app.state::<MeetingState>();
    if let Some(flag) = state.cancel.lock().unwrap().get(&id) {
        flag.store(true, Ordering::Relaxed);
    }
    // Кусок в двадцать четыре секунды на медленной машине считается минуту, и
    // всё это время флага никто не видит. Движку говорим отдельно — он
    // бросает работу между шагами декодера.
    {
        let active = state.gguf_transcription.lock().unwrap();
        if *active == Some(id) {
            app.state::<crate::AppState>().engine.request_cancel();
        }
    }
    notify(app);
}

pub fn import(app: &AppHandle, source: PathBuf) -> Result<()> {
    import_to_project(app, source, None)
}
pub fn import_to_project(app: &AppHandle, source: PathBuf, project: Option<String>) -> Result<()> {
    let (id, mut meta) = create(app, true)?;
    meta.project = project.filter(|id| projects(app).iter().any(|p| &p.id == id));
    save_meta(app, id, &meta);
    // Имя файла становится названием встречи: по нему её и ищут потом,
    // «Импорт 26 августа» ни о чём не говорит.
    if let Some(name) = source.file_stem().map(|s| s.to_string_lossy().to_string()) {
        meta.title = clean_title(&name, &meta.title);
        save_meta(app, id, &meta);
    }
    let state = app.state::<MeetingState>();
    state.cancel.lock().unwrap().insert(id, Arc::new(AtomicBool::new(false)));
    state.phase.lock().unwrap().insert(id, "importing");
    notify(app);

    let app = app.clone();
    std::thread::spawn(move || {
        let result = import_job(&app, id, &source, meta);
        let state = app.state::<MeetingState>();
        state.cancel.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().remove(&id);
        match result {
            // Расшифровка запускается здесь, а не в конце import_job:
            // пока импорт числится в работах, transcribe считает, что
            // работа уже идёт, и молча выходит.
            Ok(()) => transcribe(&app, id),
            Err(e) => {
                log::error!("импорт не удался: {e}");
                mark_failed(&app, id, &e.to_string());
                // Встреча без звука в списке бессмысленна — убираем след.
                let _ = std::fs::remove_dir_all(dir(&app, id));
                let _ = app.emit("solflow-import-failed", format!("{e}"));
            }
        }
        notify(&app);
    });
    Ok(())
}

fn import_job(app: &AppHandle, id: i64, source: &Path, mut meta: Meta) -> Result<()> {
    let target = audio_file(app, id);

    to_wav_16k(app, id, source, &target)?;

    let wav = WavReader::open(&target)?;
    if wav.total_samples < SAMPLE_RATE as u64 / 2 {
        return Err(anyhow!("в файле не нашлось звука"));
    }
    meta.seconds = wav.total_samples as f32 / SAMPLE_RATE as f32;
    save_meta(app, id, &meta);
    notify(app);
    Ok(())
}

/// Приводит любой звук или видео к 16 кГц моно WAV — тому виду, в котором
/// работает движок.
///
/// На macOS этим занимаются встроенные утилиты: afconvert читает всё, что
/// умеет CoreAudio (wav, m4a, mp3, aiff...), а видео он не берёт — тогда
/// avconvert вытаскивает дорожку в m4a, и afconvert дожимает её. Цепочка
/// проверена руками.
#[cfg(target_os = "macos")]
fn to_wav_16k(app: &AppHandle, id: i64, source: &Path, target: &Path) -> Result<()> {
    let direct = convert_ok(
        "/usr/bin/afconvert",
        &[
            "-f",
            "WAVE",
            "-d",
            "LEI16@16000",
            "-c",
            "1",
            &source.to_string_lossy(),
            &target.to_string_lossy(),
        ],
    );
    if direct {
        return Ok(());
    }

    let m4a = dir(app, id).join("import.m4a");
    if !convert_ok(
        "/usr/bin/avconvert",
        &[
            "--preset",
            "PresetAppleM4A",
            "--source",
            &source.to_string_lossy(),
            "--output",
            &m4a.to_string_lossy(),
            "--replace",
        ],
    ) {
        let _ = std::fs::remove_file(&m4a);
        return to_wav_ffmpeg(app, id, source, target);
    }
    let ok = convert_ok(
        "/usr/bin/afconvert",
        &[
            "-f",
            "WAVE",
            "-d",
            "LEI16@16000",
            "-c",
            "1",
            &m4a.to_string_lossy(),
            &target.to_string_lossy(),
        ],
    );
    let _ = std::fs::remove_file(&m4a);
    if !ok {
        return to_wav_ffmpeg(app, id, source, target);
    }
    Ok(())
}

/// На Windows встроенного конвертера нет — работу делает ffmpeg, который
/// приложение качает себе в настройках. Одной командой: он и видео берёт,
/// и в нужный формат кладёт сразу.
#[cfg(windows)]
fn to_wav_16k(app: &AppHandle, id: i64, source: &Path, target: &Path) -> Result<()> {
    to_wav_ffmpeg(app,id,source,target)
}

fn to_wav_ffmpeg(app: &AppHandle, id: i64, source: &Path, target: &Path) -> Result<()> {
    // Первый импорт докачивает ffmpeg — как первая диаризация докачивает
    // модель голосов. Проценты идут в строку встречи: молчащая строка на
    // восьмидесяти мегабайтах выглядит как зависшая.
    if crate::tools::ffmpeg().is_none() {
        let state = app.state::<MeetingState>();
        state.phase.lock().unwrap().insert(id, "helper");
        state.progress.lock().unwrap().insert(id, 0);
        notify(app);

        let report = |pct: u8| {
            let state = app.state::<MeetingState>();
            let changed = state.progress.lock().unwrap().insert(id, pct) != Some(pct);
            if changed {
                notify(app);
            }
        };
        let result = crate::tools::ensure_ffmpeg(&report);

        let state = app.state::<MeetingState>();
        state.progress.lock().unwrap().remove(&id);
        state.phase.lock().unwrap().insert(id, "importing");
        notify(app);
        result?;
    }

    let ffmpeg = crate::tools::ffmpeg()
        .ok_or_else(|| anyhow!("ffmpeg не нашёлся — поставьте его в настройках"))?;
    let ok = convert_ok(
        &ffmpeg.to_string_lossy(),
        &[
            "-nostdin",
            "-y",
            "-i",
            &source.to_string_lossy(),
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
            &target.to_string_lossy(),
        ],
    );
    if !ok {
        return Err(anyhow!("файл не читается как аудио или видео"));
    }
    Ok(())
}

/// Чистит название от следов чужой кодировки. Ромбик U+FFFD появляется,
/// когда чей-то вывод пришёл не в UTF-8; лучше короткое название без него,
/// чем строка из ромбиков.
fn clean_title(title: &str, fallback: &str) -> String {
    let cleaned = title.replace('\u{FFFD}', "").trim().to_string();
    let letters = cleaned.chars().filter(|c| c.is_alphanumeric()).count();
    if letters == 0 {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Помечает встречу неудавшейся и запоминает причину.
fn mark_failed(app: &AppHandle, id: i64, reason: &str) {
    if let Some(mut meta) = load_meta(app, id) {
        meta.state = "failed".to_string();
        meta.error = Some(reason.to_string());
        save_meta(app, id, &meta);
    }
    notify(app);
}

fn convert_ok(bin: &str, args: &[&str]) -> bool {
    crate::sys::command(bin)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

// --- экспорт ---------------------------------------------------------------

/// «12:34» или «1:02:34» после часа — метка времени в таймлайне.
fn clock_label(seconds: f32) -> String {
    let total = seconds as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// «1 ч 42 мин» или «12 мин» — длительность для шапки файла.
fn duration_label(seconds: f32) -> String {
    let total = seconds as u64;
    let (h, m) = (total / 3600, total % 3600 / 60);
    match (h, m) {
        (0, 0) => format!("{total} с"),
        (0, m) => format!("{m} мин"),
        (h, m) => format!("{h} ч {m} мин"),
    }
}

/// Подпись говорящего на смене голоса, как в пьесе; None — голос тот же.
/// Если пользователь дал человеку имя, в файл идёт имя.
fn speaker_at(segments: &[Segment], index: usize, names: &HashMap<String, String>) -> Option<String> {
    let seg = &segments[index];
    if seg.spk.is_none() {
        return if seg.voices.len() > 1 { Some("Несколько голосов — проверьте".into()) }
        else if seg.spk_review || segments.iter().any(|s| s.spk.is_some() || !s.voices.is_empty()) { Some("Голос не определён".into()) }
        else { None };
    }
    let spk = seg.spk?;
    if index > 0 && segments[index - 1].spk == Some(spk) {
        return None;
    }
    Some(speaker_label(spk, names))
}

pub fn speaker_label(spk: u32, names: &HashMap<String, String>) -> String {
    names
        .get(&spk.to_string())
        .filter(|n| !n.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| format!("Говорящий {}", spk + 1))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Строки саммери для экспорта: (это заголовок?, текст) без markdown-меток.
pub fn summary_lines(summary: &str) -> Vec<(bool, String)> {
    summary
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() {
                return None;
            }
            if let Some(h) = l.strip_prefix("##") {
                Some((true, h.trim_start_matches('#').trim().to_string()))
            } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("• ")) {
                Some((false, format!("• {b}")))
            } else {
                Some((false, l.to_string()))
            }
        })
        .collect()
}

pub fn as_text(title: &str, duration: &str, summary: &str, segments: &[Segment], names: &HashMap<String, String>) -> String {
    let mut out = format!("{title}\n{duration}\n\n");
    for (head, line) in summary_lines(summary) {
        if head {
            out.push('\n');
        }
        out.push_str(&line);
        out.push('\n');
    }
    if !summary.is_empty() {
        out.push('\n');
    }
    for (i, s) in segments.iter().enumerate() {
        if let Some(name) = speaker_at(segments, i, names) {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&name);
            out.push('\n');
        }
        out.push_str(&format!("{}  {}\n", clock_label(s.s), s.text));
    }
    out
}

pub fn as_markdown(title: &str, duration: &str, summary: &str, segments: &[Segment], names: &HashMap<String, String>) -> String {
    let mut out = format!("# {title}\n\n*{duration}*\n\n");
    if !summary.is_empty() {
        out.push_str(summary.trim());
        out.push_str("\n\n---\n\n");
    }
    for (i, s) in segments.iter().enumerate() {
        if let Some(name) = speaker_at(segments, i, names) {
            out.push_str(&format!("## {name}\n\n"));
        }
        out.push_str(&format!("**{}** {}\n\n", clock_label(s.s), s.text));
    }
    out
}

/// HTML — промежуточный формат для docx: textutil переносит из него
/// размеры, начертания и цвета, так что документ выходит свёрстанным,
/// а не голым текстом.
pub fn as_html(title: &str, duration: &str, summary: &str, segments: &[Segment], names: &HashMap<String, String>) -> String {
    let mut out = String::from(
        "<html><head><meta charset=\"utf-8\"></head>\
         <body style=\"font-family:Helvetica,Arial,sans-serif\">",
    );
    out.push_str(&format!(
        "<h1 style=\"font-size:18pt;font-weight:500\">{}</h1>\
         <p style=\"color:#8a8a8a;font-size:10pt\">{}</p>",
        esc(title),
        esc(duration)
    ));
    for (head, line) in summary_lines(summary) {
        if head {
            out.push_str(&format!(
                "<p style=\"font-size:12pt;font-weight:500;margin-top:14pt\">{}</p>",
                esc(&line)
            ));
        } else {
            out.push_str(&format!("<p style=\"font-size:11pt\">{}</p>", esc(&line)));
        }
    }
    for (i, s) in segments.iter().enumerate() {
        if let Some(name) = speaker_at(segments, i, names) {
            out.push_str(&format!(
                "<p style=\"font-size:12pt;font-weight:500;margin-top:16pt\">{}</p>",
                esc(&name)
            ));
        }
        out.push_str(&format!(
            "<p style=\"font-size:11pt\">\
             <span style=\"color:#8a8a8a;font-size:9pt\">{}&nbsp;&nbsp;</span>{}</p>",
            esc(&clock_label(s.s)),
            esc(&s.text)
        ));
    }
    out.push_str("</body></html>");
    out
}

/// docx собирается своим генератором: textutil, который делал это раньше,
/// есть только на macOS.
pub fn as_docx(
    title: &str,
    duration: &str,
    summary: &str,
    segments: &[Segment],
    names: &HashMap<String, String>,
) -> Vec<u8> {
    crate::docx::build(
        title,
        duration,
        summary,
        segments,
        names,
        &|i| speaker_at(segments, i, names),
        &clock_label,
    )
}

/// PDF собирается своим генератором со встроенным Inter — вид тот же, что
/// в окне приложения и в экспорте на Android.
pub fn as_pdf(title: &str, duration: &str, summary: &str, segments: &[Segment], names: &HashMap<String, String>) -> Result<Vec<u8>> {
    use crate::pdf::{Block, Document, Face};

    let regular = crate::inter_regular();
    let medium = crate::inter_medium();
    let mut doc = Document::new(regular, medium);

    doc.add(&Block::new(title, Face::Medium, 18.0));
    doc.add(&Block::new(duration, Face::Regular, 10.0).gray().gap(2.0));
    for (head, line) in summary_lines(summary) {
        if head {
            doc.add(&Block::new(line, Face::Medium, 12.0).gap(14.0));
        } else {
            doc.add(&Block::new(line, Face::Regular, 11.0).gap(4.0));
        }
    }

    for (i, s) in segments.iter().enumerate() {
        if let Some(name) = speaker_at(segments, i, names) {
            doc.add(&Block::new(name, Face::Medium, 12.0).gap(18.0));
        }
        // Метка времени слева в своей колонке, текст — с отступом под неё.
        doc.add_row(&clock_label(s.s), &s.text, 11.5, 62.0);
    }
    Ok(doc.finish())
}

/// Экспорт в Загрузки; заголовок приходит из интерфейса — там же, где
/// собирается «Встреча 27 августа». Возвращает путь готового файла.
///
/// txt и md пишутся напрямую, docx собирает системный textutil из HTML,
/// pdf — свой генератор.
/// Название встречи, пригодное для имени файла: двоеточия и слэши в именах
/// не живут ни на одной из систем.
pub fn safe_file_name(title: &str) -> String {
    title
        .chars()
        .map(|c| match c {
            ':' => '.',
            '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c => c,
        })
        .collect()
}

/// Куда сохранять экспорт.
pub enum Target {
    /// Как выбрано в настройках: папка оттуда или «Загрузки».
    AsSettings,
    /// Конкретная папка — её выбрали в диалоге на эту выгрузку.
    Dir(PathBuf),
    /// Конкретный файл — его выбрали в диалоге вместе с именем.
    File(PathBuf),
}

/// Папка и свободное имя для файла экспорта — общее для одиночного и
/// склееного: папка из настроек или «Загрузки», «имя 2» при занятом имени.
/// Пропавшую папку (флешку вынули) молча заменяем «Загрузками», иначе
/// экспорт упал бы вместо того, чтобы сохраниться.
pub(crate) fn export_target_path(app: &AppHandle, target: Target, safe: &str, format: &str) -> Result<PathBuf> {
    let ext = match format {
        "md" | "docx" | "pdf" | "wav" | "png" | "svg" => format,
        _ => "txt",
    };
    let chosen = match &target {
        Target::Dir(dir) => Some(dir.clone()),
        _ => app
            .state::<crate::AppState>()
            .settings
            .lock()
            .unwrap()
            .export_dir
            .clone()
            .map(PathBuf::from),
    }
    .filter(|dir| dir.is_dir());
    let downloads = match chosen {
        Some(dir) => dir,
        None => app
            .path()
            .download_dir()
            .map_err(|_| anyhow!("папка Загрузки не нашлась"))?,
    };

    // Выбранный в диалоге файл берём как есть: человек уже решил и про имя,
    // и про перезапись. В остальных случаях не перезаписываем чужое:
    // «имя 2», «имя 3»...
    let chosen_file = matches!(target, Target::File(_));
    let mut path = match target {
        Target::File(path) => path,
        _ => downloads.join(format!("{safe}.{ext}")),
    };
    if path.extension().is_none() {
        path.set_extension(ext);
    }
    if !chosen_file {
        let mut counter = 2;
        while path.exists() {
            path = downloads.join(format!("{safe} {counter}.{ext}"));
            counter += 1;
        }
    }
    Ok(path)
}

/// Несколько встреч одним файлом: каждая начинается со своего заголовка,
/// в PDF и Word — со своей страницы. Встречи без расшифровки пропускаются.
pub fn export_combined(
    app: &AppHandle,
    items: &[(i64, String)],
    format: &str,
    title: &str,
    target: Target,
) -> Result<String> {
    let mut parts: Vec<(String, String, String, Vec<Segment>, HashMap<String, String>)> =
        Vec::new();
    for (id, item_title) in items {
        let Some(meta) = load_meta(app, *id) else { continue };
        let segments = load_transcript(app, *id);
        if segments.is_empty() {
            continue;
        }
        parts.push((
            item_title.clone(),
            duration_label(meta.seconds),
            meta.summary,
            segments,
            meta.names,
        ));
    }
    if parts.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }

    let path = export_target_path(app, target, &safe_file_name(title), format)?;

    let bytes: Vec<u8> = match format {
        "md" => {
            let mut out = String::new();
            for (n, (t, d, summary, segs, names)) in parts.iter().enumerate() {
                if n > 0 {
                    out.push_str("---\n\n");
                }
                out.push_str(&as_markdown(t, d, summary, segs, names));
            }
            out.into_bytes()
        }
        "docx" => {
            let closures: Vec<Box<dyn Fn(usize) -> Option<String>>> = parts
                .iter()
                .map(|(_, _, _, segs, names)| {
                    let segs = segs.clone();
                    let names = names.clone();
                    Box::new(move |i: usize| speaker_at(&segs, i, &names))
                        as Box<dyn Fn(usize) -> Option<String>>
                })
                .collect();
            let sections: Vec<crate::docx::Section> = parts
                .iter()
                .zip(&closures)
                .map(|((t, d, summary, segs, _), c)| crate::docx::Section {
                    title: t,
                    duration: d,
                    summary,
                    segments: segs,
                    speaker_at: c.as_ref(),
                })
                .collect();
            crate::docx::build_many(&sections, &clock_label)
        }
        "pdf" => {
            use crate::pdf::{Block, Document, Face};
            let regular = crate::inter_regular();
            let medium = crate::inter_medium();
            let mut doc = Document::new(regular, medium);
            for (n, (t, d, summary, segs, names)) in parts.iter().enumerate() {
                if n > 0 {
                    doc.page_break();
                }
                doc.add(&Block::new(t.as_str(), Face::Medium, 18.0));
                doc.add(&Block::new(d.as_str(), Face::Regular, 10.0).gray().gap(2.0));
                for (head, line) in summary_lines(summary) {
                    if head {
                        doc.add(&Block::new(line, Face::Medium, 12.0).gap(14.0));
                    } else {
                        doc.add(&Block::new(line, Face::Regular, 11.0).gap(4.0));
                    }
                }
                for (i, s) in segs.iter().enumerate() {
                    if let Some(name) = speaker_at(segs, i, names) {
                        doc.add(&Block::new(name, Face::Medium, 12.0).gap(18.0));
                    }
                    doc.add_row(&clock_label(s.s), &s.text, 11.5, 62.0);
                }
            }
            doc.finish()
        }
        _ => {
            let mut out = String::new();
            for (n, (t, d, summary, segs, names)) in parts.iter().enumerate() {
                if n > 0 {
                    out.push_str("\n————————\n\n");
                }
                out.push_str(&as_text(t, d, summary, segs, names));
            }
            out.into_bytes()
        }
    };
    std::fs::write(&path, bytes)?;
    crate::sys::reveal_file(&path);
    Ok(path.to_string_lossy().to_string())
}

/// `reveal` — показать ли файл в проводнике. При выгрузке пачкой его
/// выключают: иначе на каждую встречу открылось бы своё окно.
pub fn export(
    app: &AppHandle,
    id: i64,
    format: &str,
    title: &str,
    reveal: bool,
    target: Target,
    lang: Option<&str>,
) -> Result<String> {
    // Сам звук — отдельная ветка: он есть и у нерасшифрованной встречи,
    // и собирать ему нечего — WAV копируется как лежит.
    if format == "wav" {
        let source = audio_file(app, id);
        if !source.exists() {
            return Err(anyhow!("звука нет"));
        }
        let path = export_target_path(app, target, &safe_file_name(title), "wav")?;
        std::fs::copy(&source, &path)?;
        if reveal {
            crate::sys::reveal_file(&path);
        }
        return Ok(path.to_string_lossy().to_string());
    }

    let mut meta = load_meta(app, id).ok_or_else(|| anyhow!("встреча пропала"))?;
    // Выгрузка перевода: реплики и саммери подменяются переведёнными,
    // время и имена говорящих — те же.
    let translation = lang.and_then(|l| load_translation(app, id, l));
    if let Some(t) = &translation {
        if !t.summary.is_empty() {
            meta.summary = t.summary.clone();
        }
    }

    // Только саммери — в письмо или заметку, без двух часов расшифровки.
    if let Some(ext) = format.strip_prefix("summary-") {
        if meta.summary.trim().is_empty() {
            return Err(anyhow!("саммери ещё нет"));
        }
        let ext = if ext == "md" { "md" } else { "txt" };
        let path = export_target_path(
            app,
            target,
            &format!("{} — саммери", safe_file_name(title)),
            ext,
        )?;
        let body = if ext == "md" {
            format!("# {title}\n\n{}\n", meta.summary.trim())
        } else {
            let mut out = format!("{title}\n\n");
            for (head, line) in summary_lines(&meta.summary) {
                if head {
                    out.push_str(&format!("\n{line}\n"));
                } else {
                    out.push_str(&format!("• {line}\n"));
                }
            }
            out
        };
        std::fs::write(&path, body)?;
        if reveal {
            crate::sys::reveal_file(&path);
        }
        return Ok(path.to_string_lossy().to_string());
    }

    let mut segments = load_transcript(app, id);
    if segments.is_empty() {
        return Err(anyhow!("расшифровки ещё нет"));
    }
    if let Some(t) = &translation {
        for (seg, text) in segments.iter_mut().zip(t.segments.iter()) {
            seg.text = text.clone();
        }
    }
    let duration = duration_label(meta.seconds);
    let path = export_target_path(app, target, &safe_file_name(title), format)?;

    match format {
        "md" => std::fs::write(
            &path,
            as_markdown(title, &duration, &meta.summary, &segments, &meta.names),
        )?,
        "docx" => std::fs::write(
            &path,
            as_docx(title, &duration, &meta.summary, &segments, &meta.names),
        )?,
        "pdf" => std::fs::write(
            &path,
            as_pdf(title, &duration, &meta.summary, &segments, &meta.names)?,
        )?,
        _ => std::fs::write(
            &path,
            as_text(title, &duration, &meta.summary, &segments, &meta.names),
        )?,
    }

    // Показать файл в Finder или проводнике — та же роль, что «Открыть» в
    // снекбаре Android.
    if reveal {
        crate::sys::reveal_file(&path);
    }
    Ok(path.to_string_lossy().to_string())
}

#[derive(Serialize)]
pub struct MapView { pub map: Option<crate::mindmap::Map>, pub stale: bool, pub error: Option<String> }
pub fn map_view(app: &AppHandle, id: i64) -> Result<MapView> {
    let m = load_meta(app, id).ok_or_else(|| anyhow!("Запись не найдена"))?;
    let hash = crate::mindmap::source(load_transcript(app, id).iter().map(|s| s.text.as_str()));
    let stale = m.mindmap.as_ref().is_some_and(|m| m.source != hash);
    let error = std::fs::read(dir(app,id).join("mindmap-error.json")).ok()
        .and_then(|bytes| serde_json::from_slice::<String>(&bytes).ok());
    Ok(MapView { map: m.mindmap, stale, error })
}
pub fn map_save(app: &AppHandle, id: i64, mut map: crate::mindmap::Map, expected: crate::mindmap::Map) -> Result<()> {
    map.validate()?;
    let state = app.state::<MeetingState>();
    let busy = state.cancel.lock().unwrap();
    if busy.contains_key(&id) { return Err(anyhow!("Запись сейчас обрабатывается")); }
    let mut meta = load_meta(app, id).ok_or_else(|| anyhow!("Запись не найдена"))?;
    if meta.mindmap.as_ref() != Some(&expected) { return Err(anyhow!("Карта изменилась; откройте её заново")); }
    if expected.source != crate::mindmap::source(load_transcript(app, id).iter().map(|s| s.text.as_str())) {
        return Err(anyhow!("Расшифровка изменилась; создайте карту заново"));
    }
    crate::transcript_store::TranscriptDraft::begin(&dir(app, id))?;
    map.source = expected.source;
    map.revised = now_ms().max(expected.revised + 1);
    meta.mindmap = Some(map);
    try_save_meta(app, id, &meta)?;
    drop(busy);
    notify(app);
    Ok(())
}
