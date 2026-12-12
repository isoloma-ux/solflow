//! Exercise the real local model on synthetic text, without a meeting database.
//! SOLFLOW_TEST_QWEN=... cargo run --example summary_fixture -- tasks sample.txt
#[cfg(has_summary)]
fn main() -> anyhow::Result<()> {
    use solflow_lib::summary::{derive_with, summarize_with};
    use std::{
        path::PathBuf,
        sync::{atomic::AtomicBool, Arc},
        time::Instant,
    };
    let model = PathBuf::from(std::env::var_os("SOLFLOW_TEST_QWEN").expect("SOLFLOW_TEST_QWEN"));
    let mut args = std::env::args().skip(1);
    let kind = args.next().expect("meeting|talk|tasks");
    for path in args {
        let start = Instant::now();
        let text = std::fs::read_to_string(&path)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let out = match kind.as_str() {
            "talk" | "meeting" => summarize_with(&model, &text, &kind, |_| {}, cancel)?,
            _ => derive_with(&model, &kind, &text, |_| {}, cancel)?,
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
