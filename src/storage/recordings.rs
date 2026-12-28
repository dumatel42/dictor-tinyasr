use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::paths;

const HEADER_BYTES: u64 = 44;
const MAX_DATA_BYTES: u64 = (u32::MAX as u64 - 36) & !1;
const SAMPLE_RATE: u32 = 16_000;
pub const RECORDING_RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

pub fn folder() -> io::Result<PathBuf> {
    Ok(paths::app_data_dir()?.join("Recordings"))
}

fn recording_stem(file_name: &str) -> Option<&str> {
    if !file_name.starts_with("dictation-") {
        return None;
    }
    file_name.split('.').next().filter(|s| !s.is_empty())
}

#[derive(Default)]
struct RecordingGroup {
    newest_mtime: Option<SystemTime>,
    has_unreadable_mtime: bool,
    wav_path: Option<PathBuf>,
    other_paths: Vec<PathBuf>,
}

/// Удаляет устаревшие файлы записей (`dictation-*`) старше 7 дней в каталоге по умолчанию.
pub fn prune_expired_default_location(exclude_stem: Option<&str>) -> io::Result<usize> {
    let dir = folder()?;
    prune_expired_in(&dir, SystemTime::now(), RECORDING_RETENTION, exclude_stem)
}

/// Удаляет группы файлов `dictation-*`, чей самый свежий файл в группе старше `max_age`.
pub fn prune_expired_in(
    dir: &Path,
    now: SystemTime,
    max_age: Duration,
    exclude_stem: Option<&str>,
) -> io::Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut groups: HashMap<String, RecordingGroup> = HashMap::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Some(stem) = recording_stem(name_str) else {
            continue;
        };
        if exclude_stem == Some(stem) {
            continue;
        }

        let path = entry.path();
        let group = groups.entry(stem.to_string()).or_default();
        match entry
            .metadata()
            .and_then(|meta| meta.modified().or_else(|_| meta.created()))
        {
            Ok(mtime) => {
                group.newest_mtime = Some(match group.newest_mtime {
                    Some(prev) => prev.max(mtime),
                    None => mtime,
                });
            }
            Err(_) => {
                group.has_unreadable_mtime = true;
            }
        }

        if path.extension().is_some_and(|ext| ext == "wav") {
            group.wav_path = Some(path);
        } else {
            group.other_paths.push(path);
        }
    }

    let mut removed = 0usize;
    for group in groups.into_values() {
        if group.has_unreadable_mtime {
            continue;
        }
        let Some(newest) = group.newest_mtime else {
            continue;
        };
        let Ok(age) = now.duration_since(newest) else {
            continue;
        };
        if age <= max_age {
            continue;
        }

        // Удаляем сначала WAV, чтобы при ошибке доступа не удалить только .txt
        // и не оставить старую запись в статусе «незавершённой» для восстановления.
        if let Some(wav_path) = group.wav_path {
            match fs::remove_file(&wav_path) {
                Ok(()) => removed += 1,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(_) => continue,
            }
        }
        for path in group.other_paths {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }

    Ok(removed)
}

pub struct Recording {
    path: PathBuf,
    data_bytes: AtomicU64,
}

impl Recording {
    pub fn new(dir: &Path) -> Arc<Self> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Arc::new(Self {
            path: dir.join(format!(
                "dictation-{timestamp:013}-{}-{id:06}.wav",
                std::process::id()
            )),
            data_bytes: AtomicU64::new(0),
        })
    }

    pub fn has_audio(&self) -> bool {
        self.data_bytes.load(Ordering::Acquire) > 0
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stem(&self) -> Option<&str> {
        recording_stem(self.path.file_name()?.to_str()?)
    }

    pub fn save_text(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("txt"), text.as_bytes())
    }

    pub fn save_status(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("status.txt"), text.as_bytes())
    }

    pub fn save_partial(&self, text: &str) -> io::Result<()> {
        paths::atomic_write(&self.path.with_extension("partial.txt"), text.as_bytes())
    }
}

pub struct RecordingWriter {
    recording: Arc<Recording>,
    file: File,
    buffer: Vec<u8>,
    checkpoint: Instant,
}

