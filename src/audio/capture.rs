use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, DeviceId, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
};
use crossbeam_channel::{Receiver, Sender, bounded, select_biased};

use crate::audio::resample::Resampler16k;
use crate::storage::logger::{LogLevel, log_event};

const RAW_QUEUE_CAPACITY: usize = 256;
const LEVEL_INTERVAL: Duration = Duration::from_millis(33);
const HEALTH_LOG_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct AudioInputDeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug)]
pub enum AudioEvent {
    Level(f32),
    FatalDisconnect(ErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureError {
    NonFatal,
    FatalDisconnect,
}

fn classify_cpal_error(kind: ErrorKind) -> CaptureError {
    match kind {
        ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {
            CaptureError::NonFatal
        }
        _ => CaptureError::FatalDisconnect,
    }
}

#[derive(Default)]
struct AudioHealth {
    xrun: AtomicU64,
    device_changed: AtomicU64,
    realtime_denied: AtomicU64,
    queue_overrun: AtomicU64,
}

impl AudioHealth {
    fn note_error(&self, kind: ErrorKind, fatal: &Sender<ErrorKind>) {
        if classify_cpal_error(kind) == CaptureError::FatalDisconnect {
            let _ = fatal.try_send(kind);
            return;
        }
        match kind {
            ErrorKind::Xrun => &self.xrun,
            ErrorKind::DeviceChanged => &self.device_changed,
            ErrorKind::RealtimeDenied => &self.realtime_denied,
            _ => return,
        }
        .fetch_add(1, Ordering::Relaxed);
    }

    fn log_pending(&self) {
        for (code, counter) in [
            ("Xrun", &self.xrun),
            ("DeviceChanged", &self.device_changed),
            ("RealtimeDenied", &self.realtime_denied),
            ("RawQueueOverrun", &self.queue_overrun),
        ] {
            let count = counter.swap(0, Ordering::Relaxed);
            if count > 0 {
                log_event(
                    LogLevel::Warn,
                    "audio",
                    format_args!("{code} count={count}"),
                );
            }
        }
    }
}

pub fn list_input_devices() -> Vec<AudioInputDeviceInfo> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut list = Vec::new();
    for dev in devices {
        if let (Ok(id), Ok(desc)) = (dev.id(), dev.description()) {
            list.push(AudioInputDeviceInfo {
                id: id.to_string(),
                name: desc.name().to_string(),
            });
        }
    }
    list
}

type AudioStatus = Arc<dyn Fn(AudioEvent) + Send + Sync>;

pub struct AudioCaptureHandle {
    stop: Sender<()>,
    join: Option<JoinHandle<()>>,
}

impl AudioCaptureHandle {
    pub fn start(
        device_id: Option<String>,
        output: Option<Sender<Vec<f32>>>,
        on_event: impl Fn(AudioEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let (stop, stop_rx) = bounded(1);
        let (init_tx, init_rx) = bounded(1);
        let notify: AudioStatus = Arc::new(on_event);
        let join = thread::Builder::new()
            .name("audio-capture".into())
            .spawn(move || {
                let capture = match start_input(device_id.as_deref(), output, notify.clone()) {
                    Ok(capture) => capture,
                    Err(err) => {
                        log_event(LogLevel::Error, "audio", "CaptureStartFailed");
                        let _ = init_tx.send(Err(err));
                        return;
                    }
                };
                let _ = init_tx.send(Ok(()));
                capture.wait_for_stop(stop_rx, &notify);
            })
            .map_err(|err| format!("Не удалось создать поток захвата аудио: {err}"))?;

        match init_rx
            .recv()
            .unwrap_or_else(|_| Err("Поток захвата аудио завершился до инициализации".into()))
        {
            Ok(()) => Ok(Self {
                stop,
                join: Some(join),
            }),
            Err(err) => {
                let _ = join.join();
                Err(err)
            }
        }
    }

    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct RunningCapture {
    stream: cpal::Stream,
    health: Arc<AudioHealth>,
    fatal: Receiver<ErrorKind>,
}

impl RunningCapture {
    fn wait_for_stop(self, stop: Receiver<()>, notify: &AudioStatus) {
        let fatal = loop {
            select_biased! {
                recv(self.fatal) -> result => break result.ok(),
                recv(stop) -> _ => break None,
                default(HEALTH_LOG_INTERVAL) => self.health.log_pending(),
            }
        };
        drop(self.stream);
        if let Some(kind) = fatal {
            log_event(
                LogLevel::Error,
                "audio",
                format_args!("FatalDisconnect {kind:?}"),
            );
            notify(AudioEvent::FatalDisconnect(kind));
        }
        self.health.log_pending();
    }
}

fn select_input_device(preferred_id: Option<&str>) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Some(id_str) = preferred_id
        && let Ok(parsed) = DeviceId::from_str(id_str)
        && let Some(dev) = host.device_by_id(&parsed)
    {
        return Ok(dev);
    }

    host.default_input_device()
        .ok_or_else(|| "Микрофон не найден (нет входного аудиоустройства)".to_string())
}

fn start_input(
    preferred_id: Option<&str>,
    output: Option<Sender<Vec<f32>>>,
    notify: AudioStatus,
) -> Result<RunningCapture, String> {
    let device = select_input_device(preferred_id)?;
    let supported = device
        .default_input_config()
        .map_err(|err| format!("Ошибка конфигурации микрофона: {err}"))?;
    let format = supported.sample_format();
    let config = supported.into();
    match format {
        SampleFormat::F32 => start_stream::<f32>(&device, config, output, notify),
        SampleFormat::I16 => start_stream::<i16>(&device, config, output, notify),
        SampleFormat::U16 => start_stream::<u16>(&device, config, output, notify),
        other => Err(format!("Неподдерживаемый формат аудио: {other:?}")),
    }
}

fn start_stream<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: StreamConfig,
    output: Option<Sender<Vec<f32>>>,
    notify: AudioStatus,
) -> Result<RunningCapture, String>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let src_rate = config.sample_rate;
    let packet_samples = src_rate.div_ceil(50) as usize * channels;
    if packet_samples == 0 {
        return Err("Микрофон вернул неверную конфигурацию аудио".into());
    }
    let (raw_tx, raw_rx) = bounded(RAW_QUEUE_CAPACITY);
    let (pool_tx, pool_rx) = bounded(RAW_QUEUE_CAPACITY);
    for _ in 0..RAW_QUEUE_CAPACITY {
        let _ = pool_tx.try_send(Vec::with_capacity(packet_samples));
    }
    let health = Arc::new(AudioHealth::default());

