use tinyasr_desktop::asr::engine::AsrEngine;
use tinyasr_desktop::asr::formatting::format_transcript;
use tinyasr_desktop::storage::config::LanguageMode;
use tinyasr_desktop::{Event, Options, Session};

#[test]
fn embedded_en_ru_uk_model_loads_and_processes_silence_cleanly() {
    let engine = AsrEngine::load_embedded().expect("embedded tinyasr model should load");
    let langs = engine.models().langs();
    assert!(langs.contains(&"ru"));
    assert!(langs.contains(&"en"));
    assert!(langs.contains(&"uk"));

    let mut session = Session::new(
        engine.models(),
        LanguageMode::Auto.tinyasr_langs(),
        Options {
            start_lang: LanguageMode::Auto.start_lang().to_string(),
            clock: None,
            decode_rtf: 0.1,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu: false,
        },
    );

    // 1.5 сек тишины на 16 кГц — должно отработать без паник и выдать пустую строку
    let silence = vec![0.0_f32; 24_000];
    let mut committed = Vec::new();
    for ev in session
        .push(&silence)
        .into_iter()
        .chain(session.finish())
    {
        if let Event::Commit(words) = ev {
            committed.extend(words);
        }
    }

    let text = format_transcript(&committed, &[], &[]);
    assert!(text.trim().is_empty());
}
