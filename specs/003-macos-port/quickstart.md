# Quickstart & Verification Checklist (`003-macos-port`)

## Сборка и установка из исходников

```bash
# из корня репозитория
export PATH="$HOME/.cargo/bin:$PATH"
cargo clippy --no-deps --all-targets -- -D warnings
cargo test --locked
cargo test --release --locked
bash scripts/build-macos-app.sh --install
```

Ожидаемый результат скрипта `scripts/build-macos-app.sh`:
- `dist/Dictor.app` (со встроенной `Dictor.icns`, `Info.plist`, бинарником `target/release/dictor`)
- Копия установлена в `/Applications/Dictor.app`
- Проверка `codesign --verify --deep --strict /Applications/Dictor.app` -> PASS
- Проверка `otool -L /Applications/Dictor.app/Contents/MacOS/dictor` -> только `/System/Library/...` и `/usr/lib/...`

## Проверка приёмки (Acceptance Walkthrough)

1. **Запуск без прав Accessibility:** при первом старте без «Универсального доступа» приложение не падает, автоматически открывает окно «Настройки» (и появляется в Dock), показывает предупреждение и кнопку перехода в системные настройки.
2. **Гибридный Dock:** после закрытия Настроек («Скрыть в строку меню» или красная кнопка) значок в Dock исчезает, в верхней строке меню остаётся иконка Диктора. При открытии «Настроек» или «Распознать аудиофайл…» значок снова появляется в Dock и `Cmd+Tab`.
3. **Диктовка и автовставка (`⌥ + ⌘`):** в Заметках / Telegram / Safari зажать `⌥ + ⌘` — появляется плавающий полупрозрачный оверлей без потери фокуса, при удержании (>300 мс) и отпускании фраза вставляется на место курсора (при русской и английской раскладках), а прежнее содержимое буфера (текст или картинка) восстанавливается. Короткий тап `⌥ + ⌘` включает режим «Свободные руки», `Esc` отменяет диктовку.
4. **Импорт файла и восстановление:** через «Распознать аудиофайл…» перетащить `.wav`/`.m4a`/`.opus`, увидеть прогресс, скопировать и сохранить в новый `.txt`. Проверить `~/Library/Application Support/TinyASR Desktop/` (`config.json`, `history.json`, `Recordings/`, `app.log`).
5. **Single-instance & Autostart:** повторный запуск `/Applications/Dictor.app` активирует существующий экземпляр (открывает Настройки); тумблер автозапуска создаёт/удаляет `~/Library/LaunchAgents/com.tinyasr.dictor.plist`.
