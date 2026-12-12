//! Managed media helpers. Updates are staged and verified before replacing
//! the working executable. Browser cookies are never read during installation.
use anyhow::{anyhow, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static BIN_DIR: OnceLock<PathBuf> = OnceLock::new();
static INSTALL: Mutex<()> = Mutex::new(());
pub fn init(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Ok(dir) = app.path().app_data_dir() {
        let _ = BIN_DIR.set(dir.join("bin"));
    }
}
fn bin_dir() -> PathBuf {
    BIN_DIR.get().cloned().unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("Library/Application Support/ru.ivansolomin.solflow/bin")
    })
}
fn executable(name: &str) -> PathBuf {
    bin_dir().join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    })
}
fn managed(name: &str) -> Option<PathBuf> {
    let p = executable(name);
    p.is_file().then_some(p)
}
pub fn ytdlp() -> Option<PathBuf> {
    if let Some(p) = managed("yt-dlp") {
        return Some(p);
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let mut paths = vec![
            PathBuf::from("/opt/homebrew/bin/yt-dlp"),
            PathBuf::from("/usr/local/bin/yt-dlp"),
            PathBuf::from(format!("{home}/.local/bin/yt-dlp")),
        ];
        if let Ok(dirs) = std::fs::read_dir(format!("{home}/Library/Python")) {
            for d in dirs.flatten() {
                paths.push(d.path().join("bin/yt-dlp"));
            }
        }
        return paths.into_iter().find(|p| p.is_file());
    }
    #[cfg(not(target_os = "macos"))]
    None
}
pub fn ffmpeg() -> Option<PathBuf> {
    managed("ffmpeg")
}
pub fn deno() -> Option<PathBuf> {
    managed("deno")
}
pub fn converter_ready() -> bool {
    cfg!(target_os = "macos") || ffmpeg().is_some()
}
pub fn ready() -> bool {
    managed("yt-dlp").is_some() && ffmpeg().is_some() && deno().is_some()
}

