//! Every inference must fit the tokenizer used by this model. Bytes and
//! punctuation only guide the choice of a readable cut, never the limit.
use super::{
    generate, token_count, ContextLimit, GenerationLimit, Llm, MAX_TOKENS, MERGE_PROMPT,
    MERGE_PROMPT_TALK, MERGE_TOKENS, N_CTX, PART_BUDGET, PART_PROMPT, PART_TOKENS, SYSTEM_PROMPT,
    SYSTEM_PROMPT_TALK,
};
use anyhow::{ensure, Result};
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;

const TEMPLATE_RESERVE: usize = 128;
const SEPARATOR: &str = "\n\n---\n\n";
type Span = (u8, u8);
type Counter<'a> = dyn Fn(&str) -> Result<usize> + 'a;
type Generate<'a> = dyn FnMut(&str, &str, c_int, Span) -> Result<String> + 'a;

struct Budget<'a> {
    count: &'a Counter<'a>,
    cancelled: &'a AtomicBool,
}

impl Budget<'_> {
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.load(Ordering::Relaxed), "отменено");
        Ok(())
    }

    fn tokens(&self, text: &str) -> Result<usize> {
        self.check()?;
        (self.count)(text)
    }

    fn capacity(&self, system: &str, output: c_int, preferred: usize) -> Result<usize> {
        // generate_with prefixes the text; the C shim adds the Qwen template
        // and requires input + max_tokens to be strictly less than n_ctx.
        let overhead = self.tokens(system)? + self.tokens("Текст:\n\n")? + TEMPLATE_RESERVE + 1;
        let free = (N_CTX as usize).saturating_sub(overhead + output as usize);
        ensure!(free > 0 && preferred > 0, ContextLimit);
        Ok(free.min(preferred))
    }

    fn parts<'a>(&self, text: &'a str, limit: usize) -> Result<Vec<&'a str>> {
        ensure!(!text.trim().is_empty(), "В записи нет текста");
        ensure!(limit > 0, ContextLimit);
        let mut pending = vec![text];
        let mut parts = Vec::new();
        while let Some(piece) = pending.pop() {
            let tokens = self.tokens(piece)?;
            if tokens <= limit {
                parts.push(piece);
                continue;
            }
            // Balance the two subtrees by their estimated number of leaves.
            // Recount both using the real tokenizer after moving the cut.
            let groups = tokens.div_ceil(limit);
            let target = piece.len() * (groups / 2) / groups;
            let at = boundary(piece, target);
            ensure!(at > 0 && at < piece.len(), ContextLimit);
            let (left, right) = piece.split_at(at);
            pending.extend([right, left]);
        }
        Ok(parts)
    }
}

/// For timed data, prefer the end of a speaker line. With no punctuation,
/// fall back to whitespace, then to a valid UTF-8 boundary in a single word.
fn boundary(text: &str, target: usize) -> usize {
    let radius = target.min(text.len() - target) / 2;
    let first = text.len() - text.trim_start().len();
    let last = text.trim_end().len();
    let mut best = None;
    for (start, ch) in text.char_indices() {
        let end = start + ch.len_utf8();
        if end >= text.len() {
            break;
        }
        let distance = target.abs_diff(end);
        let rank = if end <= first || end >= last {
            4
        } else if ch == '\n' {
            0
        } else if matches!(ch, '.' | '?' | '!' | '…' | '。' | '！' | '？')
            && distance <= radius
            && (matches!(ch, '。' | '！' | '？') || text[end..].starts_with(char::is_whitespace))
        {
            1
        } else if ch.is_whitespace() {
            2
        } else {
            3
        };
        let key = (rank, distance, end);
        if best.is_none_or(|old| key < old) {
            best = Some(key);
        }
    }
    best.map_or(0, |(_, _, end)| end)
}

pub(super) fn split<'a>(
    llm: &Llm,
    text: &'a str,
    system: &str,
    output: c_int,
    preferred: usize,
    cancelled: &AtomicBool,
) -> Result<Vec<&'a str>> {
    let planner = Budget {
        count: &|t| token_count(llm, t),
        cancelled,
    };
    planner.parts(text, planner.capacity(system, output, preferred)?)
}

