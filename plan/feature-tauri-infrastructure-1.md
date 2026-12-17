---
goal: 'Инфраструктурный вертикальный срез миграции SystemDeck на Tauri 2 + Rust (spec #90, тикеты #91–#94)'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'Completed'
tags: [feature, migration, architecture, tauri, rust, ipc]
---

# Introduction

![Status: Completed](https://img.shields.io/badge/status-Completed-brightgreen)

Реализация первого (инфраструктурного) вертикального среза миграции SystemDeck с Electron на Tauri 2 + Rust в рамках карты #72 и плана `plan/process-tauri-migration-slices-1.md` (фаза 1). Спецификация — issue #90, тикеты — #91 (Tauri shell, IPC-обёртка, Application API Adapter, ping, Application Log, гейты, smoke, CI), #92 (System Information и CPU Info), #93 (Live Subscription CPU/RAM), #94 (репортинг ошибок Renderer). Один PR закрывает #90–#94; Electron-слой остаётся legacy и запускаемым.

## 1. Requirements & Constraints

- **REQ-001**: SystemDeck запускается на Tauri 2 + Rust-ядре (`src-tauri`) и открывает окно 900×670 с заголовком SystemDeck; Renderer и Shared переиспользуются, Electron остаётся запускаемым (`dev:electron`/`build:electron`/`build:win:electron`).
- **REQ-002**: Shared-контракты: snake_case-имена 14 Tauri-команд, `SHARED_CONTRACT_VERSION = 'sd-026'`, `reportRendererError.scope` = `'renderer'`, форма `AppAPI` не меняется.
- **REQ-003**: Application API Adapter (`src/renderer/src/applicationApi.ts`) — единственное место `@tauri-apps/api`, выставляет `window.api` только под Tauri, нормализует reject в `INTERNAL`, возвращает рабочий unsubscribe; Electron Preload не меняется по поведению.
- **REQ-004**: Rust-ядро: `IpcResult`-конверт, валидация (`VALIDATION_FAILED`), rate-limit 20/с, `with_safe_handler`, Application Log JSON-lines с Log Redaction, команды `ping`, `system_info`, `cpu_info`, `live_subscribe`/`live_unsubscribe`, `report_renderer_error`; модули вне `ipc/`/`lib.rs`/`main.rs` не зависят от `tauri`.
- **REQ-005**: `system_info` и `cpu_info` — статические pull-контракты с кэшем на сессию и `Unavailable`-семантикой (ADR 0018), источник — WMI/реестр/Win32 без PowerShell.
- **REQ-006**: Live Subscription: Main владеет тактом, `intervalMs` клампится [500, 5000] (нечисловой вход — `VALIDATION_FAILED`), push `systemdeck:push:live:snapshot` через `emit_to("main", ...)`, секции контракта сохранены, CPU/RAM из `NtQuerySystemInformation`, `GlobalMemoryStatusEx`, `GetPerformanceInfo` (свап 1:1), пауза при скрытии/минимизации окна по фактам #85.
- **REQ-007**: `report_renderer_error` принимает `scope: 'renderer'`, `message`, опциональные `stack`/`componentStack`, валидирует вход, пишет полный текст/stack только в Application Log с Log Redaction; stack не пересекает IPC.
- **REQ-008**: Гейты и упаковка: `check:boundaries` по ADR 0020 (Electron-правила сохранены), `check:rust` (fmt/clippy/test) в `npm run check`, `check:file-size` только `.tsx`, NSIS-конфигурация, `scripts/smoke-tauri.mjs` + smoke-режим Rust, CI `.github/workflows/ci.yml` на `windows-latest`.
- **SEC-001**: Capabilities минимальные (`core:default`), CSP в `tauri.conf.json`, харденинг окна (`on_navigation`, `on_new_window`, `on_download`, `on_permission_request`) в Rust-билдере; Privileged API только в Main; Log Redaction не обходится.
- **CON-001**: Renderer-тесты на моках `window.api` не меняются и зелёные; Electron-слой не удаляется и не получает новых функций.
- **CON-002**: Rust edition 2024, rustfmt `max_width = 100`, clippy `-D warnings`, toolchain 1.100.1; один крейт `src-tauri`; тесты `#[cfg(test)]` inline.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Тикет #91 — Tauri shell, IPC-обёртка, Application API Adapter, ping, Application Log, гейты, smoke, CI

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                     | Completed | Date       |
| -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-001 | Крейт `src-tauri` (`main.rs`/`lib.rs`, `tauri.conf.json`, capabilities `core:default`, харденинг окна через `WebviewWindowBuilder::from_config` + `create: false`, иконки), `vite.config.ts` renderer, `rust-toolchain.toml`, `src-tauri/rustfmt.toml`, скрипты `dev`/`build`/`build:unpack`/`build:win`/`smoke` + Electron-суффиксы, `check:rust`, `.github/workflows/ci.yml`.                 | [x]       | 2026-12-17 |
| TASK-002 | Shared (`channels.ts` snake_case, `SHARED_CONTRACT_VERSION = 'sd-026'`, scope `'renderer'`), адаптер `src/renderer/src/applicationApi.ts` + тесты, подключение адаптера в `main.tsx`; legacy Electron остаётся зелёным.                                                                                                                                                                         | [x]       | 2026-12-17 |
| TASK-003 | Rust: `ipc/` обёртка (`IpcResult`, `IpcError`, rate-limit 20/с, `with_safe_handler`), команда `ping`, `util/logger.rs` (JSON-lines, redaction, ротация, путь `%LOCALAPPDATA%\com.systemdeck.app\logs\systemdeck.log`), smoke-режим (`SYSTEMDECK_SMOKE=1`, `SYSTEMDECK_SMOKE_RESULT`, команда `smoke_report`), `scripts/smoke-tauri.mjs`; переписать `scripts/check-boundaries.mjs` по ADR 0020. | [x]       | 2026-12-17 |

### Implementation Phase 2

- GOAL-002: Тикет #92 — System Information и CPU Info из Rust-ядра

| Task     | Description                                                                                                                                                                                                                                                                                                                              | Completed | Date       |
| -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-004 | Rust-модули System Info (WMI `Win32_OperatingSystem`/`Win32_ComputerSystem`/`Win32_BaseBoard` + hostname/uptime/arch) и CPU Info (реестр `ProcessorNameString`/`~MHz`, `GetLogicalProcessorInformationEx`), кэш на сессию, trait-границы и inline-тесты, команды `system_info`/`cpu_info`, serde-зеркала, smoke проверяет форму ответов. | [x]       | 2026-12-17 |

### Implementation Phase 3

- GOAL-003: Тикет #93 — Live Snapshot CPU/RAM через Live Subscription

| Task     | Description                                                                                                                                                                                                                                                                                                                                                                                       | Completed | Date       |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-005 | Rust: CPU Snapshot (`NtQuerySystemInformation(SystemProcessorPerformanceInformation)`), Memory (`GlobalMemoryStatusEx` + `GetPerformanceInfo`), дельта CPU и swap-формула 1:1, планировщик Main с паузой при скрытии окна (факты #85), команды `live_subscribe`/`live_unsubscribe`, push `systemdeck:push:live:snapshot`, serde-зеркало, тесты с fake clock, smoke проверяет форму Live Snapshot. | [x]       | 2026-12-17 |

### Implementation Phase 4

- GOAL-004: Тикет #94 — Репортинг ошибок Renderer в Application Log

| Task     | Description                                                                                                                                                                                                                                                     | Completed | Date       |
| -------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-006 | Rust-команда `report_renderer_error` (валидация `scope: 'renderer'`, запись message/stack/componentStack в Application Log с redaction, ошибка записи не ломает ответ), serde-зеркало, inline-тесты; ErrorBoundary работает через адаптер без изменений тестов. | [x]       | 2026-12-17 |

## 3. Alternatives

- **ALT-001**: Отдельный PR на каждый тикет #91–#94 — отклонено в режиме implement-spec: один PR закрывает спецификацию #90 и все её тикеты.
- **ALT-002**: `specta`/`tauri-specta` для синхронизации типов — отклонено ADR 0021: ручные serde-зеркала с тестами.
- **ALT-003**: PowerShell fallback для метрик — отклонено ADR 0018: нативные Win32/WMI/PDH-источники.

## 4. Dependencies

- **DEP-001**: `plan/process-tauri-migration-slices-1.md` (фаза 1), ADR 0018–0021.
- **DEP-002**: Rust 1.100.1 + VS Build Tools 2022 + WebView2 Runtime (проверены #77), факты прототипа #85.
- **DEP-003**: npm-пакеты `@tauri-apps/api` 2.x и `@tauri-apps/cli` 2.x, crates `tauri` 2.x, `windows` 0.62, `wmi` 0.18, `serde`/`serde_json`, `tokio`.

## 5. Files

- **FILE-001**: `src-tauri/**` — Rust-ядро, конфигурация Tauri, capabilities, иконки.
- **FILE-002**: `src/shared/ipc/channels.ts`, `src/shared/api.ts`, `src/shared/ipc/contracts.ts` — контракты.
- **FILE-003**: `src/renderer/src/applicationApi.ts`, `applicationApi.test.ts`, `main.tsx` — Application API Adapter.
- **FILE-004**: `vite.config.ts`, `package.json`, `package-lock.json`, `tsconfig*.json`, `eslint.config.mjs`, `vitest.config.ts`, `rust-toolchain.toml`.
- **FILE-005**: `scripts/check-boundaries.mjs`, `scripts/smoke-tauri.mjs`, `.github/workflows/ci.yml`.
- **FILE-006**: `plan/feature-tauri-infrastructure-1.md` — этот план.

## 6. Testing

- **TEST-001**: Vitest: новые тесты Application API Adapter на моках `@tauri-apps/api/core` и `@tauri-apps/api/event`; существующие Renderer-тесты на моках `window.api` не изменены и зелёные; legacy Electron-тесты зелёные.
- **TEST-002**: Rust inline `#[cfg(test)]`: redaction/JSON-lines, rate-limit с fake clock, `with_safe_handler`, валидация `intervalMs` и `report_renderer_error`, дельта CPU-тиков, swap-формула, кэш System/CPU Info, планировщик с fake clock, serde-зеркала JSON всех команд и push-типа.
- **TEST-003**: `npm run check` (lint, format, boundaries, file-size, typecheck, test, check:rust) и `npm run smoke` (реальный Tauri happy path с JSON-результатом и таймаутом 60 с).
- **TEST-004**: Ручной чек-лист Windows «Electron ↔ Tauri» в PR (заполняется человеком до приёмки среза).

## 7. Risks & Assumptions

- **RISK-001**: Smoke с реальным WebView2 требует GUI-сессии и времени сборки; при недоступности smoke фиксируется как невыполнимый с причиной.
- **RISK-002**: WMI/PDH/реестр на неанглоязычной Windows и >64 CPU — покрывается фактами #85 и ручным чек-листом.
- **RISK-003**: Параллельная работа над #92–#94 после #91 может дать конфликты в `ipc/mod.rs`, `lib.rs` и `smoke-tauri.mjs`; разрешается merger-шагом.
- **ASSUMPTION-001**: Текущее поведение Electron на `main` — эталон паритета; отступления только из ADR 0018/0019/0021.

## 8. Related Specifications / Further Reading

- Issue #90 «Реализовать инфраструктурный срез SystemDeck на Tauri + Rust» и тикеты #91–#94.
- `plan/process-tauri-migration-slices-1.md` — план вертикальных срезов.
- `docs/architecture.md`, `docs/adr/0018-windows-metrics-sources-rust.md`, `docs/adr/0020-tauri-rust-layers-boundaries.md`, `docs/adr/0021-ipc-contract-rust-shared.md`.
