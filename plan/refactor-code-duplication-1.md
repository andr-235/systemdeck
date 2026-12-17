---
goal: 'Устранить дублирование кода, найденное локальным jscpd в src (без legacy Electron)'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'Complete'
tags: [refactor, quality, deduplication]
---

# Introduction

![Status: Complete](https://img.shields.io/badge/status-Complete-brightgreen)

План рефакторинга после локального прогона `jscpd src --min-lines 8 --min-tokens 60 --ignore-identifiers=consistent`: убрать дубли в Tauri Application API Adapter, React-виджетах, CSS и Shared IPC-контрактах без изменения поведения. Legacy Electron-слой (`src/main`, `src/preload`) не правится: по решению пользователя он будет удалён, поэтому дубли только в нём остаются вне объёма.

## 1. Requirements & Constraints

- **REQ-001**: Сохранить публичные контракты (`AppAPI`, `IpcContracts`, экспорты компонентов) и поведение Tauri adapter.
- **REQ-002**: Не менять IPC-контракт Rust ↔ Shared и не добавлять runtime-зависимости в Shared.
- **REQ-003**: Убрать дубли, найденные `jscpd`, в не-legacy коде без ослабления проверок и без правки конфигурации `jscpd`/ignore-правил ради скрытия совпадений.
- **REQ-004**: Не изменять `src/main` и `src/preload` (legacy Electron, будет удалён).
- **CON-001**: Соблюдать границы слоёв ADR 0020: Renderer не импортирует адаптер/Electron/Tauri, `@tauri-apps/*` только в адаптере, Rust-модули вне `ipc/` без `tauri`.
- **CON-002**: Проверки: `npm run check`; тесты Renderer/Shared — Vitest, Rust — `cargo test`; `npm run smoke` при изменениях адаптера.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Устранить дубли в Tauri Application API Adapter, Renderer-компонентах и CSS.

| Task     | Description                                                                                                                                | Completed | Date       |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------ | --------- | ---------- |
| TASK-001 | Убрать повторы в `renderer/src/applicationApi.ts`: generic-хелперы `createInfoApi`/`requestCommand`, единое описание `api`.                | [x]       | 2026-12-17 |
| TASK-002 | Вынести общие `WidgetList` и `StatusBadge` для `DiskWidget`/`NetworkWidget` и `CleanerStatusBadge`/`StorageStatusBadge`.                   | [x]       | 2026-12-17 |
| TASK-003 | Сгруппировать общие CSS-правила в `renderer/src/assets/main.css` (кнопки, таблицы, поля, карточки, focus/панели) без визуальных изменений. | [x]       | 2026-12-17 |

### Implementation Phase 2

- GOAL-002: Устранить дубли в Shared-контрактах и подтвердить результат jscpd.

| Task     | Description                                                                                                                                                                            | Completed | Date       |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- | ---------- |
| TASK-004 | Заменить повторяющийся conditional-тип `IpcContracts` на компактные группы map по каналам; заменить список type-экспортов `shared/ipc/index.ts` на `export type * from './contracts'`. | [x]       | 2026-12-17 |
| TASK-005 | Прогнать `npm run check`, `npm run smoke` и повторный `jscpd` с исходными параметрами; подтвердить отсутствие дублей вне legacy Electron.                                              | [x]       | 2026-12-17 |

### Вне объёма

- Legacy Electron (`src/main`, `src/preload`): дубли IPC-фабрик, мониторинга, `fileTypes.ts`, preload и cross-clone с адаптером не исправляются, слой будет удалён.

## 3. Alternatives

- **ALT-001**: Поднять `--min-lines`/`--min-tokens` или добавить пути в ignore — отклонено: скрывает дубли, а не исправляет.
- **ALT-002**: Править `src/main` и `src/preload` — отклонено по решению пользователя: legacy Electron удаляется.
- **ALT-003**: Оставить self-overlap в типах `IpcContracts` — отклонено: map сгруппирован по доменам без изменения контракта.

## 4. Dependencies

- **DEP-001**: Установленный локально `jscpd` и npm-зависимости проекта (без скачивания).
- **DEP-002**: Существующие тесты Vitest/Rust, `npm run check` и `npm run smoke`.

## 5. Files

- **FILE-001**: `src/renderer/src/applicationApi.ts`.
- **FILE-002**: `src/renderer/src/components/WidgetList.tsx`, `StatusBadge.tsx`, `DiskWidget.tsx`, `NetworkWidget.tsx`, `cleaner/CleanerStatusBadge.tsx`, `storage/StorageStatusBadge.tsx`.
- **FILE-003**: `src/renderer/src/assets/main.css`.
- **FILE-004**: `src/shared/ipc/contracts.ts`, `src/shared/ipc/index.ts`.

## 6. Testing

- **TEST-001**: `npm run typecheck` и `npm run test` (Vitest, включая `DiskWidget.test.tsx`, `applicationApi.test.ts`).
- **TEST-002**: `npm run check` (lint, format, boundaries, file-size, typecheck, test, check:rust).
- **TEST-003**: `npm run smoke` после изменений Application API Adapter.
- **TEST-004**: Повторный `jscpd` с параметрами из задачи; подтвердить 0 клонов вне `src/main` и `src/preload`.

## 7. Risks & Assumptions

- **RISK-001**: Изменение порядка CSS-правил может повлиять на каскад; проверка — сохранение всех свойств и существующие тесты/сборка.
- **RISK-002**: `export type *` должен сохранить все прежние type-экспорты; проверка — `tsc` и тесты.
- **RISK-003**: После удаления legacy Electron jscpd-клоны в `src/main` и `src/preload` исчезнут вместе с файлами.
- **ASSUMPTION-001**: Публичные экспорты компонентов (`DiskWidget`, `NetworkWidget`, `CleanerStatusBadge`, `StorageStatusBadge`) используются тестами и сохраняются.

## 8. Related Specifications / Further Reading

- `AGENTS.md`, `CONTEXT.md`, `docs/architecture.md`, ADR 0020/0021.
