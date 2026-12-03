# Диктор

Офлайн-диктовка и распознавание аудиофайлов для Windows 10/11 x64. Рабочий файл — [dictor.exe](dist/dictor.exe).

Откройте «Распознать аудио…» в настройках или «Распознать аудиофайл…» в трее. Перетащите один файл в окно либо нажмите «Выбрать файл…». Результат можно скопировать или сохранить как TXT. Поддерживаются MP3, Opus, M4A (AAC-LC и ALAC), WAV, FLAC, AAC, Ogg Vorbis, AIFF, CAF и совместимые аудиодорожки MP4, WebM и MKV. Форматы AMR, WMA и фирменные форматы диктофонов в этой версии отсутствуют.

Для диктовки и импорта доступны «Авто (RU + EN)», «Русский (RU)» и «English (EN)». Сочетание для диктовки по умолчанию — Ctrl + Win.

## Локальная сборка

В репозитории есть исходники tinyasr и сжатые веса моделей. Для сборки нужны Rust MSVC и Visual Studio Build Tools с Windows SDK. При наличии кэша Cargo команды работают без сети.

    cargo check --all-targets --locked --offline
    cargo clippy --all-targets --locked --offline -- -D warnings
    cargo test --release --locked --offline
    cargo build --release --locked --offline

Результат сборки — target/release/dictor.exe. Настройки, история и записи сохраняются в совместимой папке %APPDATA%\TinyASR Desktop. WAV сохраняется во время диктовки, TXT — после распознавания. Для импорта приложение открывает исходник только на чтение и сохраняет текст по нажатию «Сохранить TXT…».

[Импорт аудио](specs/dictor-next.md) · [Требования к диктовке](specs/001-tinyasr-desktop/spec.md) · [Защита длинных записей](specs/002-resilience-and-weak-cpu/spec.md)
