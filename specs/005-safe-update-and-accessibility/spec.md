# Bug & Hardening Specification: Безопасное обновление Dictor.app, стабильная подпись и устранение петли Accessibility

**Feature Branch**: `005-safe-update-and-accessibility`
**Created**: 2026-12-05
**Status**: Approved — Implementing
**Input**: Расследование сбоя `2026-12-05 20:26–20:31` (`ResetCounter`) и скриншота `20:36` (повторный запрос уже выданного разрешения Accessibility и двойной запрос / петля).

## Root Cause Summary

1. **Подмена `.app` под работающим `CGEventTap` (`20:26:27` → `20:28:14`–`20:31:17`):**
   `scripts/build-macos-app.sh --install` удалял и заменял `/Applications/Dictor.app`, не останавливая запущенный `dictor[65578]`, у которого был активен синхронный глобальный `CGEventTap`. При попытке автовставки `tccd` обнаружил новый `CDHash` в `/Applications/Dictor.app`, отозвал `PostEvent`/`ListenEvent` (`Sender is prohibited from synthesizing events`), а `macos_tap` 4 раза в секунду опрашивал `AXIsProcessTrusted()` и принудительно перевключал tap на `TapDisabledByUserInput`, что в паре с `universalAccessAuthWarn` и фокусом `WindowServer` привело к зависанию ввода и принудительной перезагрузке.
2. **Потеря Accessibility после пересборки и двойной запрос в UI (`20:35:43`):**
   - `ad-hoc` подпись (`--sign -`) меняла `CDHash` при каждой сборке (`c3bf2d076c33...` → `7d948980806e...`), из-за чего старый тумблер в «Универсальном доступе» переставал работать для нового бинарника (`Failed to match existing code requirement`).
   - `onAxPermission` вызывал одновременно `prompt_accessibility_permission()` (`AXIsProcessTrustedWithOptions` с `Prompt=true`) и `open_accessibility_settings()`, а `AXIsProcessTrusted()` вызывался подряд 3 раза при старте и затем регулярно из двух мест.
   - `prompt_accessibility_permission()` создавал `CFDictionary::new` с нулевыми коллбэками (`std::ptr::null()`).

## Clarifications (Решения пользователя)

- **Q1 (Подпись кода):** Настроить локальный самоподписанный сертификат подписи `"Dictor Local Signing"` в Keychain (с fallback на `--sign -` в скрипте, если у стороннего сборщика сертификата нет), чтобы при будущих пересборках `Designated Requirement` не менялся и права Accessibility не слетали.
- **Q2 (Остановка и обновление):** Скрипт `--install` обязан сначала корректно остановить работающий `Dictor` до замены `/Applications/Dictor.app`, затем безопасно обновить бандл и перезапустить уже исправленную версию.

## Requirements

- **FR-001**: В `src/hotkey/macos_tap.rs` кэшировать доверие Accessibility в едином `AX_TRUSTED: AtomicBool`; при старте выполнять ровно 1 проверку в `MacosEventTap::install`, а внутри активного `CFRunLoop` не вызывать `AXIsProcessTrusted()` на каждом тике.
- **FR-002**: В `cg_event_tap_callback` использовать `try_lock()` вместо блокирующего `.lock()`, НЕ перевключать tap при `TapDisabledByUserInput` (сбрасывать цикл `CFRunLoop` для перепроверки доверия и безопасной выгрузки порта), ограничить число подряд идущих перевключений при `TapDisabledByTimeout`, и вызывать `CFMachPort::invalidate` с предварительным сбросом `ACTIVE_TAP_PORT`.
- **FR-003**: В `src/ui/macos/settings.rs` и `src/app/coordinator.rs` убрать двойной вызов `prompt_accessibility_permission()` + `open_accessibility_settings()`: кнопка «Настроить доступ…» открывает только «Системные настройки → Универсальный доступ» (с debounce от двойного клика), `sync_ax_status` читает `is_trusted_cached()`, а `windowDidBecomeKey:` однократно обновляет доверие при возврате в окно Настроек. Исправить `CFDictionary::from_slices` или удалить небезопасный конструктор `CFDictionary::new(..., null, null)`.
- **FR-004**: `scripts/build-macos-app.sh` должен поддерживать подпись стабильным сертификатом (`CODESIGN_IDENTITY` или автопоиск `"Dictor Local Signing"` с fallback на `--sign -`), перед `--install` мягко останавливать запущенный `/Applications/Dictor.app` с ожиданием выхода (и отменять установку, если процесс не остановился), и выполнять замену через staging-каталог.
- **FR-005**: Сохранить 100% работоспособность и компиляцию Windows (`cargo check --target x86_64-pc-windows-msvc`), все юнит- и интеграционные тесты (`tests/asr_smoke.rs`).
