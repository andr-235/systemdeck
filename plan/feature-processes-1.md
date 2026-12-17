---
goal: 'Срез Processes миграции SystemDeck на Tauri 2 + Rust: ProcessSnapshot с исправлением CPU% (#71) и команда process_terminate (spec #101, тикеты #102–#103)'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'In progress'
tags: [feature, migration, architecture, tauri, rust, processes, bug]
---

# Introduction

![Status: In progress](https://img.shields.io/badge/status-In%20progress-yellow)

Реализация третьего (Processes) вертикального среза миграции SystemDeck с Electron на Tauri 2 + Rust в рамках карты #72 и плана `plan/process-tauri-migration-slices-1.md` (фаза 3). Спецификация — issue #101, тикеты — #102 (ProcessSnapshot в Rust-ядре с исправлением нормализации CPU% #71) и #103 (команда `process_terminate` в Rust-ядре). Один PR закрывает #101, #102, #103 и #71. Electron-слой заморожен и остаётся запускаемым; Renderer, Application API Adapter и тесты на моках `window.api` не меняются.

## 1. Requirements & Constraints

- **REQ-001**: ProcessSnapshot: WMI `Win32_Process` на выделенном блокирующем `std::thread`-воркере, такт 5 с без наложения, push `systemdeck:push:process:snapshot` через `emit_to("main", ...)`; все поля `ProcessEntry` с паритетными фолбэками (name → `unknown`, отсутствующие числа → 0/`null`, пустые строки → `null`, CIM-дата → epoch-ms, `protected` по списку имён), сортировка `cpuPercent` desc (`null` в конце), затем `pid` asc.
- **REQ-002**: Исправление #71: `cpuPercent` — доля общей вычислительной мощности 0–100%: `100 × Δ(UserModeTime + KernelModeTime) / (elapsedMs × 10_000 × logicalCores)`, округление до 0.1; `logicalCores` берётся из ОС и инъектируется в чистую логику (тесты 1/4/8/16); System Idle Process (PID 0) исключён из снимка; без обрезки в Renderer.
- **REQ-003**: Unavailable-семантика: первый сэмпл, процесс без предыдущего сэмпла, регресс/отрицательная дельта, недоступные/некорректные счётчики, `elapsedMs <= 0`, несовпадение или недоступность `CreationDate` при том же PID → `cpuPercent: null` без выдуманных значений и без деления на ноль.
- **REQ-004**: Ошибка или таймаут WMI (5 с) → `{ timestamp, processes: [] }` и запись в Application Log; такт не падает; PowerShell не порождается; потерянный такт не сбрасывает предыдущий сэмпл (ADR 0012).
- **REQ-005**: `process_terminate`: `pid` — целое положительное число (иначе `VALIDATION_FAILED`); имя резолвится через WMI (`PID` не найден → `PROCESS_NOT_FOUND`); защищённое имя → `PROCESS_PROTECTED`; завершение нативно Win32 (`OpenProcess` + `TerminateProcess`) без PowerShell; успех логируется `info`, отказ/ошибка — `warn`/`error` с полным текстом только в Application Log, наружу — безопасный `IpcError` без `stack`.
- **REQ-006**: `process_terminate` проходит существующую IPC-обёртку (`IpcResult`, валидация, rate-limit 20/с, `with_safe_handler`); чистая логика вне крейта `tauri` с trait-границей Win32/WMI и inline-тестами.
- **REQ-007**: Форма Shared-контракта и `SHARED_CONTRACT_VERSION = 'sd-026'` не меняются; Application API Adapter, Renderer-компоненты/хуки и их тесты на моках `window.api` не меняются; Electron не меняется.
- **REQ-008**: Smoke расширяется проверкой формы ProcessSnapshot и безопасной негативной проверкой `process_terminate` (некорректный PID → `VALIDATION_FAILED`) без завершения реальных процессов; ручной чек-лист Windows «Electron ↔ Tauri» и критерии #71 заполняются человеком в PR.
- **SEC-001**: Privileged API только в Main (Rust-ядро); `@tauri-apps/*` только в Application API Adapter; capabilities и CSP не ослабляются; секреты не попадают в Application Log, Log Redaction не обходится.
- **CON-001**: Один крейт `src-tauri`, `edition = "2024"`, rustfmt `max_width = 100`, clippy `-D warnings`, inline-тесты; `ipc/` — единственное место `#[tauri::command]` и зависимости от `tauri`.
- **CON-002**: Отклонение от паритета Electron по формуле CPU% и исключению PID 0 зафиксировано в ADR 0012/0018 до кодирования; Electron остаётся замороженным.
- **GUD-001**: Правки слоёв — по ADR 0020/0021; `/dup-scan` держать зелёным для активных слоёв.
- **PAT-001**: Формат плана, коммиты на русском `type: кратко`, PR с первой строкой `Closes #101` и строкой `Skills: ...`.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: ProcessSnapshot в Rust-ядре и исправление нормализации CPU% (#102, #71)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Completed | Date |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------- | ---- |
| TASK-001 | Реализовать чистую логику `monitoring/process.rs` и `system/process_protection.rs`: зеркальные serde-структуры `ProcessEntry`/`ProcessSnapshot`, маппинг `ProcessRow` с паритетными фолбэками, парсинг CIM-даты, список protected, формула `cpuPercent` с инъекцией `logicalCores` (1/4/8/16), Unavailable-правила (первый сэмпл, новый процесс, регресс, недоступные счётчики, `elapsedMs <= 0`, несовпадение/недоступность `CreationDate`), исключение PID 0, сортировка; inline-тесты и serde-зеркала.                                                                                                                                                                                                                             | [ ]       |      |
| TASK-002 | Реализовать `monitoring/process_monitor.rs`: `ProcessSource`/`ProcessMonitor` с кэшированным сэмплом (ADR 0012), WMI-источник `Win32_Process` через `WmiWorker`, ошибка/таймаут 5 с → пустой снимок и запись в Application Log без сброса предыдущего сэмпла; push-цикл `ipc/process_snapshot.rs` раз в 5 с без наложения тактов через `emit_to("main", ...)`, запуск/останов по `live_subscribe`/`live_unsubscribe`; интеграция в `AppState`/`lib.rs`.                                                                                                                                                                                                                                                 | [ ]       |      |
| TASK-003 | Реализовать `system/process_termination.rs` (trait-граница WMI-резолва имени и Win32-терминации, валидация PID, protected, not found, успех/ошибка Win32, логирование `info`/`warn`/`error` с полным текстом только в лог) и команду `ipc/process_terminate.rs` через `IpcResult`/`with_safe_handler`/rate-limit; зарегистрировать команду в `lib.rs` (debug и release); inline-тесты и serde-зеркало `IpcResult`.                                                                                                                                                                                                                                                                                                       | [ ]       |      |

### Implementation Phase 2

- GOAL-002: Smoke, документация и проверки среза

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | Completed | Date |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---- |
| TASK-004 | Расширить `ipc/smoke_probe.js.inc` проверкой формы ProcessSnapshot и безопасной негативной проверкой `process_terminate` (некорректный PID → `VALIDATION_FAILED`), обновить `scripts/smoke-tauri.mjs` и Rust-тест шаблона; выполнить `npm run check` и `npm run smoke`; подготовить PR с `Closes #101`, `Closes #102`, `Closes #103`, `Closes #71`, строкой `Skills:` и ручным чек-листом Windows «Electron ↔ Tauri» (включая критерии #71). | [ ]       |      |

## 3. Alternatives

- **ALT-001**: Обрезать CPU% до 100 в Renderer — отклонено спекой #101 и #71: маскирует первопричину и нарушает границу «системная логика в Main».
- **ALT-002**: Отдельный канал подписки на ProcessSnapshot — отклонено: форма `AppAPI` и `IPC_PUSH_CHANNELS` стабильны, достаточно существующего `live_subscribe`/`live_unsubscribe`, как в Electron.
- **ALT-003**: PowerShell для сбора процессов или завершения — отклонено ADR 0018 и спекой: порождает лишние процессы, зависимость от локализации и таймаутов.
- **ALT-004**: Исправлять #71 в legacy Electron-слое — отклонено: Electron заморожен до cutover, исправление первопричины выполняется в Rust-ядре.

## 4. Dependencies

- **DEP-001**: `plan/process-tauri-migration-slices-1.md` (фаза 3), ADR 0011, 0012, 0018, 0020, 0021.
- **DEP-002**: Крейты `windows` 0.62 (фича `Win32_System_Threading` для `OpenProcess`/`TerminateProcess`) и `wmi` 0.18.
- **DEP-003**: Инфраструктура среза Monitoring (`WmiWorker`, `Worker`, `AppState`, smoke-проба).

## 5. Files

- **FILE-001**: `src-tauri/src/system/process_protection.rs`, `system/process_termination.rs`, `system/mod.rs` — protected-список и чистая логика терминации.
- **FILE-002**: `src-tauri/src/monitoring/process.rs`, `monitoring/process_monitor.rs`, `monitoring/mod.rs` — зеркала контракта, CPU%-логика, WMI-источник и монитор.
- **FILE-003**: `src-tauri/src/ipc/process_snapshot.rs`, `ipc/process_terminate.rs`, `ipc/live.rs`, `ipc/state.rs`, `ipc/mod.rs`, `lib.rs` — push-цикл, команда, интеграция состояния.
- **FILE-004**: `src-tauri/src/ipc/smoke_probe.js.inc`, `ipc/smoke.rs`, `scripts/smoke-tauri.mjs` — smoke-проверки среза.
- **FILE-005**: `docs/adr/0012-process-cached-sampling.md`, `docs/adr/0018-windows-metrics-sources-rust.md`, `plan/feature-processes-1.md` — фиксация отклонения #71 и план.

## 6. Testing

- **TEST-001**: Rust inline `#[cfg(test)]`: нормализация CPU% для 1/4/8/16 CPU, первый сэмпл, новый процесс, регресс/недоступные счётчики, нулевой/отрицательный интервал, повторное использование PID (другой/недоступный `CreationDate`), исключение PID 0, маппинг всех полей и фолбэков, парсинг CIM-даты, protected-список, сортировка (`null` в конце, tie-break PID), кэшированное сэмплирование с fake clock/source, таймаут/ошибка WMI → пустой снимок и лог; терминация (валидация, not found, protected, успех, ошибка Win32, лог, отсутствие stack), serde-зеркала `ProcessSnapshot`/`ProcessEntry`/`IpcResult`.
- **TEST-002**: `npm run check` — lint, format:check, check:boundaries, check:file-size, typecheck, Vitest (Renderer/Shared/Electron без изменений), `check:rust` (fmt, clippy `-D warnings`, cargo test `--locked`).
- **TEST-003**: `npm run smoke` — реальный Tauri happy path с проверкой формы ProcessSnapshot и негативной проверки `process_terminate`, JSON-результат, таймаут 60 с.
- **TEST-004**: Ручной чек-лист Windows «Electron ↔ Tauri» по Processes и #71 заполняется человеком в PR до приёмки среза.

## 7. Risks & Assumptions

- **RISK-001**: WMI `Win32_Process` может вернуть `null`/недоступные поля без прав администратора — обрабатывается паритетными фолбэками и `null` для CPU%, покрыто тестами и ручным чек-листом.
- **RISK-002**: Зависший COM-вызов блокирует WMI-воркер до таймаута 5 с — такт возвращает пустой снимок и пишет в лог, не блокируя приложение.
- **RISK-003**: Ручной чек-лист требует участия человека и может задержать приёмку; чек-лист готовится в PR заранее.
- **ASSUMPTION-001**: Текущее поведение Electron на `main` — эталон паритета, кроме осознанного отклонения #71 (формула CPU% и исключение PID 0 только в Rust-ядре).
- **ASSUMPTION-002**: Renderer и Application API Adapter уже маршрутизируют `terminateProcess` и `onProcessSnapshot`, их изменения не требуются.

## 8. Related Specifications / Further Reading

- Issue #101 «Реализовать срез Processes SystemDeck на Tauri + Rust», тикеты #102, #103, баг #71.
- `plan/process-tauri-migration-slices-1.md` — план вертикальных срезов (TASK-007/008, REQ-004/008/010).
- `docs/adr/0011-process-termination-standard-invoke.md`, `docs/adr/0012-process-cached-sampling.md`, `docs/adr/0018-windows-metrics-sources-rust.md`, `docs/adr/0020-tauri-rust-layers-boundaries.md`, `docs/adr/0021-ipc-contract-rust-shared.md`.
