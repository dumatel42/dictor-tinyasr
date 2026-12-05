use std::f32::consts::PI;
use std::sync::OnceLock;

static START_WAV: OnceLock<Vec<u8>> = OnceLock::new();
static STOP_WAV: OnceLock<Vec<u8>> = OnceLock::new();

fn build_tone_wav(freq_start: f32, freq_end: f32, duration_ms: u32, amplitude: f32) -> Vec<u8> {
    let sample_rate = 22_050_u32;
    let total_samples = ((sample_rate * duration_ms) / 1000).max(1);
    let data_bytes = total_samples * 2;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1_u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let mut phase = 0.0_f32;
    for i in 0..total_samples {
        let t = (i as f32) / (total_samples as f32);
        let freq = freq_start + (freq_end - freq_start) * t;
        phase += 2.0 * PI * freq / (sample_rate as f32);
        // Плавная колоколообразная огибающая без щелчков
        let env = (PI * t).sin().powf(1.4);
        let s = (phase.sin() * env * amplitude).clamp(-1.0, 1.0);
        let pcm = (s * 32767.0) as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

#[cfg(target_os = "windows")]
fn play_wav_bytes(bytes: &'static [u8]) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    use windows::core::PCWSTR;

    unsafe {
        let _ = PlaySoundW(
            PCWSTR(bytes.as_ptr() as *const u16),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

#[cfg(target_os = "macos")]
fn play_wav_bytes(bytes: &'static [u8]) {
    use std::cell::RefCell;

    use dispatch2::DispatchQueue;
    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;

    // Удерживаем последний NSSound на главном потоке, чтобы воспроизведение не оборвалось при drop.
    thread_local! {
        static ACTIVE_CHIME: RefCell<Option<Retained<NSSound>>> = const { RefCell::new(None) };
    }

    DispatchQueue::main().exec_async(move || {
        let data = NSData::with_bytes(bytes);
        if let Some(sound) = NSSound::initWithData(NSSound::alloc(), &data) {
            let _ = sound.play();
            ACTIVE_CHIME.with(|slot| *slot.borrow_mut() = Some(sound));
        }
    });
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn play_wav_bytes(_bytes: &'static [u8]) {}

pub fn play_start(enabled: bool) {
    if !enabled {
        return;
    }
    let bytes = START_WAV.get_or_init(|| build_tone_wav(520.0, 740.0, 48, 0.14));
    play_wav_bytes(bytes);
}

pub fn play_stop(enabled: bool) {
    if !enabled {
        return;
    }
    let bytes = STOP_WAV.get_or_init(|| build_tone_wav(660.0, 460.0, 52, 0.12));
    play_wav_bytes(bytes);
}
