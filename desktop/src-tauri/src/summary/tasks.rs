//! Ground task bullets in the original conversation, including replies and
//! cancellations across chunk boundaries. No tracker actions are performed.
use super::{assemble_tasks, normalize_line, strip_label};
use std::collections::HashSet;

struct Turn<'a> {
    clock: &'a str,
    speaker: &'a str,
    words: &'a str,
}

fn turns(text: &str) -> Vec<Turn<'_>> {
    text.lines()
        .filter_map(|line| {
            let (clock, raw) = line.trim().strip_prefix('[')?.split_once("] ")?;
            if !clock.contains(':') || super::clock_seconds(clock).is_none() {
                return None;
            }
            let (speaker, words) = raw
                .split_once(": ")
                .filter(|(who, _)| who.split_whitespace().count() <= 6)
                .unwrap_or(("", raw));
            Some(Turn {
                clock,
                speaker,
                words,
            })
        })
        .collect()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

fn has(text: &str, variants: &[&str]) -> bool {
    variants.iter().any(|needle| text.contains(needle))
}

fn folded(text: &str) -> String {
    text.to_lowercase().replace('ё', "е")
}

// These are high-confidence first-person commitments, not a requirement for
// all tasks. Other wordings require an explicit citation from the model.
fn promise(text: &str) -> bool {
    const ACTIONS: &[&str] = &[
        "пришлю",
        "вышлю",
        "отправлю",
        "подготовлю",
        "сделаю",
        "проверю",
        "закажу",
        "согласую",
        "позвоню",
        "разошлю",
        "соберу",
        "передам",
        "запрошу",
        "оплачу",
        "назначу",
        "организую",
        "обязуюсь",
        "обновлю",
        "добавлю",
        "покажу",
        "перешлю",
        "сверю",
        "исправлю",
        "уточню",
        "составлю",
        "внесу",
        "пришлем",
        "отправим",
        "подготовим",
        "сделаем",
        "проверим",
    ];
    words(text).any(|w| ACTIONS.contains(&w))
        || has(
            text,
            &[
                "беру на себя",
                "возьму на себя",
                "я займусь",
                "я беру",
                "i will ",
                "i'll ",
            ],
        )
}

fn withdrawn(text: &str) -> bool {
    if has(text, &["не отмен", "не снимаем задачу"]) {
        return false;
    }
    has(
        text,
        &[
            "отменя",
            "отменил",
            "решили отменить",
            "отменен",
            "снимаем задачу",
            "не нужен",
            "не нужна",
            "не нужно",
            "не надо",
            "вместо меня",
            "перепоруч",
            "не делаем",
            "не понадобится",
            "no longer needed",
            "cancelled",
            "canceled",
        ],
    )
}

fn excluded(text: &str) -> bool {
    text.contains('?')
        || withdrawn(text)
        || has(
            text,
            &[
                "если ",
                "вряд ли",
                "вдруг ",
                "например",
                "гипотетически",
                "сказал",
                "сказала",
                "вроде бы",
                "цитата",
                "бывает",
                "не факт",
                "как-нибудь",
                "наверное",
                "хорошо бы",
                "можно ",
                "было бы",
                "давайте",
                "предлагаю",
                "без обещаний",
                "не могу",
                "не смогу",
                "попробую",
                "не обещаю",
                "я могу",
                "решения нет",
                "возможно",
                "может быть",
                "можно бы",
                "уже сделал",
                "уже отправил",
                "i could",
                "maybe ",
                "i won't ",
                "i won’t ",
                "i will not ",
                "i might ",
                "i would ",
                "i'll try ",
                "i will try ",
                "i will probably ",
                "i can't ",
                "i would like ",
                "if ",
            ],
        )
        || words(text).any(|w| matches!(w, "бы" | "ли" | "нет"))
        || words(text).zip(words(text).skip(1)).any(|(word, next)| {
            word == "не" && !matches!(next, "позже" | "позднее" | "раньше" | "только")
        })
}

fn stems(text: &str) -> impl Iterator<Item = String> + '_ {
    words(text)
        .filter(|word| {
            word.chars().count() >= 4
                && !promise(word)
                && !matches!(
                    *word,
                    "завтра"
                        | "сегодня"
                        | "пятницу"
                        | "среды"
                        | "тогда"
                        | "этот"
                        | "этого"
                        | "задачу"
                        | "теперь"
                        | "неделе"
                        | "этой"
                        | "вместо"
                        | "меня"
                )
        })
        .map(|w| w.chars().take(5).collect())
}

