use tinyasr::Word;

/// Добавляет новые слова в уже собранную строку, строго соблюдая флаг `Word::join`.
pub fn append_words(out: &mut String, has_any: &mut bool, words: &[Word]) {
    for word in words {
        if *has_any && !word.join {
            out.push(' ');
        }
        out.push_str(&word.text);
        *has_any = true;
    }
}

/// Объединяет предсобранный зафиксированный префикс и текущие открытые части (`open + tail`).
pub fn compose_with_prefix(
    committed_prefix: &str,
    mut has_any: bool,
    open: &[Word],
    tail: &[Word],
) -> String {
    let mut out = String::with_capacity(committed_prefix.len() + 64);
    out.push_str(committed_prefix);
    append_words(&mut out, &mut has_any, open);
    append_words(&mut out, &mut has_any, tail);
    out
}

/// Склеивает список слов `tinyasr` строго «как есть», соблюдая флаг `Word::join`.
pub fn format_transcript(committed: &[Word], open: &[Word], tail: &[Word]) -> String {
    let mut out = String::new();
    let mut has_any = false;
    append_words(&mut out, &mut has_any, committed);
    append_words(&mut out, &mut has_any, open);
    append_words(&mut out, &mut has_any, tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, join: bool) -> Word {
        Word {
            text: text.to_string(),
            start: 0.0,
            end: 0.1,
            join,
        }
    }

    #[test]
    fn joins_committed_open_and_tail_preserving_punctuation_and_join_flag() {
        let committed = vec![w("Привет,", false), w("мир!", false)];
        let open = vec![w("Это", false), w("тест", false)];
        let tail = vec![w("без", false), w("-то", true), w("искажений.", false)];

        let res = format_transcript(&committed, &open, &tail);
        assert_eq!(res, "Привет, мир! Это тест без-то искажений.");
    }

    #[test]
    fn incremental_append_matches_full_format_transcript() {
        let c1 = vec![w("Первая", false), w("фраза.", false)];
        let c2 = vec![w("Вторая", false), w("-то", true), w("часть.", false)];
        let open = vec![w("Открытый", false)];
        let tail = vec![w("хвост", false)];

        let mut prefix = String::new();
        let mut has_any = false;
        append_words(&mut prefix, &mut has_any, &c1);
        append_words(&mut prefix, &mut has_any, &c2);

        let incremental = compose_with_prefix(&prefix, has_any, &open, &tail);
        let all_committed: Vec<Word> = c1.into_iter().chain(c2).collect();
        let full = format_transcript(&all_committed, &open, &tail);
        assert_eq!(incremental, full);
    }

    #[test]
    fn handles_empty_slices() {
        assert_eq!(format_transcript(&[], &[], &[]), "");
        assert_eq!(format_transcript(&[], &[w("Hello", false)], &[]), "Hello");
    }

    #[test]
    fn empty_word_keeps_boundary_state() {
        let committed = [w("", false)];
        let open = [w("word", false)];
        let mut prefix = String::new();
        let mut has_any = false;
        append_words(&mut prefix, &mut has_any, &committed);
        assert_eq!(
            compose_with_prefix(&prefix, has_any, &open, &[]),
            format_transcript(&committed, &open, &[])
        );
    }
}
