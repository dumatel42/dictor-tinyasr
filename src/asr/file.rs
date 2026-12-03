use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::formats::{FormatOptions, TrackType, probe::Hint};
use symphonia::core::io::MediaSourceStream;
use symphonia_opus::OpusDecoder;
use tinyasr::{Event, Models};

use super::formatting::append_words;
use super::worker::speech_session;
use crate::audio::resample::Resampler16k;
use crate::storage::config::LanguageMode;

pub(super) fn transcribe(
    models: &Models,
    path: &Path,
    language: LanguageMode,
    low_cpu: bool,
    cancel: &AtomicBool,
    progress: impl Fn(u32),
) -> Result<Option<String>, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let file = File::open(path).map_err(|error| format!("Не удалось открыть файл: {error}"))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), Default::default())
        .map_err(|error| format!("Аудиофайл не поддерживается или повреждён: {error}"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("В файле нет аудиодорожки.")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or("Не удалось определить аудиокодек.")?;
    let track_id = track.id;
    let start = track.start_ts.get();
    let duration = track
        .duration
        .map(|duration| duration.get())
        .filter(|&value| value > 0);
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder_at_tier::<OpusDecoder>(Tier::Fallback);
    let mut decoder = codecs
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|error| format!("Аудиокодек не поддерживается: {error}"))?;

    let mut session = speech_session(models, language, low_cpu);
    let mut result = String::new();
    let mut has_words = false;
    let mut accept = |events: Vec<Event>| {
        for event in events {
            if let Event::Commit(words) = event {
                append_words(&mut result, &mut has_words, &words);
            }
        }
    };
    let mut next_notice = Instant::now();
    let mut samples = Vec::<f32>::new();
    let mut filter: Option<(u32, Resampler16k)> = None;
    while !cancel.load(Ordering::Acquire) {
        let Some(packet) = format
            .next_packet()
            .map_err(|error| format!("Не удалось прочитать аудиодорожку: {error}"))?
        else {
            if let Some((_, resampler)) = &mut filter {
                progress(99);
                accept(session.push(&resampler.finish()));
                accept(session.finish());
            }
            return Ok((!cancel.load(Ordering::Acquire)).then_some(result));
        };
        if packet.track_id != track_id {
            continue;
        }
        let audio = decoder
            .decode(&packet)
            .map_err(|error| format!("Не удалось декодировать аудио: {error}"))?;
        let rate = audio.spec().rate();
        let channels = audio.spec().channels().count();
        if !(1..=32).contains(&channels) || !(8_000..=384_000).contains(&rate) {
            return Err("Поддерживаются 1–32 канала с частотой от 8 до 384 кГц.".into());
        }
        if filter
            .as_ref()
            .is_some_and(|(previous, _)| *previous != rate)
            && let Some((_, mut previous)) = filter.take()
        {
            accept(session.push(&previous.finish()));
        }
        let (_, resampler) = filter.get_or_insert_with(|| (rate, Resampler16k::new(rate)));
        samples.clear();
        audio.copy_to_vec_interleaved(&mut samples);
        for sample in &mut samples {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
        for chunk in samples.chunks((rate as usize / 25) * channels) {
            if cancel.load(Ordering::Acquire) {
                return Ok(None);
            }
            let (pcm, _) = resampler.push(chunk, channels);
            accept(session.push(&pcm));
        }

        if next_notice <= Instant::now()
            && let Some(duration) = duration
        {
            let processed = packet.pts.get().saturating_sub(start).max(0) as u64;
            let position = processed.saturating_add(packet.dur.get()).min(duration);
            progress((position.saturating_mul(99) / duration) as u32);
            next_notice = Instant::now() + Duration::from_millis(180);
        }
    }
    Ok(None)
}
