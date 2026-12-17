---
goal: 'Срез Monitoring миграции SystemDeck на Tauri 2 + Rust: Disk Volume, Network Interface, GPU Adapter, GPU Utilization, Temperature (spec #96, тикеты #97–#99)'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'Completed'
tags: [feature, migration, architecture, tauri, rust, monitoring]
---

# Introduction

![Status: Completed](https://img.shields.io/badge/status-Completed-brightgreen)

Реализация второго (Monitoring) вертикального среза миграции SystemDeck с Electron на Tauri 2 + Rust в рамках карты #72 и плана `plan/process-tauri-migration-slices-1.md` (фаза 2). Спецификация — issue #96, тикеты — #97 (Disk Volume), #98 (GPU Adapter `gpu_info` и Temperature через WMI-воркер), #99 (Network Interface и GPU Utilization через live PDH-воркер). Один PR закрывает #96–#99; Electron-слой остаётся legacy и запускаемым, Renderer и его тесты не изменяются.

## 1. Requirements & Constraints

- **REQ-001**: Disk Volume: только фиксированные тома (`DRIVE_FIXED`), `id`/метка/ФС/`total`/`used`/`free`/`percent`; `free` — `lpTotalNumberOfFreeBytes`; пустая метка/ФС → `null`; нет размера → том пропускается; ошибка → `[]`; free недоступен → `used`/`percent` `null`; ошибка не роняет такт.
- **REQ-002**: Network Interface: постоянный PDH-query (`PdhAddEnglishCounterW`), `\Network Interface(*)\Bytes Received/sec` и `Bytes Sent/sec`, `InstanceName` в `id`/`name`, фильтр `rx <= 0 && tx <= 0`, прогрев двойным `PdhCollectQueryData` при создании, нет данных/счётчика → `[]`.
- **REQ-003**: GPU Utilization: PDH `\GPU Engine(*)\Utilization Percentage`, разбор LUID `luid_(0x…)_(0x…)_phys_0`, максимум по LUID, сортировка по LUID, округление до 0.1, первый тик warmup `null`, нет данных/ошибка → `[{ utilization: null }]`, ошибка не роняет такт.
- **REQ-004**: GPU Adapter (`gpu_info`): WMI `Win32_VideoController` (`Name`, `AdapterCompatibility`, `AdapterRAM`, `DriverVersion`), `sharedMemoryBytes: null`, кэш на сессию, `Unknown GPU` при пустом имени, пустые строки → `null`, `AdapterRAM` ~4 ГБ паритетно, ошибка логируется и даёт пустой список.
- **REQ-005**: Temperature: WMI `ROOT\WMI` `MSAcpi_ThermalZoneTemperature`, `round((tenthsKelvin − 2732) / 10)`, eager-probe один раз при старте с кэшем на сессию, ошибка/отказ доступа → `[]`, права администратора не запрашиваются, ленивый fallback в `getLive`.
- **REQ-006**: Два выделенных блокирующих `std::thread`-воркера: WMI (владеет `WMIConnection`/COM на своём потоке) и live PDH (владеет постоянными query сети и GPU); async/ожидающая сторона ждёт ответ с таймаутом 5 с; по таймауту — Unavailable-значение и запись в Application Log; ошибка источника не роняет такт и другие секции.
- **REQ-007**: `LiveCollector` заполняет `disks`, `network`, `gpu`, `temperatures` на каждом такте вместе с CPU/Memory и единым `timestamp`; форма контракта `LiveSnapshot` и `SHARED_CONTRACT_VERSION = 'sd-026'` не меняются; `gpu_info` реализуется через существующую IPC-обёртку (`IpcResult`, rate-limit 20/с, `with_safe_handler`, безопасные ошибки без stack).
- **REQ-008**: Чистая Rust-логика живёт вне крейта `tauri` (trait-границы) с inline `#[cfg(test)]` тестами: маппинг дисков, агрегация сети, LUID/агрегация/округление/warmup GPU, маппинг/кэш GPU Adapter, формула/кэш Temperature, таймаут воркера, секции `LiveCollector`; serde-зеркала `DiskVolumeMetrics`, `NetworkInterfaceMetrics`, `GpuUtilizationEntry`, `TemperatureEntry`, `GpuInfoResponse`, `LiveSnapshot`.
- **REQ-009**: Smoke расширяется проверкой формы секций `disks`/`network`/`gpu`/`temperatures` полного Live Snapshot и формы ответа `gpu_info` (`adapters` — массив); результат пишется в JSON-файл, Node-скрипт ждёт выхода до 60 с.
- **REQ-010**: Renderer-компоненты, hooks, Application API Adapter и тесты на моках `window.api` не изменяются; Electron-слой (`src/main`, `src/preload`) не изменяется и остаётся запускаемым.
- **REQ-011**: Факты прототипа #85 учтены: `PdhAddEnglishCounterW` с wildcard работает на неанглоязычной Windows, `PdhExpandWildCardPathW` не используется, `PDH_NO_DATA` на первом сэмпле трактуется как отсутствие данных/Unavailable; при противоречии с ADR 0018 обновить ADR/план до кодирования.
- **SEC-001**: Privileged API только в Main (Rust-ядро); `@tauri-apps/*` только в Application API Adapter; новых JS-плагинов Tauri, ослабления CSP и повышения привилегий нет; секреты не попадают в Application Log, Log Redaction не обходится; метрики не порождают PowerShell-процессов.
- **CON-001**: Один крейт `src-tauri`; `edition = "2024"`, rustfmt `max_width = 100`, clippy `-D warnings`, тесты inline; `ipc/` — единственное место `#[tauri::command]` и зависимости от `tauri`.
- **CON-002**: Источники и формулы сохраняют паритет с Electron 1:1; отклонения только из ADR 0018/0020/0021; `windows` 0.62 и `wmi` 0.18 без новых крейтов и без `sysinfo`.
- **GUD-001**: Правки слоёв — по ADR 0020/0021; не трогать замороженный Electron-слой; `/dup-scan (локальный jscpd)` держать зелёным для активных слоёв.
- **PAT-001**: Формат плана, коммиты на русском `type: кратко`, PR с первой строкой `Closes #96` и строкой `Skills: ...`.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Общая инфраструктура воркеров и источников Main (Rust)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                  | Completed | Date       |
| -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-001 | Вынести общий `monitoring/worker.rs` (`WorkerError`, `WORKER_TIMEOUT = 5s`, `receive_with_timeout`) и `monitoring/wmi_worker.rs` (`WmiWorker` с выделенным `std::thread`, ленивыми COM-соединениями `ROOT\CIMV2`/`ROOT\WMI` на своём потоке, типизированным `query` с таймаутом); перевести `WindowsSystemInfoSource` на общий `WmiWorker`; добавить фичи `windows` `Win32_Storage_FileSystem` и `Win32_System_Performance`. | [x]       | 2026-12-17 |

### Implementation Phase 2

- GOAL-002: Disk Volume (#97) и Network Interface (#99)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                        | Completed | Date       |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-002 | Реализовать `monitoring/disk.rs`: Win32-источник (`GetLogicalDriveStringsW`, `GetDriveTypeW(DRIVE_FIXED)`, `GetVolumeInformationW`, `GetDiskFreeSpaceExW`), чистые `parse_mount_points`/`filter_fixed_mounts`/`build_disk_volume`, `DiskVolumeSource`/`DiskMonitor` с fallback `[]`, inline-тесты (Unavailable, пропуск без размера, DRIVE_FIXED, ошибка) и serde-зеркало.                                                                         | [x]       | 2026-12-17 |
| TASK-003 | Реализовать `monitoring/network.rs` и сетевую часть `monitoring/pdh_worker.rs`: постоянный PDH-query (`PdhOpenQueryW` + `PdhAddEnglishCounterW`, двойной прогрев `PdhCollectQueryData`), `PdhGetFormattedCounterArrayW`, чтение rx/tx по инстансам, чистую `aggregate_network_counters` (объединение, фильтр нулевых, пустой результат, нечисловые значения → 0), `NetworkSource`/`NetworkMonitor`, таймаут с логом; inline-тесты и serde-зеркало. | [x]       | 2026-12-17 |

### Implementation Phase 3

- GOAL-003: GPU Utilization (#99), GPU Adapter и Temperature (#98)

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   | Completed | Date       |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-004 | Реализовать GPU-часть `monitoring/gpu.rs` и `monitoring/pdh_worker.rs`: PDH `\GPU Engine(*)\Utilization Percentage`, чистые `luid_key_of`/`aggregate_gpu_util_samples`, `GpuUtilSource`/`GpuLiveMonitor` с warmup `null` и fallback `[{ utilization: null }]`; `GpuInfoAdapter`/`GpuInfoResponse`, `GpuInfoSource`/`GpuInfoMonitor` (кэш на сессию, ошибка → пустой список с записью в лог), WMI `Win32_VideoController` маппинг (`Unknown GPU`, `null`-строки, `AdapterRAM` ~4 ГБ, `sharedMemoryBytes: null`); inline-тесты и serde-зеркало. | [x]       | 2026-12-17 |
| TASK-005 | Реализовать `monitoring/temperature.rs`: WMI `ROOT\WMI` `MSAcpi_ThermalZoneTemperature`, чистая формула `round((tenthsKelvin − 2732) / 10)`, `TemperatureSource`/`TemperatureMonitor` с eager-probe один раз и кэшем на сессию, ошибка/отказ доступа → `[]`, ленивый fallback; inline-тесты и serde-зеркало.                                                                                                                                                                                                                                  | [x]       | 2026-12-17 |

### Implementation Phase 4

- GOAL-004: Интеграция IPC/LiveCollector, smoke и чек-лист

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | Completed | Date       |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-006 | Интегрировать источники: `AppState` владеет общим `WmiWorker`, `PdhWorker`, мониторами GPU/Temperature, сетевым/GPU-источниками; eager-probe Temperature в фоне при старте; `LiveCollector` заполняет `disks`/`network`/`gpu`/`temperatures` на каждом такте; команда `ipc/gpu_info.rs` через `IpcResult`/`with_safe_handler` + регистрация в `lib.rs` (debug и release); тесты `LiveCollector` (все секции, ошибки не роняют такт) и `gpu_info` IPC (успех, ошибка/лог, rate-limit). | [x]       | 2026-12-17 |
| TASK-007 | Расширить smoke: `smoke_probe.js.inc` проверяет форму секций Live Snapshot (`disks`/`network`/`gpu`/`temperatures`) и `api.gpu.getInfo()` (`adapters`), `smoke-tauri.mjs` требует `gpuOk`, Rust-тест шаблона обновлён; выполнить `npm run check` и `npm run smoke`; подготовить план, PR с `Closes #96–#99`, строкой `Skills:` и ручным чек-листом Windows «Electron ↔ Tauri» для человека.                                                                                           | [x]       | 2026-12-17 |

## 3. Alternatives

- **ALT-001**: Отдельный PR на каждый тикет #97–#99 — отклонено в режиме implement-spec: один PR закрывает спецификацию #96 и все её тикеты.
- **ALT-002**: PowerShell fallback для метрик — отклонено ADR 0018: нативные Win32/WMI/PDH-источники без порождения процессов.
- **ALT-003**: Один общий воркер на WMI и PDH или `spawn_blocking` на каждый вызов — отклонено ADR 0018: Docker/COM/PDH-состояние привязано к потоку, тяжёлый WMI не должен задерживать live-тик.
- **ALT-004**: `GetIfTable2`/DXGI как альтернативные источники сети/GPU — отклонено ADR 0018: другой набор адаптеров/полей и потеря паритета с Electron.

## 4. Dependencies

- **DEP-001**: `plan/process-tauri-migration-slices-1.md` (фаза 2), ADR 0018, 0020, 0021.
- **DEP-002**: Факты прототипа #85 (PDH на неанглоязычной Windows, `PDH_NO_DATA`, `PdhAddEnglishCounterW` с wildcard).
- **DEP-003**: Крейты `windows` 0.62 (фичи `Win32_Storage_FileSystem`, `Win32_System_Performance`) и `wmi` 0.18; Rust 1.100.1, VS Build Tools, WebView2.

## 5. Files

- **FILE-001**: `src-tauri/Cargo.toml` — фичи `windows` для FileSystem/Performance.
- **FILE-002**: `src-tauri/src/monitoring/worker.rs`, `wmi_worker.rs`, `disk.rs`, `network.rs`, `gpu.rs`, `temperature.rs`, `pdh_worker.rs`, `collector.rs`, `mod.rs`, `system_info.rs` — источники, воркеры, тесты.
- **FILE-003**: `src-tauri/src/ipc/gpu_info.rs`, `state.rs`, `live.rs`, `mod.rs`, `smoke.rs`, `smoke_probe.js.inc`, `lib.rs` — IPC-команда, интеграция состояния, smoke.
- **FILE-004**: `scripts/smoke-tauri.mjs` — проверка `gpuOk`.
- **FILE-005**: `plan/feature-monitoring-1.md` — этот план.

## 6. Testing

- **TEST-001**: Rust inline `#[cfg(test)]`: Disk (маппинг, Unavailable, `DRIVE_FIXED`, ошибка), Network (агрегация, фильтр, пусто, ошибка), GPU (LUID, максимум/сортировка/округление, warmup/fallback, GPU Info маппинг/кэш/ошибка, serde), Temperature (формула, фильтр, кэш eager-probe, ошибка → `[]`, serde), worker timeout/disconnect/log, `LiveCollector` (все секции, деградация не роняет такт), `gpu_info` IPC (успех, ошибка, rate-limit), serde-зеркала.
- **TEST-002**: `npm run check` — lint, format:check, check:boundaries, check:file-size, typecheck, Vitest (Renderer/Shared/Electron без изменений), `check:rust` (fmt, clippy `-D warnings`, cargo test `--locked`).
- **TEST-003**: `npm run smoke` — реальный Tauri happy path, форма Live Snapshot с новыми секциями и `gpu_info`, JSON-результат, таймаут 60 с.
- **TEST-004**: Ручной чек-лист Windows «Electron ↔ Tauri» по Monitoring заполняется человеком в PR до приёмки среза.

## 7. Risks & Assumptions

- **RISK-001**: PDH-счётчики `GPU Engine` недоступны на части машин (нет WDDM 2.x/VM) — обрабатывается fallback `[{ utilization: null }]`; smoke проверяет форму, реальные значения подтверждает ручной чек-лист.
- **RISK-002**: `PdhGetFormattedCounterArrayW` может вернуть `PDH_NO_DATA`/`PDH_MORE_DATA` на первом сэмпле — обрабатывается как пустой результат/повторный запрос размера буфера по фактам #85.
- **RISK-003**: WMI/PDH-вызов может зависнуть — таймаут 5 с в воркере возвращает Unavailable и пишет в Application Log; зависший поток не блокирует другие секции.
- **RISK-004**: Smoke требует GUI-сессию и времени сборки; при недоступности фиксируется как невыполнимый с причиной.
- **ASSUMPTION-001**: Текущее поведение Electron на `main` — эталон паритета 1:1; Renderer и его тесты на моках `window.api` не требуют изменений.

## 8. Related Specifications / Further Reading

- Issue #96 «Реализовать срез Monitoring SystemDeck на Tauri + Rust» и тикеты #97–#99.
- `plan/process-tauri-migration-slices-1.md` — план вертикальных срезов (TASK-005/006).
- `docs/adr/0018-windows-metrics-sources-rust.md`, `docs/adr/0020-tauri-rust-layers-boundaries.md`, `docs/adr/0021-ipc-contract-rust-shared.md`.
- Прототип #85 (факты PDH на неанглоязычной Windows).
