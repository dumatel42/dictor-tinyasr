use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::unbounded;
use tinyasr_desktop::asr::engine::AsrEngine;
use tinyasr_desktop::asr::formatting::format_transcript;
use tinyasr_desktop::asr::worker::{AsrCommand, AsrUiEvent, AsrWorkerHandle};
use tinyasr_desktop::storage::config::LanguageMode;
use tinyasr_desktop::storage::recordings::{Recording, RecordingWriter};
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
    for ev in session.push(&silence).into_iter().chain(session.finish()) {
        if let Event::Commit(words) = ev {
            committed.extend(words);
        }
    }

    let text = format_transcript(&committed, &[], &[]);
    assert!(text.trim().is_empty());
}

#[test]
fn import_handles_stereo_wav_cancel_and_invalid_file() {
    let dir = std::env::temp_dir().join(format!("dictor-import-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let valid = dir.join("тишина.wav");
    let invalid = dir.join("повреждённый.wav");
    let mut wav = hound::WavWriter::create(
        &valid,
        hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..(2 * 44_100) {
        wav.write_sample(0_i16).unwrap();
    }
    wav.finalize().unwrap();
    std::fs::write(&invalid, b"not a WAV").unwrap();
    let checksum_input = std::fs::read(&valid).unwrap();

    let engine = AsrEngine::load_embedded().expect("load model");
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    let import = |path, cancelled| {
        worker.send(AsrCommand::TranscribeFile {
            path,
            language: LanguageMode::Ru,
            cancel: Arc::new(AtomicBool::new(cancelled)),
        });
        loop {
            if let AsrUiEvent::FileFinished(result) =
                rx.recv_timeout(Duration::from_secs(30)).unwrap()
            {
                break result;
            }
        }
    };
    assert_eq!(import(valid.clone(), false).unwrap(), Some(String::new()));
    assert_eq!(import(valid.clone(), true).unwrap(), None);
    assert!(import(invalid.clone(), false).is_err());
    assert_eq!(std::fs::read(&valid).unwrap(), checksum_input);

    std::fs::remove_file(valid).unwrap();
    std::fs::remove_file(invalid).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "requires local recordings in the formats being checked"]
fn offline_file_import_recognizes_speech_across_formats() {
    let dir = std::env::var_os("DICTOR_AUDIO_FIXTURES").expect("path to fixture directory");
    let expected = std::env::var("DICTOR_AUDIO_EXPECTED").expect("expected text");
    let engine = AsrEngine::load_embedded().expect("load model");
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    let mut fixtures: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty());
    for path in fixtures {
        let before = std::fs::read(&path).unwrap();
        worker.send(AsrCommand::TranscribeFile {
            path: path.clone(),
            language: LanguageMode::Ru,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        loop {
            if let AsrUiEvent::FileFinished(result) =
                rx.recv_timeout(Duration::from_secs(30)).unwrap()
            {
                let text = result
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
                    .unwrap();
                eprintln!("{}: {text}", path.file_name().unwrap().to_string_lossy());
                assert!(
                    text.to_lowercase().contains(&expected.to_lowercase()),
                    "{}",
                    path.display()
                );
                break;
            }
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
#[ignore = "requires a local 16 kHz mono PCM fixture"]
fn embedded_worker_streams_and_finalizes_speech() {
    let path = std::env::var_os("TINYASR_TEST_PCM16").expect("path to raw PCM signed 16-bit LE");
    let expected = std::env::var("TINYASR_TEST_EXPECTED").expect("word or phrase to recognize");
    let pcm = std::fs::read(path).expect("read PCM fixture");
    assert!(!pcm.is_empty() && pcm.len().is_multiple_of(2));
    let samples: Vec<f32> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
        .collect();
    let language_mode = match std::env::var("TINYASR_TEST_LANGUAGE").as_deref() {
        Ok("ru") => LanguageMode::Ru,
        Ok("en") => LanguageMode::En,
        _ => LanguageMode::Auto,
    };
    let start = Instant::now();
    let engine = AsrEngine::load_embedded().expect("load embedded models");
    let load_time = start.elapsed();
    let (tx, rx) = unbounded();
    let worker = AsrWorkerHandle::spawn(
        engine,
        Box::new(move |event| {
            let _ = tx.send(event);
        }),
    );
    let disposable = std::env::temp_dir().join(format!("tinyasr-fixture-{}", std::process::id()));
    let recording = Recording::new(&disposable);
    let mut writer = RecordingWriter::create(recording.clone()).expect("create wav spool");
    worker.send(AsrCommand::StartSession {
        session_id: 1,
        language_mode,
        cancel_flag: Arc::new(AtomicBool::new(false)),
        recording: recording.clone(),
        draft_path: None,
    });

    let started = Instant::now();
    let mut first_partial = None;
    for (index, chunk) in samples.chunks(320).enumerate() {
        writer.append(chunk).expect("append PCM");
        for event in rx.try_iter() {
            if matches!(event, AsrUiEvent::Partial { text, .. } if !text.trim().is_empty()) {
                first_partial.get_or_insert_with(|| started.elapsed());
            }
        }
        let expected_elapsed = Duration::from_millis((index as u64 + 1) * 20);
        thread::sleep(expected_elapsed.saturating_sub(started.elapsed()));
    }

    writer.finish().expect("finalize WAV");
    let finalizing = Instant::now();
    worker.send(AsrCommand::FinishSession { session_id: 1 });
    let text = loop {
        match rx
            .recv_deadline(finalizing + Duration::from_secs(8))
            .expect("final result")
        {
            AsrUiEvent::Completed { text, .. } => break text,
            AsrUiEvent::Partial { .. } => {}
            AsrUiEvent::Cancelled { .. } => panic!("speech session was cancelled"),
            AsrUiEvent::Failed { error, .. } => panic!("{error}"),
            AsrUiEvent::FileProgress(_) | AsrUiEvent::FileFinished(_) => unreachable!(),
        }
    };
    let first_partial = first_partial.expect("no preview before finalization");
    eprintln!(
        "Model load {load_time:?}; first partial {first_partial:?}; final pass {:?}; text {text:?}",
        finalizing.elapsed()
    );
    assert!(text.to_lowercase().contains(&expected.to_lowercase()));
    drop(worker);
    std::fs::remove_file(recording.path()).expect("clean sound fixture");
    std::fs::remove_dir(disposable).expect("clean sound fixture directory");
}
