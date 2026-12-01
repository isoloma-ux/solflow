//! Exercise the production downloader with an isolated application data directory.
#![allow(dead_code)]
extern crate self as tauri;

use anyhow::{bail, Context, Result};
use std::path::PathBuf;

pub struct AppHandle;
pub struct Paths;
pub trait Manager {
    fn path(&self) -> Paths {
        Paths
    }
}
impl Manager for AppHandle {}
impl Paths {
    pub fn app_data_dir(&self) -> std::io::Result<PathBuf> {
        std::env::var_os("SOLFLOW_MEDIA_TEST_DIR")
            .map(PathBuf::from)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "missing isolated test directory",
                )
            })
    }
}

#[path = "../src/fetch.rs"]
mod fetch;
#[path = "../src/net.rs"]
mod net;
#[path = "../src/sys.rs"]
mod sys;
#[path = "../src/tools.rs"]
mod tools;

fn main() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let mode = arguments.next().context("missing mode")?;
    let directory = PathBuf::from(arguments.next().context("missing test directory")?);
    std::fs::create_dir_all(&directory)?;
    std::env::set_var("SOLFLOW_MEDIA_TEST_DIR", &directory);
    tools::init(&AppHandle);
    if mode == "--install" {
        return tools::install(&|p| println!("helpers {p}%"));
    }
    if mode != "--fetch" {
        bail!("unknown mode");
    }
    let url = arguments.next().context("missing URL")?;
    let report = |done, total| {
        if done > 0 {
            println!("bytes {done}/{total}");
        }
    };
    let progress = fetch::Progress {
        report: &report,
        cancelled: &|| false,
    };
    let (path, title) = fetch::fetch(
        url.to_str().context("invalid URL")?,
        &directory,
        &progress,
        None,
    )?;
    println!("RESULT {} {}", path.display(), title);
    Ok(())
}