fn span(begin: usize, end: usize, index: usize, total: usize) -> Span {
    let at = |i| (begin + (end - begin) * i / total) as u8;
    (at(index), at(index + 1))
}

fn retry_limit(output: c_int) -> c_int {
    output + output / 2
}

impl Budget<'_> {
    fn pass(
        &self,
        run: &mut Generate<'_>,
        text: &str,
        prompt: &str,
        output: c_int,
        progress: Span,
    ) -> Result<String> {
        self.check()?;
        // Reserve headroom up front. A retry regenerates only the unfinished
        // job, never appends partial output or reprocesses earlier chunks.
        let answer = match run(text, prompt, output, progress) {
            Err(e) if e.is::<GenerationLimit>() => {
                self.check()?;
                run(text, prompt, retry_limit(output), progress)?
            }
            other => other?,
        };
        self.check()?;
        ensure!(
            !answer.trim().is_empty(),
            "Модель вернула пустой ответ. Попробуйте ещё раз."
        );
        Ok(answer)
    }

    fn summarize(&self, text: &str, kind: &str, run: &mut Generate<'_>) -> Result<String> {
        let (whole, merge) = if kind == "meeting" || kind.is_empty() {
            (SYSTEM_PROMPT, MERGE_PROMPT)
        } else {
            (SYSTEM_PROMPT_TALK, MERGE_PROMPT_TALK)
        };
        let whole_limit = self.capacity(whole, retry_limit(MAX_TOKENS), PART_BUDGET)?;
        let part_limit = self.capacity(PART_PROMPT, retry_limit(PART_TOKENS), PART_BUDGET)?;
        let parts = self.parts(text, whole_limit.min(part_limit))?;
        if parts.len() == 1 {
            return self.pass(run, text, whole, MAX_TOKENS, (0, 100));
        }
        let mut notes = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            notes.push(self.pass(
                run,
                part,
                PART_PROMPT,
                PART_TOKENS,
                span(0, 75, i, parts.len()),
            )?);
        }
        self.reduce(notes, merge, run)
    }

    fn reduce(
        &self,
        mut notes: Vec<String>,
        merge: &str,
        run: &mut Generate<'_>,
    ) -> Result<String> {
        // Keep complete neighbouring notes together. A slice that was
        // already summarized must not be split through a decision or a name.
        let limit = self.capacity(merge, retry_limit(MERGE_TOKENS), PART_BUDGET)?;
        let mut begin = 75;
        loop {
            let mut batches: Vec<(String, usize)> = Vec::new();
            for note in &notes {
                if let Some((batch, size)) = batches.last_mut() {
                    let before = batch.len();
                    batch.push_str(SEPARATOR);
                    batch.push_str(note);
                    if self.tokens(batch)? <= limit {
                        *size += 1;
                        continue;
                    }
                    batch.truncate(before);
                }
                ensure!(self.tokens(note)? <= limit, ContextLimit);
                batches.push((note.clone(), 1));
            }
            if batches.len() == 1 {
                return self.pass(run, &batches[0].0, merge, MERGE_TOKENS, (begin as u8, 100));
            }
            // Even a defective backend cannot make the loop run forever.
            ensure!(batches.len() < notes.len(), ContextLimit);
            let end = (begin + 96) / 2;
            let n = batches.len();
            notes.clear();
            for (i, (batch, size)) in batches.into_iter().enumerate() {
                let out = if size == 1 {
                    batch
                } else {
                    self.pass(run, &batch, merge, MAX_TOKENS, span(begin, end, i, n))?
                };
                notes.push(out);
            }
            begin = end;
        }
    }
}

