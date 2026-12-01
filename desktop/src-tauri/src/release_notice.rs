//! Onboarding and release notices live in app data, outside the WebView profile.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{Manager, WebviewWindow};

const VERSION: &str = env!("CARGO_PKG_VERSION");
static NOTICE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StartupNotice {
    Hidden,
    Intro,
    Done,
    WhatsNew { previous_version: String },
}

fn marker_path(window: &WebviewWindow) -> tauri::Result<PathBuf> {
    Ok(window.path().app_data_dir()?.join("last-seen-release"))
}

fn valid_release(version: &str) -> bool {
    let mut parts = version.split('.');
    (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            part.bytes().all(|byte| byte.is_ascii_digit()) && part.parse::<u32>().is_ok()
        })
    }) && parts.next().is_none()
}

fn legacy_release(marker: &str) -> Option<&str> {
    let (version, revision) = marker.split_once('-')?;
    (valid_release(version) && revision.parse::<u32>().is_ok()).then_some(version)
}

fn read_marker(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(version) if valid_release(version.trim()) => Ok(Some(version.trim().to_owned())),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid release marker",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn save_marker(path: &Path, version: &str) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("release marker has a parent"))?;
    crate::transcript_store::atomic_write(path, version.as_bytes())
}

fn claim_notice(
    path: &Path,
    current: &str,
    legacy_intro_seen: bool,
    legacy_marker: &str,
) -> io::Result<StartupNotice> {
    let stored = read_marker(path)?;
    let previous = match stored.as_deref() {
        Some(version) => version,
        None if !legacy_intro_seen => return Ok(StartupNotice::Intro),
        None => legacy_release(legacy_marker).unwrap_or_default(),
    };

    if previous.is_empty() || crate::version_newer(current, previous) {
        // Record the claim before rendering, so a second check or a restart cannot repeat it.
        save_marker(path, current)?;
        return Ok(StartupNotice::WhatsNew {
            previous_version: previous.to_owned(),
        });
    }
    if stored.is_none() {
        save_marker(path, previous)?;
    }
    Ok(StartupNotice::Done)
}

fn complete_intro(path: &Path, current: &str) -> io::Result<()> {
    if read_marker(path)?.is_none() {
        save_marker(path, current)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn check_startup_notice(
    window: WebviewWindow,
    legacy_intro_seen: bool,
    legacy_marker: String,
) -> Result<StartupNotice, String> {
    if window.label() != "main"
        || !window.is_visible().map_err(|error| error.to_string())?
        || window.is_minimized().map_err(|error| error.to_string())?
    {
        return Ok(StartupNotice::Hidden);
    }
    let path = marker_path(&window).map_err(|error| error.to_string())?;
    let _guard = NOTICE_LOCK.lock().map_err(|error| error.to_string())?;
    claim_notice(&path, VERSION, legacy_intro_seen, &legacy_marker)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn complete_startup_intro(window: WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Ok(());
    }
    let path = marker_path(&window).map_err(|error| error.to_string())?;
    let _guard = NOTICE_LOCK.lock().map_err(|error| error.to_string())?;
    complete_intro(&path, VERSION).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_marker(name: &str, test: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!(
            "solflow-release-notice-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        test(&dir.join("last-seen-release"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrates_the_old_release_and_preserves_history_across_restarts() {
        with_marker("migration", |path| {
            assert_eq!(
                claim_notice(path, "1.1.1", true, "1.1.1-5").unwrap(),
                StartupNotice::Done
            );
            assert_eq!(
                claim_notice(path, "1.1.1", false, "").unwrap(),
                StartupNotice::Done
            );
            assert_eq!(
                claim_notice(path, "1.1.3", false, "").unwrap(),
                StartupNotice::WhatsNew {
                    previous_version: "1.1.1".into()
                }
            );
            assert_eq!(
                claim_notice(path, "1.1.3", false, "").unwrap(),
                StartupNotice::Done
            );
            assert_eq!(
                claim_notice(path, "1.1.2", false, "").unwrap(),
                StartupNotice::Done
            );
            assert_eq!(read_marker(path).unwrap().as_deref(), Some("1.1.3"));
        });
    }

    #[test]
    fn a_fresh_install_shows_only_the_intro() {
        with_marker("fresh", |path| {
            assert_eq!(
                claim_notice(path, "1.1.1", false, "1.1.1-5").unwrap(),
                StartupNotice::Intro
            );
            assert!(!path.exists());
            complete_intro(path, "1.1.1").unwrap();
            assert_eq!(
                claim_notice(path, "1.1.1", false, "").unwrap(),
                StartupNotice::Done
            );
        });
    }
}
