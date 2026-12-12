//! Exercise the real local model on synthetic text, without a meeting database.
//! SOLFLOW_TEST_QWEN=... cargo run --example summary_fixture -- tasks sample.txt
#[cfg(has_summary)]
fn main() -> anyhow::Result<()> {
    use solflow_lib::summary::{derive_with, summarize_with};
    use std::{
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, AtomicU8, Ordering},
            Arc,
        },
        time::Instant,
    };
    let model = PathBuf::from(std::env::var_os("SOLFLOW_TEST_QWEN").expect("SOLFLOW_TEST_QWEN"));
    let mut args = std::env::args().skip(1);
    let kind = args.next().expect("meeting|talk|tasks");
    anyhow::ensure!(args.len() > 0, "pass at least one synthetic transcript");
    for path in args {
        let start = Instant::now();
        let text = std::fs::read_to_string(&path)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let shown = Arc::new(AtomicU8::new(0));
        let progress = move |percent: u8| {
            let previous = shown.fetch_max(percent, Ordering::Relaxed);
            if percent / 5 > previous / 5 {
                eprintln!("{percent}% after {:.1}s", start.elapsed().as_secs_f32());
            }
        };
        let out = match kind.as_str() {
            "talk" | "meeting" => summarize_with(&model, &text, &kind, progress, cancel)?,
            _ => derive_with(&model, &kind, &text, progress, cancel)?,
        };
        println!(
            "--- {kind} {path} {:.1}s ---\n{out}",
            start.elapsed().as_secs_f32()
        );
    }
    Ok(())
}

#[cfg(not(has_summary))]
fn main() {
    panic!("build llama-shim first");
}
