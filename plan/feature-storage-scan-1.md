---
goal: 'Срез Storage Scan миграции SystemDeck на Tauri 2 + Rust: лёгкое complete-событие, Rust-ядро storage, команды storage_scan_* и smoke (spec #106, тикеты #107–#108)'
version: 1.0
date_created: 2026-12-18
last_updated: 2026-12-18
owner: systemdeck-agent
status: 'Completed'
tags: [feature, migration, architecture, tauri, rust, storage]
---

# Introduction

![Status: Completed](https://img.shields.io/badge/status-Completed-green)

Реализация четвёртого (Storage Scan) вертикального среза миграции SystemDeck с Electron на Tauri 2 + Rust в рамках карты #72 и плана `plan/process-tauri-migration-slices-1.md` (фаза 4). Спецификация — issue #106, тикеты — #107 (лёгкое `complete`-событие Scan и адаптация `useStorageScan`) и #108 (Rust-ядро `storage` и команды `storage_scan_start`/`storage_scan_get`/`storage_scan_cancel`). Один PR закрывает #106, #107, #108. Electron-слой заморожен и остаётся запускаемым; Renderer-компоненты и их тесты на моках `window.api` не меняются.

## 1. Requirements & Constraints

- **REQ-001**: Shared: `ScanProgressEvent` в ветке `complete` допускает отсутствие `ScanResult` (Tauri шлёт только `volumeId`/статус, legacy Electron может передавать `result`); остальные типы Storage не меняются; `SHARED_CONTRACT_VERSION` синхронно повышается `sd-026` → `sd-027` в Shared, Rust `ping` и smoke-пробе.
- **REQ-002**: Renderer: `useStorageScan` при лёгком `complete` без `result` читает результат через `window.api.storage.getScanResult(volumeId)`; успех с данными → `complete`, `null` или ошибка → `failed` с сообщением; при наличии `result` использует его сразу; сохраняются защита от `disposed`/гонок, поведение `startScan`/`cancelScan` и существующие тесты хука; добавляются тесты лёгкого `complete`, `null`, ошибки, гонок, отмены.
- **REQ-003**: Rust-ядро `storage` без зависимости от крейта `tauri`: `ScanFs`-trait, `std::fs`, последовательный DFS с проверками отмены в точках TS (каталог, запись/чанк, подкаталог), reparse point по сырому `FILE_ATTRIBUTE_REPARSE_POINT` — лист (не файл, не каталог, не обходится), имена каталогов через `CompareStringOrdinal`, `children` по `sizeBytes` по убыванию (стабильно), top-100 `BinaryHeap<Reverse<_>>` с tie-break по порядку обнаружения, категории файлов по статической таблице, `inaccessible`-узлы, пропуск ошибок чтения/стата, `isFixedVolumeId`.
- **REQ-004**: `ScanManager` в `storage` (чистая логика): один активный скан (`SCAN_ALREADY_ACTIVE`), отмена без активного (`SCAN_NOT_ACTIVE`), `CancellationToken` активного скана, throttle прогресса 100 мс по инъектированным часам, кэш результата на сессию по тому, терминальное событие отправляется всегда (`complete` лёгкое, `cancelled`, `failed`), сбой отправки running-события не роняет скан, отмена возвращает `Ok`, ошибка скана приходит и в `failed`-событии, и в ответе.
- **REQ-005**: Тонкие async-команды Tauri `storage_scan_start`/`storage_scan_get`/`storage_scan_cancel` в `ipc/`: `ScanManager` в `Arc<tokio::sync::Mutex<...>>` с короткими критическими секциями, `spawn_blocking` для обхода, валидация `volumeId` (`VALIDATION_FAILED`), `IpcResult` через существующую обёртку (rate-limit 20/с, `with_safe_handler`), push через `emit_to("main", "systemdeck:push:storage:scan:progress", ...)`.
- **REQ-006**: Ошибки и логи: наружу только безопасный `IpcError` без `stack`, полный текст `io::Error` пишется только в Rust Application Log с Log Redaction; PowerShell/Node/`walkdir`/`rayon`/`trash` не используются.
- **REQ-007**: Smoke расширяется проверкой формы `storage_scan_get` для валидного фиксированного тома (`null` или `ScanResult`), негативной валидацией некорректного `volumeId` (`VALIDATION_FAILED`) и `storage_scan_cancel` без активного скана (`SCAN_NOT_ACTIVE`); полный скан тома в smoke не запускается (таймаут 60 с).
- **REQ-008**: Гейты не ослабляются: `npm run check` (включая `check:rust`: fmt/clippy/test `--locked`, `check:boundaries`, `check:file-size`) и `npm run smoke` зелёные; Renderer-компоненты и их тесты, а также Electron не меняются (меняются только `useStorageScan` и его тесты); ручной чек-лист Windows «Electron ↔ Tauri» заполняется человеком в PR до приёмки среза.
- **SEC-001**: Privileged API только в Main (Rust-ядро) и `src-tauri/src/ipc/`; `@tauri-apps/*` только в Application API Adapter; capabilities и CSP не ослабляются; Log Redaction не обходится; `volumeId` валидируется в Rust.
- **CON-001**: Один крейт `src-tauri`, `edition = "2024"`, rustfmt `max_width = 100`, clippy `-D warnings`, inline `#[cfg(test)]`; чистая логика `storage` не импортирует `tauri` (только `ipc/`).
- **CON-002**: Разрешённые ADR 0019 отклонения (лёгкое `complete`, ordinal-сравнение, любой reparse point — лист, детерминированный tie-break) отражены в ADR 0019 и этом плане/PR; Electron остаётся референсом паритета до cutover.
- **GUD-001**: Правки слоёв — по ADR 0020/0021, одна ответственность на файл, без barrel-реэкспортов и дублей; `/dup-scan` держать зелёным для активных слоёв.
- **PAT-001**: Формат плана и структура среза соответствуют `plan/feature-processes-1.md`; коммиты на русском `type: кратко`, PR с первой строкой `Closes #106` и строкой `Skills: ...`.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Лёгкое `complete`-событие Scan в Shared и адаптация `useStorageScan` (#107)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | Completed | Date       |
| -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-001 | В `src/shared/ipc/contracts.ts` сделать `result` опциональным в ветке `complete` `ScanProgressEvent`; поднять `SHARED_CONTRACT_VERSION` до `sd-027` в `src/shared/api.ts`, `src-tauri/src/ipc/ping.rs` (и его тестах) и `src-tauri/src/ipc/smoke.rs` (проверка версии в шаблоне пробы); обновить `useStorageScan`: при `complete` без `result` запрашивать `getScanResult(volumeId)` с защитой от `disposed`/гонок, успех → `complete`, `null`/ошибка → `failed`, при `result` — использовать сразу; добавить тесты лёгкого `complete`, `null`, ошибки, гонок и отмены. | [x]       | 2026-12-18 |

### Implementation Phase 2

- GOAL-002: Rust-ядро `storage` и команды Storage Scan (#108)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          | Completed | Date       |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-002 | Добавить модуль `src-tauri/src/storage/`: `file_types.rs` (enum `FileTypeCategory` со строками контракта, `FILE_TYPE_CATEGORIES`, таблица расширений и `classify_file_type_category` с `trim`/последней точкой/ASCII-lowercase), `scan.rs` (serde-зеркала `LargestFileEntry`/`FileTypeTotal`/`DirectoryNode`/`ScanResult`/`ScanProgress`, `ScanFs` trait, `SystemScanFs` на `std::fs` с `DirEntry::metadata`/`MetadataExt::file_attributes`, `is_fixed_volume_id`/`volume_root_path`, `scan_tree` и `run_scan` с инъекцией `ScanClock`, DFS-агрегация, reparse point — лист, `CompareStringOrdinal`, стабильная сортировка `children`, top-100 `BinaryHeap<Reverse<_>>` с tie-break, `inaccessible`-узлы, прогресс, `ScanError`), `manager.rs` (`ScanManager`, `ScanTask`, `ScanEventSink`, `ScanProgressEvent` serde, `CancellationToken`, throttle 100 мс, кэш по тому, `SCAN_ALREADY_ACTIVE`/`SCAN_NOT_ACTIVE`, всегда терминальное событие, логирование ошибок). | [x]       | 2026-12-18 |
| TASK-003 | Добавить `src-tauri/src/ipc/storage_scan.rs`: `StorageRuntime` с `Arc<tokio::sync::Mutex<ScanManager>>` и Tauri-приёмником событий `emit_to("main", ...)`, тонкие async-команды `storage_scan_start`/`storage_scan_get`/`storage_scan_cancel` через существующую IPC-обёртку (валидация `volumeId`, `SCAN_*`, `IpcResult`, rate-limit), `spawn_blocking` для `ScanTask::run` с обработкой `JoinError`; зарегистрировать команды и состояние в `ipc/mod.rs`, `ipc/state.rs`/`lib.rs`; serde-тесты зеркал всех контрактов среза, включая лёгкий `complete`; добавить зависимости `windows` (`Win32_Globalization`), `tokio` (`sync`), `tokio-util` (`sync`), `thiserror`, dev `tempfile` и обновить `Cargo.lock`.                                                                                                                                                                                                                                                      | [x]       | 2026-12-18 |

### Implementation Phase 3

- GOAL-003: Smoke, проверки и ручной чек-лист среза (#106, #107, #108)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | Completed | Date       |
| -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-004 | Расширить `ipc/smoke_probe.js.inc` и `scripts/smoke-tauri.mjs` проверками формы `storage_scan_get` (валидный фиксированный том → `{ ok: true, data: null }` или `ScanResult`), негативной валидации некорректного `volumeId` (`VALIDATION_FAILED` без `stack`) и `storage_scan_cancel` без активного скана (`SCAN_NOT_ACTIVE`); обновить Rust-тест шаблона пробы; выполнить `npm run check` и `npm run smoke`; заполнить в PR ручной чек-лист Windows «Electron ↔ Tauri» (скан, прогресс, отмена, кэш после перемонтирования, treemap/largest files/type totals, reparse points как листья, недоступные каталоги, сверка с Electron, отсутствие PowerShell-процессов, работа без прав администратора, оба приложения запускаются). | [x]       | 2026-12-18 |
| TASK-005 | Устранить дубли inline-тестов `storage`/`ipc::storage_scan`, найденные локальным `jscpd` (хелперы событий, метаданных записей, `FileTypeTotal`, имён детей, проверки `HandlerError`), без изменения production-логики.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | [x]       | 2026-12-18 |

## 3. Alternatives

- **ALT-001**: Возвращать `ScanResult` в терминальном событии `complete` — отклонено ADR 0019: сериализация десятков мегабайт дерева в Tauri-событии создаёт риск блокировки/пиков памяти; `storage_scan_get` уже есть в протоколе.
- **ALT-002**: Параллельный обход (`rayon`/`jwalk`) или `walkdir` — отклонено ADR 0019: недетерминированный порядок и сложность агрегации/отмены; текущий TS последовательный, паритет не требует параллелизма.
- **ALT-003**: `FileType::is_symlink()` как политика reparse points — отклонено ADR 0019: пропускает cloud placeholders/WOF и расходится с паритетом; используется сырой `FILE_ATTRIBUTE_REPARSE_POINT`.
- **ALT-004**: Держать блокировку `ScanManager` на время `spawn_blocking` — отклонено ADR 0019: отмена и повторный start должны получать короткие критические секции, иначе блокируется Tokio-поток и протокол.
- **ALT-005**: Переписывать Renderer-компоненты и их тесты под новый протокол — отклонено спекой #106: меняется только хук `useStorageScan` и Shared-тип события, моки `window.api` и Electron не трогаются.

## 4. Dependencies

- **DEP-001**: `plan/process-tauri-migration-slices-1.md` (фаза 4, TASK-009/010, REQ-005/008/010), ADR 0013, 0019, 0020, 0021.
- **DEP-002**: Инфраструктура Tauri-среза: `AppState`, IPC-обёртка (`ipc/wrapper.rs`, `ipc/request.rs`, `ipc/result.rs`), Application Log (`util/logger.rs`), `scripts/smoke-tauri.mjs`, `ipc/smoke.rs`.
- **DEP-003**: Крейты `windows` 0.62 (`Win32_Globalization` для `CompareStringOrdinal`, существующий `Win32_Storage_FileSystem`), `tokio` (`sync`), `tokio-util` (`sync`), `thiserror`, dev `tempfile`; одна версия `windows` в `Cargo.lock`.

## 5. Files

- **FILE-001**: `src/shared/ipc/contracts.ts`, `src/shared/api.ts` — опциональный `result` в `complete` и `SHARED_CONTRACT_VERSION = 'sd-027'`.
- **FILE-002**: `src/renderer/src/useStorageScan.ts`, `src/renderer/src/useStorageScan.test.ts` — лёгкое `complete`-событие и тесты.
- **FILE-003**: `src-tauri/src/storage/mod.rs`, `storage/file_types.rs`, `storage/scan.rs`, `storage/manager.rs` — чистое Rust-ядро `storage`.
- **FILE-004**: `src-tauri/src/ipc/storage_scan.rs`, `ipc/mod.rs`, `ipc/state.rs` (при необходимости), `ipc/ping.rs`, `lib.rs` — команды, состояние, регистрация, версия контракта.
- **FILE-005**: `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` — зависимости среза.
- **FILE-006**: `src-tauri/src/ipc/smoke.rs`, `src-tauri/src/ipc/smoke_probe.js.inc`, `scripts/smoke-tauri.mjs` — smoke-проверки Storage Scan.
- **FILE-007**: `docs/adr/0019-storage-cleaner-rust.md` (при необходимости уточнения отклонений), `plan/feature-storage-scan-1.md` — фиксация плана и отклонений.

## 6. Testing

- **TEST-001**: Rust inline `#[cfg(test)]`: `storage` с fake-fs и `tempfile` — DFS-агрегация и размеры, недоступные каталоги, reparse point — лист, ordinal-порядок имён, сортировка детей по размеру, top-100 и tie-break, категории и расширения, отмена в контрольных точках, прогресс, `isFixedVolumeId`/корень тома; `ScanManager` с fake-fs/fake-часами/приёмником — один активный скан, `SCAN_ALREADY_ACTIVE`, `SCAN_NOT_ACTIVE`, кэш по тому, throttle 100 мс, всегда терминальное событие, сбой отправки running не роняет скан, `cancelled`/`failed`; тесты валидации команд и serde-зеркала `ScanResult`/`DirectoryNode`/`LargestFileEntry`/`FileTypeTotal`/`FileTypeCategory`/`ScanProgressEvent` (включая лёгкий `complete` без `result`) и форм `IpcResult`/`SCAN_*`.
- **TEST-002**: Renderer/Shared: существующие тесты компонентов и хука остаются зелёными; добавлены тесты `useStorageScan` для лёгкого `complete` (успех, `null`, ошибка, disposed/гонка, отмена).
- **TEST-003**: `npm run check` — lint, format:check, check:boundaries, check:file-size, typecheck, Vitest, `check:rust` (fmt, clippy `-D warnings`, cargo test `--locked`).
- **TEST-004**: `npm run smoke` — реальный Tauri happy path с проверкой формы `storage_scan_get`, негативных `VALIDATION_FAILED`/`SCAN_NOT_ACTIVE`, JSON-результат, таймаут 60 с.
- **TEST-005**: Ручной чек-лист Windows «Electron ↔ Tauri» по Storage заполняется человеком в PR до приёмки среза (REQ-008).

## 7. Risks & Assumptions

- **RISK-001**: Расхождение `DirEntry::metadata()`/атрибутов на реальной Windows (cloud placeholders, junctions, длинные пути, недоступные каталоги) может отличаться от Node-обхода; митигация — политика «любой reparse point — лист», fake-fs и `tempfile` тесты, ручной чек-лист Windows.
- **RISK-002**: Устаревший результат `getScanResult` может прийти после нового события скана или размонтирования; митигация — токен запроса в `useStorageScan` и защита `disposed`/гонок тестами.
- **RISK-003**: Сбой отправки push-события или `spawn_blocking` (паника/отмена) может оставить активный скан или не отправить терминальное событие; митигация — всегда отправлять терминальное событие и очищать активный скан в `finish_scan`, покрыть тестами.
- **RISK-004**: Ручной чек-лист требует участия человека и может задержать приёмку; митигация — подготовить чек-лист в PR заранее и не считать срез принятым без него.
- **ASSUMPTION-001**: Текущее поведение Electron на `main` — эталон паритета, кроме отклонений ADR 0019 (лёгкое `complete`, ordinal-сравнение, любой reparse point — лист, tie-break top-100).
- **ASSUMPTION-002**: Renderer-компоненты и Application API Adapter уже маршрутизируют `storage_scan_*` и `onScanProgress`; их изменения не требуются, кроме `useStorageScan`.

## 8. Related Specifications / Further Reading

- Issue #106 «Реализовать срез Storage Scan SystemDeck на Tauri + Rust», тикеты #107, #108.
- `plan/process-tauri-migration-slices-1.md` — план вертикальных срезов (TASK-009/010, REQ-005/008/010).
- `docs/adr/0013-storage-scan-protocol.md`, `docs/adr/0019-storage-cleaner-rust.md`, `docs/adr/0020-tauri-rust-layers-boundaries.md`, `docs/adr/0021-ipc-contract-rust-shared.md`.