impl RecordingWriter {
    pub fn create(recording: Arc<Recording>) -> io::Result<Self> {
        fs::create_dir_all(recording.path.parent().unwrap())?;
        let mut file = File::create_new(&recording.path)?;
        file.write_all(&wav_header(0))?;
        file.sync_all()?;
        Ok(Self {
            recording,
            file,
            buffer: Vec::new(),
            checkpoint: Instant::now(),
        })
    }

    pub fn append(&mut self, samples: &[f32]) -> io::Result<()> {
        let current = self.recording.data_bytes.load(Ordering::Relaxed);
        let total = current + samples.len() as u64 * 2;
        if total > MAX_DATA_BYTES {
            return Err(io::Error::other("Достигнут максимальный размер WAV"));
        }
        self.buffer.clear();
        self.buffer.extend(
            samples
                .iter()
                .map(|&sample| (sample.clamp(-1.0, 1.0) * 32768.0).round() as i16)
                .flat_map(i16::to_le_bytes),
        );
        self.file.write_all(&self.buffer)?;
        self.recording.data_bytes.store(total, Ordering::Release);
        if self.checkpoint.elapsed() >= Duration::from_secs(1) {
            write_header(&mut self.file, total)?;
            self.checkpoint = Instant::now();
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        let len = self.file.metadata()?.len().saturating_sub(HEADER_BYTES) & !1;
        write_header(&mut self.file, len)?;
        self.recording.data_bytes.store(len, Ordering::Release);
        if len == 0 {
            drop(self.file);
            fs::remove_file(&self.recording.path)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct RecordingReader {
    file: Option<File>,
    position: u64,
}

impl RecordingReader {
    pub fn has_samples(&self, recording: &Recording) -> bool {
        self.position < recording.data_bytes.load(Ordering::Acquire)
    }

    pub fn read(&mut self, recording: &Recording) -> io::Result<Option<Vec<f32>>> {
        let mut bytes = [0; 2560];
        let available = recording
            .data_bytes
            .load(Ordering::Acquire)
            .saturating_sub(self.position);
        let size = available.min(bytes.len() as u64) as usize;
        if size == 0 {
            return Ok(None);
        }
        if self.file.is_none() {
            let mut file = File::open(&recording.path)?;
            file.seek(SeekFrom::Start(HEADER_BYTES))?;
            self.file = Some(file);
        }
        self.file.as_mut().unwrap().read_exact(&mut bytes[..size])?;
        self.position += size as u64;
        let samples = bytes[..size]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
            .collect();
        Ok(Some(samples))
    }
}

pub fn latest_unfinished() -> io::Result<Option<Arc<Recording>>> {
    let dir = folder()?;
    fs::create_dir_all(&dir)?;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file = entry.path();
        if file.extension().is_some_and(|ext| ext == "wav")
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with("dictation-")
            && !file.with_extension("txt").try_exists()?
        {
            candidates.push(file);
        }
    }
    candidates.sort_unstable();
    for path in candidates.into_iter().rev() {
        if let Some(recording) = recover(path)? {
            return Ok(Some(Arc::new(recording)));
        }
    }
    Ok(None)
}

fn recover(path: PathBuf) -> io::Result<Option<Recording>> {
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    let len = file.metadata()?.len();
    if len <= HEADER_BYTES {
        return Ok(None);
    }
    let mut header = [0; HEADER_BYTES as usize];
    file.read_exact(&mut header)?;
    let empty = wav_header(0);
    if header[..4] != empty[..4] || header[8..40] != empty[8..40] {
        return Ok(None);
    }
    let bytes = (len - HEADER_BYTES) & !1;
    write_header(&mut file, bytes)?;
    Ok(Some(Recording {
        path,
        data_bytes: AtomicU64::new(bytes),
    }))
}

fn write_header(file: &mut File, data_bytes: u64) -> io::Result<()> {
    if data_bytes > MAX_DATA_BYTES {
        return Err(io::Error::other("Запись слишком большая для формата WAV"));
    }
    let bytes = data_bytes as u32;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&(36 + bytes).to_le_bytes())?;
    file.seek(SeekFrom::Start(40))?;
    file.write_all(&bytes.to_le_bytes())?;
    file.seek(SeekFrom::End(0))?;
    file.sync_all()
}

fn wav_header(data_bytes: u32) -> [u8; HEADER_BYTES as usize] {
    let mut header =
        *b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\0\0\0\0\0\0\0\0\x02\0\x10\0data\0\0\0\0";
    header[4..8].copy_from_slice(&(36 + data_bytes).to_le_bytes());
    header[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_recording() -> Arc<Recording> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Arc::new(Recording {
            path: std::env::temp_dir()
                .join(format!("tinyasr-test-{}-{id}.wav", std::process::id())),
            data_bytes: AtomicU64::new(0),
        })
    }

    #[test]
    fn replays_all_persisted_audio_even_when_the_reader_falls_behind() {
        let recording = create_recording();
        let mut writer = RecordingWriter::create(recording.clone()).unwrap();
        let samples = vec![0.25; SAMPLE_RATE as usize];
        // The ASR reader can stall for minutes without retaining a queue of audio in RAM.
        for _ in 0..240 {
            writer.append(&samples).unwrap();
        }
        writer.finish().unwrap();
        let mut reader = RecordingReader::default();
        let mut count = 0;
        while let Some(chunk) = reader.read(&recording).unwrap() {
            assert!(chunk.iter().all(|&sample| sample == 0.25));
            count += chunk.len();
        }
        assert_eq!(count, samples.len() * 240);
        drop(reader);
        fs::remove_file(&recording.path).unwrap();
    }

    #[test]
    fn interrupted_wav_recovers_samples_after_the_last_checkpoint() {
        let recording = create_recording();
        let mut writer = RecordingWriter::create(recording.clone()).unwrap();
        writer.append(&[0.5, -0.5]).unwrap();
        drop(writer);
        let resumed = recover(recording.path.clone()).unwrap().unwrap();
        let mut reader = RecordingReader::default();
        assert_eq!(reader.read(&resumed).unwrap(), Some(vec![0.5, -0.5]));
        assert_eq!(
            &fs::read(&resumed.path).unwrap()[40..44],
            &4_u32.to_le_bytes()
        );
        drop(reader);
        fs::remove_file(&recording.path).unwrap();
    }

    #[test]
    fn prunes_only_expired_recording_groups() {
        let dir = std::env::temp_dir().join(format!(
            "tinyasr-prune-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let now = SystemTime::now();
        let eight_days_ago = now - Duration::from_secs(8 * 24 * 60 * 60);
        let six_days_ago = now - Duration::from_secs(6 * 24 * 60 * 60);

        let write_with_mtime = |name: &str, mtime: SystemTime| {
            let path = dir.join(name);
            let file = File::create(&path).unwrap();
            file.set_modified(mtime).unwrap();
            path
        };

        // 1. Устаревшая завершённая запись (8 дней): вся группа должна удалиться.
        let old_wav = write_with_mtime("dictation-100-1-000000.wav", eight_days_ago);
        let old_txt = write_with_mtime("dictation-100-1-000000.txt", eight_days_ago);
        let old_partial = write_with_mtime("dictation-100-1-000000.partial.txt", eight_days_ago);
        let old_status = write_with_mtime("dictation-100-1-000000.status.txt", eight_days_ago);

        // 2. Устаревшая запись без txt (8 дней): тоже удаляется.
        let old_orphan = write_with_mtime("dictation-101-1-000001.wav", eight_days_ago);

        // 3. Группа со старым WAV, но свежим txt (6 дней): сохраняется целиком.
        let mixed_wav = write_with_mtime("dictation-102-1-000002.wav", eight_days_ago);
        let mixed_txt = write_with_mtime("dictation-102-1-000002.txt", six_days_ago);

        // 4. Активная исключённая запись, даже если старая: сохраняется.
        let excluded = write_with_mtime("dictation-103-1-000003.wav", eight_days_ago);

        // 5. Пользовательский файл не от Диктора: никогда не удаляется.
        let custom = write_with_mtime("personal-note.wav", eight_days_ago);

        let removed = prune_expired_in(
            &dir,
            now,
            RECORDING_RETENTION,
            Some("dictation-103-1-000003"),
        )
        .unwrap();

        assert_eq!(removed, 5);
        assert!(!old_wav.exists());
        assert!(!old_txt.exists());
        assert!(!old_partial.exists());
        assert!(!old_status.exists());
        assert!(!old_orphan.exists());
        assert!(mixed_wav.exists());
        assert!(mixed_txt.exists());
        assert!(excluded.exists());
        assert!(custom.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
