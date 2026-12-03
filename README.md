# TinyASR Desktop

Офлайн-диктовка для Windows 10/11 x64. Рабочий файл — [TinyASR.exe](dist/TinyASR.exe). Настройки позволяют выбрать «Авто (RU + EN)», «Русский (RU)» или «English (EN)». Сочетание по умолчанию — Ctrl + Win.

## Локальная сборка

В репозитории есть исходники модели и два сжатых файла весов. Для сборки нужны Rust MSVC и Visual Studio Build Tools с Windows SDK. При наличии кэша Cargo команды работают без сети.

    cargo check --all-targets --locked --offline
    cargo clippy --all-targets --locked --offline -- -D warnings
    cargo test --release --locked --offline
    cargo build --release --locked --offline

Результат сборки — target/release/tinyasr-desktop.exe. Настройки, история и записи хранятся в %APPDATA%\TinyASR Desktop. WAV сохраняется во время диктовки, TXT — после распознавания. Восстановление WAV и открытие папки доступны из трея. Старый черновик текста переносится в историю при запуске.

[Требования к диктовке](specs/001-tinyasr-desktop/spec.md) · [Защита длинных записей](specs/002-resilience-and-weak-cpu/spec.md) · [Приёмка объединённой версии](specs/002-resilience-and-weak-cpu/consolidated.md)