// Keep dates, decimal values, URLs and email addresses intact.
fn sentences(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let end = text
            .match_indices(['.', '?', '!', '…', '。', '！', '？'])
            .map(|(pos, ch)| pos + ch.len())
            .find(|&at| at == text.len() || text[at..].starts_with(char::is_whitespace))
            .unwrap_or(text.len());
        let (sentence, rest) = text.split_at(end);
        text = rest;
        Some(sentence)
    })
}

fn accepted_request<'a>(
    i: usize,
    turns: &[Turn<'a>],
    text: &str,
    prior: Option<&'a str>,
) -> Option<&'a str> {
    let answer = words(text).collect::<Vec<_>>().join(" ");
    if !matches!(
        answer.as_str(),
        "да сделаю"
            | "сделаю"
            | "хорошо сделаю"
            | "да беру"
            | "беру"
            | "ок сделаю"
            | "yes i will"
            | "да я сделаю"
    ) {
        return None;
    }
    let request = match prior {
        Some(sentence) if turns[i].speaker.is_empty() => sentence,
        Some(_) => return None,
        None => {
            let previous = turns.get(i.checked_sub(1)?)?;
            if !previous.speaker.is_empty() && previous.speaker == turns[i].speaker {
                return None;
            }
            sentences(previous.words).last()?
        }
    };
    if !request.ends_with('?') || words(request).count() < 3 {
        return None;
    }
    let lower = folded(request);
    if !words(&lower)
        .any(|w| w.ends_with("ешь") || w.ends_with("ишь") || matches!(w, "сможете" | "you"))
    {
        return None;
    }
    Some(request)
}

#[derive(Default)]
struct Evidence {
    tasks: Vec<String>,
    decisions: Vec<String>,
    superseded: Vec<String>,
}

