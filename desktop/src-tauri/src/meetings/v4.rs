use anyhow::{ensure, Result};

use super::TimedText;
use crate::gigaam_v4::Session;
use crate::wav::{WavReader, SAMPLE_RATE};

pub(super) fn transcribe(
    session: &mut Session,
    wav: &mut WavReader,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(u8),
    checkpoint: &mut dyn FnMut(Vec<TimedText>) -> Result<()>,
) -> Result<()> {
    let duration = wav.total_samples as f32 / SAMPLE_RATE as f32;
    let mut offset = 0;
    let mut committed = 0;
    // Each snapshot contains all tokens produced so far. Take a recovery
    // checkpoint every minute of input, while polling cancellation every block.
    let interval = 60 * SAMPLE_RATE as u64;
    let mut next_checkpoint = interval;
    while offset < wav.total_samples {
        if cancelled() {
            return Ok(());
        }
        let pcm = wav.read(offset, SAMPLE_RATE)?;
        session.accept(&pcm, SAMPLE_RATE)?;
        offset += pcm.len() as u64;
        let finished = offset == wav.total_samples;
        if finished || offset >= next_checkpoint {
            let tokens = if finished { session.finish_timed()? } else { session.timed()? };
            ensure!(committed <= tokens.len(), "GigaAM v4 returned a truncated transcript");
            let (rows, consumed) = phrase_rows(&tokens[committed..], duration, finished)?;
            if cancelled() {
                return Ok(());
            }
            if !rows.is_empty() {
                checkpoint(rows)?;
            }
            committed += consumed;
            next_checkpoint += interval;
        }
        progress((offset * 100 / wav.total_samples) as u8);
    }
    Ok(())
}

// One RNNT stream covers the entire recording. Only the completed text is
// grouped. Token timestamps are emission frames (40 ms); the model does not
// supply token durations. Leave silence between utterances off the timeline.
fn phrase_rows(
    tokens: &[(String, f32)],
    duration: f32,
    finished: bool,
) -> Result<(Vec<TimedText>, usize)> {
    const FRAME: f32 = 0.04;
    let mut rows = Vec::new();
    let mut text = String::new();
    let mut start = 0.0;
    let mut last = 0.0;
    let mut consumed = 0;
    for (i, (piece, stamp)) in tokens.iter().enumerate() {
        ensure!(stamp.is_finite() && *stamp >= 0.0, "Invalid GigaAM v4 token time");
        let time = stamp.min((duration - FRAME).max(0.0));
        ensure!(time >= last, "Out-of-order GigaAM v4 token time");
        if piece.trim().is_empty() {
            text.push_str(piece);
            continue;
        }
        let at_word = piece.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace);
        let sentence_end = text.trim_end().trim_end_matches(['»', '"', '”', ')', ']'])
            .ends_with(['.', '!', '?', '…']);
        if at_word && time > last && !text.trim().is_empty()
            && (sentence_end || time - last >= 0.65 || time - start >= 12.0)
        {
            rows.push((start, (last + FRAME).min(time), text.trim().to_owned()));
            text.clear();
            consumed = i;
        }
        if text.trim().is_empty() {
            start = time;
        }
        text.push_str(piece);
        last = time;
    }
    if finished {
        if !text.trim().is_empty() {
            rows.push((start, (last + FRAME).min(duration), text.trim().to_owned()));
        }
        consumed = tokens.len();
    }
    Ok((rows, consumed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoints_preserve_words_punctuation_and_gaps() {
        let input = [
            (" При", 0.8), ("вет", 1.1), ("!", 1.2), (" Я", 1.6),
            (" с", 1.8), ("оло", 2.6), (".", 2.8), (" ", 3.1),
            ("Hello", 4.0), ("!", 4.15),
        ].map(|(s, t)| (s.to_owned(), t));
        let (mut partial, consumed) = phrase_rows(&input[..7], 4.17, false).unwrap();
        let (tail, _) = phrase_rows(&input[consumed..], 4.17, true).unwrap();
        partial.extend(tail);
        assert_eq!(partial, phrase_rows(&input, 4.17, true).unwrap().0);
        assert_eq!(partial.iter().map(|(_, _, t)| t.as_str()).collect::<Vec<_>>(),
                   ["Привет!", "Я соло.", "Hello!"]);
        assert!(partial[1].1 < 3.0 && partial[2].0 == 4.0 && partial[2].1 <= 4.17);
    }

    #[test]
    #[ignore = "requires the pinned GigaAM v4 models and a public speech sample"]
    fn native_meeting_preserves_every_token_and_time_order() -> Result<()> {
        use std::{path::PathBuf, time::Instant};
        let model_dir = PathBuf::from(std::env::var("SOLFLOW_GIGAAM_TEST_MODELS")?);
        let audio = PathBuf::from(std::env::var("SOLFLOW_GIGAAM_TEST_WAV")?);
        let mut wav = WavReader::open(&audio)?;
        let duration = wav.total_samples as f32 / SAMPLE_RATE as f32;
        let start = Instant::now();
        let mut session = Session::open(&model_dir)?;
        let init = start.elapsed();
        let decode = Instant::now();
        let mut rows = Vec::new();
        transcribe(&mut session, &mut wav, &|| false, &|_| {}, &mut |batch| {
            rows.extend(batch);
            Ok(())
        })?;
        let elapsed = decode.elapsed();
        let whole_text: String = session.timed()?.into_iter().map(|(piece, _)| piece).collect();
        let timeline = rows.iter().map(|(_, _, text)| text.as_str()).collect::<Vec<_>>().join(" ");
        assert!(!timeline.is_empty());
        assert!(timeline.split_whitespace().eq(whole_text.split_whitespace()));
        assert!(rows.windows(2).all(|pair| pair[0].1 <= pair[1].0));
        assert!(rows.iter().all(|(s, e, _)| *s >= 0.0 && s < e && *e <= duration));
        println!("v4: {init:?} init, {elapsed:?} decode; {} rows, {duration:.2}s audio", rows.len());
        if let Some(gguf) = std::env::var_os("SOLFLOW_GIGAAM_TEST_GGUF") {
            drop(session);
            let start = Instant::now();
            let engine = crate::engine_for_test(&PathBuf::from(gguf));
            let init = start.elapsed();
            let decode = Instant::now();
            let mut count = 0;
            super::super::transcribe_gguf(&engine, &mut wav, &|| false, &|_| {}, &mut |batch| {
                count += batch.len(); Ok(())
            })?;
            println!("gguf: {init:?} init, {:?} decode; {count} rows", decode.elapsed());
        }
        Ok(())
    }
}
