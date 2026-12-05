# Quickstart & Verification Checklist (`004-concurrent-file-import`)

## Автоматическая проверка обеих платформ

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo check --target x86_64-pc-windows-msvc --all-targets --locked --offline
cargo clippy --no-deps --all-targets --locked --offline -- -D warnings
cargo test --locked
cargo test --release --locked
```

## Сборка и локальная установка обновлённого `Dictor.app`

```bash
bash scripts/build-macos-app.sh --install
codesign --verify --deep --strict /Applications/Dictor.app
otool -L /Applications/Dictor.app/Contents/MacOS/dictor
```

## Ручная проверка сценария одновременной работы

1. Открыть окно «Распознавание аудио» и перетащить длинный аудиофайл (от 1–2 минут).
2. Пока бежит прогресс распознавания файла, переключиться в заметки или текстовое поле и нажать `⌥ + ⌘`.
3. Надиктовать фразу и отпустить/завершить — убедиться, что фраза распозналась и вставилась без ожидания конца файла, а после завершения файла в окне импорта появился его полный текст.
4. Повторить в обратном порядке: запустить диктовку «свободные руки», перетащить файл в окно импорта и убедиться, что диктовка не прервалась.
