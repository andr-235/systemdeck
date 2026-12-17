---
goal: 'Устранить дублирование кода в src-tauri, найденное локальным jscpd'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'Completed'
tags: [refactor, rust, quality, deduplication]
---

# Introduction

![Status: Completed](https://img.shields.io/badge/status-Completed-green)

План рефакторинга после локального прогона `jscpd src-tauri --min-lines 8 --min-tokens 60 --ignore-identifiers=consistent`: убрать дубли в Rust-ядре без изменения IPC-контрактов и поведения. Затрагиваются обобщение мониторинговых источников/кэшей, IPC-обёртки, общие тестовые хелперы и структурные повторы.

## 1. Requirements & Constraints

- **REQ-001**: Сохранить IPC-контракты, имена Tauri-команд и сериализацию ответов.
- **REQ-002**: Сохранить обработку ошибок, таймаутов, логирование и Log Redaction.
- **REQ-003**: Убрать дубли, найденные `jscpd`, без ослабления проверок и без изменения конфигурации `jscpd`.
- **CON-001**: Чистая логика Rust вне `ipc/` не зависит от крейта `tauri`.
- **CON-002**: Проверки: `npm run check`, `npm run smoke`, повторный `jscpd src-tauri`.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Обобщить мониторинговые источники и кэши в `src-tauri/src/monitoring`.

| Task     | Description                                                                                      | Completed | Date       |
| -------- | ------------------------------------------------------------------------------------------------ | --------- | ---------- |
| TASK-001 | Ввести `MonitorSource<T>`, `CachedMonitor<T>`, `ReadMonitor<T>`, `ProbeMonitor<T>` в `cache.rs`. | [x]       | 2026-12-17 |
| TASK-002 | Заменить WMI/PDH-обёртки на `WmiClient`/`WmiQuerySource` и `PdhQuerySource`.                     | [x]       | 2026-12-17 |
| TASK-003 | Свести тестовые фейки и проверки ошибок в `worker.rs`/`util/test_support.rs`.                    | [x]       | 2026-12-17 |

### Implementation Phase 2

- GOAL-002: Убрать дубли в IPC, логгере, сборке окна и тестах.

| Task     | Description                                                                                | Completed | Date       |
| -------- | ------------------------------------------------------------------------------------------ | --------- | ---------- |
| TASK-004 | Обобщить асинхронные IPC-обработчики и упростить `AppState`.                               | [x]       | 2026-12-17 |
| TASK-005 | Устранить самоповторы `logger.rs`, `lib.rs`, `monitoring/mod.rs`, `snapshot.rs`, `cpu.rs`. | [x]       | 2026-12-17 |
| TASK-006 | Прогнать `npm run check`, `npm run smoke` и повторный `jscpd`; зафиксировать улучшение.    | [x]       | 2026-12-17 |

## 3. Alternatives

- **ALT-001**: Поднять `--min-lines`/`--min-tokens` или расширить ignore — отклонено: скрывает дубли.
- **ALT-002**: Оставить дубли в тестах — отклонено: запрошено исправить все найденные совпадения.

## 4. Dependencies

- **DEP-001**: Локальный `jscpd` и существующие тесты Rust.
- **DEP-002**: `npm run check`, `npm run smoke`.

## 5. Files

- **FILE-001**: `src-tauri/src/monitoring/*.rs`, `src-tauri/src/util/*.rs`.
- **FILE-002**: `src-tauri/src/ipc/*.rs`, `src-tauri/src/system/process_termination.rs`, `src-tauri/src/lib.rs`.

## 6. Testing

- **TEST-001**: `npm run check` (rustfmt, clippy `-D warnings`, `cargo test`, Vitest).
- **TEST-002**: `npm run smoke` после изменений Rust/IPC.
- **TEST-003**: Повторный `jscpd src-tauri` с исходными параметрами; сравнение статистики.

## 7. Risks & Assumptions

- **RISK-001**: Изменение тестовых хелперов может скрыть регрессию; проверка — сохранение всех поведенческих тестов и `cargo test`.
- **RISK-002**: Обобщение источников не должно менять fallback-значения и тексты логов; проверка — существующие тесты и smoke.

## 8. Related Specifications / Further Reading

- `AGENTS.md`, `CONTEXT.md`, `docs/adr/0020`, `docs/adr/0021`.