fn verify(path: &Path, expected: &str) -> Result<()> {
    let sum = format!("{:x}", Sha256::digest(std::fs::read(path)?));
    if sum != expected.trim_start_matches("sha256:") {
        return Err(anyhow!(
            "Не совпала контрольная сумма загрузчика. Повторите обновление."
        ));
    }
    Ok(())
}
fn make_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
fn activate(staged: &Path, target: &Path, version_arg: &str) -> Result<()> {
    make_executable(staged)?;
    if !crate::sys::command(staged)
        .arg(version_arg)
        .output()?
        .status
        .success()
    {
        return Err(anyhow!(
            "Компонент загрузки не запускается. Повторите обновление."
        ));
    }
    // Windows cannot rename over an existing executable. Keep a rollback copy.
    let backup = target.with_extension("previous");
    let _ = std::fs::remove_file(&backup);
    if target.exists() {
        std::fs::rename(target, &backup)?;
    }
    if let Err(e) = std::fs::rename(staged, target) {
        if backup.exists() {
            let _ = std::fs::rename(&backup, target);
        }
        return Err(e.into());
    }
    let _ = std::fs::remove_file(backup);
    Ok(())
}
fn release_download(
    repo: &str,
    name: &str,
    target: &Path,
    report: &dyn Fn(u64, u64),
) -> Result<()> {
    let release = crate::net::get_json(&format!(
        "https://api.github.com/repos/{repo}/releases/latest"
    ))?;
    let asset = release["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"].as_str() == Some(name)))
        .ok_or_else(|| anyhow!("Компонент загрузки не найден на сервере."))?;
    let url = asset["browser_download_url"]
        .as_str()
        .ok_or_else(|| anyhow!("Нет адреса компонента"))?;
    if !url.starts_with(&format!("https://github.com/{repo}/releases/download/")) {
        return Err(anyhow!("Недопустимый адрес компонента"));
    }
    let digest = asset["digest"]
        .as_str()
        .filter(|s| s.starts_with("sha256:"))
        .ok_or_else(|| anyhow!("Нет контрольной суммы компонента"))?;
    crate::net::download(url, target, report, &|| false)?;
    verify(target, digest)
}
// Pick a single regular file from the already SHA-256 verified ZIP. Never
// materialize arbitrary archive paths or rely on shell extraction succeeding.
fn extract_helper(archive: &Path, name: &str, staged: &Path) -> Result<()> {
    use std::io::Read;
    const MAX_BYTES: u64 = 512 * 1024 * 1024;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    let mut found = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        if entry.is_file()
            && entry
                .enclosed_name()
                .and_then(|path| path.file_name().map(|file| file == name))
                == Some(true)
        {
            anyhow::ensure!(found.is_none(), "В архиве несколько файлов {name}");
            found = Some(i);
        }
    }
    let index = found.ok_or_else(|| anyhow!("В архиве нет {name}"))?;
    let entry = zip.by_index(index)?;
    let size = entry.size();
    anyhow::ensure!((1..=MAX_BYTES).contains(&size), "Неверный размер {name}");
    let mut tmp = tempfile::NamedTempFile::new_in(
        staged
            .parent()
            .ok_or_else(|| anyhow!("Нет папки компонента"))?,
    )?;
    let written = std::io::copy(&mut entry.take(size + 1), tmp.as_file_mut())?;
    anyhow::ensure!(written == size, "Не удалось распаковать {name}");
    tmp.persist(staged)?;
    Ok(())
}
fn ffmpeg_install(report: &dyn Fn(u8)) -> Result<()> {
    if ffmpeg().is_some() {
        return Ok(());
    }
    let dir = bin_dir();
    std::fs::create_dir_all(&dir)?;
    let staged = dir.join(if cfg!(windows) {
        "ffmpeg-new.exe"
    } else {
        "ffmpeg-new"
    });
    #[cfg(target_os = "macos")]
    {
        // ImageIO's standalone arm64 FFmpeg 7.1; source and license in docs/media-import.md.
        let url="https://raw.githubusercontent.com/imageio/imageio-binaries/f8f64710ea88e7e4a352c0f7d8c0deac9f5fd685/ffmpeg/ffmpeg-macos-aarch64-v7.1";
        crate::net::download(
            url,
            &staged,
            &|d, t| {
                report(if t > 0 {
                    (d * 100 / t).min(99) as u8
                } else {
                    0
                })
            },
            &|| false,
        )?;
        verify(
            &staged,
            "6d175a4743ca50256e89a8cdd731100f9cee33bd79aeea46894d209410dc6617",
        )?;
    }
    #[cfg(windows)]
    {
        let archive = dir.join("ffmpeg.zip");
        release_download(
            "yt-dlp/FFmpeg-Builds",
            "ffmpeg-master-latest-win64-gpl.zip",
            &archive,
            &|d, t| {
                report(if t > 0 {
                    (d * 100 / t).min(99) as u8
                } else {
                    0
                })
            },
        )?;
        extract_helper(&archive, "ffmpeg.exe", &staged)?;
        let _ = std::fs::remove_file(archive);
    }
    activate(&staged, &executable("ffmpeg"), "-version")?;
    report(100);
    Ok(())
}
pub fn ensure_ffmpeg(report: &dyn Fn(u8)) -> Result<()> {
    let _guard = INSTALL
        .lock()
        .map_err(|_| anyhow!("Не удалось запустить установку"))?;
    ffmpeg_install(report)
}
pub fn install(report: &dyn Fn(u8)) -> Result<()> {
    let _guard = INSTALL
        .try_lock()
        .map_err(|_| anyhow!("Дождитесь завершения установки загрузчика."))?;
    let dir = bin_dir();
    std::fs::create_dir_all(&dir)?;
    ffmpeg_install(&|p| report(p / 2))?;
    #[cfg(target_os = "macos")]
    let (yt, deno_zip) = ("yt-dlp_macos", "deno-aarch64-apple-darwin.zip");
    #[cfg(windows)]
    let (yt, deno_zip) = ("yt-dlp.exe", "deno-x86_64-pc-windows-msvc.zip");
    let archive = dir.join("deno.zip");
    release_download("denoland/deno", deno_zip, &archive, &|d, t| {
        report(50 + if t > 0 { (d * 25 / t).min(25) as u8 } else { 0 })
    })?;
    let name = if cfg!(windows) { "deno.exe" } else { "deno" };
    let staged = dir.join(if cfg!(windows) {
        "deno-new.exe"
    } else {
        "deno-new"
    });
    extract_helper(&archive, name, &staged)?;
    activate(&staged, &executable("deno"), "--version")?;
    let _ = std::fs::remove_file(archive);
    let staged = dir.join(if cfg!(windows) {
        "yt-dlp-new.exe"
    } else {
        "yt-dlp-new"
    });
    release_download("yt-dlp/yt-dlp", yt, &staged, &|d, t| {
        report(75 + if t > 0 { (d * 24 / t).min(24) as u8 } else { 0 })
    })?;
    activate(&staged, &executable("yt-dlp"), "--version")?;
    report(100);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_only_the_verified_helper_and_preserves_old_files_on_failure() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("компоненты.zip");
        let out = dir.path().join("подготовка.exe");
        for ambiguous in [false, true] {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive)?);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("ffmpeg-master-latest-win64-gpl/bin/ffmpeg.exe", options)?;
            writer.write_all(b"ffmpeg data")?;
            writer.start_file("deno.exe", options)?;
            writer.write_all(b"deno data")?;
            if ambiguous {
                writer.start_file("second/ffmpeg.exe", options)?;
                writer.write_all(b"duplicate")?;
            }
            writer.finish()?;
            std::fs::write(&out, b"old")?;
            assert!(extract_helper(&archive, "missing.exe", &out).is_err());
            assert_eq!(std::fs::read(&out)?, b"old");
            let result = extract_helper(&archive, "ffmpeg.exe", &out);
            if ambiguous {
                assert!(result.is_err());
                assert_eq!(std::fs::read(&out)?, b"old");
            } else {
                result?;
                assert_eq!(std::fs::read(&out)?, b"ffmpeg data");
                extract_helper(&archive, "deno.exe", &out)?;
                assert_eq!(std::fs::read(&out)?, b"deno data");
            }
        }
        Ok(())
    }

    #[test]
    fn incorrect_download_never_passes_checksum() {
        let p = std::env::temp_dir().join(format!("sf-checksum-{}", std::process::id()));
        std::fs::write(&p, b"test").unwrap();
        assert!(verify(&p, "bad").is_err());
        assert!(verify(
            &p,
            "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        )
        .is_ok());
        std::fs::remove_file(p).unwrap();
    }
    #[test]
    #[cfg(unix)]
    fn failed_helper_keeps_existing_version() {
        let d = std::env::temp_dir().join(format!("sf-activate-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let staged = d.join("new");
        let old = d.join("installed");
        std::fs::write(&old, b"old working version").unwrap();
        std::fs::write(&staged, b"#!/bin/sh\nexit 1\n").unwrap();
        assert!(activate(&staged, &old, "--version").is_err());
        assert_eq!(std::fs::read(&old).unwrap(), b"old working version");
        std::fs::remove_dir_all(d).unwrap();
    }
}