pub(super) fn summarize(
    llm: &Llm,
    transcript: &str,
    kind: &str,
    progress: impl Fn(u8) + Send + Sync + Clone + 'static,
    cancelled: Arc<AtomicBool>,
) -> Result<String> {
    let planner = Budget {
        count: &|t| token_count(llm, t),
        cancelled: &cancelled,
    };
    let high_water = Arc::new(AtomicU8::new(0));
    planner.summarize(transcript, kind, &mut |text, system, output, slice| {
        let high_water = high_water.clone();
        let show = progress.clone();
        generate(
            llm,
            text,
            system,
            output,
            slice,
            move |pct| {
                if pct > high_water.fetch_max(pct, Ordering::Relaxed) {
                    show(pct);
                }
            },
            cancelled.clone(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    static ACTIVE: AtomicBool = AtomicBool::new(false);
    fn plan() -> Budget<'static> {
        Budget {
            count: &|t| Ok(t.chars().count()),
            cancelled: &ACTIVE,
        }
    }

    #[test]
    fn splits_at_turns_words_and_utf8_boundaries_without_losing_text() {
        let p = plan();
        let turns = "[0:00] Олег: Это так?\n[0:02] Вера: Именно!\n".repeat(12);
        let chunks = p.parts(&turns, 60).unwrap();
        assert_eq!(chunks.concat(), turns);
        assert!(chunks
            .iter()
            .all(|s| s.ends_with('\n') && p.tokens(s).unwrap() <= 60));
        let uneven = String::from("[0:05] Да.\n[0:09] ") + &"длинная реплика ".repeat(6);
        let chunks = p.parts(&uneven, 105).unwrap();
        assert_eq!(chunks[0], "[0:05] Да.\n");
        assert_eq!(chunks.len(), 2);
        let words = "нет пунктуации но есть пробелы ".repeat(20);
        let chunks = p.parts(&words, 80).unwrap();
        assert_eq!(chunks.concat(), words);
        assert!(chunks
            .iter()
            .all(|s| s.ends_with(' ') && p.tokens(s).unwrap() <= 80));
        let mixed = "👋пример東京".repeat(42);
        let chunks = p.parts(&mixed, 13).unwrap();
        assert_eq!(chunks.concat(), mixed);
        assert!(chunks
            .iter()
            .all(|s| !s.is_empty() && p.tokens(s).unwrap() <= 13));
        assert!(p.parts(" ", 20).is_err());
    }

    #[test]
    fn preserves_short_format_and_reserves_template_and_response() {
        let p = plan();
        let limit = p.capacity("abc", 1500, usize::MAX).unwrap();
        assert_eq!(
            limit + 3 + "Текст:\n\n".chars().count() + 1500 + TEMPLATE_RESERVE + 1,
            N_CTX as usize
        );
        assert!(p
            .capacity("abc", N_CTX, 50)
            .unwrap_err()
            .is::<ContextLimit>());
        for (kind, expected) in [("meeting", SYSTEM_PROMPT), ("talk", SYSTEM_PROMPT_TALK)] {
            let result = p.summarize("Вопрос?", kind, &mut |text, system, output, slice| {
                assert_eq!(
                    (text, system, output, slice),
                    ("Вопрос?", expected, MAX_TOKENS, (0, 100))
                );
                Ok("готово".into())
            });
            assert_eq!(result.unwrap(), "готово");
        }
    }

    #[test]
    fn retry_repeats_only_the_truncated_pass_and_is_bounded() {
        let p = plan();
        let text = "a".repeat(10000) + &"b".repeat(10000);
        let mut outputs = Vec::new();
        let result = p
            .summarize(&text, "meeting", &mut |input, _, output, _| {
                outputs.push((input.chars().next().unwrap(), output));
                if outputs.len() == 2 {
                    return Err(GenerationLimit.into());
                }
                Ok("итог".into())
            })
            .unwrap();
        assert_eq!(result, "итог");
        assert_eq!(
            outputs,
            [
                ('a', PART_TOKENS),
                ('b', PART_TOKENS),
                ('b', retry_limit(PART_TOKENS)),
                ('и', MERGE_TOKENS)
            ]
        );
        let attempts = Cell::new(0);
        let err = p
            .summarize("встреча", "meeting", &mut |_, _, _, _| {
                attempts.set(attempts.get() + 1);
                Err(GenerationLimit.into())
            })
            .unwrap_err();
        assert!(err.is::<GenerationLimit>());
        assert_eq!(attempts.get(), 2);
    }

    #[test]
    fn cancelled_jobs_never_retry_or_commit_a_response() {
        let flag = AtomicBool::new(false);
        let p = Budget {
            cancelled: &flag,
            ..plan()
        };
        for result in [Ok("готово".to_string()), Err(GenerationLimit.into())] {
            flag.store(false, Ordering::Relaxed);
            let mut answer = Some(result);
            let error = p
                .summarize("текст", "talk", &mut |_, _, _, _| {
                    flag.store(true, Ordering::Relaxed);
                    answer.take().unwrap()
                })
                .unwrap_err();
            assert_eq!(error.to_string(), "отменено");
            assert!(p.parts("текст", 8).is_err());
        }
    }

    #[test]
    fn multilevel_reduction_retains_order_with_more_than_255_parts() {
        // Emulate a high token-to-byte ratio in sources, and sizeable notes.
        let p = Budget {
            count: &|s| {
                Ok(if s.starts_with('x') {
                    s.len() * 1200
                } else {
                    s.chars().count()
                })
            },
            ..plan()
        };
        let mut order = 0;
        let mut prev = 0;
        let mut reductions = 0;
        let out = p
            .summarize(
                &"x".repeat(2700),
                "talk",
                &mut |input, prompt, output, slice| {
                    assert!(slice.0 >= prev && slice.1 <= 100 && slice.0 <= slice.1);
                    prev = slice.1;
                    let limit = p
                        .capacity(prompt, retry_limit(output), PART_BUDGET)
                        .unwrap();
                    assert!(p.tokens(input)? <= limit);
                    if prompt == PART_PROMPT {
                        order += 1;
                        return Ok(format!("{order} {}", ".".repeat(1300)));
                    }
                    assert_eq!(prompt, MERGE_PROMPT_TALK);
                    let ids = input
                        .split(SEPARATOR)
                        .map(|p| p.split_once(' ').unwrap().0)
                        .collect::<Vec<_>>()
                        .join(",");
                    if output == MERGE_TOKENS {
                        return Ok(ids);
                    }
                    reductions += 1;
                    Ok(format!("{ids} {}", ".".repeat(1000)))
                },
            )
            .unwrap();
        assert!(order > 255 && reductions > 2);
        assert_eq!(
            out,
            (1..=order)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(prev, 100);
    }

    #[test]
    #[ignore = "requires a local Qwen3 4B model"]
    fn real_mixed_transcript_respects_qwen_budget() -> Result<()> {
        let model = std::env::var_os("SOLFLOW_TEST_QWEN").expect("test model");
        let llm = super::super::load_path(std::path::Path::new(&model), N_CTX)?;
        let text = "Участник говорит без пауз и без пунктуации ".repeat(1200)
            + &"東京会議議題😊2026 ".repeat(1300)
            + &"Отдельная реплика с итогами.\n".repeat(500);
        let answer = retry_limit(PART_TOKENS);
        let parts = split(&llm, &text, PART_PROMPT, answer, PART_BUDGET, &ACTIVE)?;
        assert_eq!(parts.concat(), text);
        assert!(parts.len() >= 2);
        for part in parts {
            let total = token_count(&llm, part)?
                + token_count(&llm, PART_PROMPT)?
                + token_count(&llm, "Текст:\n\n")?
                + TEMPLATE_RESERVE
                + answer as usize;
            assert!(total < N_CTX as usize);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a local Qwen3 4B model and the current native shim"]
fn native_capped_generation_is_never_a_success() -> Result<()> {
    use super::load_path;
    let model = std::env::var_os("SOLFLOW_TEST_QWEN").expect("test model");
    let llm = load_path(std::path::Path::new(&model), 2048)?;
    let run = |limit, stop| {
        generate(
            &llm,
            "Проверка.",
            "Перечисли все месяцы года по порядку. /no_think",
            limit,
            (0, 100),
            |_| {},
            Arc::new(AtomicBool::new(stop)),
        )
    };
    assert!(run(1, false).unwrap_err().is::<GenerationLimit>());
    assert!(run(2048, false).unwrap_err().is::<ContextLimit>());
    assert_eq!(run(80, true).unwrap_err().to_string(), "отменено");
    assert!(!run(256, false)?.is_empty());
    Ok(())
}
