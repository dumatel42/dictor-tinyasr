use std::f32::consts::PI;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Сводит многоканальный кадр сэмплов в моно (среднее арифметическое по каналам).
pub fn downmix_to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    let frames = interleaved.len() / channels;
    let mut mono = Vec::with_capacity(frames);
    let inv = 1.0 / (channels as f32);
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        mono.push((sum * inv).clamp(-1.0, 1.0));
    }
    mono
}

/// Вычисляет нормализованный уровень громкости (RMS) с лёгкой логарифмической компрессией `[0.0..=1.0]`.
pub fn compute_visual_level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
    let rms = (sum_sq / samples.len() as f32).sqrt();
    // Поднимаем тихую речь (обычно 0.01..0.25 RMS) до наглядной шкалы [0..1].
    ((rms * 5.5).powf(0.7)).clamp(0.0, 1.0)
}

/// Потоковый ресемплер с произвольной частоты входного устройства (например 44100/48000/96000 Гц)
/// в 16 000 Гц mono `f32` с использованием оконного sinc-фильтра (Lanczos-3 + антиалиасинг).
pub struct Resampler16k {
    src_rate: u32,
    history: Vec<f32>,
    cursor: f64,
    cutoff: f64,
}

impl Resampler16k {
    pub fn new(src_rate: u32) -> Self {
        let src = src_rate.max(1);
        let ratio = (TARGET_SAMPLE_RATE as f64) / (src as f64);
        Self {
            src_rate: src,
            history: Vec::new(),
            cursor: 0.0,
            cutoff: ratio.min(1.0) * 0.90,
        }
    }

    pub fn push(&mut self, interleaved: &[f32], channels: usize) -> (Vec<f32>, f32) {
        let mono = downmix_to_mono(interleaved, channels);
        let level = compute_visual_level(&mono);

        if mono.is_empty() || self.src_rate == TARGET_SAMPLE_RATE {
            return (mono, level);
        }
        (self.resample(&mono, false), level)
    }

    pub fn finish(mut self) -> Vec<f32> {
        self.resample(&[], true)
    }

    fn resample(&mut self, mono: &[f32], finishing: bool) -> Vec<f32> {
        const RADIUS: isize = 12;
        self.history.extend_from_slice(mono);

        let step = (self.src_rate as f64) / (TARGET_SAMPLE_RATE as f64);
        let lookahead = if finishing { 0 } else { RADIUS };
        let limit = (self.history.len() as f64) - (lookahead as f64);
        let mut out = Vec::with_capacity(((mono.len() as f64) / step).ceil() as usize + 4);

        while self.cursor < limit {
            let center = self.cursor.floor() as isize;
            let frac = self.cursor - (center as f64);

            let mut acc = 0.0_f64;
            let mut norm = 0.0_f64;
            let a = (RADIUS as f64) * self.cutoff;

            for k in -RADIUS..=RADIUS {
                let idx = (center + k).clamp(0, (self.history.len() - 1) as isize) as usize;
                let x = ((k as f64) - frac) * self.cutoff;
                let w = if x.abs() < 1e-9 {
                    1.0
                } else if x.abs() < a {
                    let pix = (PI as f64) * x;
                    let pix_a = pix / a;
                    (pix.sin() / pix) * (pix_a.sin() / pix_a)
                } else {
                    0.0
                };
                acc += (self.history[idx] as f64) * w;
                norm += w;
            }

            let val = if norm.abs() > 1e-9 {
                (acc / norm) as f32
            } else {
                0.0
            };
            out.push(val.clamp(-1.0, 1.0));
            self.cursor += step;
        }

        let discard = ((self.cursor.floor() as isize) - RADIUS).max(0) as usize;
        if discard > 0 && discard <= self.history.len() {
            self.history.drain(..discard);
            self.cursor -= discard as f64;
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_stereo_to_mono() {
        let stereo = [0.2, 0.6, -0.4, 0.4];
        let mono = downmix_to_mono(&stereo, 2);
        assert_eq!(mono.len(), 2);
        assert!((mono[0] - 0.4).abs() < 1e-6);
        assert!(mono[1].abs() < 1e-6);
    }

    #[test]
    fn resamples_48khz_to_16khz_preserving_ratio_and_sine_frequency() {
        let src_rate = 48_000;
        let duration_s = 1.0_f64;
        let n = (src_rate as f64 * duration_s) as usize;
        let freq = 440.0_f64;
        let input: Vec<f32> = (0..n)
            .map(|i| {
                ((2.0 * std::f64::consts::PI * freq * (i as f64)) / (src_rate as f64)).sin() as f32
            })
            .collect();

        let mut resampler = Resampler16k::new(src_rate);
        let mut out = Vec::new();
        for chunk in input.chunks(960) {
            let (part, _) = resampler.push(chunk, 1);
            out.extend_from_slice(&part);
        }

        // ~16000 сэмплов (за вычетом 12 сэмплов правого окна истории)
        assert!(out.len() > 15_950 && out.len() <= 16_005);

        // Проверяем, что синус 440 Гц сохранил амплитуду ~1.0 в середине сигнала
        let mid_peak = out[2000..14000]
            .iter()
            .fold(0.0_f32, |m, &x| m.max(x.abs()));
        assert!(mid_peak > 0.95 && mid_peak <= 1.0);
    }

    #[test]
    fn resamples_44100_to_16000() {
        let src_rate = 44_100;
        let input = vec![0.5_f32; 44_100];
        let mut resampler = Resampler16k::new(src_rate);
        let (out, level) = resampler.push(&input, 1);
        assert!(out.len() > 15_950 && out.len() <= 16_010);
        assert!(level > 0.9);
        assert!((out[8000] - 0.5).abs() < 0.01);
    }

    #[test]
    fn finish_flushes_the_remaining_filter_window() {
        let mut resampler = Resampler16k::new(48_000);
        let (samples, _) = resampler.push(&[0.5; 960], 1);
        let tail = resampler.finish();
        assert_eq!(samples.len() + tail.len(), 320);
        assert!(tail.iter().all(|sample| (*sample - 0.5).abs() < 1e-6));
    }
}