    let open = |buffer_size| {
        let raw_tx = raw_tx.clone();
        let pool_rx = pool_rx.clone();
        let data_health = health.clone();
        let error_health = health.clone();
        let (fatal_tx, fatal_rx) = bounded(1);
        let stream = device.build_input_stream(
            StreamConfig {
                buffer_size,
                ..config
            },
            move |data: &[T], _| {
                for chunk in data.chunks(packet_samples) {
                    let Ok(mut buffer) = pool_rx.try_recv() else {
                        data_health.queue_overrun.fetch_add(1, Ordering::Relaxed);
                        return;
                    };
                    buffer.extend_from_slice(chunk);
                    if raw_tx.try_send(buffer).is_err() {
                        data_health.queue_overrun.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                }
            },
            move |err| error_health.note_error(err.kind(), &fatal_tx),
            None,
        )?;
        stream.play()?;
        Ok::<_, cpal::Error>((stream, fatal_rx))
    };

    let (stream, fatal) = match open(BufferSize::Fixed(src_rate / 10)) {
        Ok(capture) => capture,
        Err(err) => {
            log_event(
                LogLevel::Warn,
                "audio",
                format_args!("DefaultBufferFallback {:?}", err.kind()),
            );
            open(BufferSize::Default)
                .map_err(|err| format!("Не удалось открыть микрофон: {err}"))?
        }
    };

    thread::Builder::new()
        .name("audio-preprocess".into())
        .spawn(move || preprocess(raw_rx, pool_tx, (src_rate, channels), output, &notify))
        .map_err(|err| format!("Не удалось запустить обработку аудио: {err}"))?;

    Ok(RunningCapture {
        stream,
        health,
        fatal,
    })
}

#[derive(Default)]
struct LevelMeter {
    smoothed: Option<f32>,
    last_sent: Option<Instant>,
}

impl LevelMeter {
    fn update(&mut self, level: f32, now: Instant) -> Option<f32> {
        let previous = self.smoothed.unwrap_or(level);
        let smoothed = previous + (level - previous) * 0.45;
        self.smoothed = Some(smoothed);
        if self
            .last_sent
            .is_some_and(|last| now.duration_since(last) < LEVEL_INTERVAL)
        {
            return None;
        }
        self.last_sent = Some(now);
        Some(smoothed)
    }
}

fn preprocess<T: Copy>(
    raw: Receiver<Vec<T>>,
    pool: Sender<Vec<T>>,
    (src_rate, channels): (u32, usize),
    mut output: Option<Sender<Vec<f32>>>,
    notify: &AudioStatus,
) where
    f32: FromSample<T>,
{
    let mut resampler = Resampler16k::new(src_rate);
    let mut meter = LevelMeter::default();
    let mut floats = Vec::new();
    for mut packet in raw {
        floats.clear();
        floats.extend(packet.iter().copied().map(f32::from_sample));
        packet.clear();
        let _ = pool.try_send(packet);

        let (samples, level) = resampler.push(&floats, channels);
        if let Some(level) = meter.update(level, Instant::now()) {
            notify(AudioEvent::Level(level));
        }
        if !samples.is_empty() && output.as_ref().is_some_and(|tx| tx.send(samples).is_err()) {
            output = None;
        }
    }
    if let Some(tx) = output {
        let tail = resampler.finish();
        if !tail.is_empty() {
            let _ = tx.send(tail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonfatal_events_keep_capture_open_and_count_xruns() {
        let health = AudioHealth::default();
        let (fatal_tx, fatal_rx) = bounded(1);
        for kind in [
            ErrorKind::Xrun,
            ErrorKind::DeviceChanged,
            ErrorKind::RealtimeDenied,
            ErrorKind::Xrun,
        ] {
            assert_eq!(classify_cpal_error(kind), CaptureError::NonFatal);
            health.note_error(kind, &fatal_tx);
        }
        assert!(fatal_rx.is_empty());
        assert_eq!(health.xrun.load(Ordering::Relaxed), 2);
        for kind in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::PermissionDenied,
        ] {
            assert_eq!(classify_cpal_error(kind), CaptureError::FatalDisconnect);
            health.note_error(kind, &fatal_tx);
            assert_eq!(fatal_rx.try_recv().unwrap(), kind);
        }
    }

    #[test]
    fn level_updates_are_smoothed_and_rate_limited() {
        let mut meter = LevelMeter::default();
        let start = Instant::now();
        assert_eq!(meter.update(0.0, start), Some(0.0));
        assert_eq!(meter.update(1.0, start + Duration::from_millis(10)), None);
        let level = meter.update(1.0, start + LEVEL_INTERVAL).unwrap();
        assert!((0.45..1.0).contains(&level));
    }

    #[test]
    fn preprocessing_drains_raw_packets_to_asr_in_order() {
        let (raw_tx, raw_rx) = bounded(2);
        let (sample_tx, sample_rx) = bounded(2);
        let (pool_tx, _pool_rx) = bounded(2);
        raw_tx.send(vec![16384_i16, 0]).unwrap();
        raw_tx.send(vec![-16384, -32768]).unwrap();
        drop(raw_tx);
        let notify: AudioStatus = Arc::new(|_| {});
        preprocess(raw_rx, pool_tx, (16_000, 1), Some(sample_tx), &notify);
        assert_eq!(
            sample_rx.iter().collect::<Vec<_>>(),
            [vec![0.5, 0.0], vec![-0.5, -1.0]]
        );
    }
}