/// Prefer the original sentence to a model paraphrase. Even a real timecode
/// does not prove a generated assignee, scope or due date.
fn verified(transcript: &[Turn<'_>], candidates: &[String]) -> Evidence {
    let cited: HashSet<_> = candidates
        .iter()
        .filter_map(|s| {
            s.trim_end_matches([' ', '.', '*', '_'])
                .strip_suffix(']')?
                .rsplit_once('[')
                .map(|p| p.1)
        })
        .collect();
    let mut output = Evidence::default();
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    for (i, t) in transcript.iter().enumerate() {
        for (pos, sentence) in sentences(t.words).enumerate() {
            let lower = folded(sentence);
            if withdrawn(&lower) {
                changes.push(((i, pos), lower));
            }
        }
    }
    for (i, turn) in transcript.iter().enumerate() {
        if turn.speaker.starts_with('[') {
            continue;
        }
        let mut last = None;
        for (pos, sentence) in sentences(turn.words).enumerate() {
            let prior = last.replace(sentence);
            let lower = folded(sentence);
            if sentence.is_empty() || excluded(&lower) {
                continue;
            }
            let decision = [
                "договорились ",
                "договорились, ",
                "мы договорились ",
                "решили ",
                "решили, ",
                "мы решили ",
                "утвердили ",
                "приняли решение ",
            ]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
                && words(&lower).count() >= 3;
            let request = accepted_request(i, transcript, &lower, prior);
            let action = promise(&lower);
            let direct = action && words(&lower).count() >= 3;
            let referenced = cited.contains(turn.clock)
                && (action || has(&lower, &["согласен выполнить", "согласна выполнить", "обещаю ",
                    "я буду ", "моя задача ", "беру в работу", "за мной ", "я отвечаю за ",
                    "договорились, что", "я напишу", "я изучу", "я свяжусь", "я запущу",
                    "займусь ", "я завершу", "мы берем", "я направлю", "мы пришлем"])
                // On an unfamiliar language only use the cited sentence
                // if the model actually included some of the source words.
                || (!lower.chars().any(|c| ('а'..='я').contains(&c)) &&
                    candidates.iter().any(|item| item.contains(&format!("[{}]", turn.clock))
                        && (item.contains(sentence) || stems(&lower).filter(|word| folded(item).contains(word)).count() >= 2))));
            if !decision
                && request.is_none()
                && !(direct || referenced && lower.chars().count() >= 6)
            {
                continue;
            }
            let subject = folded(request.unwrap_or(sentence));
            let keys: HashSet<_> = stems(&subject).collect();
            let cancelled = changes.iter().any(|(where_, change)| {
                *where_ > (i, pos)
                    && (stems(change).any(|word| keys.contains(&word))
                        || (where_.0 == i || where_.0 == i + 1)
                            && (has(change, &["это отмен", "эту задачу"])
                                || matches!(
                                    change.trim().trim_end_matches(['.', '!']),
                                    "отменяем" | "отменили"
                                )))
            });
            if cancelled {
                output.superseded.push(subject);
                continue;
            }
            if !seen.insert((turn.speaker, subject)) {
                continue;
            }
            if decision {
                output
                    .decisions
                    .push(format!("{sentence} [{}]", turn.clock));
                continue;
            }
            let who = if turn.speaker.is_empty() {
                String::new()
            } else {
                format!("{}: ", turn.speaker)
            };
            let quote = match request {
                Some(q) => format!("«{q}» — {who}«{sentence}»"),
                None => format!("{who}{sentence}"),
            };
            output.tasks.push(format!("{quote} [{}]", turn.clock));
        }
    }
    output
}

/// Qwen sometimes spells out the timestamp, even with /no_think.
fn citation(line: &str) -> String {
    let line = normalize_line(line);
    for marker in [" Время: ", " Время обещания: "] {
        if let Some((head, raw)) = line.rsplit_once(marker) {
            let at = raw.trim_end_matches(['.', ' ']);
            if at.contains(':') && super::clock_seconds(at).is_some() {
                return format!("{head} [{at}]");
            }
        }
    }
    line
}

fn plausible_label(line: &str, source: &[Turn<'_>]) -> bool {
    let Some((_, clock)) = line
        .trim_end_matches([' ', '.', '*'])
        .strip_suffix(']')
        .and_then(|s| s.rsplit_once('['))
    else {
        return true;
    };
    let lower = line.to_lowercase();
    let question = strip_label(&lower, line, "вопрос").is_some();
    let decision = strip_label(&lower, line, "решение").is_some();
    if !(question || decision) {
        return true;
    }
    source.iter().filter(|t| t.clock == clock).any(|t| {
        let words = folded(t.words);
        if question {
            words.contains('?')
                || has(&words, &["вопрос", "неясно", "не решили", "неизвестно"])
                || !words.chars().any(|c| matches!(c, '.' | '!'))
        } else {
            !has(
                &words,
                &[
                    "хорошо бы",
                    "решения нет",
                    "можно ",
                    "подумаем",
                    "если ",
                    "предлагаю",
                    "без обещаний",
                ],
            ) && !words.ends_with('?')
                && (!promise(&words)
                    || has(
                        &words,
                        &[
                            "решили",
                            "согласовали",
                            "утвердили",
                            "договорились",
                            "отмен",
                        ],
                    ))
        }
    })
}

pub(super) fn assemble_checked(pieces: &[String], text: &str) -> String {
    let source = turns(text);
    if source.is_empty() {
        return assemble_tasks(pieces);
    }
    let (tasks, mut rest): (Vec<_>, Vec<_>) = pieces
        .iter()
        .flat_map(|p| p.lines())
        .map(citation)
        .filter(|s| plausible_label(s, &source))
        .partition(|line| strip_label(&line.to_lowercase(), line, "задача").is_some());
    let grounded = verified(&source, &tasks);
    if !rest
        .iter()
        .any(|s| strip_label(&s.to_lowercase(), s, "решение").is_some())
    {
        rest.extend(
            grounded
                .decisions
                .into_iter()
                .map(|value| format!("Решение: {value}")),
        );
    }
    rest.extend(
        grounded
            .tasks
            .into_iter()
            .map(|value| format!("Задача: {value}")),
    );
    assemble_tasks(&rest)
}

// A merge may copy an early assignment to Decisions even after correctly
// reporting its cancellation. Only suppress a parallel claim on strong
// evidence. Never substitute a guessed name or rewrite the other sentences.
fn same_topic(a: &str, b: &str) -> bool {
    let topics = |s: &str| {
        stems(s)
            .map(|key| key.chars().take(4).collect::<String>())
            .collect::<HashSet<_>>()
    };
    topics(a).intersection(&topics(b)).take(2).count() == 2
}

fn contradictory(
    sentence: &str,
    in_decisions: bool,
    source: &[Turn<'_>],
    evidence: &Evidence,
) -> bool {
    let claim = folded(sentence.trim_start_matches(['-', '•', '*', ' ']));
    let assignment = has(
        &claim,
        &[
            "поруч",
            "обязал",
            "должен ",
            "должна ",
            "обещал",
            "ответственным",
            "ответственной",
        ],
    );
    if !assignment && !in_decisions {
        return false;
    }
    if in_decisions && !withdrawn(&claim) {
        if evidence
            .superseded
            .iter()
            .any(|old| same_topic(old, &claim))
            && !evidence
                .tasks
                .iter()
                .any(|new| same_topic(&folded(new), &claim))
        {
            return true;
        }
        // A verbatim first-person promise is already shown under Tasks.
        if promise(&claim)
            && evidence.tasks.iter().any(|task| {
                folded(task).split_once(": ").map_or_else(
                    || folded(task).starts_with(&claim),
                    |(_, body)| body.starts_with(&claim),
                )
            })
        {
            return true;
        }
    }
    if !assignment {
        return false;
    }
    let owners: HashSet<_> = evidence
        .tasks
        .iter()
        .filter_map(|task| {
            let (owner, action) = task.split_once(": ")?;
            same_topic(&folded(action), &claim).then_some(owner)
        })
        .collect();
    if owners.len() != 1 {
        return false;
    }
    let mentioned: HashSet<_> = source
        .iter()
        .map(|t| t.speaker)
        .filter(|s| {
            !s.is_empty()
                && !s.starts_with('[')
                && sentence
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|name| name == *s)
        })
        .collect();
    mentioned.len() == 1 && owners.is_disjoint(&mentioned)
}

fn review_prose(summary: &str, source: &[Turn<'_>], evidence: &Evidence) -> String {
    if evidence.tasks.is_empty() && evidence.superseded.is_empty() {
        return summary.to_owned();
    }
    let mut in_decisions = false;
    summary
        .lines()
        .filter_map(|line| {
            let header = line.trim_matches([' ', '#', '*', ':', '_']).to_lowercase();
            if line.starts_with("##") || header == "решения" || header == "задачи" {
                in_decisions = header == "решения";
                return Some(line.to_owned());
            }
            let mut removed = false;
            let keep = sentences(line)
                .filter(|sentence| {
                    let conflict = contradictory(sentence, in_decisions, source, evidence);
                    removed |= conflict;
                    !conflict
                })
                .collect::<Vec<_>>();
            if !removed {
                Some(line.to_owned())
            } else if keep.is_empty() {
                None
            } else {
                Some(keep.join(" "))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn review_summary(summary: &str, text: &str) -> String {
    let source = turns(text);
    if source.is_empty() {
        return summary.to_owned();
    }
    let is_tasks = |line: &&str| {
        matches!(
            line.trim_matches([' ', '#', '*', ':', '_'])
                .to_lowercase()
                .as_str(),
            "задачи" | "поручения" | "задачи и поручения"
        )
    };
    let candidates: Vec<_> = summary
        .lines()
        .skip_while(|line| !is_tasks(line))
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with("## "))
        .map(citation)
        .collect();
    let evidence = verified(&source, &candidates);
    let filtered = review_prose(summary, &source, &evidence);
    let Evidence {
        tasks, decisions, ..
    } = evidence;
    let lines: Vec<_> = filtered.lines().collect();
    let header = lines.iter().position(|line| is_tasks(&line));
    let start = header.unwrap_or(lines.len());
    let after = (start + 1).min(lines.len());
    let end = lines[after..]
        .iter()
        .position(|line| line.trim_start().starts_with("## "))
        .map_or(lines.len(), |i| i + after);
    let mut out = lines[..start].join("\n").trim_end().to_owned();
    // Only fill an explicitly empty decisions section. Preserve model prose
    // and never promote an isolated request to a decision.
    if !decisions.is_empty() || filtered != summary {
        if let Some(i) = lines[..start].iter().rposition(|line| {
            line.trim_matches([' ', '#', '*', ':', '_']).to_lowercase() == "решения"
        }) {
            if lines[i + 1..start].iter().all(|line| {
                matches!(
                    line.trim_matches([' ', '.', '-', '•', '*', '«', '»'])
                        .to_lowercase()
                        .as_str(),
                    "" | "нет" | "явных решений не зафиксировано"
                )
            }) {
                out = lines[..=i].join("\n").trim_end().to_owned();
                if decisions.is_empty() {
                    out.push_str("\n- Явных решений не зафиксировано");
                }
                for decision in decisions {
                    out.push_str(&format!("\n- {decision}"));
                }
            }
        }
    }
    if header.is_none() && tasks.is_empty() {
        return out;
    }
    out.push_str("\n\n## Задачи");
    if tasks.is_empty() {
        out.push_str("\n- Задачи не проговаривались");
    }
    for task in tasks {
        out.push_str(&format!("\n- {task}"));
    }
    if end < lines.len() {
        out.push_str("\n\n");
        out.push_str(&lines[end..].join("\n"));
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bullets(input: &str, notes: &[&str]) -> String {
        let out = assemble_checked(
            &notes.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            input,
        );
        out.split_once("## Задачи\n")
            .unwrap()
            .1
            .split_once("\n##")
            .unwrap()
            .0
            .to_owned()
    }
    #[test]
    fn refuses_ideas_questions_and_completed_or_conditional_work() {
        let text = "[0:01] Вера: Можно запросить скидку.\n[0:02] Олег: Сделаешь это?\n[0:03] Вера: Я не обещаю.\n[0:04] Олег: Если будет время, я отправлю договор.\n[0:05] Вера: Я уже отправила письмо.\n[0:06] Аня: Я люблю театр.";
        let notes = "Задача: Скидка. [0:01]\nЗадача: Выслать договор. [0:04]\nЗадача: В театр. [0:06]\nЗадача: Вымышленная. [2:23]";
        assert_eq!(bullets(text, &[notes]), "- нет");
        assert_eq!(
            review_summary("## Решения\n- нет\n## Задачи\n- В театр. [0:06]", text),
            "## Решения\n- нет\n\n## Задачи\n- Задачи не проговаривались"
        );
    }
    #[test]
    fn quotes_promises_and_never_uses_an_invented_owner_or_deadline() {
        let text = "[2:12] Вера: Да, я пришлю расчёт по двум регионам в пятницу.\n[2:24] Павел: Хорошо бы получить три дизайна.";
        let task = "Задача: Петя пришлёт расчёт в среду. [2:12]";
        let expected = "- Вера: Да, я пришлю расчёт по двум регионам в пятницу. [2:12]";
        assert_eq!(bullets(text, &[task, task]), expected);
        let main = review_summary(
            &format!("## О чем говорили\n- Бюджет.\n**Задачи:**\n- {task}"),
            text,
        );
        assert!(main.ends_with(expected));
        assert!(main.starts_with("## О чем говорили\n- Бюджет."));
        assert!(!main.contains("Петя"));
    }
    #[test]
    fn keeps_an_accepted_request_across_chunks_but_not_a_bare_question() {
        let request = "[0:08] Павел: Марина, отправишь договор юристам завтра?";
        assert_eq!(
            bullets(request, &["Задача: Отправить договор [0:08]"]),
            "- нет"
        );
        let text = format!("{request}\n[0:15] Марина: Да, сделаю.");
        let result = bullets(&text, &["Вопрос: Договор? Время: 0:08", "НЕТ"]);
        assert_eq!(
            result,
            "- «Марина, отправишь договор юристам завтра?» — Марина: «Да, сделаю.» [0:15]"
        );
    }
    #[test]
    fn later_changes_apply_to_the_same_subject_only() {
        let input = "[0:05] Игорь: Я до среды пришлю расчёт.\n[0:20] Оля: Я пришлю договор завтра.\n[4:30] Игорь: Расчётом займётся Аня вместо меня.\n[4:42] Аня: Да, я пришлю итоговый расчёт в пятницу.";
        let out = bullets(input, &["Задача: Игорь пришлёт расчёт. [0:05]", "НЕТ"]);
        assert!(!out.contains("Игорь"));
        assert!(out.contains("Оля:") && out.contains("Аня:"));
        assert_eq!(
            bullets(
                "[0:01] Я закажу автобус на конференцию. Автобус заказывать не нужно.",
                &[]
            ),
            "- нет"
        );
        assert_eq!(
            bullets(
                "[0:01] Я закажу автобус на конференцию.\n[0:18] Это отменили.",
                &[]
            ),
            "- нет"
        );
        assert!(bullets(
            "[0:01] Я закажу автобус на конференцию.\n[0:18] Бронь гостиницы отменили.",
            &[]
        )
        .contains("автобус"));
    }
    #[test]
    fn ignores_ambiguous_speakers_and_preserves_legacy_input() {
        assert_eq!(
            bullets(
                "[0:01] [Голос не определён]: Я обновлю таблицу.",
                &["Задача: Петя обновит таблицу. [0:01]"]
            ),
            "- нет"
        );
        assert_eq!(
            review_summary("## Задачи\n- Лена проверит текст.", "Текст без времени"),
            "## Задачи\n- Лена проверит текст."
        );
        let result = assemble_checked(
            &[
                "Решение: Дать скидку. Время: 0:01\nВопрос: Кто ведёт встречу? Время: 0:05."
                    .to_string(),
            ],
            "[0:01] Хорошо бы дать скидку.\n[0:05] Кто ведёт встречу?",
        );
        assert!(result.ends_with("- Кто ведёт встречу? [0:05]"));
        assert!(!result.contains("скидку"));
    }

    #[test]
    fn keeps_an_explicit_decision_out_of_the_task_list() {
        let text = "[7:16] Оля: Договорились проводить презентацию в офисе.\n[7:40] Вера: Кто будет встречать гостей?";
        let notes = "## Решения\n- Явных решений не зафиксировано.\n## Задачи\n- Организовать встречу гостей. [7:40]";
        let result = review_summary(notes, text);
        assert!(result.contains("Договорились проводить презентацию в офисе. [7:16]"));
        assert!(result.ends_with("Задачи не проговаривались"));
        let cancelled = format!("{text}\n[8:01] Презентацию в офисе отменили.");
        assert!(!review_summary(notes, &cancelled).contains("Договорились"));
        let details = assemble_checked(&["Задача: Организовать презентацию. [7:16]".into()], text);
        assert!(details.contains("в офисе. [7:16]\n## Задачи\n- нет"));
    }

    #[test]
    fn keeps_numbers_and_links_and_avoids_negated_or_unrelated_sentences() {
        let input = "[0:01] Вера: Я отправлю отчёт на 1.5 млн на a@b.ru не позднее 15.12.2026. Я не отправлю смету.\n[0:09] Alice: Hello there. I will send the files. Thanks. I will not send the invoice.";
        let out = bullets(input, &["Задача: Alice will send the files. [0:09]"]);
        assert_eq!(out, "- Вера: Я отправлю отчёт на 1.5 млн на a@b.ru не позднее 15.12.2026. [0:01]\n- Alice: I will send the files. [0:09]");
        let combined = "[0:10] Павел, проверишь отчёт? Да, сделаю.";
        assert_eq!(
            bullets(combined, &[]),
            "- «Павел, проверишь отчёт?» — «Да, сделаю.» [0:10]"
        );
    }

    #[test]
    fn removes_superseded_decisions_and_wrong_assignments_from_a_merged_summary() {
        let text = "[0:00] Ольга: Я подготовлю график отгрузки к среде.\n[1:03:50] Ольга: График отгрузки уже не нужен, мы это отменили.\n[1:04:00] Борис: Я отправлю итоговую смету в пятницу.";
        let model = "## Главное\nОбсуждали график отгрузки. Ольга была поручена подготовка итоговой сметы в пятницу.\n## Решения\n- Ольга подготовит график отгрузки к среде.\n- График отгрузки отменён.\n- Я отправлю итоговую смету в пятницу.\n## Задачи\n- нет";
        let out = review_summary(model, text);
        assert!(out.contains("Обсуждали график отгрузки."));
        assert!(!out.contains("Ольга"), "{out}");
        assert!(out.contains("- График отгрузки отменён."));
        assert_eq!(out.matches("Я отправлю").count(), 1);
        assert!(out.ends_with("Борис: Я отправлю итоговую смету в пятницу. [1:04:00]"));
        let accurate = model.replace(
            "Ольга была поручена подготовка",
            "Борис должен заняться подготовкой",
        );
        assert!(review_summary(&accurate, text).contains("Борис должен"));
    }
}
